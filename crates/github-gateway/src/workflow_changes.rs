//! Workflow changes in the new commits and in the branch update itself.
//!
//! Every commit the remote lacks is compared with each of its parents (`-m`, so a merge counts),
//! or with nothing for a root commit, without rename detection, so a rename is a deletion and an
//! addition. A change to `.github` or `.github/workflows` themselves, such as replacing the
//! directory with a symbolic link, counts too.

use std::collections::BTreeSet;

use github_gateway_protocol::{GitPushParams, ObjectId, PushLease};

use crate::bundle_import::invalid;
use crate::error::{Outcome, Refusal};
use crate::mirror::Mirror;
use crate::visible::{has_hidden_characters, visible_text};

/// The paths whose changes need the owner's approval: this directory, its parent, and what is
/// under it.
const WORKFLOWS_DIR: &str = ".github/workflows";
/// The directory that holds [`WORKFLOWS_DIR`].
const GITHUB_DIR: &str = ".github";

/// What the push changes in workflow files, including changes across a history rewrite.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct WorkflowReview {
    /// The commits the remote lacks, oldest first.
    pub(crate) commits: Vec<ObjectId>,
    /// Changes per commit, followed by any additional changes between branch tips.
    changes: Vec<WorkflowChange>,
}

/// A change to a workflow file in one new commit of a push.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkflowChange {
    /// The commit that makes the change.
    commit: ObjectId,
    /// The path, `.github/workflows/...`, or `.github` or `.github/workflows` itself.
    path: String,
    /// What the commit does to it.
    change: WorkflowChangeKind,
}

/// What a commit does to a workflow path, compared with each of its parents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkflowChangeKind {
    /// The path appears.
    Added,
    /// Its content changes.
    Modified,
    /// Only its file mode changes.
    ModeChanged,
    /// It becomes another kind of entry, such as a symbolic link.
    TypeChanged,
    /// The path disappears; a rename is a deletion and an addition.
    Deleted,
}

/// Maximum unique workflow paths shown verbatim in an owner confirmation prompt.
const MAX_PROMPT_PATHS: usize = 5;
/// Maximum byte length of a single workflow path shown in an owner confirmation prompt.
const MAX_PROMPT_PATH_BYTES: usize = 80;

impl WorkflowReview {
    pub(crate) fn requires_step_up(&self) -> bool {
        !self.changes.is_empty()
    }

    pub(crate) fn paths(&self) -> String {
        format_prompt_paths(&self.changes)
    }
}

fn format_prompt_paths(changes: &[WorkflowChange]) -> String {
    let unique: BTreeSet<&str> = changes.iter().map(|change| change.path.as_str()).collect();
    let shown = unique
        .iter()
        .take(MAX_PROMPT_PATHS)
        .map(|path| format_prompt_path(path))
        .collect::<Vec<_>>()
        .join(", ");
    let remaining = unique.len().saturating_sub(MAX_PROMPT_PATHS);
    if remaining == 0 {
        shown
    } else {
        format!("{shown} (+{remaining} more)")
    }
}

fn format_prompt_path(path: &str) -> String {
    if path.len() <= MAX_PROMPT_PATH_BYTES && path.chars().all(is_safe_prompt_char) {
        return path.to_owned();
    }
    let truncated = truncate_utf8(path, MAX_PROMPT_PATH_BYTES);
    format!("{truncated:?}")
}

fn is_safe_prompt_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | '/')
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}

/// The lease has already been checked against the mirror, so it gives the old branch tip.
pub(crate) async fn review_push(
    mirror: &Mirror,
    params: &GitPushParams,
) -> Outcome<WorkflowReview> {
    let commits = new_commits(mirror, &params.new_oid).await?;
    let raw = diff_tree(mirror, &commits, params).await?;
    Ok(WorkflowReview {
        changes: parse_raw_changes(&raw)?,
        commits,
    })
}

