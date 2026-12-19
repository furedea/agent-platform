# Design

<p align="center">
  <a href="DESIGN.md"><img alt="English" src="https://img.shields.io/badge/lang-English-0969da"></a>
  <a href="DESIGN_ja.md"><img alt="日本語" src="https://img.shields.io/badge/lang-%E6%97%A5%E6%9C%AC%E8%AA%9E-8c959f"></a>
</p>

This document explains why agent-platform is shaped the way it is. The [README](../README.md)
covers what the repository contains, each decision links to its source, and the facts that live
elsewhere ([ADRs](adr/), the [protocol crate README](../crates/github-gateway-protocol/README.md),
the linked Issues) are linked rather than repeated.

## Status

The protocol types, the GitHub Gateway, and `gh-gw` are built and tested in CI, against a fake
GitHub and local repositories. Nothing runs them yet: the Mac wiring that starts the Gateway and
hands agents `gh-gw` is stage 3. Everything else in this document is a decision or a plan, and is
marked **planned** wherever it could be mistaken for working software.

| Part                                                            | State                                              |
| --------------------------------------------------------------- | -------------------------------------------------- |
| `github-gateway-protocol` (request types, rules)                | Built, tested in CI                                |
| GitHub Gateway (resident process)                               | Built, tested in CI (stage 2 of [#291 plan][plan]) |
| `gh-gw` (thin client)                                           | Built, tested in CI (stage 2)                      |
| Step-up approval of workflow pushes (Mac, phase 1 of [#13][13]) | Built, tested in CI; the device prompt is manual   |
| Mac wiring (launchd job, token and socket paths, sandbox rules) | **Planned**, stage 3 (dotfiles and agent-config)   |
| Removal of the agent-visible write token                        | **Planned**, stage 4                               |
| Management VM deployment                                        | **Planned**, part of [#181][181]; not started      |

## Problem

Coding agents need GitHub to do their work: push a branch, open and edit pull requests, answer
review threads, read CI results and logs. Today an agent can do that only because a write token is
reachable from its sandbox, so a prompt-injected or misbehaving agent can use the token for anything
the GitHub App may do, and some of those things (merging, approving, enabling auto-merge) are stopped
only by a skill's prose and a command-string guard, not by GitHub
([#291][291] §1).

The requirement is therefore: **an agent can do the work of a lane on GitHub, and no agent holds or
can read a write credential.**

This is the first piece of a larger platform
([furedea/agent-config#181][181]): a single owner gives goals and permissions, and agents work in
isolated environments, in parallel and for a long time, and affect the outside world only through
gateways that check each effect. The components are listed in the [README](../README.md#components);
the GitHub Gateway is the first Capability / Effect Gateway.

## Core decisions

**1. A typed Gateway, not a token-injecting proxy.**

- Decision: a resident process alone holds the write credential and exposes a closed list of
    operations, each with typed parameters.
- Reason: a proxy that adds a token to arbitrary requests must infer intent from a request it does
    not understand, which is how the current command-string guard works. A typed operation can be
    checked before anything is sent.
- Sources: [#291][291], [decision comment][291-decision].

**2. The operation list is closed, and what is never offered is as much a decision as what is.**

- Decision: the operations in the protocol README's table exist, and nothing else does: push, pull
    request and Issue writes, comments and edits of the App's own comments, review-thread replies
    and resolves, reads of pull requests and CI, and the re-run of failed jobs on runs of branches the
    App pushed. Merge, auto-merge, approval, closing, deleting branches or
    tags, tag pushes, releases, workflow dispatch, and arbitrary REST or GraphQL relay have no
    operation and no field.
- Reason: GitHub does not stop these for the App, so omission is the control.
- Sources: [protocol README](../crates/github-gateway-protocol/README.md#operations), [#291 §2][291].

**3. Push through a git bundle into the Gateway's own mirror.**

- Decision: the agent builds a bundle, and the Gateway imports it into a repository it owns, checks
    it with fsck, and pushes with its own credential and a mandatory lease. It never reads the agent
    worktree's `.git/config`, hooks, `core.*`, or credential helper.
- Reason: a push from the agent's checkout would run the agent's configuration with the Gateway's
    credential.
- Sources: [#291][291], [decision comment][291-decision].

**4. Reads are split: a public-only token for agents, private reads through the Gateway.**

- Decision: agents get a read-only token limited to public repositories. Private repositories are
    read only through the Gateway's read operations (`pr.read`, `run.list`, `run.view`, `run.logs`,
    `repo.fetch`).
- Reason: the token an agent can see should unlock only what anyone can read. Routing every read
    through the Gateway would need a typed operation per read and tends to decay into an arbitrary
    GET relay; a read token for every repository would let private contents leave through allowed
    egress.
- Sources: [#291 §3][291], [decision comment][291-decision].

**5. Rely on GitHub's rules and do not duplicate them.**

- Decision: the `main protection` ruleset (pull request required, one approval, `all-green`, squash
    only, no force push, no deletion), the missing `workflows` permission of every token but the
    step-up token below, and `actions:write` held only by the Gateway's token are enforced by
    GitHub. The Gateway
    repeats a rule only where GitHub does not enforce it everywhere: it refuses default-branch and
    tag pushes in every repository, because a repository may have no ruleset, and it omits the
    operations above. Where a ruleset exists this duplicates GitHub on purpose, as defence in depth.
- Reason: a copy of a rule drifts from the rule it copies, and a design that claims a protection
    must say who enforces it.
- Sources: [#291 §1][291], [decision comment][291-decision].

**6. Rust for the Gateway and `gh-gw`, TypeScript for the Control Plane.**

- Decision: each component uses the language that suits its failure mode.
- Reason: the credential-holding processes get a single static binary and no Node.js dependency
    tree; the Control Plane gets pg-boss's transactional queue.
- ADR: [0001](adr/0001_per_component_languages.md).

**7. Rust types are the protocol's source of truth.**

- Decision: the protocol is hand-written Rust types with validating newtypes. A raw request is
    parsed once at the boundary, and past it every value is valid by construction. JSON Schema is
    derived (schemars) only when a non-Rust consumer appears.
- Reason: the schema-first options were measured and accepted requests that the schema forbids,
    unless a second validator ran; one parser that is also the rule is easier to review.
- ADR: [0002](adr/0002_repository_layout_and_protocol_types.md). It deviates from #181 §6, and
    #181 records the deviation.

**8. The Gateway verifies workflow pushes and Issue dispatch inline.**

The Gateway asks through `OwnerVerifier` when a push changes workflow files.
It rechecks the push after confirmation, mints a short-lived token scoped to the repository with
`contents` and `workflows` write, and revokes the token immediately after use. Missing issuer
configuration or failed verification prevents the push.

The Gateway rejects `agent:run` at Issue creation. A separate edit adding this label requires
confirmation for that Issue before the first write. This keeps a worker from launching another
worker on its own. If confirmation fails, the owner can still dispatch from the existing Issue
on GitHub.

See [the plan for #460](https://github.com/furedea/agent-config/issues/460#issuecomment-7870984322),
[ADR-0003][adr3] and the [Gateway README](../crates/github-gateway/README.md#step-up-approval).

## Alternatives considered

| Question                                           | Rejected alternative                                             | Why it was rejected                                                                              |
| -------------------------------------------------- | ---------------------------------------------------------------- | ------------------------------------------------------------------------------------------------ |
| Why not allow-list `gh` commands in a hook?        | Infer intent from the command string (`gh_policy.py` today)      | The check and the action see different things; typed payloads are checked as sent ([#291][291]). |
| Why not run the Gateway as a separate OS user now? | A dedicated user for the interim Mac Gateway                     | The owner decided against it until the management VM exists ([decision comment][291-decision]).  |
| Why not send every read through the Gateway?       | R1: all reads typed; R2: a read token for all repositories       | R1 decays into a GET relay; R2 exposes private contents to egress ([#291 §3][291]).              |
| Why not push from the agent's checkout?            | `git push` with the Gateway's credential in the agent's worktree | The worktree's configuration would run with the credential ([#291][291]).                        |
| Why not mirror GitHub's rules in the Gateway?      | A second copy of the ruleset checks                              | Copies drift; GitHub enforces them regardless ([#291 §1][291]).                                  |
| Why not generate the types from JSON Schema?       | typify at compile time or as a committed file                    | Needed a second validator, and the trusted type depended on call order ([ADR-0002][adr2]).       |
| Why not TypeScript for every component?            | One language                                                     | Puts a Node.js dependency tree inside the credential-holding trust boundary ([ADR-0001][adr1]).  |

## Architecture

### Request pipeline

```mermaid
flowchart LR
    A["Agent (OS sandbox)"] --> C["gh-gw"]
    C -->|"JSON request, bundle for push"| S["unix socket"]
    S --> P["Parse into protocol types"]
    P --> G["Gateway checks against<br/>its configuration and GitHub state"]
    G --> L["Audit log"]
    G --> H["GitHub<br/>rulesets and App permissions enforce the rest"]
```

- `gh-gw` is a thin client: it builds a request and sends it. It holds no credential and decides
    nothing.
- The Gateway parses the raw request into the protocol's `Request` once. That step rejects every
    request that is wrong by itself: an unknown op or field, a malformed branch name, a missing push
    lease. The rules live in the protocol crate, and the Gateway applies them at its boundary.
- The checks that need the Gateway's configuration or GitHub state (trusted owners, lease against
    the remote branch, bundle verification, authorship by the App, secrets, size) run after parsing.
    The [protocol README](../crates/github-gateway-protocol/README.md#which-checks-live-where) is
    the one table of which check lives where, and the
    [Gateway README](../crates/github-gateway/README.md#how-the-checks-that-need-state-work) says
    how each is done.
- Every request, carried out or refused, leaves an audit record: caller pid and uid, operation,
    repository, ref or number, payload digest, and the outcome with GitHub's status when GitHub
    refused.

### Trust boundaries (planned)

| Side    | Holds                                                                          | Can reach                                                              |
| ------- | ------------------------------------------------------------------------------ | ---------------------------------------------------------------------- |
| Agent   | The public-only read token; its own worktree                                   | The Gateway's socket; public GitHub; nothing under the token directory |
| Gateway | The App key and installation tokens, its mirror of repositories, the audit log | GitHub, with the App's permissions and `actions:write`                 |
| GitHub  | Rulesets, App permissions, workflow-file protection                            | Final enforcement                                                      |

Agents are untrusted input. The Gateway therefore treats every request as hostile until it has
parsed into a protocol type, and treats the agent worktree as data, never as configuration.

### Now: the interim Mac Gateway (planned)

Until the management VM exists, the Gateway is a stopgap on the owner's Mac
([decision comment][291-decision]).

```text
Mac, one OS user
  agents (Claude, Codex, Antigravity, in their OS sandboxes)
      | gh-gw
      v
  unix socket in a directory agents can reach but not write
      |
  Gateway  (launchd agent, runs as the owner)
      |-- token directory: denied to the agents' sandboxes
      '-- tokens and App key minted by a launchd job in dotfiles
      v
  GitHub
```

- The Gateway runs as the same OS user as the agents, not a separate one. The token and the App key
    sit in directories the agents' sandboxes may not read, and the socket directory is not writable
    by them. The separation is the sandbox plus file permissions.
- Pi and dsh are not launched until they run inside a sandbox (furedea/dotfiles#535).
- The operations, checks, and bundle push do not depend on this transport or placement, so they move
    to the management VM unchanged.

### Target: the management VM (planned)

In [#181][181] §6, a resident management VM holds the control state and the write authority; the
work VMs that run agents hold only a read-only GitHub integration, and the Gateway is placed on the
VM that holds write authority. The VM boundary replaces the sandbox plus file-permission separation,
which removes the interim hole listed below. How a work VM reaches the Gateway, and how the Gateway
authenticates the caller, are **not decided**.

## Verification

Built, and run in CI on every pull request:

- The protocol crate has valid and must-reject examples for every op, a list of operations that
    must not be representable, and a test that adding an unknown property to any object of a valid
    instance makes it fail to parse ([README](../crates/github-gateway-protocol/README.md#examples)).
- Integration tests of the Gateway against a fake GitHub and local bare repositories, for every
    operation and every Gateway-side check, including a push with a mismatched lease
    ([README](../crates/github-gateway/README.md#tests)).
- End-to-end tests of `gh-gw` against a running Gateway, for every subcommand and the key refusals.
    One pushes from a worktree whose hooks, `core.fsmonitor`, `core.sshCommand`, `credential.helper`,
    `uploadpack.*`, and other program settings are poisoned, and shows that none of them runs and
    that the Gateway's token appears nowhere the agent or the pushed objects can see
    ([README](../crates/gh-gw/README.md#tests)).
- clippy with warnings denied, rustfmt, `cargo test`, cargo-deny, cargo-machete, and
    `nix flake check`, which evaluates the Nix packages `github-gateway` and `gh-gw`.

Planned, with the acceptance criteria of [#291][291] as the contract:

- From each provider's sandbox, the write token and App key cannot be read through files,
    environment variables, `gh auth token`, `git credential fill`, or `/proc` and `ps`.
- Each omitted operation is shown to be refused on the real setup, either by the Gateway or by
    GitHub; today the protocol shows only that none can be expressed.
- After the cutover, the old token and App key no longer work.

## Known limitations

- **The Gateway is not in use yet.** The Gateway and `gh-gw` are built and tested, but the Mac
    wiring (stage 3) does not exist, so agents still use the visible write token. Stage 4 removes
    it only after the Gateway is in use.
- **The interim hole.** Claude's `excludedCommands` (`herdr *`, `hc *`, `t3 thread *`, `docker *`,
    `agent-desktop *`, `agent-browser *`, and others) run outside the sandbox, so a session that uses
    one could read the token. Today only Claude's permission decision stops that. The owner accepted
    this until the VM layout in #181 ([decision comment][291-decision]).
- **Same OS user.** While the Gateway runs as the owner, anything that runs outside an agent's
    sandbox as that user can read what the Gateway reads. This is the same hole seen from the other
    side.
- **Pi and dsh** have no OS sandbox. They stay unlaunched until furedea/dotfiles#535 wraps them.
- **GitHub-side rules were read, not tested.** The ruleset and App permissions were read with
    `gh api` on 2026-12-01. `bypass_actors`, branch-protection settings, and push-protection state
    need admin rights and were not visible ([#291 §1][291]). The refusal of workflow-file pushes
    follows GitHub's documentation and was not measured on these repositories.
- **A public-only read token is visible to agents by design.** It unlocks only what anyone can
    read. A private repository is readable only through the Gateway, so lanes on private repositories
    depend on those read operations.
- **`run.rerun_failed` needs a permission that is not granted yet.** `actions:write` has to be
    added to the App, and only the Gateway's token requests it. The operation is limited to runs of
    non-default branches the App pushed.
- **Secret detection is a pattern check** on bodies and pushed files, not a guarantee.
- **Parse errors can be coarse.** For rules that span fields, serde reports the enclosing object
    ([ADR-0002](adr/0002_repository_layout_and_protocol_types.md#consequences)).

[181]: https://github.com/furedea/agent-config/issues/181
[291]: https://github.com/furedea/agent-config/issues/291
[291-decision]: https://github.com/furedea/agent-config/issues/291#issuecomment-7304136370
[plan]: https://github.com/furedea/agent-config/issues/291#issuecomment-7305650314
[13]: https://github.com/furedea/agent-platform/issues/13
[adr1]: adr/0001_per_component_languages.md
[adr2]: adr/0002_repository_layout_and_protocol_types.md
[adr3]: adr/0003_owner_verification_with_local_authentication.md
