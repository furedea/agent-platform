# Issue to PR for T3 Code 0.1.16

Point `T3CODE_WORKFLOWS` at `issue_to_pr.ts` or its directory. Ship the entry and its relative production
imports under `src/` together. T3 injects `T3`, `Effect`, `Schema` and `Option`. The deployed workflow has no
package installation step. Give the server access to Git, a public-read-only `gh` session and the configured
`gh-gw` socket. Keep write credentials out of the server and worker. Enforce Gateway-only writes and the
owner verification for applying `agent:run` outside the prompt.

Set `T3_ISSUE_TO_PR` to a JSON object in the server environment. Missing or invalid configuration registers
no workflows. Replace the illustrative values below before use. Each project must be the absolute root of a
registered single-repository T3 project whose origin matches the canonical GitHub repository.

```json
{
  "trusted_owners": ["example"],
  "trusted_authors": ["AUTHOR_NODE_ID"],
  "trusted_labelers": ["LABELER_NODE_ID"],
  "blocked_repositories": [],
  "repositories": [
    {
      "repository": "example/widget",
      "project": "/path/to/widget",
      "required_checks": ["test", "all-green"],
      "implementation_checks": ["test"]
    }
  ],
  "concurrency": 2,
  "model": {
    "instance_id": "PROVIDER_INSTANCE",
    "name": "MODEL",
    "options": []
  }
}
```

Use GitHub GraphQL node IDs for authors, editors and labelers. Only trust a bot as a labeler if the
owner must authorize each label application. Allowlisting a repository requires its owner too.
Blocks override grants. Configure the complete set of expected check names, including late checks.
Only jobs listed under `implementation_checks` with recognized diagnostics can prompt a CI fix.
Model options use T3's array of `{ "id": "...", "value": "..." }` pairs and also accept boolean values.

## Operation

- Every five minutes the scanner checks open labeled issues, including those labeled after creation.
    T3's `issues.opened` cursor misses later labels. The last matching label event must be visible in
    the last 100 label changes. Issue comments never authorize a run or enter its brief.
- `T3.start` gives each issue one independent run. Its key and a transactional claim persist after
    completion, failure or cancellation. Reapplying a label cannot reset the budget. Inspect stopped
    runs in T3 for the JSON reason and available thread, PR and revision details. Handle stopped work
    manually. A paused run can resume with its original journal. Use a single server and persistent store.
- The worker uses a new worktree at the remote default branch. Publish and repair steps use
    `T3.agent.try`. T3 journals turns and can retry a dead turn once internally. The limit is three
    CI repair steps per check and two review repairs per PR. A combined fix counts against both
    budgets. Gateway reruns consume a single persistent reservation before sending, even when
    delivery is uncertain.
- After checks settle, the worker can investigate a failed Claude review or actionable inline
    findings by the GitHub Actions and Codex connector bots. Every comment in every unresolved
    thread must be unedited, from an allowed Bot and on the current head. Stale threads, missing
    evidence, other authors and change requests require human review. P3-only feedback and a
    failed approval gate cannot trigger a repair by themselves or count as a pass.
- The worker receives bounded excerpts and thread locations as untrusted data. It verifies the
    findings against code and tests, pushes one fix, then replies to and resolves only fixed
    threads via `gh-gw`. False positives and architectural decisions go to human review.
- The workflow inspects up to 120 snapshots with durable one-minute sleeps. The aggregate
    `pullRequests.wait` result lacks the commit and review details needed here. Incomplete pages,
    non-successful terminal checks, unresolved feedback and unexpected revisions cannot pass.
    Only the public GitHub read path is supported. Private repositories need a Gateway read API
    with label history, revisions and thread resolution before enabling them.
- A passing result ends this workflow. Approval and merging belong to GitHub Actions.

## Development

Use Node 24 and pnpm. Run `pnpm install --frozen-lockfile`, `pnpm run check` and `pnpm mutation`.
The unit tests simulate T3's journal, store and agent boundaries. Check the injected API against the
installed server's `dist/api-*.mjs` and workflow source maps when upgrading T3. Preserve old workflow
versions until their runs finish if the order of steps or journal schemas change.
