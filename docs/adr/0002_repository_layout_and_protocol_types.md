---
status: accepted
date: 2026-12-02
decision-makers: [furedea]
related: [ADR-0001]
---

# Lay out the repository by language around JSON Schema as the type source

## Context and Problem Statement

[ADR-0001](0001_per_component_languages.md) splits the components between Rust and TypeScript, and
their protocols (first the GitHub Gateway's, later the Control Plane's) cross that split. #181 §6
and [furedea/agent-platform#2](https://github.com/furedea/agent-platform/issues/2) make JSON Schema
the source of truth for shared types. Two questions follow: where does each kind of code live, and
how do Rust types follow the schema without drifting from it? The schema is also the boundary the
Gateway parses untrusted agent requests with, so every constraint it states must hold at runtime.

## Considered Options

Layout:

- Top-level directories by language and role: `schema/`, `crates/` (one Cargo workspace),
    `packages/` (one pnpm workspace), `web/`, `deploy/`
- A directory per component that mixes its languages
- A repository per component

Rust types from the schema:

- Generate them at compile time with typify's `import_types!` macro
- Generate them with the `cargo typify` CLI into a committed file, with a CI check for drift
- Write the Rust types and derive the schema from them with schemars, compared with the committed
    schema
- Write the Rust types by hand and check them against the schema's examples

## Decision Outcome

Chosen layout: "Top-level directories by language and role", because each toolchain gets one
workspace root with shared lint and dependency policy (`[workspace.lints]`, `clippy.toml`,
`deny.toml`), and `schema/` belongs to no language. A directory per component would repeat
workspace configuration per component; a repository per component would split the schema from its
consumers and make one protocol change several pull requests. `packages/`, `web/`, and `deploy/`
are created with their first content.

Chosen generation: "typify's `import_types!` macro", because the types are regenerated from the
schema on every build, so there is no generated file to drift and no drift check to maintain. The
CLI gives the same types but adds a committed file and a check. schemars would make Rust the
source of truth, against #181 §6, and the TypeScript side would then depend on Rust output.
Hand-written types restate every constraint and catch drift only where an example happens to touch
it.

The generated types do not carry every constraint. Measured with typify 0.10.2 on this schema,
deserializing into them rejects `pattern`, `minLength` / `maxLength`, `minimum`, unknown properties
(`additionalProperties: false`), and unknown `op` values, but accepts `not` (the branch name `HEAD`
or a component ending in `.lock`), `uniqueItems`, `minItems`, and `minProperties`. So a consumer
that parses untrusted input validates it against the same schema with the `jsonschema` crate first
and deserializes into the generated types second. The crate documents this order
(`crates/github-gateway-protocol/src/lib.rs`), and its tests validate every example against the
schema and round-trip every valid example through the generated types
(`crates/github-gateway-protocol/tests/schema_examples.rs`).

TypeScript types are chosen when the first TypeScript package starts, under the same rule: generated
from or checked against `schema/`, never the other way around.

### Consequences

- Good, because a schema change that breaks the Rust code fails the build, and one that breaks an
    example fails the tests.
- Good, because the schema stays readable by any language and by reviewers without Rust.
- Bad, because the generated code is not visible in review; `cargo expand` or the CLI shows it when
    needed.
- Bad, because every untrusted input is checked twice (schema validation, then deserialization).
    The second check is cheap and keeps the typed values honest.
- Bad, because typify-macro brings a compile-time-only MPL-2.0 dependency (`version-ranges`),
    allowed as a `deny.toml` exception.
