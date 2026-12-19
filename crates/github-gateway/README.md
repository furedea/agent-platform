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
github-gateway admin --config /path/to/gateway.json (list | show <id> | approve <id> | deny <id>)
github-gateway check-owner-auth
```

```json
{
  "socket_path": "/var/run/agent-gh-gateway/sock",
  "admin_socket_path": "/var/lib/agent-gh-gateway/admin.sock",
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
      "mode": "inline",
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

`admin_socket_path` and `step_up` are optional; with `step_up.mode` omitted or `"admin"`,
`step_up` needs `admin_socket_path`, and the two sockets must differ. With `"mode": "inline"` no
admin socket is needed. See [Step-up approval](#step-up-approval).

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

A push whose new commits change a workflow file waits for the owner instead of going to GitHub
([#13](https://github.com/furedea/agent-platform/issues/13)). Without `step_up` in the
configuration, such a push goes out with the write token like any other, and GitHub refuses it
unless that token has `workflows` write.

- **Detection.** Every commit the remote lacks is compared with each of its parents
    (`git diff-tree --stdin -r -m --root --no-renames`), so a merge, a commit a later one reverts, a
    rename (a deletion and an addition), and a change of mode or type all count. A change to
    `.github`, `.github/workflows`, or anything under `.github/workflows/` needs approval. Local
    actions under `.github/actions/` and scripts a workflow runs are not covered. A workflow path that
    is not UTF-8 or holds a control or bidirectional formatting character is refused with
    `bundle_invalid`, since the owner could not read it as it is.
- **Record.** The push becomes an `ApprovalRecord` (schema `github-gateway/approval-record/v1`,
    every value a string): repository, branch, lease, `new_oid`, the new commits, the SHA-256 of the
    bundle, the workflow changes, the SHA-256 of their full-index patch, and when it was created and
    expires (15 minutes later). The owner's decision is bound to
    `record_digest = SHA256(RFC8785_JCS(record))`. `git.push` answers
    `{"outcome": "approval_required", "approval_id": ...}`. A newer push of the same branch that also
    needs approval supersedes the older one; pushing the same commits again returns the pending
    approval instead, so a repeated push cannot replace what the owner is approving.
- **State.** `state_dir/approvals/<id>/` holds the record, the bundle, the workflow diff, and
    `events.jsonl`, an append-only log synced on every line: `pending`, then `consumed`, `dispatched`,
    and `pushed`, `failed`, or `unknown`; or `denied`, `expired`, or `superseded`. Each state is
    logged before the step it stands for, so a decision, the single use, an expiry, or a replacement
    holds across a restart. At start, a `consumed` approval becomes `failed` (it never reached the
    push) and a `dispatched` one `unknown`. A record whose digest is not the logged one, or a log
    that breaks the state rules, makes the approval unusable. The bundle is deleted when the approval
    ends.
- **Sockets.** Agents may only read an approval with `approval.status`. Decisions are
    `AdminRequest`s, which only the admin socket parses; it is created readable and writable by the
    Gateway's user alone, and its directory must be out of the agents' sandboxes.
- **Approval mode.** `step_up.mode` is `"admin"` by default, keeping the two-step flow for headless
    VMs: `git.push` answers `approval_required` and the owner approves later with
    `github-gateway admin approve <id>`. With `"mode": "inline"`, `git.push` holds the same record
    and asks the owner directly through the device prompt (naming the repository, branch, new
    commit, and changed workflow files); if they confirm, the Gateway consumes the approval and
    carries out the same checked push in that request, returning `pushed`. If they cancel or
    verification fails, nothing is pushed, the approval is denied, and the refusal is audited.
    `gh-gw` allows five minutes for the Gateway's answer, beyond the device prompt's two-minute
    limit.
- **Approval.** `approval.approve` names the approval and the `record_digest` the owner was shown
    (`github-gateway admin approve <id>` shows the record and the diff, then sends that digest). The
    diff is shown only when its bytes still have the SHA-256 the record holds, with every control and
    bidirectional formatting character but line feeds and tabs, and every byte that is not UTF-8,
    written as an escape, so nothing in it can hide a line on the owner's terminal. The device prompt
    names the commit and the first digits of the record digest. The
    Gateway then asks the owner itself, with the device's authentication prompt (Touch ID, or the
    password), logs `consumed`, and carries the push out from the stored bundle: every check of an
    agent's push again, and the new commits and the workflow diff must be the ones the record binds.
    Only then does it run `mint_command`, with `{repository}` (`owner/name`), `{owner}`, `{name}`,
    and `{token_dir}` filled in, without a shell or environment, and read the token from
    `{token_dir}/token`, which it deletes at once. It refuses a token that
    `GET /installation/repositories` shows reaching more than the repository, logs `dispatched`,
    pushes with the token, and revokes it with `DELETE /installation/token` whatever the push did.
    A token directory a stopped Gateway left behind is removed when the Gateway starts.
- **Audit.** Besides the record of each request (on either socket), the audit log has one line per
    step: `push.approval_requested`, `approval.approved`, `approval.denied`, `approval.expired`,
    `approval.superseded`, and `approval.executed`, each with the approval ID, repository, branch,
    `new_oid`, and `record_digest`. No token, bundle, or diff is written to it.

The device prompt needs the owner's logged-in session, so the tests use a fake;
[ADR-0003](../../docs/adr/0003_owner_verification_with_local_authentication.md) records how it is
called. `github-gateway check-owner-auth` shows the prompt once, to check it in a session.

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
