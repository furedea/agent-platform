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

## Running

```bash
nix shell nixpkgs#quint nixpkgs#coreutils --command \
  quint verify --main=guarded --invariant=noUnseenWorkOverwritten --max-steps=10 models/quint/push_lease.qnt
nix shell nixpkgs#quint nixpkgs#coreutils --command \
  quint verify --main=unguarded --invariant=noUnseenWorkOverwritten --max-steps=10 models/quint/push_lease.qnt
```

The first reports no violation and the second a counterexample. The nixpkgs `quint` package bundles
Apalache and a JDK, so nothing is downloaded at run time. `coreutils` is there for macOS: the
Apalache launcher calls `mktemp -t`, which on macOS ignores `TMPDIR` and fails inside a sandbox that
denies the per-user temporary directory; GNU `mktemp` honors `TMPDIR`. `quint verify` also starts an
Apalache server on local TCP port 8822.

The models are not run in CI.
