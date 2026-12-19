//! Hard-coded safety floors for auto-merge: repository policy can only narrow these rules, never
//! widen or remove them.

use github_gateway_protocol::{AutoMergeCategory, AutoMergeKind};

use super::glob::matches_glob;

/// Hard-blocked path patterns in categories A, B, and C.
pub(crate) const BLOCKED_PATHS: &[(AutoMergeCategory, &str)] = &[
    // Category A: permissions, security boundaries, `.github/**`, CODEOWNERS, build hooks, and Gateway crates.
    (AutoMergeCategory::Permission, ".github/auto_merge.json"),
    (AutoMergeCategory::Permission, ".github/auto-merge.json"),
    (AutoMergeCategory::Permission, ".github/**"),
    (AutoMergeCategory::Permission, ".github"),
    (AutoMergeCategory::Permission, "CODEOWNERS"),
    (AutoMergeCategory::Permission, "docs/CODEOWNERS"),
    (AutoMergeCategory::Permission, "**/.cargo/**"),
    (AutoMergeCategory::Permission, "**/.envrc"),
    (AutoMergeCategory::Permission, "**/.gitmodules"),
    (AutoMergeCategory::Permission, "**/.husky/**"),
    (AutoMergeCategory::Permission, "**/.devcontainer/**"),
    (AutoMergeCategory::Permission, "**/build.rs"),
    (AutoMergeCategory::Permission, "**/Makefile"),
    (AutoMergeCategory::Permission, "**/makefile"),
    (AutoMergeCategory::Permission, "**/GNUmakefile"),
    (AutoMergeCategory::Permission, "**/justfile"),
    (AutoMergeCategory::Permission, "**/Justfile"),
    (AutoMergeCategory::Permission, "agents/hooks/**"),
    (AutoMergeCategory::Permission, "agents/*policy*.json"),
    (
        AutoMergeCategory::Permission,
        "agents/command_permissions.json",
    ),
    (AutoMergeCategory::Permission, "crates/**"),
    // Category B: AI behaviour, skills, linters, formatters, dotfiles, and verification rules.
    (AutoMergeCategory::Behavior, "**/AGENTS.md"),
    (AutoMergeCategory::Behavior, "**/CLAUDE.md"),
    (AutoMergeCategory::Behavior, "**/.claude/**"),
    (AutoMergeCategory::Behavior, "**/.mcp.json"),
    (AutoMergeCategory::Behavior, "agents/skills/**"),
    (AutoMergeCategory::Behavior, "skills/**"),
    (AutoMergeCategory::Behavior, "**/treefmt.nix"),
    (AutoMergeCategory::Behavior, "**/prek.toml"),
    (AutoMergeCategory::Behavior, "**/.pre-commit*"),
    (AutoMergeCategory::Behavior, "**/lefthook.yml"),
    (AutoMergeCategory::Behavior, "**/.commitlintrc.yml"),
    (AutoMergeCategory::Behavior, "**/.ls-lint.yml"),
    (AutoMergeCategory::Behavior, "**/ast-grep/**"),
    (AutoMergeCategory::Behavior, "**/.ast-grep/**"),
    (AutoMergeCategory::Behavior, "**/clippy.toml"),
    (AutoMergeCategory::Behavior, "**/rustfmt.toml"),
    (AutoMergeCategory::Behavior, "**/deny.toml"),
    (AutoMergeCategory::Behavior, "**/ruff.toml"),
    (AutoMergeCategory::Behavior, "**/biome.json"),
    (AutoMergeCategory::Behavior, "**/pyrightconfig.json"),
    (AutoMergeCategory::Behavior, "**/pytest.ini"),
    (AutoMergeCategory::Behavior, "**/tox.ini"),
    (AutoMergeCategory::Behavior, "**/mypy.ini"),
    (AutoMergeCategory::Behavior, "**/setup.cfg"),
    (AutoMergeCategory::Behavior, "**/tsconfig*.json"),
    (AutoMergeCategory::Behavior, "**/vitest.config.*"),
    (AutoMergeCategory::Behavior, "**/jest.config.*"),
    (AutoMergeCategory::Behavior, "models/quint/**"),
    (AutoMergeCategory::Behavior, "**/eslint.config.*"),
    (AutoMergeCategory::Behavior, "**/.eslintrc*"),
    // Category C: external dependencies, lockfiles, package-manager config, and infrastructure.
    (AutoMergeCategory::Dependency, "**/flake.nix"),
    (AutoMergeCategory::Dependency, "**/flake.lock"),
    (AutoMergeCategory::Dependency, "nix/**"),
    (AutoMergeCategory::Dependency, "**/Dockerfile*"),
    (AutoMergeCategory::Dependency, "**/wrangler.*"),
    (AutoMergeCategory::Dependency, "**/Cargo.toml"),
    (AutoMergeCategory::Dependency, "**/Cargo.lock"),
    (AutoMergeCategory::Dependency, "**/package.json"),
    (AutoMergeCategory::Dependency, "**/package-lock.json"),
    (AutoMergeCategory::Dependency, "**/npm-shrinkwrap.json"),
    (AutoMergeCategory::Dependency, "**/pnpm-lock.yaml"),
    (AutoMergeCategory::Dependency, "**/pnpm-workspace.yaml"),
    (AutoMergeCategory::Dependency, "**/yarn.lock"),
    (AutoMergeCategory::Dependency, "**/.npmrc"),
    (AutoMergeCategory::Dependency, "**/.yarnrc*"),
    (AutoMergeCategory::Dependency, "**/pyproject.toml"),
    (AutoMergeCategory::Dependency, "**/uv.lock"),
    (AutoMergeCategory::Dependency, "**/uv.toml"),
    (AutoMergeCategory::Dependency, "**/poetry.lock"),
    (AutoMergeCategory::Dependency, "**/requirements*.txt"),
    (AutoMergeCategory::Dependency, "**/Gemfile.lock"),
    (AutoMergeCategory::Dependency, "**/go.mod"),
    (AutoMergeCategory::Dependency, "**/go.sum"),
    (AutoMergeCategory::Dependency, "renovate.json"),
    (AutoMergeCategory::Dependency, "release-please-config.json"),
    (
        AutoMergeCategory::Dependency,
        ".release-please-manifest.json",
    ),
    // Catch-all for any remaining dotfile or dot-directory config at any depth (fail-closed).
    (AutoMergeCategory::Behavior, "**/.*"),
    (AutoMergeCategory::Behavior, "**/.*/**"),
];

