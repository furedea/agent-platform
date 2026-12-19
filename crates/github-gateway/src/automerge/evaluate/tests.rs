use super::*;
use crate::automerge::policy::Policy;
use github_gateway_protocol::{FileStatus, NonEmptyText};

fn loaded_policy(json: &str) -> PolicyLoad {
    PolicyLoad::Loaded(Policy::parse_json(json.as_bytes()).unwrap_or_else(|_| panic!("policy")))
}

fn facts<'a>(title: &'a str, body: &'a str) -> PullRequestFacts<'a> {
    PullRequestFacts {
        state: "open",
        draft: false,
        title,
        body,
        author_login: Some("kaito"),
        author_type: Some("User"),
        base_ref: "main",
        base_sha: "1111111111111111111111111111111111111111",
        head_sha: "2222222222222222222222222222222222222222",
        mergeable: Some(true),
        mergeable_state: Some("clean"),
        changed_files: 1,
    }
}

fn file(path: &str, status: FileStatus) -> PrFile {
    PrFile {
        path: NonEmptyText::try_from(path.to_owned()).unwrap_or_else(|_| panic!("path")),
        previous_path: None,
        status,
        additions: 1,
        deletions: 0,
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "the unit-test helper fills each evaluation input field once"
)]
fn input<'a>(
    policy: &'a PolicyLoad,
    pull: PullRequestFacts<'a>,
    files: &'a [PrFile],
    diff: &'a str,
    checks: &'a [CheckRun<'a>],
    statuses: &'a [CommitStatus<'a>],
    required: &'a RequiredChecks,
) -> EvaluationInput<'a> {
    EvaluationInput {
        policy,
        max_level: AutoMergeLevel::L1,
        pull,
        files,
        diff,
        checks,
        statuses,
        required_checks: required,
        unresolved_threads: 0,
    }
}

fn required(context: &str) -> RequiredChecks {
    RequiredChecks {
        contexts: vec![context.to_owned()],
    }
}

#[test]
fn missing_policy_is_blocked() {
    let policy = PolicyLoad::Missing;
    let files = [file("docs/a.md", FileStatus::Modified)];
    let required = required("ci");
    let input = input(
        &policy,
        facts("docs: edit", ""),
        &files,
        "",
        &[],
        &[],
        &required,
    );
    let reasons = match evaluate(&input) {
        Verdict::Blocked { reasons } => reasons,
        Verdict::Pending { .. } | Verdict::Eligible { .. } => panic!("expected blocked"),
    };
    assert_eq!(reasons[0].category, AutoMergeCategory::Eligibility);
    assert!(reasons[0].detail.as_str().contains("missing"));
}

#[test]
fn allowed_docs_change_is_eligible() {
    let policy = loaded_policy(r#"{"schema":"agent-platform/auto-merge-policy/v1","level":"L1"}"#);
    let files = [file("docs/a.md", FileStatus::Modified)];
    let checks = [CheckRun {
        name: "ci",
        status: "completed",
        conclusion: Some("success"),
    }];
    let required = required("ci");
    let input = input(
        &policy,
        facts("docs: edit", ""),
        &files,
        "diff --git a/docs/a.md b/docs/a.md\n--- a/docs/a.md\n+++ b/docs/a.md\n@@ -1 +1 @@\n+hello\n",
        &checks,
        &[],
        &required,
    );
    assert_eq!(
        evaluate(&input),
        Verdict::Eligible {
            level: AutoMergeLevel::L1
        }
    );
}
