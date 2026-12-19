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

#[test]
fn blocked_mergeable_state_with_running_required_check_is_pending() {
    let policy = loaded_policy(r#"{"schema":"agent-platform/auto-merge-policy/v1","level":"L1"}"#);
    let mut pull = facts("docs: edit", "");
    pull.mergeable = Some(true);
    pull.mergeable_state = Some("blocked");
    let files = [file("docs/a.md", FileStatus::Modified)];
    let checks = [CheckRun {
        name: "ci",
        status: "in_progress",
        conclusion: None,
    }];
    let required = required("ci");
    let input = input(
        &policy,
        pull,
        &files,
        "diff --git a/docs/a.md b/docs/a.md\n--- a/docs/a.md\n+++ b/docs/a.md\n@@ -1 +1 @@\n+hello\n",
        &checks,
        &[],
        &required,
    );
    assert_eq!(
        evaluate(&input),
        Verdict::Pending {
            state: PendingState::ChecksRunning,
            retry_after_seconds: 30,
        }
    );
}

#[test]
fn blocked_mergeable_state_with_unresolved_thread_is_pending() {
    let policy = loaded_policy(r#"{"schema":"agent-platform/auto-merge-policy/v1","level":"L1"}"#);
    let mut pull = facts("docs: edit", "");
    pull.mergeable = Some(true);
    pull.mergeable_state = Some("blocked");
    let files = [file("docs/a.md", FileStatus::Modified)];
    let checks = [CheckRun {
        name: "ci",
        status: "completed",
        conclusion: Some("success"),
    }];
    let required = required("ci");
    let mut eval_input = input(
        &policy,
        pull,
        &files,
        "diff --git a/docs/a.md b/docs/a.md\n--- a/docs/a.md\n+++ b/docs/a.md\n@@ -1 +1 @@\n+hello\n",
        &checks,
        &[],
        &required,
    );
    eval_input.unresolved_threads = 1;
    assert_eq!(
        evaluate(&eval_input),
        Verdict::Pending {
            state: PendingState::ReviewThreadsUnresolved,
            retry_after_seconds: 60,
        }
    );
}

#[test]
fn blocked_mergeable_state_with_all_checks_green_stays_blocked() {
    let policy = loaded_policy(r#"{"schema":"agent-platform/auto-merge-policy/v1","level":"L1"}"#);
    let mut pull = facts("docs: edit", "");
    pull.mergeable = Some(true);
    pull.mergeable_state = Some("blocked");
    let files = [file("docs/a.md", FileStatus::Modified)];
    let checks = [CheckRun {
        name: "ci",
        status: "completed",
        conclusion: Some("success"),
    }];
    let required = required("ci");
    let input = input(
        &policy,
        pull,
        &files,
        "diff --git a/docs/a.md b/docs/a.md\n--- a/docs/a.md\n+++ b/docs/a.md\n@@ -1 +1 @@\n+hello\n",
        &checks,
        &[],
        &required,
    );
    assert!(matches!(evaluate(&input), Verdict::Blocked { .. }));
}

#[test]
fn blocked_mergeable_state_with_mergeable_false_stays_blocked_while_checks_run() {
    let policy = loaded_policy(r#"{"schema":"agent-platform/auto-merge-policy/v1","level":"L1"}"#);
    let mut pull = facts("docs: edit", "");
    pull.mergeable = Some(false);
    pull.mergeable_state = Some("blocked");
    let files = [file("docs/a.md", FileStatus::Modified)];
    let checks = [CheckRun {
        name: "ci",
        status: "in_progress",
        conclusion: None,
    }];
    let required = required("ci");
    let input = input(
        &policy,
        pull,
        &files,
        "diff --git a/docs/a.md b/docs/a.md\n--- a/docs/a.md\n+++ b/docs/a.md\n@@ -1 +1 @@\n+hello\n",
        &checks,
        &[],
        &required,
    );
    assert!(matches!(evaluate(&input), Verdict::Blocked { .. }));
}

#[test]
fn extra_blocked_paths_blocks_renovate_package_json_update() {
    let allowed_policy = loaded_policy(
        r#"{"schema":"agent-platform/auto-merge-policy/v1","level":"L1","renovate":{"allow_lockfile_updates":true}}"#,
    );
    let blocked_policy = loaded_policy(
        r#"{"schema":"agent-platform/auto-merge-policy/v1","level":"L1","renovate":{"allow_lockfile_updates":true},"extra_blocked_paths":["package.json"]}"#,
    );
    let mut pull = facts("chore(deps): update dependency foo to v1.2.3", "");
    pull.author_login = Some("renovate[bot]");
    pull.author_type = Some("Bot");
    let files = [file("package.json", FileStatus::Modified)];
    let checks = [CheckRun {
        name: "ci",
        status: "completed",
        conclusion: Some("success"),
    }];
    let required = required("ci");
    let diff = concat!(
        "diff --git a/package.json b/package.json\n",
        "--- a/package.json\n",
        "+++ b/package.json\n",
        "@@ -1 +1 @@\n",
        "-\"foo\": \"1.2.2\"\n",
        "+\"foo\": \"1.2.3\"\n",
    );
    assert_eq!(
        evaluate(&input(
            &allowed_policy,
            pull,
            &files,
            diff,
            &checks,
            &[],
            &required
        )),
        Verdict::Eligible {
            level: AutoMergeLevel::L1
        }
    );
    let reasons = match evaluate(&input(
        &blocked_policy,
        pull,
        &files,
        diff,
        &checks,
        &[],
        &required,
    )) {
        Verdict::Blocked { reasons } => reasons,
        Verdict::Pending { .. } | Verdict::Eligible { .. } => {
            panic!("expected extra_blocked_paths to block Renovate")
        }
    };
    assert!(
        reasons
            .iter()
            .any(|reason| reason.detail.as_str().contains("package.json"))
    );
}

#[test]
fn extra_blocked_paths_blocks_renovate_previous_path_on_rename() {
    let allowed_policy = loaded_policy(
        r#"{"schema":"agent-platform/auto-merge-policy/v1","level":"L1","renovate":{"allow_lockfile_updates":true}}"#,
    );
    let blocked_policy = loaded_policy(
        r#"{"schema":"agent-platform/auto-merge-policy/v1","level":"L1","renovate":{"allow_lockfile_updates":true},"extra_blocked_paths":["package.json"]}"#,
    );
    let mut pull = facts("chore(deps): update dependency foo to v1.2.3", "");
    pull.author_login = Some("renovate[bot]");
    pull.author_type = Some("Bot");
    let mut renamed = file("pnpm-lock.yaml", FileStatus::Renamed);
    renamed.previous_path =
        Some(NonEmptyText::try_from("package.json".to_owned()).unwrap_or_else(|_| panic!("prev")));
    let files = [renamed];
    let checks = [CheckRun {
        name: "ci",
        status: "completed",
        conclusion: Some("success"),
    }];
    let required = required("ci");
    let diff = concat!(
        "diff --git a/package.json b/pnpm-lock.yaml\n",
        "--- a/package.json\n",
        "+++ b/pnpm-lock.yaml\n",
        "@@ -1 +1 @@\n",
        "-\"foo\": \"1.2.2\"\n",
        "+\"foo\": \"1.2.3\"\n",
    );
    assert_eq!(
        evaluate(&input(
            &allowed_policy,
            pull,
            &files,
            diff,
            &checks,
            &[],
            &required
        )),
        Verdict::Eligible {
            level: AutoMergeLevel::L1
        }
    );
    assert!(matches!(
        evaluate(&input(
            &blocked_policy,
            pull,
            &files,
            diff,
            &checks,
            &[],
            &required
        )),
        Verdict::Blocked { .. }
    ));
}
