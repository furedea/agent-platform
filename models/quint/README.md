# Quint models

Small [Quint](https://quint-lang.org/) models of Gateway properties that depend on how concurrent
steps interleave, which example-based tests cover only one ordering at a time. A model states what
the code is meant to do; it is not generated from the code, so a change to the modeled code needs a
matching change here.

## `push_lease.qnt`

Models `git.push` (`crates/github-gateway/src/operations/push.rs`): the Gateway syncs its mirror,
refuses a push whose lease does not match the tip it sees, runs its slower checks, and pushes with
`--force-with-lease` on that tip. Two requests run at once, and others can move or delete the branch
between any two steps.

Invariant `noUnseenWorkOverwritten`: every push the Gateway reports as done replaced the commit its
lease named, or found the branch already at its new commit and changed nothing, so an agent never
overwrites work it has not seen.

- Module `guarded` is the Gateway as it is. The invariant holds.
- Module `unguarded` replaces the compare-and-swap with a plain forced push. Apalache finds the
    counterexample in which someone moves the branch between the lease check and the push, which shows
    the model can detect the race it is about.
- The stronger `exactlyTheLeaseReplaced` fails even in `guarded`: when the branch is already at the
    new commit, git reports the push up to date and succeeds without checking the lease, so the
    Gateway reports success although the branch is no longer where the lease said.

A bound of 10 steps covers every ordering: each request takes at most two Gateway steps, and
consecutive writes by others collapse into one, so no counterexample needs more than 4 Gateway steps
with one other write before, between, and after them.

## `step_up_approval.qnt`

Models the step-up approval of a workflow-changing push (`crates/github-gateway/src/approval/`
and `crates/github-gateway/src/operations/approval.rs`, `approved_push.rs`): a held push binds one
record (lease, new commit, commits, bundle digest, workflow-diff digest); the owner is prompted
with its digest; the store's locked `consume` re-checks that the approval is still pending,
unexpired, and the digest the owner approved; execution then re-checks that the presented bundle,
commits, and diff are still the ones the record binds before it mints a token and dispatches.
Two approvals to one branch stand for successive pushes, and between the prompt starting and
`consume` the approval can be denied, expire, or be superseded by a newer push; between
`consume` and dispatch its presented payload can be substituted.

Invariants, all checked together on `guarded`:

- `singleUse`: no approval is dispatched twice.
- `consumedOnlyWithRecordDigest`: whatever is consumed was consumed with its own record's digest.
- `consumedOnlyWhilePendingUnexpired`: whatever is consumed was pending and unexpired at that
    moment (not denied, expired, or superseded while the prompt was under way).
- `executedMatchesApprovedRecord`: what is dispatched is the payload the record binds.
- `executedOnlyWithApprovedDigest`: what is dispatched was consumed with that record's digest.
- `atMostOnePendingPerBranch`: creating an approval supersedes the branch's other pending one.

- Module `guarded` is the Gateway as it is. All six invariants hold at 10 steps (this took about
    140 seconds, against about 5 seconds for `push_lease.qnt`).
- Module `unguarded_consume` drops the re-checks at `consume`, trusting the checks made before the
    owner's prompt. Apalache finds counterexamples to both `consumedOnlyWhilePendingUnexpired`
    (the approval is superseded while the prompt is under way and still consumed) and
    `consumedOnlyWithRecordDigest` (another record's digest is consumed), each within a few steps.
- Module `unguarded_binding` drops the re-checks at execution. Apalache finds a counterexample to
    `executedMatchesApprovedRecord`: the presented payload is substituted after `consume` and still
    dispatched.

A bound of 10 steps covers each approval's whole lifecycle (create, prompt, consume, dispatch,
finish) for both approvals, with the interleaved denial, expiry, supersession, and substitution;
the shortest mutant counterexamples need 3 to 5 steps. It is a bounded check, not a proof for
arbitrary numbers of approvals.

What this model does not check: the owner's device prompt itself (a prompt under way is an
assumption), the trusted-owner and lease checks before dispatch (lease behaviour is
`push_lease.qnt`'s subject), token minting and revocation and the push's outcome after dispatch
(the model stops at dispatch, then assumes success), workflow-change detection, the same-push
case in `create` that keeps the pending approval instead of superseding it, and restart recovery
of a consumed or dispatched approval. The Rust tests in
`crates/github-gateway/src/approval/store/tests.rs` and `crates/github-gateway/tests/gateway/`
cover those orderings one at a time; this model adds the interleavings between the prompt, the
decision, and execution.

## Running

```bash
nix shell nixpkgs#quint nixpkgs#coreutils --command \
  quint verify --main=guarded --invariant=noUnseenWorkOverwritten --max-steps=10 models/quint/push_lease.qnt
nix shell nixpkgs#quint nixpkgs#coreutils --command \
  quint verify --main=unguarded --invariant=noUnseenWorkOverwritten --max-steps=10 models/quint/push_lease.qnt
nix shell nixpkgs#quint nixpkgs#coreutils --command \
  quint verify --main=guarded --max-steps=10 \
    --invariants singleUse consumedOnlyWithRecordDigest consumedOnlyWhilePendingUnexpired \
      executedMatchesApprovedRecord executedOnlyWithApprovedDigest atMostOnePendingPerBranch \
    models/quint/step_up_approval.qnt
nix shell nixpkgs#quint nixpkgs#coreutils --command \
  quint verify --main=unguarded_consume --invariant=consumedOnlyWhilePendingUnexpired \
    --max-steps=10 models/quint/step_up_approval.qnt
nix shell nixpkgs#quint nixpkgs#coreutils --command \
  quint verify --main=unguarded_binding --invariant=executedMatchesApprovedRecord \
    --max-steps=10 models/quint/step_up_approval.qnt
```

The `push_lease.qnt` pair reports no violation and a counterexample, as does the
`step_up_approval.qnt` trio (the guarded run takes minutes; the mutants are refuted in seconds). The nixpkgs `quint` package bundles
Apalache and a JDK, so nothing is downloaded at run time. `coreutils` is there for macOS: the
Apalache launcher calls `mktemp -t`, which on macOS ignores `TMPDIR` and fails inside a sandbox that
denies the per-user temporary directory; GNU `mktemp` honors `TMPDIR`. `quint verify` also starts an
Apalache server on local TCP port 8822.

The models are not run in CI.
