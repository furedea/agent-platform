---
status: accepted
date: 2026-12-18
decision-makers: [furedea]
related: [ADR-0002]
---

# Auto-merge pull requests only through a Gateway-judged, head-pinned squash operation

## Context and Problem Statement

Earlier protocol decisions ([ADR-0002](0002_repository_layout_and_protocol_types.md)) omitted every
merge operation from `github-gateway-protocol` so an agent could not merge unreviewed code. As
autonomous lanes increased PR volume, routine low-risk changes (`docs:`, `test:`, Renovate
patch/minor updates, small `refactor:`) became a manual review bottleneck
([furedea/agent-config#449](https://github.com/furedea/agent-config/issues/449)).

Enabling GitHub's native auto-merge on a PR lets any subsequent push merge without re-evaluating
repository risk rules, and a caller-controlled `pr.merge` that accepts a SHA or merge strategy
moves the safety decision into the untrusted caller. How should the Gateway support automated
merging without weakening the trust boundary?

## Considered Options

- Add a single `pr.auto_merge` operation whose request names only `(repository, number)` and whose
    policy, hard-block evaluation, per-repository serialisation, and head-pinned squash merge live
    entirely inside the Gateway
- Expose a caller-driven `pr.merge` or `pr.enable_auto_merge` operation
- Keep all merging manual

## Decision Outcome

Chosen option: "add a single `pr.auto_merge` operation whose request names only `(repository, number)`",
because keeping every safety decision, policy load, and `sha` pin inside the Gateway prevents the
caller from smuggling a relaxed policy, unchecked commit, or unsafe merge method across the socket.

- The protocol adds `pr.auto_merge` taking only `repository` and `number`, and returns
    `AutoMergeOutcome` (`merged`, `blocked`, or `pending`). `pr.merge` and `pr.enable_auto_merge`
    remain excluded. `AutoMergeMerged` records the `kind` (`docs`, `test`, `refactor`, or
    `renovate`) under which the pull request was eligible and merged.
- Gateway configuration adds an opt-in `auto_merge` section (disabled when absent, returning
    `auto_merge_disabled`) with an `allow` list of allowed kinds, defaulting to `["docs"]`, and
    `serialization_wait_seconds`. The Gateway allowlist and the repository allowlist are
    intersected: only kinds allowed by both may auto-merge.
- Repository policy (`.github/auto_merge.json`) is always read from the base commit, never from the
    PR head. It holds the schema, a non-empty duplicate-free `allow` list of `docs`, `test`,
    `refactor`, and `renovate`, and an optional `extra_blocked_paths` list (at most 64 entries).
    Unknown fields, an empty `allow`, and other invalid policies fail closed as blocked.
- The hard-coded A through E floors (permissions/security, AI behaviour/rules, external
    dependencies/infra, test integrity/size limits, and eligibility/checks) still apply, and
    repository policy can only narrow them. Size limits are fixed rather than configurable: `docs`
    allows 100 changed lines, 5 files, and 0 deletions; the other kinds allow 300 changed lines, 15
    files, and 3 deletions. `extra_blocked_paths` always wins, including over the Renovate
    exception.
- Category D static test protection blocks `refactor:` pull requests that touch a test file
    (including `previous_path` after a rename) and blocks `test:` pull requests that remove a
    test file, rename or copy it, or delete any line from an existing one; a `test:` pull request
    may only add test files or add lines to modified test files. `**/conftest.py` is hard-blocked
    in Category B so pytest fixture overrides require human review.
- Merging is serialised per repository and executes `PUT /pulls/{n}/merge` with `merge_method:
    "squash"` and `sha` pinned to the inspected head commit (CAS: a concurrent push returns 409 and
    blocks rather than merging an uninspected commit).
- When the pull request is `behind`, the Gateway always calls `PUT /pulls/{n}/update-branch` with
    `expected_head_sha` pinned to the inspected head and returns `pending` (`branch_updated`) on
    success; a 409 or 422 blocks without merging. There is no per-repository `update_branch` flag.
- Implementation lands in three PRs so merge capability stays disconnected until the pure floors
    and read-only evaluation are reviewed and tested: PR 1 (protocol, ADR, pure core), PR 2
    (read-only Gateway evaluation and integration tests), PR 3 (head-pinned squash merge,
    serialisation, and `gh-gw` CLI).

Caller-driven `pr.merge` and `pr.enable_auto_merge` were rejected because they separate inspection
from the merge effect. Keeping all merging manual leaves routine maintenance as a permanent human
bottleneck.

### Consequences

- Good, because the caller cannot choose the merge SHA, strategy, or policy, and every hard-block
    floor is enforced in pure, property-tested Rust code.
- Good, because `pr.auto_merge` is opt-in at both Gateway and repository levels and fails closed
    when policy, required checks, or rulesets are absent or invalid.
- Bad, because the Gateway now holds merge capability once PR 3 lands, so `crates/**` itself is
    hard-blocked in Category A and every Gateway change requires human merge.
- Bad, because in-process serialisation assumes a single Gateway process (guaranteed today by
    `gateway.lock`); multi-process deployments would need a persistent lease.