/// Case-insensitive substrings in any path segment that always trigger Category A.
pub(crate) const SECRET_SEGMENT_WORDS: &[&str] = &["auth", "secret", "sandbox", "permission"];

/// Category C files eligible for the Renovate patch/minor or GHSA exception.
/// Infrastructure files (`flake.lock`, `nix/**`, `Dockerfile*`, `wrangler.*`) are never eligible.
pub(crate) const RENOVATE_ELIGIBLE_LOCKFILES: &[&str] = &[
    "**/Cargo.lock",
    "**/package.json",
    "**/pnpm-lock.yaml",
    "**/uv.lock",
    "**/go.mod",
    "**/go.sum",
];

/// Lockfiles excluded from the changed-line count of Category D.
pub(crate) const LOCKFILE_PATTERNS: &[&str] = &[
    "**/flake.lock",
    "**/Cargo.lock",
    "**/pnpm-lock.yaml",
    "**/package-lock.json",
    "**/uv.lock",
    "**/go.sum",
];

/// Allowed paths for `docs:` pull requests: documentation extensions only so scripts such as
/// `docs/conf.py` cannot ride a `docs:` PR.
pub(crate) const DOCS_PATHS: &[&str] =
    &["**/*.md", "**/*.mdx", "**/*.txt", "**/*.rst", "**/*.adoc"];

/// Allowed paths for `test:` pull requests.
pub(crate) const TEST_PATHS: &[&str] = &[
    "tests/**",
    "crates/**/tests/**",
    "**/*_test.rs",
    "**/test_*.py",
    "**/*_test.py",
    "**/*.test.ts",
    "**/*.spec.ts",
];

/// Conventional Commit types allowed for auto-merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AllowedCommitType {
    /// `docs:` documentation changes.
    Docs,
    /// `test:` test changes.
    Test,
    /// `chore:` Renovate dependency updates only.
    Chore,
    /// `refactor:` small non-breaking refactors.
    Refactor,
}

