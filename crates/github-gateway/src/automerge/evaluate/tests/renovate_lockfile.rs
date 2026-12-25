use proptest::prelude::*;

use super::*;

fn renovate_pull(title: &str, changed_files: u64) -> PullRequestFacts<'_> {
    let mut pull = facts(title, "");
    pull.author_login = Some("renovate[bot]");
    pull.author_type = Some("Bot");
    pull.changed_files = changed_files;
    pull
}

fn assert_static_blocked(pull: PullRequestFacts<'_>, files: &[PrFile], diff: &str) {
    let policy = allowed_policy();
    let req = required("all-green");
    assert!(matches!(
        evaluate_static(&input(&policy, pull, files, diff, &[], &[], &req)),
        Verdict::Blocked { .. }
    ));
}

fn cargo_lock_verdict(old: &str, new: &str) -> Verdict {
    let pull = renovate_pull("fix(deps): update rust crate foo to v1.2.4", 2);
    let files = [
        file("Cargo.toml", FileStatus::Modified),
        file("Cargo.lock", FileStatus::Modified),
    ];
    let diff = format!(
        concat!(
            "diff --git a/Cargo.toml b/Cargo.toml\n",
            "--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1,2 +1,2 @@\n",
            " [dependencies]\n-foo = \"=1.2.3\"\n+foo = \"=1.2.4\"\n",
            "diff --git a/Cargo.lock b/Cargo.lock\n",
            "--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,3 +1,3 @@\n",
            " [[package]]\n name = \"bar\"\n-version = \"{}\"\n+version = \"{}\"\n",
        ),
        old, new
    );
    let policy = allowed_policy();
    let req = required("all-green");
    evaluate_static(&input(&policy, pull, &files, &diff, &[], &[], &req))
}

#[test]
fn lockfile_prereleases_block_even_with_an_unchanged_or_compatible_core() {
    for (old, new) in [
        ("1.2.3", "1.2.3-rc.1"),
        ("1.2.3", "1.3.0-beta.1"),
        ("1.2.3", "1.2.4-rc.1+build"),
        ("1.2.3-rc.1", "1.2.3"),
    ] {
        assert!(
            matches!(cargo_lock_verdict(old, new), Verdict::Blocked { .. }),
            "{old} -> {new}"
        );
    }
}

#[test]
fn cargo_lock_allows_patch_and_minor_updates_with_hyphenated_build_metadata() {
    for (old, new) in [
        ("0.25.21+spec-1.1.0", "0.25.22+spec-1.1.0"),
        ("1.2.3+spec-1.1.0", "1.3.0+spec-1.1.0"),
    ] {
        assert_eq!(
            cargo_lock_verdict(old, new),
            Verdict::Eligible {
                kind: AutoMergeKind::Renovate
            }
        );
    }
}

#[test]
fn go_sum_pseudo_versions_block_a_stable_manifest_update() {
    assert_static_blocked(
        renovate_pull("fix(deps): update module example.com/mod to v1.2.4", 2),
        &[
            file("go.mod", FileStatus::Modified),
            file("go.sum", FileStatus::Modified),
        ],
        concat!(
            "diff --git a/go.mod b/go.mod\n",
            "--- a/go.mod\n+++ b/go.mod\n@@ -1 +1 @@\n",
            "-\texample.com/mod v1.2.3\n+\texample.com/mod v1.2.4\n",
            "diff --git a/go.sum b/go.sum\n",
            "--- a/go.sum\n+++ b/go.sum\n@@ -1 +1 @@\n",
            "-example.com/dep v0.0.0-20250101000000-abcdef123456/go.mod h1:old=\n",
            "+example.com/dep v0.0.0-20250201000000-123456abcdef/go.mod h1:new=\n",
        ),
    );
}

fn pnpm_verdict(hunks: &str) -> Verdict {
    let pull = renovate_pull("chore(deps): update dependency foo to v1.3.0", 2);
    let files = [
        file("package.json", FileStatus::Modified),
        file("pnpm-lock.yaml", FileStatus::Modified),
    ];
    let prefix = concat!(
        "diff --git a/package.json b/package.json\n",
        "--- a/package.json\n+++ b/package.json\n@@ -1 +1 @@\n",
        "-  \"foo\": \"^1.2.3\"\n+  \"foo\": \"^1.3.0\"\n",
        "diff --git a/pnpm-lock.yaml b/pnpm-lock.yaml\n",
        "--- a/pnpm-lock.yaml\n+++ b/pnpm-lock.yaml\n",
    );
    let diff = format!("{prefix}{hunks}");
    let policy = allowed_policy();
    let req = required("all-green");
    evaluate_static(&input(&policy, pull, &files, &diff, &[], &[], &req))
}

