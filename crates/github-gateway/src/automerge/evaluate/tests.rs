use std::sync::LazyLock;

use super::*;
use crate::automerge::TomlManifestPair;
use crate::automerge::policy::Policy;
use github_gateway_protocol::{FileStatus, NonEmptyText};

static EMPTY_TOML_MANIFESTS: LazyLock<BTreeMap<String, TomlManifestPair>> =
    LazyLock::new(BTreeMap::new);

mod checks;
mod policy;
mod renovate;
mod renovate_lockfile;
mod test_integrity;

const ALL_ALLOW_POLICY: &str =
    r#"{"enabled":true,"allowed_pr_types":["docs","test","refactor","renovate"]}"#;
const DOCS_ONLY_POLICY: &str = r#"{"enabled":true,"allowed_pr_types":["docs"]}"#;

fn loaded_policy(json: &str) -> Policy {
    serde_json::from_str(json).unwrap()
}

fn allowed_policy() -> Policy {
    loaded_policy(ALL_ALLOW_POLICY)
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
    policy: &'a Policy,
    pull: PullRequestFacts<'a>,
    files: &'a [PrFile],
    diff: &'a str,
    checks: &'a [CheckRun<'a>],
    statuses: &'a [CommitStatus<'a>],
    required: &'a RequiredChecks,
) -> EvaluationInput<'a> {
    EvaluationInput {
        policy,
        repository: "org/repo",
        labels: &[],
        pull,
        files,
        diff,
        toml_manifests: &EMPTY_TOML_MANIFESTS,
        checks,
        statuses,
        required_checks: required,
        unresolved_threads: 0,
    }
}

fn required(context: &str) -> RequiredChecks {
    RequiredChecks {
        contexts: vec![context.to_owned()],
        integrations: vec![],
    }
}

fn only_block(verdict: Verdict) -> AutoMergeReason {
    let Verdict::Blocked { mut reasons } = verdict else {
        panic!("expected a single block, got {verdict:?}");
    };
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    reasons.pop().unwrap()
}

#[test]
fn omitted_policy_is_disabled() {
    let policy = Policy::default();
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
    assert!(reasons[0].detail.as_str().contains("disabled"));
}

#[test]
fn allowed_docs_change_is_eligible() {
    let policy = allowed_policy();
    let files = [file("docs/a.md", FileStatus::Modified)];
    let checks = [CheckRun {
        app_id: None,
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
            kind: AutoMergeKind::Docs
        }
    );
}

