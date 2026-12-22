# Auto-merge in CI and the Gateway

`gh-auto-merge` uses GitHub REST and GraphQL directly. `gh-gw` asks a local Gateway to
perform the same full inspection. Both use the same Rust policy and eligibility checks.
Auto-merge is disabled by default.

## Trusted configuration

Use a trusted, pinned revision of the CI binary and policy, for example
`reusable-workflows/config/auto_merge.json` at the workflow's reviewed commit.
Keep the approver, API endpoint and repository selection under workflow control.
Never load policy from a PR checkout or run PR code with a write token. The Gateway
takes the same object under `gateway.auto_merge` in its own `github_gateway.json`.
Neither client fetches `.github/auto_merge.json` from the target repository.

The following example opts into small documentation changes only.

```json
{
  "enabled": true,
  "allowed_pr_types": ["docs"],
  "required_labels": [],
  "blocked_labels": [],
  "blocked_repositories": [],
  "blocked_paths": ["docs/internal/**"]
}
```

- Omitted `enabled` means false. Every omitted array is empty. Enabling requires one
    or more of `docs`, `test`, `refactor` and `renovate`.
- The evaluator reads PR labels from GitHub. Every required label must be present
    and any blocked label wins. Labels and `owner/name` exclusions ignore case.
    The Issue dispatch label `agent:run` grants no PR approval.
- `blocked_paths` adds exclusions for both names of a renamed file. Use at most
    64 repository-relative globs of at most 256 bytes each. Within a segment `*`
    matches any number of characters and `?` matches one. A `**` segment matches
    zero or more segments. Negation, character classes, braces, backslashes, empty
    segments and dot traversal are rejected.
- Unknown keys and duplicates within an array are errors. Run `config validate`
    for semantic checks including case-insensitive duplicates and byte limits in
    addition to JSON Schema validation.

### Migration

Before enabling, move all applicable restrictions from the old base-branch file and
Gateway settings into the trusted policy. Use the intersection of the old allowed
types and the union of exclusions. Exclude repositories that should stay manual.
Replace `allow` with `allowed_pr_types` and `extra_blocked_paths` with `blocked_paths`.
Remove `schema` and `serialization_wait_seconds`. The old keys fail validation.
Upgrade the Gateway and its client together for `dry_run` and the new response states.

## CI commands and exit codes

```sh
gh-auto-merge config schema
gh-auto-merge config validate --config "$POLICY"
gh-auto-merge config show --config "$POLICY" --json
gh-auto-merge review-gate --repo "$REPO" --number "$PR" --config "$POLICY" --approver "$APPROVER" --json
gh-auto-merge evaluate --repo "$REPO" --number "$PR" --config "$POLICY" --dry-run --json
gh-auto-merge merge --repo "$REPO" --number "$PR" --config "$POLICY" --update-next-behind --json
```

Only PR commands need `GITHUB_TOKEN`. Give the gate and evaluator read access.
Reserve write credentials for the merge job and serialize that job per repository.
In GitHub Actions, mint a repository-scoped GitHub App installation token (not the
default Actions `GITHUB_TOKEN`) for the `merge` job so `update-branch` triggers PR CI
workflows and squash merges trigger base-branch `push` workflows.
`--api-url` overrides the GitHub API base for trusted endpoints. Output is JSON,
with `--json` selecting a single line.

| Command       | Exit 0                                           | Exit 1                                         |
| ------------- | ------------------------------------------------ | ---------------------------------------------- |
| `config`      | Effective settings, validation success or schema | —                                              |
| `review-gate` | `passed: true` with `reason`                     | `passed: false` with `reasons` or an API error |
| `evaluate`    | `verdict` is `eligible`, `pending` or `blocked`  | API or inspection error                        |
| `merge`       | `outcome` is `merged`, `pending` or `blocked`    | API or inspection error                        |

Usage and configuration errors, including missing credentials, exit 2. An operational
error has an `error` field. In CI test `outcome == "merged"` before acting on a merge.
A blocked decision is a successful invocation.

### Review gate

