use std::collections::BTreeMap;

use super::*;
use crate::automerge::CargoManifestPair;

fn renovate_pull(title: &str, changed_files: u64) -> PullRequestFacts<'_> {
    let mut pull = facts(title, "");
    pull.author_login = Some("renovate[bot]");
    pull.author_type = Some("Bot");
    pull.changed_files = changed_files;
    pull
}

fn reusable_dep_review_checks() -> [CheckRun<'static>; 2] {
    [
        CheckRun {
            app_id: Some(15_368),
            name: "all-green",
            status: "completed",
            conclusion: Some("success"),
        },
        CheckRun {
            app_id: Some(15_368),
            name: "dependency-review / Review dependencies",
            status: "completed",
            conclusion: Some("success"),
        },
    ]
}

fn assert_static_blocked(pull: PullRequestFacts<'_>, files: &[PrFile], diff: &str) {
    let policy = allowed_policy();
    let req = required("all-green");
    assert!(matches!(
        evaluate_static(&input(&policy, pull, files, diff, &[], &[], &req)),
        Verdict::Blocked { .. }
    ));
}

#[test]
fn renovate_pyproject_and_uv_lock_patch_bump_is_eligible_with_reusable_dependency_review() {
    let policy = allowed_policy();
    let pull = renovate_pull("chore(deps): update dependency ty to v0.0.115", 2);
    let files = [
        file("pyproject.toml", FileStatus::Modified),
        file("uv.lock", FileStatus::Modified),
    ];
    let diff = concat!(
        "diff --git a/pyproject.toml b/pyproject.toml\n",
        "--- a/pyproject.toml\n+++ b/pyproject.toml\n@@ -157,1 +157,1 @@\n",
        "-  \"ty==0.0.87\",\n+  \"ty==0.0.115\",\n",
        "diff --git a/uv.lock b/uv.lock\n",
        "--- a/uv.lock\n+++ b/uv.lock\n@@ -449,2 +449,2 @@\n",
        "-version = \"0.0.87\"\n",
        "-sdist = { url = \"https://files.pythonhosted.org/packages/aa/ty-0.0.87.tar.gz\", hash = \"sha256:aaa\" }\n",
        "+version = \"0.0.115\"\n",
        "+sdist = { url = \"https://files.pythonhosted.org/packages/bb/ty-0.0.115.tar.gz\", hash = \"sha256:bbb\" }\n",
    );
    let checks = reusable_dep_review_checks();
    let req = required("all-green");
    assert_eq!(
        evaluate(&input(&policy, pull, &files, diff, &checks, &[], &req)),
        Verdict::Eligible {
            kind: AutoMergeKind::Renovate
        }
    );
}

#[test]
fn renovate_cargo_deep_dependencies_needs_verified_table_and_blocks_non_dep_tables() {
    let policy = allowed_policy();
    let pull = renovate_pull("fix(deps): update rust crate toml_edit to v0.25.22", 2);
    let files = [
        file("packages/app/Cargo.toml", FileStatus::Modified),
        file("Cargo.lock", FileStatus::Modified),
    ];
    let diff = concat!(
        "diff --git a/packages/app/Cargo.toml b/packages/app/Cargo.toml\n",
        "--- a/packages/app/Cargo.toml\n+++ b/packages/app/Cargo.toml\n@@ -9,2 +9,2 @@\n",
        "-toml_edit = \"=0.25.21\"\n",
        "-clap = { version = \"=4.6.10\", features = [\"derive\"] }\n",
        "+toml_edit = \"=0.25.22\"\n",
        "+clap = { version = \"=4.7.0\", features = [\"derive\"] }\n",
        "diff --git a/Cargo.lock b/Cargo.lock\n",
        "--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,2 +1,2 @@\n",
        "-version = \"0.25.21+spec-1.1.0\"\n-checksum = \"aaaa\"\n",
        "+version = \"0.25.22+spec-1.1.0\"\n+checksum = \"bbbb\"\n",
    );
    let checks = reusable_dep_review_checks();
    let req = required("all-green");

    // Without Cargo.toml contents or a visible table header, section verification fails closed.
    assert_static_blocked(pull, &files, diff);

    let dep_base = concat!(
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n",
        "[dependencies]\na = \"=1.0.0\"\nb = \"=1.0.0\"\nc = \"=1.0.0\"\n",
        "toml_edit = \"=0.25.21\"\n",
        "clap = { version = \"=4.6.10\", features = [\"derive\"] }\n",
    );
    let dep_head = dep_base
        .replace("=0.25.21", "=0.25.22")
        .replace("=4.6.10", "=4.7.0");
    let manifests = BTreeMap::from([(
        "packages/app/Cargo.toml".to_owned(),
        CargoManifestPair {
            base: dep_base.to_owned(),
            head: dep_head,
        },
    )]);
    let mut eval = input(&policy, pull, &files, diff, &checks, &[], &req);
    eval.cargo_manifests = &manifests;
    assert_eq!(
        evaluate(&eval),
        Verdict::Eligible {
            kind: AutoMergeKind::Renovate
        }
    );

    // Same diff lines under [build-dependencies] stay blocked even far below the header.
    let build_base = dep_base.replace("[dependencies]", "[build-dependencies]");
    let build_head = build_base
        .replace("=0.25.21", "=0.25.22")
        .replace("=4.6.10", "=4.7.0");
    let build_manifests = BTreeMap::from([(
        "packages/app/Cargo.toml".to_owned(),
        CargoManifestPair {
            base: build_base,
            head: build_head,
        },
    )]);
    eval.cargo_manifests = &build_manifests;
    assert!(matches!(evaluate_static(&eval), Verdict::Blocked { .. }));
}