#[test]
fn pnpm_snapshot_edges_cannot_switch_to_an_existing_major() {
    let diff = concat!(
        "@@ -40,6 +40,6 @@\n",
        " snapshots:\n",
        "   bar@1.0.0: {}\n",
        "   bar@2.0.0: {}\n",
        "   parent@1.0.0:\n",
        "     dependencies:\n",
        "-      bar: 1.0.0\n+      bar: 2.0.0\n",
    );
    assert!(matches!(pnpm_verdict(diff), Verdict::Blocked { .. }));
}

#[test]
fn pnpm_blocks_a_new_url_edge_without_a_dependency_header() {
    let diff = concat!(
        "@@ -30,3 +30,4 @@\n",
        "       aaa: 1.0.0\n",
        "       abc: 1.0.0\n",
        "       bar-prev: 1.0.0\n",
        "+      bar: https://codeload.github.com/org/repo/tar.gz/abc\n",
    );
    assert!(matches!(pnpm_verdict(diff), Verdict::Blocked { .. }));
}

#[test]
fn pnpm_blocks_an_unparsed_edge_added_before_its_removal_in_a_later_hunk() {
    let diff = concat!(
        "@@ -30,0 +31 @@\n+      bar: latest\n",
        "@@ -60 +60,0 @@\n-      bar: 1.0.0\n",
    );
    assert!(matches!(pnpm_verdict(diff), Verdict::Blocked { .. }));
}

#[test]
fn pnpm_rejects_unsafe_snapshot_edges_in_partial_hunks() {
    for hunk in [
        "@@ -30 +30 @@\n-      bar: 1.0.0\n+      bar: 2.0.0\n",
        "@@ -30 +30 @@\n-      bar: v1.0.0\n+      bar: v2.0.0\n",
        concat!(
            "@@ -30,2 +30,2 @@\n",
            "     optionalDependencies:\n",
            "-      '@org/bar': '1.0.0(peer@1.0.0)'\n",
            "+      \"@org/bar\": 2.0.0(peer@1.0.0)\n",
        ),
        "@@ -30,2 +30,2 @@\n     dependencies:\n-      bar: 1.0.0\n+      bar: 1.1.0-rc.1\n",
        "@@ -30,2 +30,2 @@\n     dependencies:\n-      bar: 1.0.0\n+      bar: latest\n",
        "@@ -30 +30,2 @@\n     dependencies:\n+      tarball: https://registry.npmjs.org/bar/-/bar-1.0.0.tgz\n",
        "@@ -30,0 +31 @@\n+      tarball: https://evil.example/bar-1.0.0.tgz\n",
        concat!(
            "@@ -12,2 +12,2 @@\n     peerDependencies:\n",
            "-      bar: ^1.0.0\n+      bar: ^2.0.0\n",
            "@@ -60 +60 @@\n-      bar: 1.0.0\n+      bar: 2.0.0\n",
        ),
        "@@ -30 +30 @@\n-      bar: other@1.0.0\n+      bar: other@2.0.0\n",
        "@@ -30 +30 @@\n-      bar: 1.0.0\n+      bar: other@2.0.0\n",
        "@@ -30 +30 @@\n-      bar: '@org/other@1.0.0(peer@1.0.0)'\n+      bar: '@org/other@2.0.0(peer@1.0.0)'\n",
        "@@ -30 +30 @@\n-      bar: 1.0.0\n+      bar: latest\n",
        "@@ -30 +30 @@\n-      bar: 1.0.0\n+      bar: https://codeload.github.com/org/repo/tar.gz/abc\n",
        "@@ -30 +30 @@\n-      bar: 1.0.0\n+      bar: \"2.0.0\" # comment\n",
        "@@ -30 +30 @@\n-      bar: \"1.0.0\" # comment\n+      bar: \"2.0.0\" # comment\n",
        "@@ -30 +30 @@\n-      react: '16.x || 17.x'\n+      react: '18'\n",
    ] {
        assert!(
            matches!(pnpm_verdict(hunk), Verdict::Blocked { .. }),
            "{hunk}"
        );
    }
}