/// The commits reachable from `new_oid` and from no branch of the mirror, oldest first.
async fn new_commits(mirror: &Mirror, new_oid: &ObjectId) -> Outcome<Vec<ObjectId>> {
    let args = [
        "rev-list",
        "--topo-order",
        "--reverse",
        new_oid.as_str(),
        "--not",
        "--branches",
    ];
    let listed = mirror.git().run(&args).await.map_err(|failure| {
        Refusal::internal(format!("cannot list the new commits: {}", failure.stderr))
    })?;
    String::from_utf8_lossy(&listed)
        .lines()
        .map(|line| {
            ObjectId::try_from(line.to_owned())
                .map_err(|_| Refusal::internal("git listed something that is not a commit"))
        })
        .collect()
}

/// Compare every new commit with its parents and the new branch tip with the old tip.
async fn diff_tree(
    mirror: &Mirror,
    commits: &[ObjectId],
    params: &GitPushParams,
) -> Outcome<Vec<u8>> {
    let mut input = String::new();
    for commit in commits {
        input.push_str(commit.as_str());
        input.push('\n');
    }
    // Rewriting a branch can drop a workflow without touching it in any new commit.
    // diff-tree --stdin accepts an explicit parent after the commit to compare.
    if let PushLease::At { oid } = &params.lease {
        input.push_str(params.new_oid.as_str());
        input.push(' ');
        input.push_str(oid.as_str());
        input.push('\n');
    }
    let command = [
        "diff-tree",
        "--stdin",
        "-r",
        "-m",
        "--root",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--raw",
        "-z",
        "--",
        GITHUB_DIR,
    ];
    mirror
        .git()
        .run_with_input(&command, input.as_bytes())
        .await
        .map_err(|failure| {
            Refusal::internal(format!(
                "cannot compare the new commits: {}",
                failure.stderr
            ))
        })
}

/// The workflow changes in `git diff-tree --stdin --raw -z` output: a commit ID, then for each
/// changed path a `:<old mode> <new mode> <old id> <new id> <status>` field and the path, all
/// NUL-terminated. A merge repeats its ID for each parent.
fn parse_raw_changes(output: &[u8]) -> Outcome<Vec<WorkflowChange>> {
    let mut fields = output
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty());
    let mut parsed = RawChanges::default();
    while let Some(field) = fields.next() {
        take_field(&mut parsed, field, &mut fields)?;
    }
    Ok(parsed.changes)
}

/// What has been read of raw diff output so far.
#[derive(Debug, Default)]
struct RawChanges {
    /// The commit the changes being read belong to.
    commit: Option<ObjectId>,
    changes: Vec<WorkflowChange>,
}

/// Reads one field: a commit ID, or a change whose path is the next field in `rest`.
fn take_field<'a>(
    parsed: &mut RawChanges,
    field: &[u8],
    rest: &mut impl Iterator<Item = &'a [u8]>,
) -> Outcome<()> {
    match field.strip_prefix(b":") {
        Some(meta) => add_change(parsed, meta, rest.next()),
        None => set_commit(parsed, field),
    }
}

fn set_commit(parsed: &mut RawChanges, field: &[u8]) -> Outcome<()> {
    parsed.commit = Some(commit_id(&String::from_utf8_lossy(field))?);
    Ok(())
}

/// Adds the change `meta` describes to `path`, if the path is a workflow path it has not added.
fn add_change(parsed: &mut RawChanges, meta: &[u8], path: Option<&[u8]>) -> Outcome<()> {
    let path = path.ok_or_else(|| {
        Refusal::internal("cannot read the new commits' changes: git printed one without its path")
    })?;
    let change = WorkflowChange {
        commit: parsed.commit.clone().ok_or_else(|| {
            Refusal::internal(
                "cannot read the new commits' changes: git printed one before its commit",
            )
        })?,
        change: kind_of(&String::from_utf8_lossy(meta)),
        path: String::from_utf8_lossy(path).into_owned(),
    };
    if !is_workflow_path(&change.path) || parsed.changes.contains(&change) {
        return Ok(());
    }
    refuse_unshowable(path)?;
    parsed.changes.push(change);
    Ok(())
}

/// Refuses a workflow path the owner could not read as it is: one that is not UTF-8 or holds a
/// character that would hide or reorder what the owner is shown.
fn refuse_unshowable(path: &[u8]) -> Outcome<()> {
    let showable = std::str::from_utf8(path).is_ok_and(|text| !has_hidden_characters(text));
    if showable {
        Ok(())
    } else {
        Err(invalid(&format!(
            "cannot show the push to the owner: the workflow path {} is not UTF-8 or holds control characters",
            visible_text(path)
        )))
    }
}

