use super::*;

fn success_checks() -> [CheckRun<'static>; 1] {
    [CheckRun {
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
    let reasons = match evaluate(&eval) {
        Verdict::Blocked { reasons } => reasons,
        Verdict::Pending { .. } | Verdict::Eligible { .. } => {
            panic!("expected {title} to be blocked by repository allow list")
        }
    };
    assert!(
        reasons
            .iter()
            .any(|reason| reason.detail.as_str().contains("not allowed")),
        "{title}: {reasons:?}"
    );
}

#[test]
fn docs_only_repository_blocks_refactor_and_test_prs() {
    assert_docs_only_blocks("refactor: tidy", "src/lib.rs");
    assert_docs_only_blocks("test: add", "tests/a.rs");
}

#[test]
fn repository_without_renovate_blocks_renovate_updates() {
    let policy = loaded_policy(
        r#"{"schema":"agent-platform/auto-merge-policy/v1","allow":["docs","test","refactor"]}"#,
    );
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
fn gateway_allow_intersects_repository_allow() {
    let policy = allowed_policy();
    let files = [file("tests/a.rs", FileStatus::Modified)];
    let checks = success_checks();
    let required = required("ci");
    let mut eval = input(
        &policy,
        facts("test: add", ""),
        &files,
        "",
        &checks,
        &[],
        &required,
    );
    eval.gateway_allow = &[AutoMergeKind::Docs];
    let reasons = match evaluate(&eval) {
        Verdict::Blocked { reasons } => reasons,
        Verdict::Pending { .. } | Verdict::Eligible { .. } => {
            panic!("expected Gateway allow intersection to block test:")
        }
    };
    assert!(
        reasons
            .iter()
            .any(|reason| reason.detail.as_str().contains("not allowed"))
    );
}

#[test]
fn empty_allow_policy_fails_closed_as_invalid() {
    let empty = br#"{"schema":"agent-platform/auto-merge-policy/v1","allow":[]}"#;
    let error = Policy::parse_json(empty).unwrap_err().to_string();
    let policy = PolicyLoad::Invalid(error);
    let files = [file("docs/a.md", FileStatus::Modified)];
    let checks = success_checks();
    let required = required("ci");
    let eval = input(
        &policy,
        facts("docs: edit", ""),
        &files,
        "",
        &checks,
        &[],
        &required,
    );
    let reasons = match evaluate(&eval) {
        Verdict::Blocked { reasons } => reasons,
        Verdict::Pending { .. } | Verdict::Eligible { .. } => panic!("expected invalid policy"),
    };
    assert!(reasons[0].detail.as_str().contains("empty"), "{reasons:?}");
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