proptest! {
    #[test]
    fn pnpm_snapshot_major_changes_are_blocked_without_headers(
        major in 0_u16..u16::MAX,
        minor in any::<u16>(),
        patch in any::<u16>(),
    ) {
        let next = major + 1;
        let hunk = format!(
            "@@ -30 +30 @@\n-      bar: {major}.{minor}.{patch}\n+      bar: '{next}.0.0(peer@1.0.0)'\n"
        );
        let verdict = pnpm_verdict(&hunk);
        prop_assert!(matches!(verdict, Verdict::Blocked { .. }), "unexpected {verdict:?}");
    }
}

#[test]
fn pnpm_metadata_and_dependency_block_keys_are_not_snapshot_versions() {
    let diff = concat!(
        "@@ -4,2 +4,5 @@\n",
        "   .:\n     dependencies:\n",
        "+      '@org/foo':\n+        specifier: ^1.2.3\n+        version: 1.2.3\n",
        "@@ -20,2 +23,2 @@\n",
        "     peerDependencies:\n-      bar: 1.0.0\n+      bar: 2.0.0\n",
        "@@ -50 +53 @@\n-      peer: ^1.0.0\n+      peer: ^2.0.0\n",
        "@@ -60 +63 @@\n-      node: '>=16'\n+      node: '>=18'\n",
        "@@ -70,0 +74 @@\n+      tarball: https://registry.npmjs.org/bar/-/bar-1.0.0.tgz\n",
        "@@ -80 +83,0 @@\n-      other: 1.0.0\n",
    );
    assert_eq!(
        pnpm_verdict(diff),
        Verdict::Eligible {
            kind: AutoMergeKind::Renovate
        }
    );
}

#[test]
fn pnpm_allows_compatible_snapshot_updates_and_new_edges_alongside_metadata() {
    let diff = concat!(
        "@@ -8,2 +8,2 @@\n",
        "       foo:\n",
        "-        specifier: ^1.2.3\n+        specifier: ^1.3.0\n",
        "@@ -20,2 +20,6 @@\n",
        " packages:\n   parent@1.0.0:\n",
        "+    deprecated: use another package\n",
        "+    engines: {node: '>=18'}\n",
        "+    peerDependencies:\n+      bar: ^2.0.0\n",
        "@@ -40,5 +44,6 @@\n",
        " snapshots:\n   parent@1.0.0:\n     dependencies:\n",
        "-      bar: 1.0.0\n+      bar: 1.1.0\n",
        "-      baz: 0.1.2\n+      baz: 0.1.3(peer@1.0.0)\n",
        "+      vfile: 6.0.3\n",
    );
    assert_eq!(
        pnpm_verdict(diff),
        Verdict::Eligible {
            kind: AutoMergeKind::Renovate
        }
    );
}

#[test]
fn paired_lockfile_attacks_stay_blocked_across_ecosystems() {
    assert_static_blocked(
        renovate_pull("chore(deps): update dependency ty to v0.0.115", 2),
        &[
            file("pyproject.toml", FileStatus::Modified),
            file("uv.lock", FileStatus::Modified),
        ],
        concat!(
            "diff --git a/pyproject.toml b/pyproject.toml\n",
            "--- a/pyproject.toml\n+++ b/pyproject.toml\n@@ -1,2 +1,2 @@\n",
            " [dependency-groups]\n-  \"ty==0.0.87\",\n+  \"ty==0.0.115\",\n",
            "diff --git a/uv.lock b/uv.lock\n",
            "--- a/uv.lock\n+++ b/uv.lock\n@@ -1,2 +1,2 @@\n",
            "-version = \"0.0.87\"\n",
            "-sdist = { url = \"https://files.pythonhosted.org/ty-0.0.87.tar.gz\" }\n",
            "+version = \"0.0.115\"\n",
            "+sdist = { url = \"https://evil.example/ty-0.0.115.tar.gz\" }\n",
        ),
    );

    let cargo_pull = renovate_pull("fix(deps): update rust crate toml_edit to v0.25.22", 2);
    let cargo_files = [
        file("Cargo.toml", FileStatus::Modified),
        file("Cargo.lock", FileStatus::Modified),
    ];
    for bad_lock in [
        concat!(
            "diff --git a/Cargo.toml b/Cargo.toml\n",
            "--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1,2 +1,2 @@\n",
            " [dependencies]\n-toml_edit = \"=0.25.21\"\n+toml_edit = \"=0.25.22\"\n",
            "diff --git a/Cargo.lock b/Cargo.lock\n",
            "--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,3 +1,7 @@\n",
            " [[package]]\n name = \"foo\"\n-version = \"1.2.0\"\n+version = \"2.0.0\"\n",
            "+\n+[[package]]\n+name = \"foo-macros\"\n+version = \"1.2.1\"\n",
        ),
        concat!(
            "diff --git a/Cargo.toml b/Cargo.toml\n",
            "--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1,2 +1,2 @@\n",
            " [dependencies]\n-toml_edit = \"=0.25.21\"\n+toml_edit = \"=0.25.22\"\n",
            "diff --git a/Cargo.lock b/Cargo.lock\n",
            "--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,6 +1,6 @@\n",
            " [[package]]\n name = \"bar\"\n-version = \"1.2.0\"\n+version = \"2.0.0\"\n",
            " [[package]]\n name = \"bar\"\n-version = \"3.0.0\"\n+version = \"3.0.1\"\n",
        ),
        concat!(
            "diff --git a/Cargo.toml b/Cargo.toml\n",
            "--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1,2 +1,2 @@\n",
            " [dependencies]\n-toml_edit = \"=0.25.21\"\n+toml_edit = \"=0.25.22\"\n",
            "diff --git a/Cargo.lock b/Cargo.lock\n",
            "--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,2 +1,2 @@\n",
            "-source = \"registry+https://github.com/rust-lang/crates.io-index\"\n",
            "+source = \"git+https://github.com/attacker/toml_edit\"\n",
        ),
    ] {
        assert_static_blocked(cargo_pull, &cargo_files, bad_lock);
    }
}

