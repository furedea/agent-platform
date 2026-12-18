//! Local git repositories standing in for GitHub's: bare remotes, and the working copies an
//! agent would make commits and bundles in.

use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// The bare repositories that act as GitHub's remotes, one per `owner/name`.
#[derive(Debug)]
pub struct Remotes {
    root: PathBuf,
}

/// A working copy of a repository, where an agent commits.
#[derive(Debug)]
pub struct Work {
    dir: PathBuf,
}

/// A bundle of a branch and the commit it ends at, ready to push.
#[derive(Debug, Clone)]
pub struct Prepared {
    /// The bundle in base64.
    pub bundle: String,
    /// The commit the branch ends at.
    pub new_oid: String,
}

/// Runs `git` in `dir`, with no user or system configuration, and returns its trimmed output.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = run(dir, args);
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// Runs `git` in `dir` and reports whether it succeeded.
pub fn git_succeeds(dir: &Path, args: &[&str]) -> bool {
    run(dir, args).status.success()
}

fn run(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .current_dir(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "kaito")
        .env("GIT_AUTHOR_EMAIL", "kaito@example.com")
        .env("GIT_COMMITTER_NAME", "kaito")
        .env("GIT_COMMITTER_EMAIL", "kaito@example.com")
        .env("LC_ALL", "C")
        .output()
        .unwrap()
}

impl Remotes {
    /// Remotes kept under `root`.
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// The URL template that points the Gateway at these remotes.
    pub fn template(&self) -> String {
        format!("{}/{{repository}}.git", self.root.display())
    }

    /// The directory of a remote.
    pub fn path(&self, repository: &str) -> PathBuf {
        self.root.join(format!("{repository}.git"))
    }

    /// Creates a remote whose `main` holds one commit, and returns a working copy of it.
    pub fn create(&self, repository: &str) -> Work {
        let path = self.path(repository);
        std::fs::create_dir_all(&path).unwrap();
        git(
            &path,
            &["init", "--bare", "--quiet", "--initial-branch=main"],
        );
        let work = self.clone_of(repository);
        work.commit("README.md", "# project\n");
        work.git(&["push", "--quiet", "origin", "main"]);
        work
    }

    /// A new working copy of the remote.
    pub fn clone_of(&self, repository: &str) -> Work {
        let dir = self.root.join(format!("work-{}", self.next_work_number()));
        let remote = self.path(repository);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["clone", "--quiet", &remote.to_string_lossy(), "."]);
        Work { dir }
    }

    /// Where a branch of a remote points, if it exists.
    pub fn tip(&self, repository: &str, branch: &str) -> Option<String> {
        let reference = format!("refs/heads/{branch}");
        let path = self.path(repository);
        let found = git_succeeds(&path, &["rev-parse", "--verify", "--quiet", &reference]);
        found.then(|| git(&path, &["rev-parse", &reference]))
    }

    /// Adds `count` branches, all at the tip of `main`, by writing them straight into the remote's
    /// packed refs.
    pub fn add_branches(&self, repository: &str, count: usize) {
        let path = self.path(repository);
        let main = git(&path, &["rev-parse", "main"]);
        let existing = git(&path, &["pack-refs", "--all"]);
        let packed = std::fs::read_to_string(path.join("packed-refs")).unwrap_or(existing);
        let lines: Vec<String> = (0..count)
            .map(|index| format!("{main} refs/heads/chore/bot-{index}\n"))
            .collect();
        let lines = lines.concat();
        std::fs::write(path.join("packed-refs"), format!("{packed}{lines}")).unwrap();
    }

    /// Installs a `pre-receive` hook in a remote, as GitHub's own receive hooks would act.
    pub fn install_pre_receive(&self, repository: &str, script: &str) {
        let hook = self.path(repository).join("hooks").join("pre-receive");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, script).unwrap();
        make_executable(&hook);
    }

    fn next_work_number(&self) -> usize {
        std::fs::read_dir(&self.root).unwrap().count()
    }
}

#[cfg(unix)]
fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;

    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Work {
    /// The directory of the working copy.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Runs `git` in the working copy and returns its trimmed output.
    pub fn git(&self, args: &[&str]) -> String {
        git(&self.dir, args)
    }

    /// Writes a file and stages it.
    pub fn write(&self, file: &str, content: &str) {
        let path = self.dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
        self.git(&["add", "--all"]);
    }

    /// Commits what is staged, returning the new commit's ID.
    pub fn commit_staged(&self, message: &str) -> String {
        self.git(&["commit", "--quiet", "--message", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// Commits a file, returning the new commit's ID.
    pub fn commit(&self, file: &str, content: &str) -> String {
        self.write(file, content);
        self.commit_staged(&format!("feat: change {file}"))
    }

    /// Starts a branch at `start`.
    pub fn branch_from(&self, branch: &str, start: &str) {
        self.git(&["checkout", "--quiet", "-B", branch, start]);
    }

    /// A bundle of `range`, which names the branch and what the remote already has, such as
    /// `main..feat/x`, ready to push the branch's tip.
    pub fn prepare(&self, range: &str, branch: &str) -> Prepared {
        let file = self.dir.join("push.bundle");
        self.git(&[
            "bundle",
            "create",
            "--quiet",
            &file.to_string_lossy(),
            range,
        ]);
        let new_oid = self.git(&["rev-parse", branch]);
        let bundle = STANDARD.encode(std::fs::read(&file).unwrap());
        Prepared { bundle, new_oid }
    }

    /// Adds a root commit that shares no history with the repository.
    pub fn orphan_commit(&self, branch: &str) -> String {
        self.git(&["checkout", "--quiet", "--orphan", branch]);
        self.git(&["rm", "--quiet", "--force", "-r", "--ignore-unmatch", "."]);
        self.commit("unrelated.txt", "alone\n")
    }

    /// Writes a commit object that git's strict checks reject, though git can still walk it: its
    /// author line has no timezone.
    pub fn malformed_commit(&self, parent: &str) -> String {
        let tree = self.git(&["rev-parse", &format!("{parent}^{{tree}}")]);
        let identity = "kaito <kaito@example.com> 1700000000";
        let body = format!(
            "tree {tree}\nparent {parent}\nauthor {identity}\ncommitter {identity} +0000\n\nbad\n"
        );
        let file = self.dir.join("bad-commit.txt");
        std::fs::write(&file, body).unwrap();
        let path = file.to_string_lossy().into_owned();
        self.git(&["hash-object", "-t", "commit", "-w", "--literally", &path])
    }

    /// Pushes a local branch to the remote directly, as someone other than the Gateway would.
    pub fn push_directly(&self, branch: &str) {
        let refspec = format!("+{branch}:refs/heads/{branch}");
        self.git(&["push", "--quiet", "origin", &refspec]);
    }
}
