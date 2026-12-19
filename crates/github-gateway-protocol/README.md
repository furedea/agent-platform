# github-gateway-protocol

The protocol between agents (through `gh-gw`) and the GitHub Gateway: `Request` is what an agent
may send, `Response` a successful result, and `ErrorResponse` a refusal. These Rust types are the
protocol's source of truth ([ADR-0002](../../docs/adr/0002_repository_layout_and_protocol_types.md)). The
operation list is the one decided in
[furedea/agent-config#291](https://github.com/furedea/agent-config/issues/291) (§2 and the
2026-12-01 decision comment).

The Gateway parses a raw request into `Request` once, at its boundary. Parsing applies every check
that needs only the request itself, so code past the boundary holds constrained values (`Repository`,
`BranchName`, `ObjectId`, bounded `Title` and `Body`, …) and never re-validates them. A `Response`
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
| `approval.status`                              | Read how the owner's step-up approval of a held push stands    |
| `pr.auto_merge`                                | Evaluate a pull request for auto-merge (read-only until PR 3)  |

Nothing else is representable: `Request` is an enum with one variant per op, tagged by `op` with
its parameters in `params`, and every object rejects unknown fields, so an unknown op or field fails
to parse. Merge, auto-merge, review approval or change requests, closing, transfer, deletion of
branches, tags, comments, or Issues, releases, workflow dispatch or cancellation, repository
settings, gists, deciding a step-up approval, and arbitrary REST or GraphQL relay have no op and no
field. An optional field is either absent or holds a value; `null` is rejected.

`git.push` answers with an outcome: `pushed`, with the branch's old and new commit, or
`approval_required`, when the Gateway holds a push whose new commits change workflow files for the
owner ([#13](https://github.com/furedea/agent-platform/issues/13)).

## The owner's operations

`AdminRequest` and `AdminResponse` are a second closed list, for the owner's admin socket only:

| Op                 | Purpose                                                                   |
| ------------------ | ------------------------------------------------------------------------- |
| `approval.list`    | List the approvals the Gateway keeps                                      |
| `approval.show`    | Show one approval: its record, `record_digest`, state, and workflow diff  |
| `approval.approve` | Approve the record with the given `record_digest`, and carry out its push |
| `approval.deny`    | Refuse an approval                                                        |

None of them is a `Request`, and no `Request` op is an `AdminRequest`. `ApprovalRecord` is what an
approval binds; every value in it is a string, so the Gateway binds the owner's decision to
`SHA256(RFC8785_JCS(record))` without number formatting.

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

GitHub itself still enforces rulesets, App permissions, and workflow-file protection; the Gateway
does not repeat those (#291 §1).

## Examples

`tests/examples/<op>.json` holds valid and must-reject instances of the `Request` and `Response`
for each op, `tests/examples/excluded_ops.json` the operations that must not be representable, and
`tests/examples/error.json` the error shape. Each rejected instance names the JSON Pointer where
parsing fails. `cargo test` checks them (`tests/protocol_examples.rs`), and also that adding an
unknown property to any object of a valid instance makes it fail to parse.