fn commit_id(text: &str) -> Outcome<ObjectId> {
    let id = text.split(' ').next().unwrap_or_default();
    ObjectId::try_from(id.to_owned())
        .map_err(|_| Refusal::internal("git printed something that is not a commit"))
}

/// What a raw diff field says happened. A status git does not print without copy or rename
/// detection counts as a modification.
fn kind_of(meta: &str) -> WorkflowChangeKind {
    let parts: Vec<&str> = meta.split(' ').collect();
    match parts.as_slice() {
        [_, _, _, _, status] if status.starts_with('A') => WorkflowChangeKind::Added,
        [_, _, _, _, status] if status.starts_with('D') => WorkflowChangeKind::Deleted,
        [_, _, _, _, status] if status.starts_with('T') => WorkflowChangeKind::TypeChanged,
        [old_mode, new_mode, old_id, new_id, _] if old_id == new_id && old_mode != new_mode => {
            WorkflowChangeKind::ModeChanged
        }
        _ => WorkflowChangeKind::Modified,
    }
}

/// `.github`, `.github/workflows`, or a path under `.github/workflows/`.
fn is_workflow_path(path: &str) -> bool {
    path == GITHUB_DIR
        || path
            .strip_prefix(WORKFLOWS_DIR)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const ZERO: &str = "0000000000000000000000000000000000000000";

    fn raw(entries: &[&str]) -> Vec<u8> {
        entries
            .iter()
            .flat_map(|entry| entry.bytes().chain(std::iter::once(0)))
            .collect()
    }

    #[test]
    fn only_the_workflows_directory_its_parent_and_what_is_under_it_are_workflow_paths() {
        assert!(is_workflow_path(".github/workflows/ci.yml"));
        assert!(is_workflow_path(".github/workflows/nested/x.yml"));
        assert!(is_workflow_path(".github/workflows"));
        assert!(is_workflow_path(".github"));
        assert!(!is_workflow_path(".github/workflows-old/ci.yml"));
        assert!(!is_workflow_path(".github/dependabot.yml"));
        assert!(!is_workflow_path("docs/.github/workflows/ci.yml"));
        assert!(!is_workflow_path(".GitHub/Workflows/ci.yml"));
    }

    #[test]
    fn each_status_is_read_as_its_kind_of_change() {
        let changes = parse_raw_changes(&raw(&[
            A,
            &format!(":000000 100644 {ZERO} {A} A"),
            ".github/workflows/a.yml",
            &format!(":100644 100644 {A} {B} M"),
            ".github/workflows/b.yml",
            &format!(":100644 100755 {A} {B} M"),
            ".github/workflows/b2.yml",
            &format!(":100644 100755 {A} {A} M"),
            ".github/workflows/c.yml",
            &format!(":100644 120000 {A} {B} T"),
            ".github/workflows/d.yml",
            &format!(":100644 000000 {A} {ZERO} D"),
            ".github/workflows/e.yml",
            &format!(":100644 100644 {A} {B} M"),
            ".github/dependabot.yml",
        ]))
        .unwrap();

        let kinds: Vec<(&str, WorkflowChangeKind)> = changes
            .iter()
            .map(|change| (change.path.as_str(), change.change))
            .collect();
        assert_eq!(
            kinds,
            [
                (".github/workflows/a.yml", WorkflowChangeKind::Added),
                (".github/workflows/b.yml", WorkflowChangeKind::Modified),
                (".github/workflows/b2.yml", WorkflowChangeKind::Modified),
                (".github/workflows/c.yml", WorkflowChangeKind::ModeChanged),
                (".github/workflows/d.yml", WorkflowChangeKind::TypeChanged),
                (".github/workflows/e.yml", WorkflowChangeKind::Deleted),
            ]
        );
    }

    #[test]
    fn changes_belong_to_the_commit_printed_before_them_and_a_merge_s_repeats_count_once() {
        let entry = format!(":000000 100644 {ZERO} {A} A");
        let changes = parse_raw_changes(&raw(&[
            A,
            &entry,
            ".github/workflows/x.yml",
            B,
            &entry,
            ".github/workflows/x.yml",
            B,
            &entry,
            ".github/workflows/x.yml",
        ]))
        .unwrap();

        let commits: Vec<&str> = changes
            .iter()
            .map(|change| change.commit.as_str())
            .collect();
        assert_eq!(commits, [A, B]);
    }

    #[test]
    fn a_workflow_path_that_could_hide_what_the_owner_reads_is_refused() {
        let entry = format!(":000000 100644 {ZERO} {A} A");
        let hidden = parse_raw_changes(&raw(&[A, &entry, ".github/workflows/x\r.yml"]));
        let mut not_utf8 = raw(&[A, &entry]);
        not_utf8.extend_from_slice(b".github/workflows/\xff.yml\0");

        assert!(hidden.is_err());
        assert!(parse_raw_changes(&not_utf8).is_err());
        assert!(parse_raw_changes(&raw(&[A, &entry, "docs/x\r.md"])).is_ok());
    }

    #[test]
    fn a_change_without_a_commit_or_a_path_is_a_failure_not_a_pass() {
        let entry = format!(":000000 100644 {ZERO} {A} A");

        assert!(parse_raw_changes(&raw(&[&entry, ".github/workflows/x.yml"])).is_err());
        assert!(parse_raw_changes(&raw(&[A, &entry])).is_err());
    }

    fn review_for_paths(paths: &[&str]) -> WorkflowReview {
        let commit = ObjectId::try_from(A.to_owned()).unwrap();
        let changes = paths
            .iter()
            .map(|path| WorkflowChange {
                commit: commit.clone(),
                path: (*path).to_owned(),
                change: WorkflowChangeKind::Modified,
            })
            .collect();
        WorkflowReview {
            commits: vec![commit],
            changes,
        }
    }

    #[test]
    fn prompt_paths_are_deduplicated_sorted_and_capped() {
        let review = review_for_paths(&[
            ".github/workflows/z.yml",
            ".github/workflows/a.yml",
            ".github/workflows/a.yml",
            ".github/workflows/b.yml",
            ".github/workflows/c.yml",
            ".github/workflows/d.yml",
            ".github/workflows/e.yml",
            ".github/workflows/f.yml",
        ]);
        let rendered = review.paths();
        assert_eq!(
            rendered,
            ".github/workflows/a.yml, .github/workflows/b.yml, .github/workflows/c.yml, .github/workflows/d.yml, .github/workflows/e.yml (+2 more)"
        );
    }

    #[test]
    fn truncated_paths_keep_the_longest_complete_utf8_prefix() {
        assert_eq!(truncate_utf8("a界", 4), "a界");
        assert_eq!(truncate_utf8("a界b", 4), "a界...");
        assert_eq!(truncate_utf8("a界b", 3), "a...");
        assert_eq!(truncate_utf8("界", 1), "...");
    }

    #[test]
    fn prompt_paths_quote_prose_characters_and_truncate_long_names() {
        let crafted = ".github/workflows/ci.yml) and nothing else (x";
        let long_name = format!(".github/workflows/{}.yml", "a".repeat(120));
        let review = review_for_paths(&[crafted, &long_name]);
        let rendered = review.paths();
        assert!(rendered.contains(&format!("{crafted:?}")), "{rendered}");
        assert!(rendered.contains("...\""), "{rendered}");
        assert!(rendered.len() < 200, "{rendered}");
    }

    fn arbitrary_path() -> impl Strategy<Value = String> {
        proptest::collection::vec(any::<char>(), 0..=60)
            .prop_map(|chars| chars.into_iter().collect())
    }

    proptest! {
        #[test]
        fn a_path_under_github_workflows_always_requires_step_up(suffix in arbitrary_path()) {
            let path = format!(".github/workflows/{suffix}");

            prop_assert!(is_workflow_path(&path));
        }

        #[test]
        fn workflow_paths_are_exactly_the_github_directory_and_its_workflows(
            path in arbitrary_path(),
        ) {
            let expected = path == ".github"
                || path == ".github/workflows"
                || path.starts_with(".github/workflows/");

            prop_assert_eq!(is_workflow_path(&path), expected);
        }
    }
}
