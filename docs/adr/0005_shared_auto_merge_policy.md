---
status: accepted
date: 2026-12-20
related: [ADR-0004]
---

# Share one auto-merge policy between trusted CI and the Gateway

## Context and Problem Statement

The [CI plan](https://github.com/furedea/agent-config/issues/460#issuecomment-7870984322)
needs a required review check running alongside CI and a later merge job.
Hosted runners have no local Gateway socket. Running the full eligibility check in the
review job would make a required check depend on itself. Agents using the
[Gateway](0004_auto_merge_pinned_to_the_checked_head.md) must still have no way to select
a more permissive policy.

## Considered Options

- Keep the Gateway's intersection with a separate policy on each target's base branch
    and implement a second evaluator for workflows.
- Use one Rust evaluator with trusted settings at each entry point and distinct static
    and full evaluation phases.

## Decision Outcome

We share one evaluator because duplicated policies and implementations can drift as rules
change. CI supplies a trusted, pinned policy to a standalone binary. The Gateway uses
its trusted service configuration. A target repository cannot change either source.
Both default to disabled. See the [migration guide](../auto_merge.md).

The gate accepts a named approver's current-head approval or static eligibility.
This keeps CI independent of its own result. A merge always requires a fresh full
evaluation, even after human approval. Both write paths pin the inspected head.

### Consequences

- CI can run the gate with read access and reserve write credentials for the merge job.
- Workflow owners must protect the binary, policy, inputs and token, and serialize
    merges per repository. The Gateway's process lock only coordinates socket callers.
- Operators must migrate repository-specific exclusions before opting in. The target
    branch no longer needs its own copy of the policy.
