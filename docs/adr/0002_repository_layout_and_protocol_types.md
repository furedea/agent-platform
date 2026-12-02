---
status: accepted
date: 2026-12-02
decision-makers: [furedea]
related: [ADR-0001]
---

# Lay out the repository by language and write protocol types in Rust

## Context and Problem Statement

[ADR-0001](0001_per_component_languages.md) splits the components between Rust and TypeScript.
Two questions follow: where does each kind of code live, and what is the source of truth for the
types of a protocol between components? The first protocol is the GitHub Gateway's
([furedea/agent-platform#2](https://github.com/furedea/agent-platform/issues/2)). Its only
producer and consumer today are the Gateway and `gh-gw`, both Rust. It is also the boundary where
the Gateway parses untrusted agent requests, so every rule it states must hold at runtime, and
reviewers must be able to see those rules.

[furedea/agent-config#181](https://github.com/furedea/agent-config/issues/181) §6 makes JSON Schema
the source of truth for shared types. This decision deviates from that for now, for the reasons
below; #181 is updated to match.

## Considered Options

Layout:

- Top-level directories by language and role: `crates/` (one Cargo workspace), `packages/` (one
    pnpm workspace), `web/`, `deploy/`
- A directory per component that mixes its languages
- A repository per component

Protocol types:

- JSON Schema as the source, Rust types generated at compile time with typify's `import_types!`
- JSON Schema as the source, Rust types generated with the `cargo typify` CLI into a committed file
- Rust types as the source, JSON Schema derived from them with schemars
- Hand-written Rust types with validating newtypes, and no schema until a non-Rust consumer exists

## Decision Outcome

Chosen layout: "Top-level directories by language and role", because each toolchain gets one
workspace root with shared lint and dependency policy (`[workspace.lints]`, `clippy.toml`,
`deny.toml`). A directory per component would repeat workspace configuration per component; a
repository per component would split a protocol from its consumers and make one protocol change
several pull requests. `packages/`, `web/`, and `deploy/` are created with their first content.

Chosen protocol types: "Hand-written Rust types with validating newtypes"
(`crates/github-gateway-protocol`), because they parse a raw request once, at the boundary, into
constrained types, and every rule then lives in one place that diffs and rust-analyzer show. The
strict rules are for `Request`, the untrusted input. A `Response` is built by the Gateway from
GitHub's data and read by `gh-gw`, so values GitHub reports (URLs, timestamps, logins, branch names
of runs) stay strings: hand-written grammars for them would only risk rejecting real GitHub data
and grow what reviewers read.

The schema-first options were built and measured first. With typify 0.10.2, deserializing into the
generated types rejected `pattern`, `minLength` / `maxLength`, `minimum`, unknown properties, and
unknown `op` values, but accepted what `not`, `uniqueItems`, `minItems`, and `minProperties` forbid:
the branch name `HEAD`, a component ending in `.lock`, duplicate labels, empty lists, and empty
change sets. Closing that gap needed a second validation against the schema with the `jsonschema`
crate before deserializing. That meant two validators that must agree, a trusted type whose
guarantees depend on a call order, and generated code that does not appear in review. The
committed-file CLI shows the code but generates the same types, so it has the same gap. With
schemars, the Rust types are the source and the schema only describes them. That is the right
direction, but nothing reads the schema yet, so it would be a second artifact to keep in step for
no consumer.

When a TypeScript consumer appears (the Control Plane or the web UI), derive JSON Schema from these
types with schemars, commit it with a CI check for drift, and generate the TypeScript types from
that schema. The Rust types stay the source of truth.

### Consequences

- Good, because the Gateway validates each request once, and a value of a protocol type is valid
    by construction; nothing downstream re-validates it.
- Good, because the protocol's rules, including the ones the generated types dropped, are ordinary
    reviewed code with tests (`crates/github-gateway-protocol/tests/protocol_examples.rs`).
- Bad, because the protocol is not readable without Rust until the schema is derived. The crate
    README lists the operations and which checks live where.
- Bad, because this deviates from #181 §6, so the deviation and the schemars path have to be
    recorded there.
- Bad, because serde reports the enclosing object, not the field, for a rule that spans fields (a
    change set, an error's `github_status`) or an internally tagged object (a push lease). The
    Gateway's `invalid_request` message is less precise there.
