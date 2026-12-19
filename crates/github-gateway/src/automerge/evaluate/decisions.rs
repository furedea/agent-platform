use github_gateway_protocol::{AutoMergeCategory, AutoMergeKind, BoundedText, FileStatus};

use super::{
    Analysis, LimitViolation, Policy, PrFile, category_label, commit_label, kind_enabled,
    push_reason,
};
use crate::automerge::classify::classify_change;
use crate::automerge::diff_scan::scan_added_suppressions;
use crate::automerge::floors::{AllowedCommitType, is_renovate_eligible, is_test_path};
use crate::automerge::limits::{FileChurn, check_limits};
use crate::automerge::policy::{FLOOR_LIMITS, Limits};
use crate::automerge::version_bump::all_bumps_are_patch_or_minor_or_ghsa;

pub(super) fn evaluate_pull_state(analysis: &mut Analysis<'_, '_>) {
    let pull = analysis.input.pull;
    if pull.state != "open" {
        push_reason(
            &mut analysis.reasons,
            AutoMergeCategory::Eligibility,
            format!("pull request state is {}", pull.state),
        );
    }
    if pull.draft {
        push_reason(
            &mut analysis.reasons,
            AutoMergeCategory::Eligibility,
            "pull request is a draft",
        );
    }
    if pull.changed_files != 0 && pull.head_sha == pull.base_sha {
        push_reason(
            &mut analysis.reasons,
            AutoMergeCategory::Eligibility,
            "pull request head is the base commit",
        );
    }
}

pub(super) fn analyze_commit_type(analysis: &mut Analysis<'_, '_>) {
    let pull = analysis.input.pull;
    let commit_type = AllowedCommitType::from_title(pull.title, pull.body);
    match commit_type {
        Some(commit_type) => analyze_allowed_commit_type(analysis, commit_type),
        None => push_reason(
            &mut analysis.reasons,
            AutoMergeCategory::Eligibility,
            "pull request title is not an allowed docs, test, refactor, or chore commit without a breaking-change footer",
        ),
    }
    analysis.commit_type = commit_type;
}

fn analyze_allowed_commit_type(analysis: &mut Analysis<'_, '_>, commit_type: AllowedCommitType) {
    let kind = commit_type.kind();
    analysis.kind = Some(kind);
    if kind_enabled(analysis, kind) {
        return;
    }
    push_reason(
        &mut analysis.reasons,
        AutoMergeCategory::Eligibility,
        format!(
            "{}: pull requests are not allowed by both repository and Gateway auto-merge policy",
            commit_label(commit_type)
        ),
    );
}

pub(super) fn analyze_renovate(analysis: &mut Analysis<'_, '_>) {
    let renovate_ok = renovate_allowed(analysis);
    analysis.renovate_ok = renovate_ok;
    if analysis.commit_type == Some(AllowedCommitType::Chore) && !renovate_ok {
        push_reason(
            &mut analysis.reasons,
            AutoMergeCategory::Eligibility,
            "chore: pull requests require an allowed Renovate patch/minor or GHSA update",
        );
    }
}

fn renovate_allowed(analysis: &Analysis<'_, '_>) -> bool {
    let pull = analysis.input.pull;
    let author_ok = pull.author_type == Some("Bot")
        && pull
            .author_login
            .is_some_and(|login| login.eq_ignore_ascii_case("renovate[bot]"));
    let c_paths_eligible = analysis.input.files.iter().all(renovate_path_eligible);
    kind_enabled(analysis, AutoMergeKind::Renovate)
        && analysis.commit_type == Some(AllowedCommitType::Chore)
        && author_ok
        && all_bumps_are_patch_or_minor_or_ghsa(analysis.input.diff, pull.body)
        && c_paths_eligible
}

fn renovate_path_eligible(file: &PrFile) -> bool {
    let current = is_renovate_eligible(file.path.as_str());
    let previous = file
        .previous_path
        .as_ref()
        .is_none_or(|path| is_renovate_eligible(path.as_str()));
    current && previous
}

pub(super) fn analyze_paths(analysis: &mut Analysis<'_, '_>) {
    let input = analysis.input;
    let policy = analysis.policy;
    for file in input.files {
        check_classified_path(analysis, file, policy);
    }
    if let Some(commit_type) = analysis.commit_type {
        check_commit_paths(analysis, commit_type);
        check_static_test_integrity(analysis, commit_type);
    }
}

fn check_classified_path(analysis: &mut Analysis<'_, '_>, file: &PrFile, policy: &Policy) {
    let previous = file.previous_path.as_ref().map(BoundedText::as_str);
    let classification = classify_change(file.path.as_str(), previous, &policy.extra_blocked_paths);
    if let Some(category) = classification {
        check_floor_path(analysis, file, category);
    }
}

fn check_floor_path(analysis: &mut Analysis<'_, '_>, file: &PrFile, category: AutoMergeCategory) {
    let path = file.path.as_str();
    let previous = file.previous_path.as_ref().map(BoundedText::as_str);
    let extra_blocked = matches_extra_blocked(path, previous, analysis.policy);
    let renovate_allowed = category == AutoMergeCategory::Dependency
        && analysis.renovate_ok
        && !extra_blocked
        && is_renovate_eligible(path)
        && previous.is_none_or(is_renovate_eligible);
    if renovate_allowed {
        return;
    }
    let effective_category =
        if extra_blocked && category == AutoMergeCategory::Dependency && analysis.renovate_ok {
            AutoMergeCategory::Eligibility
        } else {
            category
        };
    push_reason(
        &mut analysis.reasons,
        effective_category,
        format!(
            "path {path} is blocked by category {}",
            category_label(effective_category)
        ),
    );
}

