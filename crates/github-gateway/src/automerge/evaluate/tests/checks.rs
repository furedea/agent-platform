use super::*;

const SUCCESS: CheckRun<'static> = CheckRun {
    name: "ci",
    app_id: Some(42),
    status: "completed",
    conclusion: Some("success"),
};

fn docs_verdict(
    pull: PullRequestFacts<'_>,
    runs: &[CheckRun<'_>],
    statuses: &[CommitStatus<'_>],
) -> Verdict {
    evaluate(&input(
        &allowed_policy(),
        pull,
        &[file("docs/a.md", FileStatus::Modified)],
        "",
        runs,
        statuses,
        &required("ci"),
    ))
}

#[test]
fn only_the_required_commit_status_can_grant_eligibility() {
    let pull = facts("docs: edit", "");
    let success = CommitStatus {
        context: "ci",
        state: "success",
    };
    let unrelated = CommitStatus {
        context: "other",
        state: "failure",
    };
    assert_eq!(
        docs_verdict(pull, &[], &[success, unrelated]),
        Verdict::Eligible {
            kind: AutoMergeKind::Docs
        }
    );
    let missing = only_block(docs_verdict(
        pull,
        &[],
        &[CommitStatus {
            context: "other",
            ..success
        }],
    ));
    assert!(missing.detail.as_str().contains("ci"));
    assert!(missing.detail.as_str().contains(pull.head_sha));
}

#[test]
fn a_successful_run_cannot_mask_a_pending_or_failed_status() {
    let pull = facts("docs: edit", "");
    let pending = CommitStatus {
        context: "ci",
        state: "pending",
    };
    assert!(matches!(
        docs_verdict(pull, &[SUCCESS], &[pending]),
        Verdict::Pending {
            state: PendingState::ChecksRunning,
            ..
        }
    ));
    for state in ["failure", "error", "unexpected"] {
        let failed = CommitStatus { state, ..pending };
        let reason = only_block(docs_verdict(pull, &[SUCCESS], &[pending, failed]));
        assert_eq!(reason.category, AutoMergeCategory::Eligibility);
        assert!(reason.detail.as_str().contains("ci"));
    }
}

#[test]
fn the_required_app_and_context_must_match_on_the_same_run() {
    let mut req = required("ci");
    req.integrations.push(("ci".to_owned(), 42));
    let policy = allowed_policy();
    let files = [file("docs/a.md", FileStatus::Modified)];
    let runs = [
        CheckRun {
            app_id: Some(7),
            ..SUCCESS
        },
        CheckRun {
            name: "other",
            ..SUCCESS
        },
    ];
    let eval = input(
        &policy,
        facts("docs: edit", ""),
        &files,
        "",
        &runs,
        &[],
        &req,
    );
    let reason = only_block(evaluate(&eval));
    assert!(reason.detail.as_str().contains("ci"));
    assert_eq!(
        evaluate(&EvaluationInput {
            checks: &[SUCCESS],
            ..eval
        }),
        Verdict::Eligible {
            kind: AutoMergeKind::Docs
        }
    );
}

#[test]
fn unknown_mergeability_waits_unless_github_explicitly_reports_a_conflict() {
    for mergeable_state in [None, Some("unknown"), Some("unrecognized")] {
        let mut pull = facts("docs: edit", "");
        pull.mergeable_state = mergeable_state;
        assert_eq!(
            docs_verdict(pull, &[SUCCESS], &[]),
            Verdict::Pending {
                state: PendingState::MergeabilityUnknown,
                retry_after_seconds: 10,
            },
            "{mergeable_state:?}"
        );
        pull.mergeable = Some(false);
        let reason = only_block(docs_verdict(pull, &[SUCCESS], &[]));
        assert_eq!(reason.category, AutoMergeCategory::Eligibility);
        assert!(reason.detail.as_str().contains("not mergeable"));
    }
}

#[test]
fn running_checks_cannot_explain_conflicts_drafts_or_instability() {
    let running = CheckRun {
        status: "in_progress",
        conclusion: None,
        ..SUCCESS
    };
    for state in ["dirty", "draft", "unstable"] {
        let mut pull = facts("docs: edit", "");
        pull.mergeable_state = Some(state);
        let reason = only_block(docs_verdict(pull, &[running], &[]));
        assert_eq!(reason.category, AutoMergeCategory::Eligibility, "{state}");
    }
}
