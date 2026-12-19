# github-gateway-protocol

The protocol between agents (through `gh-gw`) and the GitHub Gateway: `Request` is what an agent
may send, `Response` a successful result, and `ErrorResponse` a refusal. These Rust types are the
protocol's source of truth ([ADR-0002](../../docs/adr/0002_repository_layout_and_protocol_types.md)). The
operation list follows
[furedea/agent-config#291](https://github.com/furedea/agent-config/issues/291) and
[the inline verification plan](https://github.com/furedea/agent-config/issues/460#issuecomment-7870984322).

The Gateway parses a raw request into `Request` once, at its boundary. Parsing enforces structural constraints
such as repository and branch syntax, object IDs and text lengths. A `Response`
is built by the Gateway from GitHub's data, so values GitHub reports (URLs, timestamps, logins,
branch names of runs) stay strings there.

## Operations

| Op                                             | Purpose                                                        |
| ---------------------------------------------- | -------------------------------------------------------------- |
| `git.push`                                     | Push an agent branch from a git bundle, with a mandatory lease |
| `pr.create`, `pr.edit`                         | Open or edit a pull request from an agent branch               |
| `pr.comment`, `issue.comment`                  | Comment on a pull request or Issue                             |
| `comment.edit`                                 | Replace the body of a comment the App wrote                    |
| `issue.create`, `issue.edit`                   | Open or edit an Issue (title, body, labels, sub-issues)        |
| `review_thread.reply`, `review_thread.resolve` | Answer or resolve a review thread                              |
| `pr.read`                                      | Read a pull request's diff, files, reviews, comments, checks   |
| `run.list`, `run.view`, `run.logs`             | Read workflow runs and failed-job logs                         |
| `run.rerun_failed`                             | Re-run the failed jobs of a run                                |
| `repo.fetch`                                   | Fetch branches of a repository as a git bundle                 |
| `pr.auto_merge`                                | Check eligibility and optionally squash or update a branch     |

Nothing else is representable: `Request` is an enum with one variant per op, tagged by `op` with
its parameters in `params`, and every object rejects unknown fields, so an unknown op or field fails
to parse. Unconditional merge, GitHub native auto-merge, review approval or change requests, closing, transfer, deletion of
branches, tags, comments, or Issues, releases, workflow dispatch or cancellation, repository
settings, gists, deciding a step-up approval, and arbitrary REST or GraphQL relay have no op and no
field. An optional field is either absent or holds a value; `null` is rejected.

`pr.auto_merge` takes a repository, PR number and optional `dry_run` flag (default false).
Only the Gateway chooses the policy, merge method and head pin. A dry run returns `eligible`,
`blocked` or `pending` and suppresses all GitHub writes. A live request can return `merged`,
`blocked` or `pending`. See the [policy guide](../../docs/auto_merge.md).

A successful `git.push` returns `outcome: "pushed"`, the branch, its new commit and the previous
commit when present. Workflow changes require inline verification. The Gateway returns
`step_up_unavailable` without a configured issuer, `owner_not_verified` without confirmation,
or `approval_mismatch` if the changes differ after rechecking.

## Which checks live where

Parsing checks the request shape. The Gateway then enforces policy and checks GitHub state.
Only parsing failures use `invalid_request`.

| Check                                                                                                      | When parsing | Gateway, against its state |
| ---------------------------------------------------------------------------------------------------------- | :----------: | :------------------------: |
| Op is one of the list above; no unknown fields                                                             |      ✓       |                            |
| Repository in `owner/name` form                                                                            |      ✓       |                            |
| Repository is in the trusted owners                                                                        |              | ✓ `repository_not_allowed` |
| Branch name follows `git check-ref-format --branch`, so never `HEAD`, an option, or a (forced) refspec     |      ✓       |                            |
| Pushed or PR head branch is `<type>/<kebab-subject>`, so never `main` or a tag                             |      ✓       |                            |
| Branch is not the default branch and has no ruleset forbidding the push                                    |              |    ✓ `ref_not_allowed`     |
| An existing branch was last pushed by the App, so a lease cannot overwrite a branch the agent does not own |              |    ✓ `ref_not_allowed`     |
| Push lease is present (`absent` or `at` an object ID)                                                      |      ✓       |                            |
| Remote branch matches the lease                                                                            |              |     ✓ `lease_mismatch`     |
| Bundle is base64; object IDs are full hex                                                                  |      ✓       |                            |
| Bundle verifies, contains `new_oid`, connects to remote history                                            |              |     ✓ `bundle_invalid`     |
| Title, body, and label lengths within GitHub's limits                                                      |      ✓       |                            |
| Lists are non-empty and free of duplicates; a change set changes something and adds no label it removes    |      ✓       |                            |
| `github_status` present exactly when GitHub refused (`github_rejected`)                                    |      ✓       |                            |
| Total payload size                                                                                         |              |   ✓ `payload_too_large`    |
| No secrets in bodies or pushed files                                                                       |              |    ✓ `secret_detected`     |
| Edited comment or pull request, a thread's pull request, or a rerun run belongs to the App                 |              |    ✓ `not_app_authored`    |
| An `issue.edit` target is an Issue; a pull request number is edited only through `pr.edit`                 |              |       ✓ `not_found`        |
| A review thread belongs to pull request `number`                                                           |              |       ✓ `not_found`        |
| Number, comment, thread, or run exists                                                                     |              |       ✓ `not_found`        |

`issue.edit` may target any Issue, and `issue.comment` and `pr.comment` any Issue or pull request,
in a trusted repository, because lanes update and answer Issues and pull requests the owner opened.

The Gateway refuses `agent:run` in `issue.create.labels` with `agent_run_on_create`. The caller
must create the Issue first, then add the label in `issue.edit`. A match in `changes.add_labels`
requires owner confirmation before any write. A refusal returns `owner_not_verified`. Matching
ignores surrounding whitespace and ASCII case. Other edits, including removals, need no prompt.

GitHub also enforces rulesets, App permissions and workflow-file protection.

## Examples

`tests/examples/<op>.json` holds valid and must-reject instances of the `Request` and `Response`
for each op, `tests/examples/excluded_ops.json` the operations that must not be representable, and
`tests/examples/error.json` the error shape. Each rejected instance names the JSON Pointer where
parsing fails. `cargo test` checks them (`tests/protocol_examples.rs`), and also that adding an
unknown property to any object of a valid instance makes it fail to parse.
