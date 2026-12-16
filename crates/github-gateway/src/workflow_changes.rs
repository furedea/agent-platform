//! Which new commits of a push touch workflow files (furedea/agent-platform#13, plan point 1).
//!
//! Every commit the remote lacks is compared with each of its parents (`-m`, so a merge counts),
//! or with nothing for a root commit, without rename detection, so a rename is a deletion and an
//! addition. A change to `.github` or `.github/workflows` themselves, such as replacing the
//! directory with a symbolic link, counts too.

use github_gateway_protocol::{ObjectId, WorkflowChange, WorkflowChangeKind};

use crate::bundle_import::invalid;
use crate::error::{Outcome, Refusal};
use crate::mirror::Mirror;
use crate::visible::{has_hidden_characters, visible_text};

/// The paths whose changes need the owner's approval: this directory, its parent, and what is
/// under it.
const WORKFLOWS_DIR: &str = ".github/workflows";
/// The directory that holds [`WORKFLOWS_DIR`].
const GITHUB_DIR: &str = ".github";

/// What the new commits of a push do to workflow files.
#[derive(Debug)]
pub(crate) struct WorkflowReview {
    /// The commits the remote lacks, oldest first.
    pub(crate) commits: Vec<ObjectId>,
    /// Every change to a workflow path, in commit order.
    pub(crate) changes: Vec<WorkflowChange>,
}

/// Reviews the commits `new_oid` brings that the mirror's branches, the remote's, lack.
pub(crate) async fn review_new_commits(
    mirror: &Mirror,
    new_oid: &ObjectId,
) -> Outcome<WorkflowReview> {
    let commits = new_commits(mirror, new_oid).await?;
    let raw = diff_tree(mirror, &commits, &["--raw", "-z", "--", GITHUB_DIR]).await?;
    Ok(WorkflowReview {
        changes: parse_raw_changes(&raw)?,
        commits,
    })
}

/// The full-index patch of what `commits` change under `.github/workflows`, commit by commit, as
/// the owner reviews it and the record binds it. A change to `.github` itself is in the review's
/// changes only: a pathspec for it would take in all of `.github`.
pub(crate) async fn workflow_diff(mirror: &Mirror, commits: &[ObjectId]) -> Outcome<Vec<u8>> {
    let args = ["-p", "--full-index", "--binary", "--", WORKFLOWS_DIR];
    diff_tree(mirror, commits, &args).await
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

/// Runs `git diff-tree --stdin` over `commits` with `args` after the common options.
async fn diff_tree(mirror: &Mirror, commits: &[ObjectId], args: &[&str]) -> Outcome<Vec<u8>> {
    let mut input = String::new();
    for commit in commits {
        input.push_str(commit.as_str());
        input.push('\n');
    }
    let mut command = vec![
        "diff-tree",
        "--stdin",
        "-r",
        "-m",
        "--root",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
    ];
    command.extend_from_slice(args);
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

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    const fn padded<const N: usize>(prefix: &[u8]) -> [u8; N] {
        let mut bytes = [0u8; N];
        let mut index = 0;
        while index < prefix.len() {
            bytes[index] = prefix[index];
            index += 1;
        }
        bytes
    }

    const GITHUB: [u8; 9] = padded(b".github");
    const WORKFLOWS: [u8; 19] = padded(b".github/workflows");
    const WORKFLOWS_DIR: [u8; 20] = padded(b".github/workflows/");

    fn check<const N: usize>(
        template: [u8; N],
        prefix_len: usize,
        symbols: [u8; 2],
        suffix_len: u8,
    ) {
        let mut bytes = template;
        let [first, second] = symbols;
        if let Some(slot) = bytes.get_mut(prefix_len) {
            *slot = first;
        }
        if let Some(slot) = bytes.get_mut(prefix_len + 1) {
            *slot = second;
        }
        let end = prefix_len + usize::from(suffix_len);
        let path = core::str::from_utf8(bytes.get(..end).unwrap_or_default()).unwrap_or_default();
        let expected = path == ".github"
            || path == ".github/workflows"
            || path.starts_with(".github/workflows/");

        kani::assert(
            is_workflow_path(path) == expected,
            "workflow paths are exactly .github and .github/workflows and what is under it",
        );
    }

    #[kani::proof]
    #[kani::unwind(28)]
    fn workflow_paths_are_exactly_the_github_directory_and_its_workflows() {
        let symbols: [u8; 2] = kani::any();
        let suffix_len: u8 = kani::any();
        kani::assume(suffix_len <= 2);
        kani::assume(
            symbols
                .iter()
                .all(|&byte| matches!(byte, b'a' | b'/' | b'.' | b'-' | b'w')),
        );

        check(GITHUB, 7, symbols, suffix_len);
        check(WORKFLOWS, 17, symbols, suffix_len);
        check(WORKFLOWS_DIR, 18, symbols, suffix_len);
    }
}
