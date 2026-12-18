//! The caller's own git repository: where a push's bundle is made and a fetch's bundle lands.
//!
//! gh-gw runs `git` here as the agent itself, and only commands that read objects and refs
//! (`rev-parse`, `rev-list`, `for-each-ref`, `bundle create`) or add the objects of a bundle file
//! and write refs (`bundle unbundle`, `update-ref`), with hooks, the file system monitor, and the
//! lazy fetching of a partial clone turned off, so its own bookkeeping runs no program the
//! repository configures and reaches no remote. The Gateway never sees this repository; it
//! receives only the bundle bytes.

use std::path::{Path, PathBuf};
use std::process::Command;

use github_gateway_protocol::{AgentBranchName, FetchedBranch, ObjectId};

/// Options that keep a git command from running hooks or a file system monitor the repository
/// configures.
const NO_REPOSITORY_PROGRAMS: [&str; 4] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.fsmonitor=false",
];

/// A git repository the agent works in.
#[derive(Debug)]
pub(crate) struct Worktree {
    dir: PathBuf,
}

/// A remote of the repository, seen through its remote-tracking refs: what GitHub held the
/// last time the agent looked.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Remote<'a> {
    worktree: &'a Worktree,
    name: &'a str,
}

/// Why a git command in the agent's repository failed.
#[derive(Debug, thiserror::Error)]
pub enum GitError {
    /// `git` could not be started.
    #[error("cannot run git: {0}")]
    Spawn(#[source] std::io::Error),
    /// `git` ran and failed.
    #[error("git {command} failed in {}: {stderr}", dir.display())]
    Failed {
        /// The arguments, joined by spaces.
        command: String,
        /// The repository it ran in.
        dir: PathBuf,
        /// What git wrote to standard error.
        stderr: String,
    },
    /// The fetched bundle could not be stored for `git bundle unbundle`.
    #[error("cannot store the fetched bundle at {path}: {source}")]
    Store {
        /// Where it was to be stored.
        path: PathBuf,
        /// Why it could not be.
        source: std::io::Error,
    },
    /// `git` printed something other than an object ID where one was expected.
    #[error("git printed {0:?} where an object ID was expected")]
    NotAnObjectId(String),
}

impl Worktree {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The commit the local branch points to.
    pub(crate) fn branch_tip(&self, branch: &AgentBranchName) -> Result<ObjectId, GitError> {
        let spec = format!("refs/heads/{}^{{commit}}", branch.as_str());
        object_id(&self.git(&["rev-parse", "--verify", &spec])?)
    }

    /// The remote called `name`, such as `origin`.
    pub(crate) fn remote<'a>(&'a self, name: &'a str) -> Remote<'a> {
        Remote {
            worktree: self,
            name,
        }
    }

    /// A bundle of the local branch without the commits that `known` reaches.
    fn bundle(&self, branch: &AgentBranchName, known: &str) -> Result<Vec<u8>, GitError> {
        let reference = format!("refs/heads/{}", branch.as_str());
        let excluded = excluded_from_push(self, &reference, known)?;
        let mut args = vec!["bundle", "create", "--quiet", "-", reference.as_str()];
        let excluded: Vec<&str> = excluded.lines().collect();
        args.extend((!excluded.is_empty()).then_some("--not"));
        args.extend(excluded);
        let output = self.run(&args)?;
        self.checked(&args, output).map(|output| output.stdout)
    }

    /// A bundle of the local branch with its whole history, which needs nothing the Gateway's
    /// mirror may lack.
    pub(crate) fn self_contained_bundle(
        &self,
        branch: &AgentBranchName,
    ) -> Result<Vec<u8>, GitError> {
        self.bundle(branch, "")
    }

    /// Stores `bundle` in the repository's git directory for the time `use_file` takes.
    fn with_bundle_file<T>(
        &self,
        bundle: &[u8],
        use_file: impl FnOnce(&Path) -> Result<T, GitError>,
    ) -> Result<T, GitError> {
        let git_dir = PathBuf::from(self.git(&["rev-parse", "--absolute-git-dir"])?.trim());
        let path = git_dir.join(format!("gh-gw-fetch-{}.bundle", std::process::id()));
        std::fs::write(&path, bundle).map_err(|source| GitError::Store {
            path: path.clone(),
            source,
        })?;
        let used = use_file(&path);
        // The file is named for this process, so one left behind is overwritten by the next
        // fetch of a process with the same ID and harms nothing meanwhile.
        let _ = std::fs::remove_file(&path);
        used
    }

    /// Adds the objects of the bundle file at `bundle` to the repository. `bundle unbundle`
    /// reads only that file: unlike `fetch`, it resolves no URL and contacts no remote, so no
    /// `url.*.insteadOf`, transport command, or submodule setting can redirect it.
    fn unbundle(&self, bundle: &Path) -> Result<(), GitError> {
        let bundle = bundle.to_string_lossy();
        self.git(&["bundle", "unbundle", &bundle]).map(|_| ())
    }

