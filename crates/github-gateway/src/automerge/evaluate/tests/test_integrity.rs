use super::*;

fn success_checks() -> [CheckRun<'static>; 1] {
    [CheckRun {
        name: "ci",
        status: "completed",
        conclusion: Some("success"),
    }]
}

fn evaluate_simple(title: &str, files: &[PrFile], diff: &str) -> Verdict {
    let policy = allowed_policy();
    let checks = success_checks();
    let required = required("ci");
    let eval = input(
        &policy,
        facts(title, ""),
        files,
        diff,
        &checks,
        &[],
        &required,
    );
    evaluate(&eval)
}

fn renamed_file(path: &str, previous: &str) -> PrFile {
    let mut renamed = file(path, FileStatus::Renamed);
    renamed.previous_path =
        Some(NonEmptyText::try_from(previous.to_owned()).unwrap_or_else(|_| panic!("prev")));
    renamed
}

fn blocked_reasons(title: &str, files: &[PrFile]) -> Vec<AutoMergeReason> {
    match evaluate_simple(title, files, "") {
        Verdict::Blocked { reasons } => reasons,
        Verdict::Pending { .. } | Verdict::Eligible { .. } => panic!("expected blocked"),
    }
}

fn assert_test_integrity_block(title: &str, files: &[PrFile], path: &str) {
    let reasons = blocked_reasons(title, files);
    assert!(
        reasons.iter().any(|reason| {
            reason.category == AutoMergeCategory::TestIntegrity
                && reason.detail.as_str().contains(path)
        }),
        "{reasons:?}"
    );
}

fn assert_behavior_block(title: &str, files: &[PrFile], path: &str) {
    let reasons = blocked_reasons(title, files);
    assert!(
        reasons.iter().any(|reason| {
            reason.category == AutoMergeCategory::Behavior && reason.detail.as_str().contains(path)
        }),
        "{reasons:?}"
    );
}

#[test]
fn refactor_changing_only_implementation_is_eligible() {
    let files = [file("src/lib.rs", FileStatus::Modified)];
    assert_eq!(
        evaluate_simple("refactor: tidy", &files, ""),
        Verdict::Eligible {
            kind: AutoMergeKind::Refactor
        }
    );
}

#[test]
fn refactor_adding_test_file_is_blocked_by_test_integrity() {
    let files = [file("tests/new_test.rs", FileStatus::Added)];
    assert_test_integrity_block("refactor: add helper", &files, "tests/new_test.rs");
}

#[test]
fn refactor_modifying_test_file_is_blocked_by_test_integrity() {
    let files = [file("tests/a_test.rs", FileStatus::Modified)];
    assert_test_integrity_block("refactor: tidy tests", &files, "tests/a_test.rs");
}

#[test]
fn refactor_renaming_test_file_is_blocked_by_test_integrity() {
    let from_test = [renamed_file("src/lib.rs", "tests/old_test.rs")];
    assert_test_integrity_block("refactor: rename test", &from_test, "tests/old_test.rs");
    let to_test = [renamed_file("tests/new_test.rs", "src/lib.rs")];
    assert_test_integrity_block("refactor: rename test", &to_test, "tests/new_test.rs");
}

#[test]
fn refactor_removing_test_file_is_blocked_by_test_integrity() {
    let files = [file("tests/old_test.rs", FileStatus::Removed)];
    assert_test_integrity_block("refactor: remove test", &files, "tests/old_test.rs");
}

#[test]
fn test_adding_new_test_file_is_eligible() {
    let files = [file("tests/new_test.rs", FileStatus::Added)];
    assert_eq!(
        evaluate_simple("test: add coverage", &files, ""),
        Verdict::Eligible {
            kind: AutoMergeKind::Test
        }
    );
}

#[test]
fn test_adding_lines_to_existing_test_file_is_eligible() {
    let mut modified = file("tests/a_test.rs", FileStatus::Modified);
    modified.additions = 3;
    let files = [modified];
    assert_eq!(
        evaluate_simple("test: add cases", &files, ""),
        Verdict::Eligible {
            kind: AutoMergeKind::Test
        }
    );
}

#[test]
fn test_removing_lines_from_existing_test_file_is_blocked_by_test_integrity() {
    let mut modified = file("tests/a_test.rs", FileStatus::Modified);
    modified.additions = 1;
    modified.deletions = 1;
    let files = [modified];
    assert_test_integrity_block("test: adjust cases", &files, "tests/a_test.rs");
}

#[test]
fn test_removing_test_file_is_blocked_by_test_integrity() {
    let files = [file("tests/a_test.rs", FileStatus::Removed)];
    assert_test_integrity_block("test: remove obsolete test", &files, "tests/a_test.rs");
}

#[test]
fn test_renaming_test_file_is_blocked_by_test_integrity() {
    let files = [renamed_file("tests/new_test.rs", "tests/a_test.rs")];
    assert_test_integrity_block("test: rename test file", &files, "tests/new_test.rs");
}

#[test]
fn test_adding_or_modifying_conftest_is_blocked_as_behavior() {
    let added = [file("tests/conftest.py", FileStatus::Added)];
    assert_behavior_block("test: add fixture", &added, "tests/conftest.py");
    let modified = [file("tests/conftest.py", FileStatus::Modified)];
    assert_behavior_block("test: update fixture", &modified, "tests/conftest.py");
}
