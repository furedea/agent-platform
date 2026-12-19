# github-gateway

The GitHub Gateway: a resident process that alone holds the GitHub write token and carries out the
closed list of operations of [`github-gateway-protocol`](../github-gateway-protocol/README.md). It
is the first Capability / Effect Gateway of agent-platform
([furedea/agent-config#291](https://github.com/furedea/agent-config/issues/291)).

The library holds the Gateway core, `Gateway::handle`, which turns the bytes of a request into the
bytes of a response and knows nothing about how they travel. `serve_stream` frames it over any byte
stream, and `serve` over a Unix domain socket. The `github-gateway` binary is that socket server.
Request handling, policy checks, secret scanning, bundle push and fetch, the GitHub client, and the
audit log do not depend on the socket or on launchd, so the core moves to the management VM
([furedea/agent-config#181](https://github.com/furedea/agent-config/issues/181)) unchanged.

## Running

```sh
github-gateway --config /path/to/gateway.json
github-gateway check-owner-auth
```

```json
{
  "socket_path": "/var/run/agent-gh-gateway/sock",
  "gateway": {
    "token_path": "/var/lib/agent-gh-gateway/token",
    "state_dir": "/var/lib/agent-gh-gateway/state",
    "mirrors_dir": "/var/lib/agent-gh-gateway/mirrors",
    "audit_log_path": "/var/lib/agent-gh-gateway/audit.jsonl",
    "trusted_owners": ["furedea"],
    "app_login": "furedea-agent[bot]",
    "github_api_url": "https://api.github.com",
    "git_remote_template": "https://github.com/{repository}.git",
    "max_payload_bytes": 33554432,
    "step_up": {
      "mint_command": [
        "/path/to/mint",
        "--format",
        "raw",
        "--repository",
        "{name}",
        "<app id>",
        "<private key>",
        "{token_dir}",
        "contents=write",
        "workflows=write",
        "metadata=read"
      ]
    }
  }
}
```

When upgrading, remove `admin_socket_path` and `gateway.step_up.mode` before starting the new
Gateway. Both are now unknown fields. Upgrade `gh-gw` with the Gateway. Old queued pushes are
never executed or resumed. Resubmit any desired change as a fresh push. The Gateway leaves legacy
approval files untouched.

`git_remote_template` takes `{repository}` (`owner/name`), `{owner}`, and `{name}`, and
`github_api_url` is the REST and GraphQL base, so the Gateway runs against a fake GitHub and local
bare repositories in tests. The token file is read again for every request, so a token that the
launcher rotates takes effect without a restart. The token is never logged and never on a command
line.

## Wire format

One request and one response per connection, each a single line of JSON (NDJSON). The Gateway
reads at most `max_payload_bytes` plus one line terminator and refuses a longer request with
`payload_too_large` before it parses anything. Everything after parsing is a protocol type, so an
unknown op or field is `invalid_request`.

## How the checks that need state work

- **Trusted owners.** A repository whose owner is not in `trusted_owners` is refused before any
    call.
- **Push.** The Gateway never reads an agent worktree. The bundle is imported into the Gateway's
    own bare mirror (`mirrors_dir/<owner>/<name>.git`). Every `git` command clears the environment,
    ignores system and global configuration, disables hooks and credential helpers, allows only the
    `https` and `file` transports, and indexes the pack with `--strict` object checks. The
    credential travels as an `http.<url>.extraHeader` in the environment, scoped to the remote's
    URL. The push uses `--force-with-lease` with the lease the agent sent. Everything git writes
    for a push goes to a quarantine directory that is deleted afterwards, so a refused push leaves
    no objects in the mirror. A git command that runs longer than ten minutes is killed, and git
    gives up on a connection that stalls.
- **"The App was last to push this branch."** Commits agents make carry the owner as author and
    committer, so commit metadata cannot show who pushed. The Gateway keeps a ledger
    (`state_dir/push_ledger.jsonl`) of the commit it last pushed to each branch. A branch is the
    App's when the ledger holds its current tip. Otherwise the newest activity of
    `GET /repos/{r}/activity?ref={branch}` (a push, a force push, the creation of the branch, or a
    merge) must be by `app_login` and end at the tip. Anything else, an unavailable activity record
    included, refuses the request. The ledger is updated in memory before it is written, so a failed
    write loses an entry only at a restart, and the activity record then recovers it.
- **Pull requests.** `pr.create` opens a pull request only from a head branch the App pushed last,
    by the same check, and refuses one whose created head commit is not the commit it checked.
    `pr.edit` and the review-thread operations act only on pull requests the App opened, and
    `comment.edit` only on comments it wrote. A logged-in bot is matched by its REST login
    (`<slug>[bot]`); a user whose login is the slug is not the App.
- **Secrets.** Titles, bodies, and replies are scanned, and so is every commit message and file
    that a push adds beyond what the remote already holds. A push that adds a file larger than
    32 MiB, or more than 256 MiB in total, is refused with `payload_too_large`, because a small
    bundle can hold far more once it is unpacked. The patterns are in
    [`src/secrets.rs`](src/secrets.rs); a refusal names the field or file and the kind of secret,
    never the value.
- **Audit log.** One JSON line per request, carried out or refused (and per step of a step-up
    approval, below): `timestamp` (RFC 3339 UTC),
    `caller_uid` and `caller_pid` (from the socket's peer credentials; `null` where the transport
    cannot tell), `op`, `repository`, `target` (`ref`, `refs`, `number`, `comment_id`, `thread_id`,
    or `run_id`), `payload_digest` (SHA-256 of the received bytes), `outcome` (`ok` or the error
    code), and `github_status` when GitHub refused. It holds no token, bundle, or request text.

## Auto-merge

`pr.auto_merge` is disabled unless Gateway configuration has an `auto_merge` section; when absent it
returns `auto_merge_disabled` without calling GitHub. When enabled, the Gateway reads the pull
request metadata, its paginated files, its bounded unified diff, check runs and combined commit
status for the inspected head commit, base-branch rulesets, unresolved review threads, and
`.github/auto_merge.json` strictly from the base commit (`ref=<base_sha>`, never the PR head). A
missing or invalid policy is `blocked`.

The repository policy lists the allowed kinds (`docs`, `test`, `refactor`, `renovate`) in a
non-empty, duplicate-free `allow` list plus optional `extra_blocked_paths`; the Gateway
configuration's `allow` list (default `["docs"]`) and repository list are intersected. Size limits
are fixed: `docs` allows 100 lines, 5 files, and 0 deletions, while other kinds allow 300 lines, 15
files, and 3 deletions.

The pure `automerge::evaluate` core combines the A through E floors, the allow intersection, diff
suppression scan, Renovate exception, required checks, mergeability, and review-thread state into a
fail-closed `blocked`, `pending`, or eligible verdict. API errors, malformed answers, an incomplete
diff, or a diff over the evaluation bound fail closed with a refusal. Every evaluation appends a
`pr.auto_merge.evaluation` audit record with the repository, pull request number, inspected
`head_sha`, verdict, reasons, and—when merged—the `kind`.

Requests are serialized per repository in-process: a second request for the same repository while
one is in flight returns `pending` with state `busy` and a 15-second retry delay immediately, while
requests for different repositories do not block each other. An eligible pull request is
squash-merged with `PUT /pulls/{n}/merge`, `merge_method: "squash"`, and `sha` pinned to the
inspected head commit; a 409 (head moved concurrently) or 405 (no longer mergeable) blocks without
retrying. When the pull request is `behind`, the Gateway always calls
`PUT /pulls/{n}/update-branch` with `expected_head_sha` pinned to the inspected head and returns
`pending` (`branch_updated`) on success; a 409 or 422 blocks without merging.

## Step-up approval

The Gateway asks the owner during the original request through `OwnerVerifier`. The default
device prompt times out after two minutes. Cancellation, timeout, or no available verifier
returns `owner_not_verified`. This check runs in the Gateway for all callers.

### Workflow pushes

- **Detection.** Every commit the remote lacks is compared with each of its parents
    (`git diff-tree --stdin -r -m --root --no-renames`), so a merge, a commit a later one reverts, a
    rename (a deletion and an addition), and a change of mode or type all count. For an existing
    branch the Gateway also compares its old and new tips to catch changes caused by rewriting
    history or moving to a commit GitHub already has. A change to
    `.github`, `.github/workflows`, or anything under `.github/workflows/` needs approval. Local
    actions under `.github/actions/` and scripts a workflow runs are not covered. A workflow path that
    is not UTF-8 or holds a control or bidirectional formatting character is refused with
    `bundle_invalid`, since the owner could not read it as it is.
- **Verification.** Missing `gateway.step_up` returns `step_up_unavailable` for a workflow push.
    Otherwise the owner sees the repository, branch, commit ID, commit count and workflow paths.
    The Gateway keeps the request in memory and releases the mirror during the prompt. After
    confirmation it reopens the mirror, checks the same bundle, lease and branch policy again,
    and refuses with `approval_mismatch` if the new commits or workflow changes differ.
- **Token.** The Gateway runs `mint_command` with an empty environment, substituting
    `{repository}`, `{owner}`, `{name}` and a fresh private `{token_dir}`. The command must mint a
    short-lived installation token scoped to that repository with `contents` and `workflows`
    write. The Gateway reads `{token_dir}/token`, removes the directory, and verifies the scope
    with `GET /installation/repositories`. It calls `DELETE /installation/token` immediately
    after the push, including on failure, or on a failed scope check. A revocation failure is
    reported on stderr. Startup removes any leftover token directories.
- **Audit.** `push.approval_requested`, `approval.approved` or `approval.denied`, and
    `approval.executed` for confirmed requests record the repository, branch, `new_oid` and
    outcome. The final `git.push` request record includes the caller and payload digest.

### Issue dispatch

Create an Issue without `agent:run` to get its number and URL without a prompt. The Gateway
refuses a create containing that label with `agent_run_on_create` before contacting GitHub.
An `issue.edit` adding the label prompts for the specific repository and Issue number before
any write, including title, body, other labels or sub-issues in the same request. The match
ignores surrounding whitespace and ASCII case. Removing the label needs no verification.
If verification fails the Issue stays intact and the owner can add the label directly on GitHub.
This policy is independent of the workflow token issuer.

The audit log records `issue.agent_run.refused` for creation attempts and
`issue.agent_run.approved` or `issue.agent_run.denied` for edit decisions, separately from the
request outcome. These events include the repository, Issue number when available, and outcome.

### Device prompt

The device prompt needs the owner's logged-in session, so the tests use a fake;
[ADR-0003](../../docs/adr/0003_owner_verification_with_local_authentication.md) records how it is
called. `github-gateway check-owner-auth` shows the prompt once, to check it in a session.

## Operational limits

Lists that GitHub serves a page at a time (files, reviews, check runs, jobs, review threads, and
the comments of a thread) are read in full. A list longer than fifty pages is refused with
`github_unavailable` rather than returned incomplete.

When told to stop (SIGTERM or Ctrl-C), the Gateway stops accepting and waits for the requests
under way. Every step of a request has a time limit of its own, so the wait ends, but a request
can take many steps (a push runs several git commands of up to ten minutes each), so a supervisor
decides when to kill the process instead.

The memory of a git child is not capped: a pack that is small but inflates to one very large commit
or tag can make `index-pack` use memory in proportion to that object before the size checks run.
What bounds it is `max_payload_bytes`, the eight connections served at once, and the ten-minute
limit on a command. Capping it needs a resource limit on the child (a `ulimit` wrapper or a
container), which is deployment work and is not done here.

Mirrors use git's default object format (SHA-1). A repository that uses SHA-256 cannot be mirrored,
so `git.push` and `repo.fetch` fail for it with `github_unavailable` until the Gateway learns the
remote's format. The protocol accepts 64-digit object IDs so that this can change without a
protocol change.

## Tests

`tests/gateway/` is the executable specification. Each test starts a Gateway against a fake GitHub
HTTP server and local bare repositories, so nothing touches the network. `git` has to be on `PATH`.
The test that connects to a real Unix domain socket is skipped where the environment forbids
creating sockets, such as an agent's sandbox; the framing tests run over an in-memory stream
everywhere.