#[test]
fn renovate_npm_pnpm_and_go_manifest_lockfile_pairs_are_eligible() {
    let policy = allowed_policy();
    let checks = reusable_dep_review_checks();
    let req = required("all-green");

    let npm_pull = renovate_pull("chore(deps): update dependency foo to v1.3.0", 2);
    let npm_files = [
        file("package.json", FileStatus::Modified),
        file("package-lock.json", FileStatus::Modified),
    ];
    let npm_diff = concat!(
        "diff --git a/package.json b/package.json\n",
        "--- a/package.json\n+++ b/package.json\n@@ -1 +1 @@\n",
        "-  \"foo\": \"1.2.3\"\n+  \"foo\": \"1.3.0\"\n",
        "diff --git a/package-lock.json b/package-lock.json\n",
        "--- a/package-lock.json\n+++ b/package-lock.json\n@@ -1,2 +1,2 @@\n",
        "-      \"resolved\": \"https://registry.npmjs.org/foo/-/foo-1.2.3.tgz\",\n",
        "-      \"integrity\": \"sha512-old\"\n",
        "+      \"resolved\": \"https://registry.npmjs.org/foo/-/foo-1.3.0.tgz\",\n",
        "+      \"integrity\": \"sha512-new\"\n",
    );
    assert_eq!(
        evaluate(&input(
            &policy,
            npm_pull,
            &npm_files,
            npm_diff,
            &checks,
            &[],
            &req
        )),
        Verdict::Eligible {
            kind: AutoMergeKind::Renovate
        }
    );

    let pnpm_files = [
        file("package.json", FileStatus::Modified),
        file("pnpm-lock.yaml", FileStatus::Modified),
    ];
    let pnpm_diff = concat!(
        "diff --git a/package.json b/package.json\n",
        "--- a/package.json\n+++ b/package.json\n@@ -1 +1 @@\n",
        "-  \"foo\": \"^1.2.3\"\n+  \"foo\": \"^1.3.0\"\n",
        "diff --git a/pnpm-lock.yaml b/pnpm-lock.yaml\n",
        "--- a/pnpm-lock.yaml\n+++ b/pnpm-lock.yaml\n@@ -1,6 +1,6 @@\n",
        "       foo:\n",
        "-        version: 1.2.3(react@18.0.0)\n+        version: 1.3.0(react@18.0.0)\n",
        " packages:\n",
        "-  foo@1.2.3:\n+  foo@1.3.0:\n",
    );
    assert_eq!(
        evaluate(&input(
            &policy,
            npm_pull,
            &pnpm_files,
            pnpm_diff,
            &checks,
            &[],
            &req
        )),
        Verdict::Eligible {
            kind: AutoMergeKind::Renovate
        }
    );

    let go_pull = renovate_pull("fix(deps): update module example.com/mod to v1.2.4", 2);
    let go_files = [
        file("go.mod", FileStatus::Modified),
        file("go.sum", FileStatus::Modified),
    ];
    let go_diff = concat!(
        "diff --git a/go.mod b/go.mod\n",
        "--- a/go.mod\n+++ b/go.mod\n@@ -1 +1 @@\n",
        "-\texample.com/mod v1.2.3 // indirect\n",
        "+\texample.com/mod v1.2.4 // indirect\n",
        "diff --git a/go.sum b/go.sum\n",
        "--- a/go.sum\n+++ b/go.sum\n@@ -1,2 +1,2 @@\n",
        "-example.com/mod v1.2.3 h1:old=\n-example.com/mod v1.2.3/go.mod h1:oldm=\n",
        "+example.com/mod v1.2.4 h1:new=\n+example.com/mod v1.2.4/go.mod h1:newm=\n",
    );
    assert_eq!(
        evaluate(&input(
            &policy,
            go_pull,
            &go_files,
            go_diff,
            &checks,
            &[],
            &req
        )),
        Verdict::Eligible {
            kind: AutoMergeKind::Renovate
        }
    );
}

