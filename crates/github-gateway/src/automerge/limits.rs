//! Category D change-size limit evaluation (excluding lockfiles from line counts).

use github_gateway_protocol::FileStatus;

use super::floors::is_lockfile;
use super::policy::Limits;

/// Minimal file summary needed to evaluate Category D size limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileChurn<'a> {
    /// Repository-relative path after the change.
    pub(crate) path: &'a str,
    /// GitHub file change status.
    pub(crate) status: FileStatus,
    /// Lines added.
    pub(crate) additions: u64,
    /// Lines deleted.
    pub(crate) deletions: u64,
}

/// A size limit exceeded by the pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LimitViolation {
    /// Total non-lockfile added + deleted lines exceeded `limit`.
    ChangedLines {
        /// Actual non-lockfile changed lines.
        actual: u64,
        /// Configured limit.
        limit: u32,
    },
    /// Total changed files exceeded `limit`.
    ChangedFiles {
        /// Actual file count.
        actual: usize,
        /// Configured limit.
        limit: u32,
    },
    /// Total removed files exceeded `limit`.
    DeletedFiles {
        /// Actual deleted file count.
        actual: usize,
        /// Configured limit.
        limit: u32,
    },
}

/// Evaluates `files` against `limits` and returns every exceeded limit.
pub(crate) fn check_limits(files: &[FileChurn<'_>], limits: Limits) -> Vec<LimitViolation> {
    let mut violations = Vec::new();
    let changed_files = files.len();
    if changed_files > usize::try_from(limits.changed_files).unwrap_or(usize::MAX) {
        violations.push(LimitViolation::ChangedFiles {
            actual: changed_files,
            limit: limits.changed_files,
        });
    }

    let non_lockfile_lines =
        files
            .iter()
            .filter(|file| !is_lockfile(file.path))
            .fold(0u64, |acc, file| {
                acc.saturating_add(file.additions)
                    .saturating_add(file.deletions)
            });
    let deleted_files = files
        .iter()
        .filter(|file| file.status == FileStatus::Removed)
        .count();

    if non_lockfile_lines > u64::from(limits.changed_lines) {
        violations.push(LimitViolation::ChangedLines {
            actual: non_lockfile_lines,
            limit: limits.changed_lines,
        });
    }
    if deleted_files > usize::try_from(limits.deleted_files).unwrap_or(usize::MAX) {
        violations.push(LimitViolation::DeletedFiles {
            actual: deleted_files,
            limit: limits.deleted_files,
        });
    }

    violations
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automerge::policy::FLOOR_LIMITS;

    #[test]
    fn exact_boundary_passes_and_plus_one_fails() {
        let exact = [FileChurn {
            path: "src/lib.rs",
            status: FileStatus::Modified,
            additions: 200,
            deletions: 100,
        }];
        assert!(check_limits(&exact, FLOOR_LIMITS).is_empty());

        let over = [FileChurn {
            path: "src/lib.rs",
            status: FileStatus::Modified,
            additions: 201,
            deletions: 100,
        }];
        assert_eq!(
            check_limits(&over, FLOOR_LIMITS),
            vec![LimitViolation::ChangedLines {
                actual: 301,
                limit: 300
            }]
        );
    }

    #[test]
    fn lockfile_line_churn_is_excluded() {
        let files = [
            FileChurn {
                path: "Cargo.lock",
                status: FileStatus::Modified,
                additions: 5000,
                deletions: 4000,
            },
            FileChurn {
                path: "docs/readme.md",
                status: FileStatus::Modified,
                additions: 10,
                deletions: 5,
            },
        ];
        assert!(check_limits(&files, FLOOR_LIMITS).is_empty());
    }

    #[test]
    fn lockfiles_count_towards_the_file_limit_even_when_their_lines_are_exempt() {
        let files = vec![
            FileChurn {
                path: "Cargo.lock",
                status: FileStatus::Modified,
                additions: 500,
                deletions: 0,
            };
            16
        ];
        assert!(check_limits(&files[..15], FLOOR_LIMITS).is_empty());
        assert_eq!(
            check_limits(&files, FLOOR_LIMITS),
            vec![LimitViolation::ChangedFiles {
                actual: 16,
                limit: 15
            }]
        );
    }

    #[test]
    fn three_deleted_files_are_allowed_but_four_are_blocked() {
        let removed: Vec<FileChurn<'_>> = (0..4)
            .map(|_| FileChurn {
                path: "src/old.rs",
                status: FileStatus::Removed,
                additions: 0,
                deletions: 1,
            })
            .collect();
        assert!(check_limits(&removed[..3], FLOOR_LIMITS).is_empty());
        assert_eq!(
            check_limits(&removed, FLOOR_LIMITS),
            vec![LimitViolation::DeletedFiles {
                actual: 4,
                limit: 3
            }]
        );
    }
}