#[test]
fn pnpm_lockfile_attacks_stay_blocked() {
    let pnpm_pull = renovate_pull("chore(deps): update dependency foo to v1.3.0", 2);
    let pnpm_files = [
        file("package.json", FileStatus::Modified),
        file("pnpm-lock.yaml", FileStatus::Modified),
    ];
    for bad_pnpm in [
        concat!(
            "diff --git a/package.json b/package.json\n",
            "--- a/package.json\n+++ b/package.json\n@@ -1 +1 @@\n",
            "-  \"foo\": \"^1.2.3\"\n+  \"foo\": \"^1.3.0\"\n",
            "diff --git a/pnpm-lock.yaml b/pnpm-lock.yaml\n",
            "--- a/pnpm-lock.yaml\n+++ b/pnpm-lock.yaml\n@@ -1,3 +1,3 @@\n",
            "       bar:\n-        version: 1.0.0\n+        version: 2.0.0\n",
        ),
        concat!(
            "diff --git a/package.json b/package.json\n",
            "--- a/package.json\n+++ b/package.json\n@@ -1 +1 @@\n",
            "-  \"foo\": \"^1.2.3\"\n+  \"foo\": \"^1.3.0\"\n",
            "diff --git a/pnpm-lock.yaml b/pnpm-lock.yaml\n",
            "--- a/pnpm-lock.yaml\n+++ b/pnpm-lock.yaml\n@@ -1,2 +1,2 @@\n",
            " packages:\n-  bar@1.0.0:\n+  bar@2.0.0:\n",
        ),
        concat!(
            "diff --git a/package.json b/package.json\n",
            "--- a/package.json\n+++ b/package.json\n@@ -1 +1 @@\n",
            "-  \"foo\": \"^1.2.3\"\n+  \"foo\": \"^1.3.0\"\n",
            "diff --git a/pnpm-lock.yaml b/pnpm-lock.yaml\n",
            "--- a/pnpm-lock.yaml\n+++ b/pnpm-lock.yaml\n@@ -1,2 +1,2 @@\n",
            "   foo@1.3.0:\n",
            "+    resolution: {integrity: sha512-x, tarball: https://evil.example/foo-1.3.0.tgz}\n",
        ),
        concat!(
            "diff --git a/package.json b/package.json\n",
            "--- a/package.json\n+++ b/package.json\n@@ -1 +1 @@\n",
            "-  \"foo\": \"^1.2.3\"\n+  \"foo\": \"^1.3.0\"\n",
            "diff --git a/pnpm-lock.yaml b/pnpm-lock.yaml\n",
            "--- a/pnpm-lock.yaml\n+++ b/pnpm-lock.yaml\n@@ -1,2 +1,2 @@\n",
            "   foo@1.3.0:\n",
            "+    resolution: {commit: abc123, repo: https://github.com/attacker/x.git, type: git}\n",
        ),
        concat!(
            "diff --git a/package.json b/package.json\n",
            "--- a/package.json\n+++ b/package.json\n@@ -1 +1 @@\n",
            "-  \"foo\": \"^1.2.3\"\n+  \"foo\": \"^1.3.0\"\n",
            "diff --git a/pnpm-lock.yaml b/pnpm-lock.yaml\n",
            "--- a/pnpm-lock.yaml\n+++ b/pnpm-lock.yaml\n@@ -1,2 +1,2 @@\n",
            "   foo@1.3.0:\n",
            "+    resolution: {tarball: ./evil.tgz}\n",
        ),
        concat!(
            "diff --git a/package.json b/package.json\n",
            "--- a/package.json\n+++ b/package.json\n@@ -1 +1 @@\n",
            "-  \"foo\": \"^1.2.3\"\n+  \"foo\": \"^1.3.0\"\n",
            "diff --git a/pnpm-lock.yaml b/pnpm-lock.yaml\n",
            "--- a/pnpm-lock.yaml\n+++ b/pnpm-lock.yaml\n@@ -1,2 +1,2 @@\n",
            "   foo@1.3.0:\n",
            "+    resolution: {directory: ../evil, type: directory}\n",
        ),
    ] {
        assert_static_blocked(pnpm_pull, &pnpm_files, bad_pnpm);
    }
}