fn matches_extra_blocked(path: &str, previous: Option<&str>, policy: &Policy) -> bool {
    let extra = &policy.extra_blocked_paths;
    let current_blocked = extra.iter().any(|glob| glob.matches(path));
    let previous_blocked = previous.is_some_and(|prev| extra.iter().any(|glob| glob.matches(prev)));
    current_blocked || previous_blocked
}

fn check_commit_paths(analysis: &mut Analysis<'_, '_>, commit_type: AllowedCommitType) {
    for file in analysis.input.files {
        check_file_commit_paths(analysis, commit_type, file);
    }
}

fn check_file_commit_paths(
    analysis: &mut Analysis<'_, '_>,
    commit_type: AllowedCommitType,
    file: &PrFile,
) {
    check_commit_path(analysis, commit_type, file.path.as_str());
    if let Some(previous) = file.previous_path.as_ref().map(BoundedText::as_str) {
        check_commit_path(analysis, commit_type, previous);
    }
}

fn check_commit_path(analysis: &mut Analysis<'_, '_>, commit_type: AllowedCommitType, path: &str) {
    if commit_type.allows_path(path) {
        return;
    }
    push_reason(
        &mut analysis.reasons,
        AutoMergeCategory::Eligibility,
        format!(
            "path {path} is not allowed for {}: pull requests",
            commit_label(commit_type)
        ),
    );
}

fn check_static_test_integrity(analysis: &mut Analysis<'_, '_>, commit_type: AllowedCommitType) {
    match commit_type {
        AllowedCommitType::Refactor => check_refactor_test_paths(analysis),
        AllowedCommitType::Test => check_test_file_churn(analysis),
        AllowedCommitType::Docs | AllowedCommitType::Chore => {}
    }
}

fn check_refactor_test_paths(analysis: &mut Analysis<'_, '_>) {
    for file in analysis.input.files {
        check_refactor_test_file(analysis, file);
    }
}

fn check_refactor_test_file(analysis: &mut Analysis<'_, '_>, file: &PrFile) {
    check_refactor_test_path(analysis, file.path.as_str());
    if let Some(previous) = file.previous_path.as_ref().map(BoundedText::as_str) {
        check_refactor_test_path(analysis, previous);
    }
}

fn check_refactor_test_path(analysis: &mut Analysis<'_, '_>, path: &str) {
    if !is_test_path(path) {
        return;
    }
    push_reason(
        &mut analysis.reasons,
        AutoMergeCategory::TestIntegrity,
        format!("refactor: pull request touches test file {path}"),
    );
}

fn check_test_file_churn(analysis: &mut Analysis<'_, '_>) {
    for file in analysis.input.files {
        check_test_file_removal(analysis, file);
    }
}

fn check_test_file_removal(analysis: &mut Analysis<'_, '_>, file: &PrFile) {
    let path = file.path.as_str();
    let previous = file.previous_path.as_ref().map(BoundedText::as_str);
    if !is_test_path(path) && !previous.is_some_and(is_test_path) {
        return;
    }
    let preserves_existing_tests =
        file.deletions == 0 && matches!(file.status, FileStatus::Added | FileStatus::Modified);
    if preserves_existing_tests {
        return;
    }
    let detail = match previous {
        Some(prev) => {
            format!("test: pull request deletes or modifies existing test file {prev} -> {path}")
        }
        None => {
            format!("test: pull request deletes or removes lines from existing test file {path}")
        }
    };
    push_reason(
        &mut analysis.reasons,
        AutoMergeCategory::TestIntegrity,
        detail,
    );
}

pub(super) fn analyze_diff_and_limits(analysis: &mut Analysis<'_, '_>) {
    let input = analysis.input;
    if input.files.len() as u64 != input.pull.changed_files {
        push_reason(
            &mut analysis.reasons,
            AutoMergeCategory::Eligibility,
            format!(
                "GitHub listed {} of {} changed files",
                input.files.len(),
                input.pull.changed_files
            ),
        );
    }
    if input.files.is_empty() {
        push_reason(
            &mut analysis.reasons,
            AutoMergeCategory::Eligibility,
            "pull request changes no files",
        );
    }
    for hit in scan_added_suppressions(input.diff) {
        push_reason(
            &mut analysis.reasons,
            AutoMergeCategory::TestIntegrity,
            format!(
                "added suppression directive {} in {}",
                hit.directive, hit.path
            ),
        );
    }
    let churn: Vec<FileChurn<'_>> = input
        .files
        .iter()
        .map(|file| FileChurn {
            path: file.path.as_str(),
            status: file.status,
            additions: file.additions,
            deletions: file.deletions,
        })
        .collect();
    let limits = analysis.kind.map_or(FLOOR_LIMITS, Limits::for_kind);
    for violation in check_limits(&churn, limits) {
        let detail = limit_detail(&violation);
        push_reason(
            &mut analysis.reasons,
            AutoMergeCategory::TestIntegrity,
            detail,
        );
    }
}

fn limit_detail(violation: &LimitViolation) -> String {
    match violation {
        LimitViolation::ChangedLines { actual, limit } => {
            format!("pull request changes {actual} non-lockfile lines, over the limit of {limit}")
        }
        LimitViolation::ChangedFiles { actual, limit } => {
            format!("pull request changes {actual} files, over the limit of {limit}")
        }
        LimitViolation::DeletedFiles { actual, limit } => {
            format!("pull request deletes {actual} files, over the limit of {limit}")
        }
    }
}
