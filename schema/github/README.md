# GitHub Gateway schema

[`gateway.schema.json`](gateway.schema.json) is the protocol between agents (through `gh-gw`) and
the GitHub Gateway: `$defs/Request` is what an agent may send, `$defs/Response` a successful result,
and `$defs/Error` a refusal. The operation list is the one decided in
[furedea/agent-config#291](https://github.com/furedea/agent-config/issues/291) (§2 and the
2026-12-01 decision comment).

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

Nothing else is representable: the document validates a `Request` at its root, and `Request` is a
`oneOf` of these variants, each with a constant `op` and objects closed by `additionalProperties:
false`. Merge, auto-merge, review approval or change requests, closing, transfer, deletion of
branches, tags, comments, or Issues, releases, workflow dispatch or cancellation, repository
settings, gists, and arbitrary REST or GraphQL relay have no op and no field.

## Which checks live where

The schema carries every check that needs only the request itself. The Gateway performs the checks
that need its configuration or GitHub state, after the request has passed the schema, and reports
them with the `Error` codes other than `invalid_request`.

| Check                                                                                                      | Schema |     Gateway (stage 2)      |
| ---------------------------------------------------------------------------------------------------------- | :----: | :------------------------: |
| Op is one of the list above; no unknown fields                                                             |   ✓    |                            |
| Repository in `owner/name` form                                                                            |   ✓    |                            |
| Repository is in the trusted owners                                                                        |        | ✓ `repository_not_allowed` |
| Branch name follows `git check-ref-format --branch`, so never an option or refspec                         |   ✓    |                            |
| Pushed or PR head branch is `<type>/<kebab-subject>`, so never `main` or a tag                             |   ✓    |                            |
| Branch is not the default branch and has no ruleset forbidding the push                                    |        |    ✓ `ref_not_allowed`     |
| An existing branch was last pushed by the App, so a lease cannot overwrite a branch the agent does not own |        |    ✓ `ref_not_allowed`     |
| Push lease is present (`absent` or `at` an object ID)                                                      |   ✓    |                            |
| Remote branch matches the lease                                                                            |        |     ✓ `lease_mismatch`     |
| Bundle is base64; object IDs are full hex                                                                  |   ✓    |                            |
| Bundle verifies, contains `new_oid`, connects to remote history                                            |        |     ✓ `bundle_invalid`     |
| Title, body, and label lengths within GitHub's limits                                                      |   ✓    |                            |
| `github_status` present exactly when GitHub refused (`github_rejected`)                                    |   ✓    |                            |
| Total payload size                                                                                         |        |   ✓ `payload_too_large`    |
| No secrets in bodies or pushed files                                                                       |        |    ✓ `secret_detected`     |
| Edited comment or pull request, a thread's pull request, or a rerun run belongs to the App                 |        |    ✓ `not_app_authored`    |
| An `issue.edit` target is an Issue; a pull request number is edited only through `pr.edit`                 |        |       ✓ `not_found`        |
| A review thread belongs to pull request `number`                                                           |        |       ✓ `not_found`        |
| Number, comment, thread, or run exists                                                                     |        |       ✓ `not_found`        |

`issue.edit` may target any Issue, and `issue.comment` and `pr.comment` any Issue or pull request,
in a trusted repository, because lanes update and answer Issues and pull requests the owner opened.

GitHub itself still enforces rulesets, App permissions, and workflow-file protection; the Gateway
does not repeat those (#291 §1).

## Examples

`examples/<op>.json` holds valid and must-reject instances of the `Request` and `Response` for each
op, `examples/excluded_ops.json` the operations that must not be representable, and
`examples/error.json` the error shape. Each rejected instance names the JSON Pointer where
validation must fail. `cargo test` checks them
(`crates/github-gateway-protocol/tests/schema_examples.rs`).
