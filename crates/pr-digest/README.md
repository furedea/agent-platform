# pr-digest

Read-only Japanese Markdown or JSON for open pull requests and weekly mutation testing.

```sh
pr-digest
pr-digest --repo org/api --repo org/ui --format json
pr-digest --config repos.json --now 2027-01-02T00:00:00Z
```

Use `{"repositories":["org/api","org/ui"]}` or a T3 workflow configuration such as
`{"repositories":[{"repository":"org/api","project":"/work/api"}]}`. Extra fields are ignored.
Explicit repositories and a config file combine in input order. With neither flag, the first available
source wins.

1. `PR_DIGEST_CONFIG` (path)
2. `$XDG_CONFIG_HOME/agent-platform/pr_digest.json` (default `~/.config/agent-platform/pr_digest.json`)
3. `T3_ISSUE_TO_PR` (inline JSON or path)

Authentication uses `GH_TOKEN`, then `GITHUB_TOKEN`, then `gh auth token` with a five-second timeout.
Use a read-only token. Only point `--api-base` or `PR_DIGEST_API_BASE` at a trusted API or local mock.
The client only sends REST GETs and a fixed GraphQL query. It never runs the printed `gh` hints.
Signed log downloads omit credentials. Raw logs and comments are never printed.

Up to four repositories are fetched concurrently. Each JSON repository has `pulls`, `advisories`
(GHSA to PR numbers), `mutation` and `errors`. Exit codes are 0 for at least one complete repository,
1 for incomplete results across all repositories and 2 for setup errors. Check `errors` for partial results.

Bot completion requires a submitted head review or a successful Claude or Codex review job on that head.
The action is advisory. Diagnostics use check output, the first 256 KiB of a failed job log when accessible
and Renovate comments. The latest explicit package release time plus seven days determines the JST unlock.
Use `--now` with an RFC 3339 timestamp to reproduce the decision.