#[test]
fn blocked_mergeable_state_with_running_required_check_is_pending() {
    let policy = allowed_policy();
    let mut pull = facts("docs: edit", "");
    pull.mergeable = Some(true);
    pull.mergeable_state = Some("blocked");
    let files = [file("docs/a.md", FileStatus::Modified)];
    let checks = [CheckRun {
        app_id: None,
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
    let policy = allowed_policy();
    let mut pull = facts("docs: edit", "");
    pull.mergeable = Some(true);
    pull.mergeable_state = Some("blocked");
    let files = [file("docs/a.md", FileStatus::Modified)];
    let checks = [CheckRun {
        app_id: None,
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
    let policy = allowed_policy();
    let mut pull = facts("docs: edit", "");
    pull.mergeable = Some(true);
    pull.mergeable_state = Some("blocked");
    let files = [file("docs/a.md", FileStatus::Modified)];
    let checks = [CheckRun {
        app_id: None,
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
    let policy = allowed_policy();
    let mut pull = facts("docs: edit", "");
    pull.mergeable = Some(false);
    pull.mergeable_state = Some("blocked");
    let files = [file("docs/a.md", FileStatus::Modified)];
    let checks = [CheckRun {
        app_id: None,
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
fn advisory_in_body_cannot_authorize_a_major_renovate_update() {
    let policy = allowed_policy();
    let mut pull = facts(
        "chore(deps): update dependency foo",
        "Fixes GHSA-abcd-1234-efgh.",
    );
    pull.author_login = Some("renovate[bot]");
    pull.author_type = Some("Bot");
    let files = [file("package.json", FileStatus::Modified)];
    let required = required("dependency-review");
    let diff = concat!(
        "diff --git a/package.json b/package.json\n",
        "--- a/package.json\n+++ b/package.json\n@@ -1 +1 @@\n",
        "-\"foo\": \"1.2.2\"\n+\"foo\": \"2.0.0\"\n",
    );
    let update = input(&policy, pull, &files, diff, &[], &[], &required);
    assert!(matches!(evaluate_static(&update), Verdict::Blocked { .. }));
    assert!(matches!(
        evaluate_static(&EvaluationInput {
            diff: &diff.replace("2.0.0", "1.2.3"),
            ..update
        }),
        Verdict::Eligible { .. }
    ));
}

#[test]
fn blocked_paths_blocks_renovate_package_json_update() {
    let allowed_policy = allowed_policy();
    let blocked_policy = loaded_policy(
        r#"{"enabled":true,"allowed_pr_types":["docs","test","refactor","renovate"],"blocked_paths":["package.json"]}"#,
    );
    let mut pull = facts("chore(deps): update dependency foo to v1.2.3", "");
    pull.author_login = Some("renovate[bot]");
    pull.author_type = Some("Bot");
    let files = [file("package.json", FileStatus::Modified)];
    let checks = [CheckRun {
        app_id: None,
        name: "dependency-review",
        status: "completed",
        conclusion: Some("success"),
    }];
    let required = required("dependency-review");
    let diff = concat!(
        "diff --git a/package.json b/package.json\n",
        "--- a/package.json\n",
        "+++ b/package.json\n",
        "@@ -1 +1 @@\n",
        "-\"foo\": \"1.2.2\"\n",
        "+\"foo\": \"1.2.3\"\n",
    );
    let ordinary_ci = self::required("ci");
    let ordinary_run = [CheckRun {
        name: "ci",
        ..checks[0]
    }];
    let no_review = input(
        &allowed_policy,
        pull,
        &files,
        diff,
        &ordinary_run,
        &[],
        &ordinary_ci,
    );
    assert!(matches!(evaluate(&no_review), Verdict::Blocked { .. }));
    let running = [
        ordinary_run[0],
        CheckRun {
            status: "in_progress",
            conclusion: None,
            ..checks[0]
        },
    ];
    assert!(matches!(
        evaluate(&EvaluationInput {
            checks: &running,
            ..no_review
        }),
        Verdict::Pending {
            state: PendingState::ChecksRunning,
            ..
        }
    ));
    let mut impostor = pull;
    impostor.author_type = Some("User");
    assert!(!impostor.is_renovate());
    let mut unrelated = pull;
    unrelated.author_login = Some("another[bot]");
    assert!(!unrelated.is_renovate());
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
            kind: AutoMergeKind::Renovate
        }
    );
    let reason = only_block(evaluate(&input(
        &blocked_policy,
        pull,
        &files,
        diff,
        &checks,
        &[],
        &required,
    )));
    assert_eq!(reason.category, AutoMergeCategory::Eligibility);
    assert!(reason.detail.as_str().contains("package.json"));
    assert!(reason.detail.as_str().contains("category E"));
}

#[test]
fn blocked_paths_blocks_renovate_previous_path_on_rename() {
    let allowed_policy = allowed_policy();
    let blocked_policy = loaded_policy(
        r#"{"enabled":true,"allowed_pr_types":["docs","test","refactor","renovate"],"blocked_paths":["package.json"]}"#,
    );
    let mut pull = facts("chore(deps): update dependency foo to v1.2.3", "");
    pull.author_login = Some("renovate[bot]");
    pull.author_type = Some("Bot");
    let mut renamed = file("pnpm-lock.yaml", FileStatus::Renamed);
    renamed.previous_path =
        Some(NonEmptyText::try_from("package.json".to_owned()).unwrap_or_else(|_| panic!("prev")));
    let files = [renamed];
    let checks = [CheckRun {
        app_id: None,
        name: "dependency-review",
        status: "completed",
        conclusion: Some("success"),
    }];
    let required = required("dependency-review");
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
            kind: AutoMergeKind::Renovate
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
