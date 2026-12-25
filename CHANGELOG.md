# Changelog

## [0.8.0](https://github.com/furedea/agent-platform/compare/v0.7.1...v0.8.0) (2026-12-25)


### Features

* **gh-gw:** reject non-ASCII PR titles locally ([#69](https://github.com/furedea/agent-platform/issues/69)) ([e40b922](https://github.com/furedea/agent-platform/commit/e40b92201099bb4528dfda7f6d7fe89cb498633b))


### Bug Fixes

* **automerge:** reject lockfile prereleases and pnpm major switches ([#62](https://github.com/furedea/agent-platform/issues/62)) ([485ea85](https://github.com/furedea/agent-platform/commit/485ea85c96d4a6687aee28f29bc932e28336aa0d))

## [0.7.1](https://github.com/furedea/agent-platform/compare/v0.7.0...v0.7.1) (2026-12-22)


### Bug Fixes

* **automerge:** support manifest+lockfile Renovate PRs and reusable dependency-review ([#53](https://github.com/furedea/agent-platform/issues/53)) ([c5f745c](https://github.com/furedea/agent-platform/commit/c5f745c22b222e908273fd37ea65173cd6748a6f))

## [0.7.0](https://github.com/furedea/agent-platform/compare/v0.6.0...v0.7.0) (2026-12-21)


### Features

* **release:** publish attested static Linux binary for gh-auto-merge ([#50](https://github.com/furedea/agent-platform/issues/50)) ([cdc9524](https://github.com/furedea/agent-platform/commit/cdc9524a5f9318a570575cdf4a24f11e9f0742fb))

## [0.6.0](https://github.com/furedea/agent-platform/compare/v0.5.0...v0.6.0) (2026-12-20)


### ⚠ BREAKING CHANGES

* share auto-merge policy between CI and the Gateway ([#48](https://github.com/furedea/agent-platform/issues/48))
* **gateway:** verify workflow pushes and agent dispatch inline ([#46](https://github.com/furedea/agent-platform/issues/46))

### Features

* share auto-merge policy between CI and the Gateway ([#48](https://github.com/furedea/agent-platform/issues/48)) ([08a470f](https://github.com/furedea/agent-platform/commit/08a470f0086379e3e91c4348b52d195b963279b9))
* **workflows:** dispatch trusted issues and repair CI ([#45](https://github.com/furedea/agent-platform/issues/45)) ([d96275c](https://github.com/furedea/agent-platform/commit/d96275c1bc13f6460f936e34bdcdcb25d8fd2908))


### Code Refactoring

* **gateway:** verify workflow pushes and agent dispatch inline ([#46](https://github.com/furedea/agent-platform/issues/46)) ([dc250ee](https://github.com/furedea/agent-platform/commit/dc250eef89fee21cd0fb612fba44d04b358cf405))

## [0.5.0](https://github.com/furedea/agent-platform/compare/v0.4.0...v0.5.0) (2026-12-19)


### Features

* **auto-merge:** enforce static test-integrity rules in Category D ([#42](https://github.com/furedea/agent-platform/issues/42)) ([c891be4](https://github.com/furedea/agent-platform/commit/c891be4c542bbd13d1833811516bc73aedc4b084))

## [0.4.0](https://github.com/furedea/agent-platform/compare/v0.3.0...v0.4.0) (2026-12-19)


### ⚠ BREAKING CHANGES

* **auto-merge:** `，非ドットファイルの linter 設定，複数行

### Features

* **auto-merge:** add protocol types, ADR-0004, and pure policy core ([#32](https://github.com/furedea/agent-platform/issues/32)) ([8506262](https://github.com/furedea/agent-platform/commit/8506262d6bfb89b187415ec132fb04706e788e1b))
* **auto-merge:** execute head-pinned squash merge and branch update ([#39](https://github.com/furedea/agent-platform/issues/39)) ([305c7c3](https://github.com/furedea/agent-platform/commit/305c7c3c947ed5754289c14df1a63b2f7ad8a5ee))
* **auto-merge:** wire read-only Gateway evaluation and tests ([#37](https://github.com/furedea/agent-platform/issues/37)) ([a3347f7](https://github.com/furedea/agent-platform/commit/a3347f7c08df4216eff6cbbd66dbb60ed2e7964d))
* **gh-gw:** require Japanese PR and Issue bodies ([#40](https://github.com/furedea/agent-platform/issues/40)) ([edd054b](https://github.com/furedea/agent-platform/commit/edd054b7b66f452210438d5e721620682ec8872d))
* **step-up:** support inline Touch ID owner verification during git.push ([#34](https://github.com/furedea/agent-platform/issues/34)) ([94e9cb4](https://github.com/furedea/agent-platform/commit/94e9cb42c8f38de4d6b7c88d463f8b6a47f98c05)), closes [#33](https://github.com/furedea/agent-platform/issues/33)


### Performance Improvements

* **mutants:** run mutation tests with nextest and a debug-free profile ([#36](https://github.com/furedea/agent-platform/issues/36)) ([ef7be4c](https://github.com/furedea/agent-platform/commit/ef7be4cf9d903942bd405a8b5a2810ae317a5836))

## [0.3.0](https://github.com/furedea/agent-platform/compare/v0.2.0...v0.3.0) (2026-12-16)


### Features

* **gh-gw:** enforce 40-line visible PR body limit outside &lt;details&gt; ([#25](https://github.com/furedea/agent-platform/issues/25)) ([2115222](https://github.com/furedea/agent-platform/commit/2115222584ed56ed9815f209034f690caa86e2a9))

## [0.2.0](https://github.com/furedea/agent-platform/compare/v0.1.2...v0.2.0) (2026-12-10)


### ⚠ BREAKING CHANGES

* **gateway:** hold workflow-changing pushes for the owner's step-up approval ([#19](https://github.com/furedea/agent-platform/issues/19))

### Features

* **gateway:** hold workflow-changing pushes for the owner's step-up approval ([#19](https://github.com/furedea/agent-platform/issues/19)) ([d7a8c19](https://github.com/furedea/agent-platform/commit/d7a8c195a77392f6a105fe69837fe9fb35354a58))

## [0.1.2](https://github.com/furedea/agent-platform/compare/v0.1.1...v0.1.2) (2026-12-09)


### Bug Fixes

* **deps:** update yanked serde crates and vulnerable serde_json ([#14](https://github.com/furedea/agent-platform/issues/14)) ([52bc3b6](https://github.com/furedea/agent-platform/commit/52bc3b66583e84452f8a7305f93f500d459868f3))
* **gateway:** report an up-to-date push as no change ([#18](https://github.com/furedea/agent-platform/issues/18)) ([de0f572](https://github.com/furedea/agent-platform/commit/de0f5721700c617cc2a58db8c120056bfc53116f))

## [0.1.1](https://github.com/furedea/agent-platform/compare/v0.1.0...v0.1.1) (2026-12-04)


### Performance Improvements

* **ci:** consolidate static checks and bump reusable-workflows to v2.0.0 ([#11](https://github.com/furedea/agent-platform/issues/11)) ([c1c1250](https://github.com/furedea/agent-platform/commit/c1c1250d1b96a733988164d6bdf8ff1c7a007e12))

## 0.1.0 (2026-12-04)


### Features

* **gh-gw:** add the gh-gw thin client, end-to-end tests, and Nix packages ([#10](https://github.com/furedea/agent-platform/issues/10)) ([ab077a0](https://github.com/furedea/agent-platform/commit/ab077a0ef9e552db818c6acaed259da7ed6e4fc4))
* **github-gateway:** add the GitHub Gateway core and socket server ([#9](https://github.com/furedea/agent-platform/issues/9)) ([e16b634](https://github.com/furedea/agent-platform/commit/e16b6345559422bc4f247c7770150ac8a49ba77c))
* lay the agent-platform foundation and GitHub Gateway schema ([#3](https://github.com/furedea/agent-platform/issues/3)) ([59eafa5](https://github.com/furedea/agent-platform/commit/59eafa5bbc225176da69cb9d8d194fc24a013d05))