Run this read-only check alongside CI. It accepts the named approver's latest review
on the exact current head SHA only when its state is `APPROVED` (`human_approved`).
A dismissal, later change request or stale approval cannot satisfy that condition.
The other route (`auto_merge_eligible`) requires an open, non-draft PR that passes
policy, type classification and all static checks below. The gate reads no branch
rules, CI results or review threads and ignores mergeability and behind state.
This avoids a dependency cycle with `all-green`. A human approval can admit a
`feat:` PR through the gate without authorizing its automatic merge.

### Full evaluation and merge

`evaluate` is always read-only, including when `--dry-run` is omitted. Its report
includes `head_sha`, `kind` (null for an unclassified title), `verdict` and `reasons`.
`merge` independently fetches the facts again. A changed PR requires a fresh evaluation.

- A–C protect permissions, security-sensitive files, agent rules, infrastructure and
    dependencies. See [the path rules](../crates/github-gateway/src/automerge/floors.rs).
    Only verified Renovate bot `chore:` or `fix(deps):` updates on eligible manifests
    (`package.json`, `pyproject.toml`, `Cargo.toml`, `go.mod`) and their paired modified
    lockfiles (`package-lock.json`, `pnpm-lock.yaml`, `uv.lock`, `Cargo.lock`, `go.sum`)
    can qualify for the dependency exception. Every manifest transition must be a patch or
    minor bump (patch only for 0.x). GHSA text cannot relax this limit. Human `fix:` PRs
    and lockfile-only maintenance PRs still need manual review.
- D rejects added suppression directives and test weakening. Refactors cannot touch
    tests. Test changes may only add files or lines. Documentation allows 100 changed
    lines, 5 files and 0 deleted files. Other kinds allow 300 lines, 15 files and
    3 deleted files. The line counts exclude recognized lockfiles.
- E requires branch rules with required checks, successful results on the inspected
    SHA, zero unresolved review threads and a mergeable, up-to-date branch. Where
    rules specify a GitHub App integration, a matching check run must come from that
    App. Configure integration IDs to constrain publishers. Every Renovate update
    also needs a successful `dependency-review` (or `dependency-review / Review dependencies`)
    run or status on that SHA. Missing, skipped or neutral results cannot grant
    eligibility. Running checks can be pending.
- A behind branch can receive a pinned `update-branch` with `expected_head_sha`.
    Renovate handles its own rebases. An eligible merge uses squash and the inspected
    `sha`. HTTP 409, merge 405 and update 422 produce `blocked` without retrying.
- After a confirmed merge, `--update-next-behind` considers open, non-draft PRs to
    the same base in the same repository. It attempts one pinned update at most,
    for a behind non-Renovate PR passing policy and static checks. `updated_pr`
    is the updated number or null. `next_update.outcome` reports `none`, `updated`,
    `blocked` or `error` independently of the completed merge.

## Home Manager

Import the flake's `homeManagerModules.default`. For example, with the input named
`agent-platform`, the following module installs all three binaries and sets
`GITHUB_GATEWAY_SOCKET` and `T3CODE_WORKFLOWS`.

```nix
{ inputs, ... }:
{
  imports = [ inputs.agent-platform.homeManagerModules.default ];
  services.agent-platform = {
    enable = true;
    trustedOwners = [ "example-org" ];
    appLogin = "example-app";
    tokenPath = "/run/secrets/installation-token";
    workflows.enable = true;
    autoMerge = {
      enable = true;
      allowedPrTypes = [ "docs" ];
      blockedPaths = [ "docs/internal/**" ];
    };
  };
}
```

The module writes `agent-platform/github_gateway.json` in the XDG config directory.
`autoMerge.writePolicy` defaults to `autoMerge.enable` and also emits a standalone
`auto_merge.json`. `requiredLabels`, `blockedLabels` and `blockedRepositories`
map to the corresponding snake_case arrays under `autoMerge`.

Supply `tokenPath` and optional `privateKeyPath` as absolute runtime path strings
outside the Nix store. Keep credentials out of Nix expressions, command arguments
and URLs. An exact `{private_key_path}` argument in `stepUpMintCommand` expands to
the key file name. Supply the issuer and rotate the token separately. The module
installs configuration and packages. Start the [Gateway](../crates/github-gateway/README.md)
with `github-gateway --config ~/.config/agent-platform/github_gateway.json` for
the default XDG location. The workflow package contains only the entry point and
its TypeScript runtime imports.