#[test]
fn non_semver_lockfile_versions_and_local_file_sources_fail_closed() {
    assert_static_blocked(
        renovate_pull("chore(deps): update dependency ty to v0.0.115", 2),
        &[
            file("pyproject.toml", FileStatus::Modified),
            file("uv.lock", FileStatus::Modified),
        ],
        concat!(
            "diff --git a/pyproject.toml b/pyproject.toml\n",
            "--- a/pyproject.toml\n+++ b/pyproject.toml\n@@ -1,2 +1,2 @@\n",
            " [dependency-groups]\n-  \"ty==0.0.87\",\n+  \"ty==0.0.115\",\n",
            "diff --git a/uv.lock b/uv.lock\n",
            "--- a/uv.lock\n+++ b/uv.lock\n@@ -1,3 +1,3 @@\n",
            " [[package]]\n name = \"packaging\"\n-version = \"24.2\"\n+version = \"25.0\"\n",
        ),
    );

    assert_static_blocked(
        renovate_pull("chore(deps): update dependency foo to v1.3.0", 2),
        &[
            file("package.json", FileStatus::Modified),
            file("package-lock.json", FileStatus::Modified),
        ],
        concat!(
            "diff --git a/package.json b/package.json\n",
            "--- a/package.json\n+++ b/package.json\n@@ -1 +1 @@\n",
            "-  \"foo\": \"1.2.3\"\n+  \"foo\": \"1.3.0\"\n",
            "diff --git a/package-lock.json b/package-lock.json\n",
            "--- a/package-lock.json\n+++ b/package-lock.json\n@@ -1 +1 @@\n",
            "-      \"resolved\": \"https://registry.npmjs.org/bar/-/bar-1.0.0.tgz\",\n",
            "+      \"resolved\": \"file:../bar.tgz\",\n",
        ),
    );
}

#[test]
fn a_lockfile_needs_a_verified_bump_in_its_own_scope_and_ecosystem() {
    let bump = concat!(
        "diff --git a/web/package.json b/web/package.json\n",
        "+++ b/web/package.json\n@@ -1 +1 @@\n",
        "-\"foo\": \"1.2.3\"\n+\"foo\": \"1.2.4\"\n",
    );
    let manifest = || file("web/package.json", FileStatus::Modified);
    let other_ecosystem = concat!(
        "diff --git a/Cargo.lock b/Cargo.lock\n",
        "+++ b/Cargo.lock\n@@ -1,3 +1,3 @@\n",
        " [[package]]\n name = \"foo\"\n-version = \"1.2.3\"\n+version = \"1.2.4\"\n",
    );
    assert_static_blocked(
        renovate_pull("fix(deps): update foo", 2),
        &[manifest(), file("Cargo.lock", FileStatus::Modified)],
        &format!("{bump}{other_ecosystem}"),
    );

    let unrelated = concat!(
        "diff --git a/app/package.json b/app/package.json\n",
        "old mode 100644\nnew mode 100755\n",
        "diff --git a/app/package-lock.json b/app/package-lock.json\n",
        "+++ b/app/package-lock.json\n@@ -1 +1 @@\n",
        "-\"integrity\": \"sha512-old\"\n+\"integrity\": \"sha512-new\"\n",
    );
    assert_static_blocked(
        renovate_pull("fix(deps): update foo", 3),
        &[
            manifest(),
            file("app/package.json", FileStatus::Modified),
            file("app/package-lock.json", FileStatus::Modified),
        ],
        &format!("{bump}{unrelated}"),
    );
}