impl AllowedCommitType {
    /// Parses a Conventional Commits PR title and returns the allowed type.
    /// Rejects breaking changes (`!` or `BREAKING CHANGE`) and unknown types.
    pub(crate) fn from_title(title: &str, body: &str) -> Option<Self> {
        parse_allowed_commit_type(title, body)
    }

    /// The protocol auto-merge kind corresponding to this commit type.
    pub(crate) fn kind(self) -> AutoMergeKind {
        match self {
            Self::Docs => AutoMergeKind::Docs,
            Self::Test => AutoMergeKind::Test,
            Self::Chore => AutoMergeKind::Renovate,
            Self::Refactor => AutoMergeKind::Refactor,
        }
    }

    /// Whether `path` is within this commit type's hard-coded path allowlist.
    pub(crate) fn allows_path(self, path: &str) -> bool {
        match self {
            Self::Docs => DOCS_PATHS.iter().any(|pat| matches_glob(pat, path)),
            Self::Test => TEST_PATHS.iter().any(|pat| matches_glob(pat, path)),
            Self::Chore | Self::Refactor => true,
        }
    }
}

/// Whether `path` is a lockfile whose line churn is excluded from Category D size limits.
pub(crate) fn is_lockfile(path: &str) -> bool {
    LOCKFILE_PATTERNS.iter().any(|pat| matches_glob(pat, path))
}

/// Whether `path` is eligible for the Renovate Category C exception.
pub(crate) fn is_renovate_eligible(path: &str) -> bool {
    RENOVATE_ELIGIBLE_LOCKFILES
        .iter()
        .any(|pat| matches_glob(pat, path))
}

fn parse_allowed_commit_type(title: &str, body: &str) -> Option<AllowedCommitType> {
    if body.contains("BREAKING CHANGE") || body.contains("BREAKING-CHANGE") {
        return None;
    }
    let (header, _) = title.split_once(':')?;
    if header.ends_with('!') {
        return None;
    }
    let kind = match header.split_once('(') {
        Some((prefix, rest)) if rest.ends_with(')') => prefix,
        Some(_) => return None,
        None => header,
    };
    match kind {
        "docs" => Some(AllowedCommitType::Docs),
        "test" => Some(AllowedCommitType::Test),
        "chore" => Some(AllowedCommitType::Chore),
        "refactor" => Some(AllowedCommitType::Refactor),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automerge::glob::matches_glob;

    fn floor_category(path: &str) -> Option<AutoMergeCategory> {
        BLOCKED_PATHS
            .iter()
            .find(|(_, pattern)| matches_glob(pattern, path))
            .map(|(category, _)| *category)
    }

    fn assert_blocks(path: &str, expected: AutoMergeCategory) {
        assert_eq!(floor_category(path), Some(expected), "{path}");
    }

    #[test]
    fn breaking_change_footers_block_all_allowed_commit_types() {
        assert_eq!(
            AllowedCommitType::from_title("docs: update", "BREAKING-CHANGE: remove old docs"),
            None
        );
        assert_eq!(
            AllowedCommitType::from_title("docs: update", "BREAKING CHANGE: remove old docs"),
            None
        );
    }

    #[test]
    fn nested_build_hooks_and_dotfiles_are_blocked() {
        assert_blocks("docs/Makefile", AutoMergeCategory::Permission);
        assert_blocks("docs/.envrc", AutoMergeCategory::Permission);
        assert_blocks("web/.husky/pre-commit", AutoMergeCategory::Permission);
        assert_blocks("pkg/justfile", AutoMergeCategory::Permission);
        assert_blocks("tools/GNUmakefile", AutoMergeCategory::Permission);
        assert_blocks("sub/makefile", AutoMergeCategory::Permission);
        assert_blocks("sub/Justfile", AutoMergeCategory::Permission);
        assert_blocks("nested/.gitmodules", AutoMergeCategory::Permission);
        assert_blocks(
            "apps/web/.devcontainer/devcontainer.json",
            AutoMergeCategory::Permission,
        );
    }
}
