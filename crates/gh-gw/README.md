# gh-gw

The thin client agents use to ask the [GitHub Gateway](../github-gateway/README.md) for GitHub
operations ([furedea/agent-config#291](https://github.com/furedea/agent-config/issues/291)). It
turns a command line into one request of
[`github-gateway-protocol`](../github-gateway-protocol/README.md), sends it over the Gateway's Unix
domain socket, and prints the answer. The Gateway owns GitHub credentials and evaluates every GitHub operation.
Local configuration commands run without a socket or token.

## Commands

The following commands send a request to the Gateway.

| Command                                                                                                                     | Op                                         |
| --------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------ |
| `gh-gw git push --repo R --branch B [--remote origin] [--lease absent\|OID]`                                                | `git.push`                                 |
| `gh-gw repo fetch --repo R [--branch B]... [--remote origin]`                                                               | `repo.fetch`                               |
| `gh-gw pr create --repo R --title T --body … --base main --head B [--draft]`                                                | `pr.create`                                |
| `gh-gw pr edit --repo R --number N [--title] [--body …] [--base] [--draft\|--ready]`                                        | `pr.edit`                                  |
| `gh-gw pr comment --repo R --number N --body …`                                                                             | `pr.comment`                               |
| `gh-gw pr read --repo R --number N [--include diff,files,reviews,review-comments,checks]`                                   | `pr.read`                                  |
| `gh-gw pr auto-merge --repo R --number N [--dry-run]`                                                                       | `pr.auto_merge`                            |
| `gh-gw issue create --repo R --title T --body … [--label L]... [--parent N]`                                                | `issue.create`                             |
| `gh-gw issue edit --repo R --number N [--title] [--body …] [--add-label L]... [--remove-label L]... [--add-sub-issue N]...` | `issue.edit`                               |
| `gh-gw issue comment --repo R --number N --body …`                                                                          | `issue.comment`                            |
| `gh-gw comment edit --repo R --comment-id ID --body …`                                                                      | `comment.edit`                             |
| `gh-gw review-thread reply --repo R --number N --thread-id ID --body …`                                                     | `review_thread.reply`                      |
| `gh-gw review-thread resolve --repo R --number N --thread-id ID`                                                            | `review_thread.resolve`                    |
| `gh-gw run list --repo R [--branch B] [--head-oid OID] [--limit N]`                                                         | `run.list`                                 |
| `gh-gw run view\|logs\|rerun-failed --repo R --run-id ID`                                                                   | `run.view`, `run.logs`, `run.rerun_failed` |

A body is given as `--body <text>` or `--body-file <path>`, where `-` reads standard input.
`gh-gw <command> --help` lists every option.

Every value the protocol constrains (repository, branch names, object IDs, lengths, non-empty and
distinct lists, a change set that changes something) is parsed into its protocol type before
anything is sent, so input the Gateway would refuse as `invalid_request` is refused locally, with
exit code 2, and never reaches the Gateway.

Write pull request titles in English as Conventional Commit subjects, for example
`feat(cli): add a dry-run option`. A squash merge uses the title as its commit subject.
`pr create` and `pr edit --title` reject non-ASCII characters locally with exit code 2.
This check does not parse the commit format or apply to Issue titles or comments.

## Inspecting auto-merge settings

`gh-gw config show|validate [--config PATH]` reads `~/.config/agent-platform/auto_merge.json`
by default, falling back to `github_gateway.json` in the same directory when absent.
`show` prints effective settings and redacts token paths, issuer commands and remote URLs.
Use `gh-gw config schema` for the policy or `gh-gw config schema --config github_gateway.json`
for the service file. Local inspection does not change the running Gateway's settings.

`pr auto-merge --dry-run` uses the running Gateway's policy and returns `eligible`,
`pending` or `blocked` without writing to GitHub. See the
[auto-merge guide](../../docs/auto_merge.md) for CI and migration instructions.

## Dispatching work from an Issue

Create the Issue without `agent:run`. Use `--json` for its number and URL. Then run
`gh-gw issue edit --repo R --number N --add-label agent:run` to request owner confirmation.
A refusal leaves the Issue in place. The owner can add the label directly on GitHub.

## The socket

`--socket <path>`, else the `GITHUB_GATEWAY_SOCKET` environment variable, else
`/var/run/agent-gh-gateway/sock`, the path of the Gateway's example configuration. The Mac wiring
(stage 3 of #291) sets the variable to wherever it places the socket.

## Output and exit codes

| Exit | Meaning                                                                                         |
| ---: | ----------------------------------------------------------------------------------------------- |
|    0 | The Gateway carried the request out                                                             |
|    1 | The Gateway, or GitHub through it, refused the request                                          |
|    2 | Local input validation failed and nothing was sent                                              |
|    3 | gh-gw could not build the request, reach the Gateway, read its answer, or finish its local step |

On success gh-gw prints a short summary: the URL of what a write created or changed, the old and
new commit of a push, the fetched tips, a run's job logs as text, and the other read results as
indented JSON. A refusal goes to standard error with its `code`, its message, and the HTTP status
when GitHub refused (`github_rejected`).

With `--json`, standard output is one line: the Gateway's response as the protocol defines it
(`{"op": …, "result": …}`), or its error response (`{"code": …, "message": …}`) for a refusal. The
one difference is `repo fetch`, whose bundle is imported rather than printed, so its result holds
only `refs`. A failure on gh-gw's side (exit 2 or 3) prints nothing to standard output and its
message to standard error.

## Push and fetch

The Gateway never reads the agent's worktree; it receives bundle bytes. gh-gw makes and imports
them in the repository it runs in:

- `git push` bundles the local branch `refs/heads/<branch>` without the commits that the
    remote-tracking refs of `--remote` reach, which the Gateway's mirror of GitHub already holds
    (when they reach the tip itself, as for a new branch at a commit GitHub has or a repeated push,
    it leaves out only the tip's parents), and sends the branch's tip as `new_oid`. The lease is `--lease` when given (`absent`, or a full
    object ID), else the remote-tracking ref of the branch, else `absent`. After a successful push it
    points the remote-tracking ref at the pushed commit, as `git push` does, so the next push leases
    on it. If the push changes workflow files, the Gateway requests inline owner confirmation.
    A refusal exits with 1 and leaves the remote-tracking ref unchanged.
    Remote-tracking refs can be stale: a branch they reach may have been deleted or
    force-pushed since, so the Gateway's mirror lacks its commits and refuses the bundle with
    `bundle_invalid`. gh-gw then sends the push once more with a bundle of the branch's whole
    history; nothing was pushed in between, and the lease is the same.
- `repo fetch` decodes the returned bundle, adds its objects with `git bundle unbundle`, and points
    `refs/remotes/<remote>/<branch>` at each returned tip, replacing what was there. Unlike
    `git fetch`, `bundle unbundle` resolves no URL and contacts no remote, so no `url.*.insteadOf`,
    transport command, or submodule setting can redirect it.

In the agent's repository, gh-gw runs only `rev-parse`, `rev-list`, `for-each-ref`,
`bundle create`, `bundle unbundle`, and `update-ref`, with hooks, `core.fsmonitor`, and the lazy
fetching of a partial clone (`GIT_NO_LAZY_FETCH`) turned off, so its own bookkeeping runs no
program the repository configures and reaches no remote. A push from a partial clone that lacks
objects of the branch therefore fails locally instead of fetching them.

## Library

The binary is a thin `main` around the library: `execute` takes the arguments, an `Environment`
(working directory, the socket variable, standard input), and a `Transport`, and returns what to
print and the exit status. `UnixSocket` is the transport of a running Gateway.

## Tests

`tests/e2e/` is the executable specification. Each test starts a Gateway against a fake GitHub
HTTP server and local bare repositories (`github-gateway-test-support`), then runs gh-gw in an
agent's working copy, so nothing touches the network. Where Unix domain sockets can be created (CI),
gh-gw is the compiled binary connecting to the Gateway's socket. Where they cannot, such as an
agent's sandbox, the same command lines run through the library in the test process, over a socket
pair that the Gateway serves exactly as it serves a socket connection. `git` has to be on `PATH`.

`malicious_worktree.rs` pushes from a worktree whose hooks, `core.fsmonitor`, `core.sshCommand`,
`core.askPass`, `core.gitProxy`, `credential.helper`, `uploadpack.packObjectsHook`, and remote
`receivepack` and `uploadpack` all point at scripts that leave a sentinel file. It checks that the
poison is live, that the push succeeds without any of them running, and that the Gateway's token
appears in neither gh-gw's output, the pushed objects, the remote, the Gateway's mirrors, nor the
worktree.