#[test]
fn non_renovate_unscoped_fix_zero_minor_and_manifest_smuggling_stay_blocked() {
    let cargo_files = [file("Cargo.toml", FileStatus::Modified)];
    let cargo_diff = concat!(
        "diff --git a/Cargo.toml b/Cargo.toml\n",
        "--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1,2 +1,2 @@\n",
        " [dependencies]\n-toml_edit = \"=0.25.21\"\n+toml_edit = \"=0.25.22\"\n",
    );
    assert_static_blocked(
        facts("fix(deps): update rust crate toml_edit to v0.25.22", ""),
        &cargo_files,
        cargo_diff,
    );
    assert_static_blocked(
        renovate_pull("fix: update rust crate toml_edit to v0.25.22", 1),
        &cargo_files,
        cargo_diff,
    );
    assert_static_blocked(
        renovate_pull(
            "chore(deps): update dependency @openai/codex to v0.179.0",
            2,
        ),
        &[
            file("package.json", FileStatus::Modified),
            file("package-lock.json", FileStatus::Modified),
        ],
        concat!(
            "diff --git a/package.json b/package.json\n",
            "--- a/package.json\n+++ b/package.json\n@@ -1 +1 @@\n",
            "-  \"@openai/codex\": \"0.177.4\"\n+  \"@openai/codex\": \"0.179.0\"\n",
            "diff --git a/package-lock.json b/package-lock.json\n",
            "--- a/package-lock.json\n+++ b/package-lock.json\n@@ -1 +1 @@\n",
            "-  \"version\": \"0.177.4\"\n+  \"version\": \"0.179.0\"\n",
        ),
    );

    let cargo_pull = renovate_pull("fix(deps): update rust crate clap", 1);
    for bad_diff in [
        concat!(
            "diff --git a/Cargo.toml b/Cargo.toml\n",
            "--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1,2 +1,2 @@\n",
            " [dependencies]\n",
            "-clap = { version = \"=4.6.10\", features = [\"derive\"] }\n",
            "+clap = { version = \"=4.6.11\", features = [\"derive\", \"evil\"] }\n",
        ),
        concat!(
            "diff --git a/Cargo.toml b/Cargo.toml\n",
            "--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1,2 +1,2 @@\n",
            " [dependencies]\n-rust-version = \"1.85.0\"\n+rust-version = \"1.86.0\"\n",
        ),
        concat!(
            "diff --git a/Cargo.toml b/Cargo.toml\n",
            "--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1,2 +1,2 @@\n",
            " [dependencies]\n-package.version = \"1.0.0\"\n+package.version = \"1.1.0\"\n",
        ),
        concat!(
            "diff --git a/Cargo.toml b/Cargo.toml\n",
            "--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1,2 +1,2 @@\n",
            " [dependencies]\n-toml_edit = \"=0.25.21\"\n+toml_edit = \"^0.25.22\"\n",
        ),
    ] {
        assert_static_blocked(cargo_pull, &cargo_files, bad_diff);
    }

    assert_static_blocked(
        renovate_pull("chore(deps): update dependency ty to v0.0.115", 1),
        &[file("pyproject.toml", FileStatus::Modified)],
        concat!(
            "diff --git a/pyproject.toml b/pyproject.toml\n",
            "--- a/pyproject.toml\n+++ b/pyproject.toml\n@@ -1 +1 @@\n",
            "-  \"ty==0.0.87\",\n+  \"ty @ https://evil.example/ty-0.0.115.whl\",\n",
        ),
    );
}