    /// Runs `git` and returns its standard output, or the failure.
    fn git(&self, args: &[&str]) -> Result<String, GitError> {
        let output = self.checked(args, self.run(args)?)?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// The output of a command that succeeded, or the failure it reports.
    fn checked(
        &self,
        args: &[&str],
        output: std::process::Output,
    ) -> Result<std::process::Output, GitError> {
        let succeeded = output.status.success();
        succeeded.then_some(()).ok_or_else(|| GitError::Failed {
            command: args.join(" "),
            dir: self.dir.clone(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })?;
        Ok(output)
    }

    fn run(&self, args: &[&str]) -> Result<std::process::Output, GitError> {
        Command::new("git")
            .current_dir(&self.dir)
            .args(NO_REPOSITORY_PROGRAMS)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_COMMON_DIR")
            .env("GIT_NO_LAZY_FETCH", "1")
            .args(args)
            .output()
            .map_err(GitError::Spawn)
    }
}

impl Remote<'_> {
    /// The commit the remote-tracking ref of `branch` points to, if it exists.
    pub(crate) fn tip(&self, branch: &str) -> Result<Option<ObjectId>, GitError> {
        let spec = format!("{}^{{commit}}", self.tracking_ref(branch));
        let args = ["rev-parse", "--verify", "--quiet", spec.as_str()];
        let output = self.worktree.run(&args)?;
        let found = output.status.success();
        found
            .then(|| object_id(&String::from_utf8_lossy(&output.stdout)))
            .transpose()
    }

    /// A bundle of the local branch without the commits any remote-tracking ref of this remote
    /// reaches, which the Gateway's mirror of GitHub already holds.
    pub(crate) fn bundle_for_push(&self, branch: &AgentBranchName) -> Result<Vec<u8>, GitError> {
        let pattern = format!("refs/remotes/{}/", self.name);
        let known = self
            .worktree
            .git(&["for-each-ref", "--format=%(objectname)", &pattern])?;
        self.worktree.bundle(branch, &known)
    }

    /// Points the remote-tracking ref of `branch` at `oid`, as `git push` does after a push.
    pub(crate) fn set_tip(&self, branch: &str, oid: &ObjectId) -> Result<(), GitError> {
        let reference = self.tracking_ref(branch);
        self.worktree
            .git(&["update-ref", &reference, oid.as_str()])
            .map(|_| ())
    }

    /// Adds the objects of `bundle` to the repository and points this remote's tracking ref of
    /// each fetched branch at its tip, replacing what was there.
    pub(crate) fn import_bundle(
        &self,
        bundle: &[u8],
        tips: &[FetchedBranch],
    ) -> Result<(), GitError> {
        self.worktree
            .with_bundle_file(bundle, |path| self.worktree.unbundle(path))?;
        tips.iter()
            .try_for_each(|tip| self.set_tip(tip.branch.as_str(), &tip.oid))
    }

    /// The remote-tracking ref of `branch`, such as `refs/remotes/origin/feat/x`.
    fn tracking_ref(&self, branch: &str) -> String {
        format!("refs/remotes/{}/{branch}", self.name)
    }
}

/// The commits a push bundle of `reference` leaves out: those `known` reaches, or, when that is
/// every commit of the branch (a new branch at a commit GitHub has, or a push repeated), the
/// tip's parents, so the bundle still carries the tip the Gateway must find.
fn excluded_from_push(
    worktree: &Worktree,
    reference: &str,
    known: &str,
) -> Result<String, GitError> {
    let mut args = vec!["rev-list", "--max-count=1", reference];
    args.extend((!known.trim().is_empty()).then_some("--not"));
    args.extend(known.lines());
    if worktree.git(&args)?.trim().is_empty() {
        worktree.git(&["rev-parse", &format!("{reference}^@")])
    } else {
        Ok(known.to_owned())
    }
}

fn object_id(text: &str) -> Result<ObjectId, GitError> {
    let trimmed = text.trim();
    ObjectId::try_from(trimmed.to_owned()).map_err(|_| GitError::NotAnObjectId(trimmed.to_owned()))
}

#[cfg(test)]
mod tests {
    use github_gateway_test_support::git_fixture::git;

    use super::*;

    /// The header of a bundle: its signature, prerequisites, and refs, up to the empty line.
    fn header(bundle: &[u8]) -> Vec<String> {
        String::from_utf8_lossy(bundle)
            .lines()
            .take_while(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn a_push_bundle_holds_the_branch_without_what_the_remote_tracking_refs_reach() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        git(path, &["init", "--quiet", "--initial-branch=main"]);
        git(path, &["commit", "--quiet", "--allow-empty", "-m", "first"]);
        let known = git(path, &["rev-parse", "HEAD"]);
        git(path, &["update-ref", "refs/remotes/origin/main", &known]);
        git(path, &["checkout", "--quiet", "-b", "feat/x"]);
        git(
            path,
            &["commit", "--quiet", "--allow-empty", "-m", "second"],
        );
        let tip = git(path, &["rev-parse", "HEAD"]);
        let branch = AgentBranchName::try_from("feat/x".to_owned()).unwrap();

        let worktree = Worktree::new(path.to_path_buf());
        let bundle = worktree.remote("origin").bundle_for_push(&branch).unwrap();

        let lines = header(&bundle);
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with(&format!("-{known}"))),
            "{lines:?}"
        );
        let refs: Vec<&String> = lines
            .iter()
            .filter(|line| line.contains(" refs/"))
            .collect();
        assert_eq!(refs, [&format!("{tip} refs/heads/feat/x")]);
    }
}
