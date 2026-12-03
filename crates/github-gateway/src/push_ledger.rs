//! A persistent record of every branch update the Gateway itself pushed.
//!
//! Commits an agent makes carry the owner's name as author and committer, so commit metadata
//! cannot show who pushed a branch last. The ledger can: it holds, for each branch, the commit the
//! Gateway last pushed to it.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use github_gateway_protocol::{ObjectId, Repository};
use serde::{Deserialize, Serialize};

/// The file name of the ledger inside the state directory.
const LEDGER_FILE: &str = "push_ledger.jsonl";

/// A branch of a repository.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BranchAddress<'a> {
    /// The repository.
    pub(crate) repository: &'a Repository,
    /// The branch name.
    pub(crate) branch: &'a str,
}

/// Which commit the Gateway last pushed to each branch, kept in memory and in a JSON Lines file.
#[derive(Debug)]
pub(crate) struct PushLedger {
    file: Mutex<File>,
    latest: Mutex<HashMap<BranchKey, String>>,
}

/// A branch of a repository; repository names compare ignoring case, as GitHub does.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BranchKey {
    repository: String,
    branch: String,
}

/// One line of the ledger file.
#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    repository: String,
    branch: String,
    oid: String,
}

impl PushLedger {
    /// Opens the ledger in `state_dir`, creating it when it does not exist, and reads what it
    /// holds. A line that cannot be read is skipped: the branch it described then fails the
    /// ownership check, which falls back to GitHub's activity record.
    pub(crate) fn open(state_dir: &Path) -> std::io::Result<Self> {
        std::fs::create_dir_all(state_dir)?;
        let path = state_dir.join(LEDGER_FILE);
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Self {
            file: Mutex::new(file),
            latest: Mutex::new(read_entries(&path)?),
        })
    }

    /// Whether the Gateway's last push to `branch` left it at `oid`.
    pub(crate) fn last_push_was(&self, branch: BranchAddress<'_>, oid: &ObjectId) -> bool {
        lock(&self.latest)
            .get(&BranchKey::of(branch))
            .is_some_and(|pushed| pushed == oid.as_str())
    }

    /// Records that the Gateway pushed `oid` to `branch`.
    pub(crate) fn record(&self, branch: BranchAddress<'_>, oid: &ObjectId) -> std::io::Result<()> {
        let key = BranchKey::of(branch);
        let entry = Entry {
            repository: key.repository.clone(),
            branch: key.branch.clone(),
            oid: oid.as_str().to_owned(),
        };
        // Remembered before it is written, so a failed write loses the entry only at a restart.
        lock(&self.latest).insert(key, entry.oid.clone());
        append_line(&self.file, &entry)
    }
}

impl BranchKey {
    fn of(branch: BranchAddress<'_>) -> Self {
        Self {
            repository: branch.repository.as_str().to_ascii_lowercase(),
            branch: branch.branch.to_owned(),
        }
    }
}

impl Entry {
    fn into_pair(self) -> (BranchKey, String) {
        let key = BranchKey {
            repository: self.repository,
            branch: self.branch,
        };
        (key, self.oid)
    }
}

/// Appends an entry to the ledger file and makes sure it reached the disk.
fn append_line(file: &Mutex<File>, entry: &Entry) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(entry).map_err(std::io::Error::other)?;
    line.push(b'\n');
    let mut file = lock(file);
    file.write_all(&line)?;
    file.sync_data()
}

/// The latest entry for every branch; a line that is not an entry is skipped.
fn read_entries(path: &Path) -> std::io::Result<HashMap<BranchKey, String>> {
    Ok(BufReader::new(File::open(path)?)
        .split(b'\n')
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_slice::<Entry>(&line).ok())
        .map(Entry::into_pair)
        .collect())
}

/// Locks a mutex, continuing with the data even if a thread panicked while holding it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository(text: &str) -> Repository {
        Repository::try_from(text.to_owned()).unwrap()
    }

    fn oid(digit: char) -> ObjectId {
        ObjectId::try_from(digit.to_string().repeat(40)).unwrap()
    }

    fn at<'a>(repository: &'a Repository, branch: &'a str) -> BranchAddress<'a> {
        BranchAddress { repository, branch }
    }

    #[test]
    fn a_recorded_push_is_remembered_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository("furedea/agent-platform");
        let other = repository("furedea/other");

        PushLedger::open(dir.path())
            .unwrap()
            .record(at(&repo, "feat/x"), &oid('a'))
            .unwrap();
        let reopened = PushLedger::open(dir.path()).unwrap();

        assert!(reopened.last_push_was(at(&repo, "feat/x"), &oid('a')));
        assert!(!reopened.last_push_was(at(&repo, "feat/x"), &oid('b')));
        assert!(!reopened.last_push_was(at(&repo, "feat/y"), &oid('a')));
        assert!(!reopened.last_push_was(at(&other, "feat/x"), &oid('a')));
    }

    #[test]
    fn a_push_is_remembered_even_when_the_ledger_file_cannot_be_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LEDGER_FILE);
        std::fs::write(&path, "").unwrap();
        let ledger = PushLedger {
            file: Mutex::new(File::open(&path).unwrap()),
            latest: Mutex::new(HashMap::new()),
        };
        let repo = repository("furedea/agent-platform");

        let written = ledger.record(at(&repo, "feat/x"), &oid('a'));

        assert!(written.is_err());
        assert!(ledger.last_push_was(at(&repo, "feat/x"), &oid('a')));
    }

    #[test]
    fn only_the_latest_push_to_a_branch_counts() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repository("furedea/agent-platform");
        let ledger = PushLedger::open(dir.path()).unwrap();

        ledger.record(at(&repo, "feat/x"), &oid('a')).unwrap();
        ledger.record(at(&repo, "feat/x"), &oid('b')).unwrap();
        let reopened = PushLedger::open(dir.path()).unwrap();

        assert!(!ledger.last_push_was(at(&repo, "feat/x"), &oid('a')));
        assert!(reopened.last_push_was(at(&repo, "feat/x"), &oid('b')));
    }

    #[test]
    fn a_line_that_is_not_text_costs_only_that_line() {
        let dir = tempfile::tempdir().unwrap();
        let entry = r#"{"repository":"furedea/repo","branch":"feat/x","oid":"cccccccccccccccccccccccccccccccccccccccc"}"#;
        let mut content = vec![0xff, 0xfe, b'\n'];
        content.extend_from_slice(entry.as_bytes());
        content.push(b'\n');
        std::fs::write(dir.path().join(LEDGER_FILE), content).unwrap();
        let repo = repository("furedea/repo");

        let ledger = PushLedger::open(dir.path()).unwrap();

        assert!(ledger.last_push_was(at(&repo, "feat/x"), &oid('c')));
    }

    #[test]
    fn repository_names_compare_ignoring_case_and_garbage_lines_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let entry = r#"{"repository":"furedea/repo","branch":"feat/x","oid":"cccccccccccccccccccccccccccccccccccccccc"}"#;
        std::fs::write(dir.path().join(LEDGER_FILE), format!("not json\n{entry}\n")).unwrap();
        let repo = repository("Furedea/Repo");

        let ledger = PushLedger::open(dir.path()).unwrap();

        assert!(ledger.last_push_was(at(&repo, "feat/x"), &oid('c')));
    }
}
