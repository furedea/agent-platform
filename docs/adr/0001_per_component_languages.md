---
status: accepted
date: 2026-12-01
decision-makers: [furedea]
---

# Choose the language per component

## Context and Problem Statement

agent-platform holds components with different failure modes
([furedea/agent-config#181](https://github.com/furedea/agent-config/issues/181) §3). The Control
Plane commits domain state and enqueues work durably; the Gateways hold credentials and parse
untrusted agent requests; the Interface runs in a browser. Which language should each component
use? The owner decided this in
[furedea/agent-platform#2](https://github.com/furedea/agent-platform/issues/2); this record keeps the
reasons and the condition for revisiting it.

## Considered Options

- TypeScript for every component
- Rust for every component
- A language per component: TypeScript for the Control Plane and the browser UI, Rust for the
    Gateway and `gh-gw`

## Decision Outcome

Chosen option: "A language per component", because each component gets the property it needs
most:

- Control Plane in TypeScript: pg-boss commits the domain state update and the enqueue in the same
    PostgreSQL transaction and already provides delays, retries with backoff, cron, and
    deduplication. The Rust equivalents (underway 0.2 and similar) are not yet mature, and #181 §6
    already settles on TypeScript with pure `decide` functions for the Control Plane.
- Gateway and `gh-gw` in Rust: the Gateway is a resident process that holds credentials and uses
    no queue. serde turns input into types at the boundary, and a single static binary keeps the
    trusted computing base small.
- Browser UI in TypeScript: it runs in the browser.

Revisit when a Rust transactional queue matches pg-boss (delayed jobs, retry with backoff, cron,
deduplication, enqueue in the caller's transaction); then re-evaluate moving the Control Plane to
Rust.

### Consequences

- Good, because the credential-holding processes have no Node.js runtime or npm dependency tree in
    their trust boundary.
- Good, because the Control Plane uses a mature transactional queue instead of building one.
- Bad, because the repository has two toolchains, and types shared across components need a
    language-neutral source; [ADR-0002](0002_schema_first_repository_layout.md) makes JSON Schema
    that source.
