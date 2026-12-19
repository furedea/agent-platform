---
status: accepted
date: 2026-12-10
decision-makers: [furedea]
related: [ADR-0001]
---

# Ask the owner through LocalAuthentication, called from Rust in one crate allowed unsafe code

## Context and Problem Statement

Step-up approval ([furedea/agent-platform#13](https://github.com/furedea/agent-platform/issues/13),
decision D2 of the plan comment) lets the Gateway push a commit that changes workflow files once
the owner approves it. On the Mac, the owner confirms with the system authentication prompt:
`LAContext.evaluatePolicy(.deviceOwnerAuthentication)` of LocalAuthentication, which uses Touch ID
where the Mac has it and the account password otherwise, as in a clamshell setup. The Gateway shows the
prompt itself. Since [#460](https://github.com/furedea/agent-config/issues/460), both workflow
pushes and edits adding `agent:run` use this verifier inline.

LocalAuthentication is an Objective-C framework. The Gateway is a single Rust binary
([ADR-0001](0001_per_component_languages.md)), and the workspace forbids unsafe code. How does the
Gateway call the framework?

## Considered Options

- The `objc2-local-authentication` crate, in a crate of its own that denies unsafe code instead
    of forbidding it
- A small Swift helper program that the Gateway runs and reads the answer of
- `osascript` or another scripting bridge

## Decision Outcome

Chosen option: "the `objc2-local-authentication` crate, in a crate of its own", because it keeps
the Gateway one binary built by Cargo and Nix with no second toolchain or helper path to trust, and
the unsafe code is three calls (`+[LAContext new]`, `evaluatePolicy:localizedReason:reply:`, and
`invalidate`) plus one pointer read, each in an `unsafe` block with a `SAFETY` comment.

`crates/device-owner-auth` sets `unsafe_code = "deny"` and allows it only through
`#[expect(unsafe_code, reason = ...)]` on those blocks; `clippy::undocumented_unsafe_blocks` and
`clippy::multiple_unsafe_ops_per_block` are denied there. Every other crate keeps
`unsafe_code = "forbid"`. The crate builds on every platform; outside macOS it reports that it
cannot ask the owner, so no approval is ever used there.

A Swift helper was rejected because it brings the Swift toolchain into the build of the
credential-holding process and adds a program whose path and output the Gateway must trust; the
reply would cross a process boundary that the in-process call does not have. `osascript` was
rejected because it is a general scripting engine, which the Gateway would run to reach one API,
and AppleScript has no access to LocalAuthentication without a bridge of its own.

### Consequences

- Good, because the owner's prompt is part of the Gateway binary, and the approval core sees it
    only through the `OwnerVerifier` trait, so tests use a fake and a later platform (furedea/
    agent-config#181) can supply another verifier.
- Bad, because one crate has unsafe code, and its lint table repeats the workspace lints, which
    Cargo cannot override one at a time; a lint added to the workspace has to be added there too.
- Bad, because the prompt needs the owner's logged-in session and cannot run in CI. Its tests are
    a fake; `github-gateway check-owner-auth` shows the prompt once for the manual check.
