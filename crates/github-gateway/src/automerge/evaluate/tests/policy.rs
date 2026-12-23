use super::*;

fn success_checks() -> [CheckRun<'static>; 1] {
    [CheckRun {
        app_id: None,
        name: "ci",
        status: "completed",
        conclusion: Some("success"),
    }]
}

fn assert_docs_only_blocks(title: &str, path: &str) {
    let policy = loaded_policy(DOCS_ONLY_POLICY);
    let checks = success_checks();
    let required = required("ci");
    let files = [file(path, FileStatus::Modified)];
    let eval = input(
        &policy,
        facts(title, ""),
        &files,
        "",
        &checks,
        &[],
        &required,
    );
    let reason = only_block(evaluate(&eval));
    let (kind, _) = title.split_once(':').unwrap();
    assert_eq!(reason.category, AutoMergeCategory::Eligibility);
    assert!(
        reason.detail.as_str().contains(&format!("{kind}:")),
        "{reason:?}"
    );
    assert!(reason.detail.as_str().contains("not allowed"), "{reason:?}");
}

#[test]
fn docs_only_repository_blocks_refactor_and_test_prs() {
    assert_docs_only_blocks("refactor: tidy", "src/lib.rs");
    assert_docs_only_blocks("test: add", "tests/a.rs");
}

#[test]
fn repository_without_renovate_blocks_renovate_updates() {
    let policy = loaded_policy(r#"{"enabled":true,"allowed_pr_types":["docs","test","refactor"]}"#);
    let mut pull = facts("chore(deps): update dependency foo to v1.2.3", "");
    pull.author_login = Some("renovate[bot]");
    pull.author_type = Some("Bot");
    let files = [file("package.json", FileStatus::Modified)];
    let checks = success_checks();
    let required = required("ci");
    let diff = concat!(
        "diff --git a/package.json b/package.json\n",
        "--- a/package.json\n",
        "+++ b/package.json\n",
        "@@ -1 +1 @@\n",
        "-\"foo\": \"1.2.2\"\n",
        "+\"foo\": \"1.2.3\"\n",
    );
    let eval = input(&policy, pull, &files, diff, &checks, &[], &required);
    assert!(matches!(evaluate(&eval), Verdict::Blocked { .. }));
}

#[test]
fn overlapping_labels_block_even_when_required() {
    let policy = loaded_policy(
        r#"{"enabled":true,"allowed_pr_types":["docs"],"required_labels":["ship"],"blocked_labels":["SHIP"]}"#,
    );
    let checks = success_checks();
    let required = required("ci");
    let files = [file("docs/a.md", FileStatus::Modified)];
    let mut eval = input(
        &policy,
        facts("docs: edit", ""),
        &files,
        "",
        &checks,
        &[],
        &required,
    );
    let labels = ["ship".to_owned()];
    eval.labels = &labels;
    assert!(matches!(evaluate(&eval), Verdict::Blocked { .. }));
}

#[test]
fn docs_use_fixed_stricter_limits_than_other_kinds() {
    let policy = allowed_policy();
    let checks = success_checks();
    let required = required("ci");
    let mut over_docs = file("docs/a.md", FileStatus::Modified);
    over_docs.additions = 101;
    let files = [over_docs];
    let docs = input(
        &policy,
        facts("docs: edit", ""),
        &files,
        "",
        &checks,
        &[],
        &required,
    );
    let reasons = match evaluate(&docs) {
        Verdict::Blocked { reasons } => reasons,
        Verdict::Pending { .. } | Verdict::Eligible { .. } => {
            panic!("expected docs size limit to block")
        }
    };
    assert!(
        reasons
            .iter()
            .any(|reason| reason.category == AutoMergeCategory::TestIntegrity
                && reason.detail.as_str().contains("100"))
    );

    let mut over_refactor = file("src/lib.rs", FileStatus::Modified);
    over_refactor.additions = 101;
    let files = [over_refactor];
    let refactor = input(
        &policy,
        facts("refactor: tidy", ""),
        &files,
        "",
        &checks,
        &[],
        &required,
    );
    assert_eq!(
        evaluate(&refactor),
        Verdict::Eligible {
            kind: AutoMergeKind::Refactor
        }
    );

    let removed = [file("docs/old.md", FileStatus::Removed)];
    let docs_delete = input(
        &policy,
        facts("docs: remove", ""),
        &removed,
        "",
        &checks,
        &[],
        &required,
    );
    assert!(matches!(evaluate(&docs_delete), Verdict::Blocked { .. }));
}

#[test]
fn a_chore_from_an_unrelated_author_and_a_retitled_renovate_are_blocked() {
    let policy = allowed_policy();
    let checks = success_checks();
    let required = required("ci");
    let files = [file("docs/a.md", FileStatus::Modified)];
    let mut pull = facts("docs: tidy", "");
    pull.author_login = Some("renovate[bot]");
    pull.author_type = Some("Bot");
    for pr in [pull, facts("chore: tidy", "")] {
        assert!(matches!(
            evaluate(&input(&policy, pr, &files, "", &checks, &[], &required)),
            Verdict::Blocked { .. }
        ));
    }
}

#[test]
fn closed_draft_and_unchanged_heads_each_block_an_otherwise_eligible_pull() {
    let policy = allowed_policy();
    let req = required("ci");
    let files = [file("docs/a.md", FileStatus::Modified)];
    let open = facts("docs: edit", "");
    for pull in [
        PullRequestFacts {
            state: "closed",
            ..open
        },
        PullRequestFacts {
            draft: true,
            ..open
        },
        PullRequestFacts {
            head_sha: open.base_sha,
            ..open
        },
    ] {
        let eval = input(&policy, pull, &files, "", &[], &[], &req);
        let reason = only_block(evaluate_static(&eval));
        assert_eq!(reason.category, AutoMergeCategory::Eligibility, "{pull:?}");
    }
}

#[test]
fn path_reasons_identify_the_floor_and_replace_control_and_bidi_characters() {
    let policy = allowed_policy();
    let req = required("ci");
    let pull = facts("refactor: tidy", "");
    for (path, category, label, displayed) in [
        (
            "src/é\n\u{202e}a.rs",
            AutoMergeCategory::Permission,
            "A",
            "src/é??a.rs",
        ),
        ("AGENTS.md", AutoMergeCategory::Behavior, "B", "AGENTS.md"),
        (
            "Cargo.toml",
            AutoMergeCategory::Dependency,
            "C",
            "Cargo.toml",
        ),
    ] {
        let files = [file(path, FileStatus::Modified)];
        let eval = input(&policy, pull, &files, "", &[], &[], &req);
        let reason = only_block(evaluate_static(&eval));
        assert_eq!(reason.category, category);
        assert!(reason.detail.as_str().contains(displayed), "{reason:?}");
        assert!(
            reason
                .detail
                .as_str()
                .contains(&format!("category {label}")),
            "{reason:?}"
        );
    }
}

#[test]
fn extra_blocks_do_not_reclassify_an_ordinary_dependency_change() {
    let policy = loaded_policy(
        r#"{"enabled":true,"allowed_pr_types":["refactor"],"blocked_paths":["package.json"]}"#,
    );
    let files = [file("package.json", FileStatus::Modified)];
    let req = required("ci");
    let eval = input(
        &policy,
        facts("refactor: tidy", ""),
        &files,
        "",
        &[],
        &[],
        &req,
    );
    let reason = only_block(evaluate_static(&eval));
    assert_eq!(reason.category, AutoMergeCategory::Dependency);
}
