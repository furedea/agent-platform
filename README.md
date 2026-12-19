# agent-platform

<p align="center">
  <a href="README.md"><img alt="English" src="https://img.shields.io/badge/lang-English-0969da"></a>
  <a href="README_ja.md"><img alt="日本語" src="https://img.shields.io/badge/lang-%E6%97%A5%E6%9C%AC%E8%AA%9E-8c959f"></a>
</p>

agent-platform is the infrastructure that runs coding agents on behalf of one owner: it accepts
requests, runs agents in isolated environments, lets them affect the outside world only through
checked gateways, and records what happened. "Platform" is used in the CNCF sense, the whole set
of capabilities offered to its users; the Interface is one part of it. The design is
[furedea/agent-config#181](https://github.com/furedea/agent-config/issues/181).

The first component built here is the GitHub Gateway
([furedea/agent-config#291](https://github.com/furedea/agent-config/issues/291)): a resident
process that alone holds the GitHub write credential and exposes a closed list of typed operations,
so agents cannot read the token, approve reviews, choose a merge SHA or relay arbitrary API calls.

The Gateway asks for owner confirmation during workflow-file pushes and before adding
`agent:run` to an existing Issue. Create the Issue first without that label. See
[inline verification](crates/github-gateway/README.md#step-up-approval).

Why the platform and the Gateway are shaped this way, what is built, and what is only planned are
in [docs/DESIGN.md](docs/DESIGN.md).

## Components

The logical components of #181 §3. A box is a responsibility, not necessarily a service.

| Component                   | Responsibility                                                                                      | Status                                                               |
| --------------------------- | --------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| Interface                   | Accept authenticated requests, instructions, approvals, and cancellations; show job state           | Not started                                                          |
| Control Plane               | Hold goals and grants; coordinate execution, waiting, recovery, verification, and promotion         | Not started                                                          |
| Durable State               | The source of truth for jobs, executions, grants, operation intents, artifacts, and approvals       | Not started                                                          |
| Agent Runtime adapters      | Drive agent harnesses (model calls, context, tool use) through a fixed protocol profile             | Not started                                                          |
| Isolated Execution          | Run generated or fetched code in constrained environments                                           | Not started                                                          |
| Capability / Effect Gateway | Check principal, resource, account, payload, revocation, and budget; perform only permitted effects | GitHub Gateway and `gh-gw`: built, not yet wired ([crates](crates/)) |
| Verification                | Verify fixed candidates against trusted criteria with independent observation                       | Not started                                                          |
| Promotion Policy            | Decide whether a verified candidate may be promoted to a shared target                              | Not started                                                          |
| Knowledge                   | Keep sources and grounded claims, with adoption, correction, and expiry                             | Not started                                                          |

The deployment of these components (management VM, storage, backups) also lives here.

## What is in and what is out

In:

- The components above, their protocols, and their deployment (`deploy/`).

Out:

- Instructions, skills, hooks, and permission declarations for agents: furedea/agent-config.
- Rendering those into each harness's configuration: furedea/agent-harness.
- Configuration of the owner's Mac: furedea/dotfiles.

## Layout

| Path                | Contents                                                                            |
| ------------------- | ----------------------------------------------------------------------------------- |
| `crates/`           | Rust crates (Gateway, `gh-gw`, the protocol types, the owner prompt, test doubles)  |
| `packages/`, `web/` | TypeScript packages (Control Plane) and the browser UI, added when started          |
| `deploy/`           | Deployment configuration, added when the first component is deployed                |
| `docs/adr/`         | Architecture decision records                                                       |
| `models/quint/`     | Quint models of Gateway properties, checked by hand ([how](models/quint/README.md)) |

Why each component uses its language is in [ADR-0001](docs/adr/0001_per_component_languages.md);
the layout and why protocol types are written in Rust are in
[ADR-0002](docs/adr/0002_repository_layout_and_protocol_types.md).

## Development

```sh
nix develop
cargo test
```

CI runs clippy, rustfmt, tests (the protocol examples, the Gateway's integration tests, and
`gh-gw`'s end-to-end tests), cargo-deny, cargo-machete, and `nix flake check`.

Nix packages the Gateway, both clients and the T3 workflow. See
[auto-merge](docs/auto_merge.md) for trusted CI configuration, command exit codes and the
`homeManagerModules.default` options.

```sh
nix build .#github-gateway
nix build .#gh-gw
nix build .#gh-auto-merge .#t3-workflows
```

## License

[MIT](LICENSE)
