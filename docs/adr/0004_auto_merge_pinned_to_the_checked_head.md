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

- The request may also set `dry_run` to suppress both writes. A dry run can report `eligible`.
    An ordinary request returns `merged`, `blocked` or `pending`. The caller can never supply
    the approval, policy, head SHA or merge method.
- The trusted service configuration owns `gateway.auto_merge`. The [CI policy decision](0005_shared_auto_merge_policy.md)
    explains how trusted CI uses the same opt-in policy and hard-coded A through E checks.
- The Gateway serializes merges per repository and sends the inspected head as `sha` when
    squashing. A stale head or a refusal to merge blocks that attempt.
- A behind branch may receive an update pinned to `expected_head_sha`. Renovate owns its own
    rebases, so adding commits to its branches would interfere with its update cycle.

Caller-driven `pr.merge` and `pr.enable_auto_merge` were rejected because they separate inspection
from the merge effect. Keeping all merging manual leaves routine maintenance as a permanent human
bottleneck.

### Consequences

- Good, because the caller cannot choose the merge SHA, strategy, or policy, and every hard-block
    floor is enforced in pure, property-tested Rust code.
- Good, because `pr.auto_merge` is opt-in and fails closed when policy, required checks,
    or rulesets are absent or invalid.
- Bad, because the Gateway holds merge capability, so `crates/**` itself is
    hard-blocked in Category A and every Gateway change requires human merge.
- Bad, because in-process serialisation assumes a single Gateway process (guaranteed today by
    `gateway.lock`); multi-process deployments would need a persistent lease.