#[test]
fn unpaired_lockfiles_mismatched_dirs_and_gateway_crates_stay_blocked() {
    assert_static_blocked(
        renovate_pull("chore(deps): lock file maintenance", 1),
        &[file("uv.lock", FileStatus::Modified)],
        concat!(
            "diff --git a/uv.lock b/uv.lock\n",
            "--- a/uv.lock\n+++ b/uv.lock\n@@ -1 +1 @@\n",
            "-version = \"1.0.0\"\n+version = \"1.0.1\"\n",
        ),
    );
    assert_static_blocked(
        renovate_pull("fix(deps): update rust crate toml_edit to v0.25.22", 2),
        &[
            file("b/Cargo.toml", FileStatus::Modified),
            file("a/Cargo.lock", FileStatus::Modified),
        ],
        concat!(
            "diff --git a/b/Cargo.toml b/b/Cargo.toml\n",
            "--- a/b/Cargo.toml\n+++ b/b/Cargo.toml\n@@ -1,2 +1,2 @@\n",
            " [dependencies]\n-toml_edit = \"=0.25.21\"\n+toml_edit = \"=0.25.22\"\n",
            "diff --git a/a/Cargo.lock b/a/Cargo.lock\n",
            "--- a/a/Cargo.lock\n+++ b/a/Cargo.lock\n@@ -1 +1 @@\n",
            "-checksum = \"aaaa\"\n+checksum = \"bbbb\"\n",
        ),
    );
    assert_static_blocked(
        renovate_pull("fix(deps): update rust crate toml_edit to v0.25.22", 1),
        &[file("crates/app/Cargo.toml", FileStatus::Modified)],
        concat!(
            "diff --git a/crates/app/Cargo.toml b/crates/app/Cargo.toml\n",
            "--- a/crates/app/Cargo.toml\n+++ b/crates/app/Cargo.toml\n@@ -1,2 +1,2 @@\n",
            " [dependencies]\n-toml_edit = \"=0.25.21\"\n+toml_edit = \"=0.25.22\"\n",
        ),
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
            "--- a/pyproject.toml\n+++ b/pyproject.toml\n@@ -1 +1 @@\n",
            "-  \"ty==0.0.87\",\n+  \"ty==0.0.115\",\n",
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
        // Unrelated major bump masked by a neighbouring added crate in the same hunk.
        concat!(
            "diff --git a/Cargo.toml b/Cargo.toml\n",
            "--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1,2 +1,2 @@\n",
            " [dependencies]\n-toml_edit = \"=0.25.21\"\n+toml_edit = \"=0.25.22\"\n",
            "diff --git a/Cargo.lock b/Cargo.lock\n",
            "--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,3 +1,7 @@\n",
            " [[package]]\n name = \"foo\"\n-version = \"1.2.0\"\n+version = \"2.0.0\"\n",
            "+\n+[[package]]\n+name = \"foo-macros\"\n+version = \"1.2.1\"\n",
        ),
        // Duplicate crate names: a later patch bump cannot hide an earlier major bump.
        concat!(
            "diff --git a/Cargo.toml b/Cargo.toml\n",
            "--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1,2 +1,2 @@\n",
            " [dependencies]\n-toml_edit = \"=0.25.21\"\n+toml_edit = \"=0.25.22\"\n",
            "diff --git a/Cargo.lock b/Cargo.lock\n",
            "--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,6 +1,6 @@\n",
            " [[package]]\n name = \"bar\"\n-version = \"1.2.0\"\n+version = \"2.0.0\"\n",
            " [[package]]\n name = \"bar\"\n-version = \"3.0.0\"\n+version = \"3.0.1\"\n",
        ),
        // Git source smuggling in Cargo.lock.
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

    // Unrelated major bump in pnpm-lock.yaml (importers version: and packages key).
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
    ] {
        assert_static_blocked(pnpm_pull, &pnpm_files, bad_pnpm);
    }
}

#[test]
fn reusable_dependency_review_pending_and_failure_are_honored() {
    let policy = allowed_policy();
    let checks = reusable_dep_review_checks();
    let req = required("all-green");
    let py_pull = renovate_pull("chore(deps): update dependency ty to v0.0.115", 1);
    let py_files = [file("pyproject.toml", FileStatus::Modified)];
    let py_diff = concat!(
        "diff --git a/pyproject.toml b/pyproject.toml\n",
        "--- a/pyproject.toml\n+++ b/pyproject.toml\n@@ -1 +1 @@\n",
        "-  \"ty==0.0.87\",\n+  \"ty==0.0.115\",\n",
    );
    let pending_checks = [
        checks[0],
        CheckRun {
            status: "in_progress",
            conclusion: None,
            ..checks[1]
        },
    ];
    assert!(matches!(
        evaluate(&input(
            &policy,
            py_pull,
            &py_files,
            py_diff,
            &pending_checks,
            &[],
            &req
        )),
        Verdict::Pending {
            state: PendingState::ChecksRunning,
            ..
        }
    ));
    let failed_checks = [
        checks[0],
        CheckRun {
            conclusion: Some("failure"),
            ..checks[1]
        },
    ];
    assert!(matches!(
        evaluate(&input(
            &policy,
            py_pull,
            &py_files,
            py_diff,
            &failed_checks,
            &[],
            &req
        )),
        Verdict::Blocked { .. }
    ));
}
