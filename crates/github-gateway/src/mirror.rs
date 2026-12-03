//! The Gateway's own bare mirror of each repository it pushes to or fetches from.
//!
//! A mirror lives under the Gateway's directory and is configured only by the Gateway. Agent
//! content enters a mirror as bundle bytes and never as a repository the Gateway reads
//! configuration from. One request at a time works on a repository's mirror.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use github_gateway_protocol::{BranchName, ObjectId, Repository};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

use crate::config::RemoteTemplate;
use crate::error::{Outcome, Refusal};
use crate::git::{Git, GitFailure, Remote};
use crate::token::Token;

/// The directory of a mirror that holds the objects of the push in progress.
const QUARANTINE_DIR: &str = "quarantine";
/// The refspec that makes a mirror's branches equal to the remote's.
const MIRROR_BRANCHES: &str = "+refs/heads/*:refs/heads/*";

/// The mirrors of every repository.
#[derive(Debug)]
pub(crate) struct Mirrors {
    dir: PathBuf,
    template: RemoteTemplate,
    locks: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
}

/// A repository's mirror, held by one request until it is dropped.
#[derive(Debug)]
pub(crate) struct Mirror {
    git: Git,
    remote: Remote,
    _held: OwnedMutexGuard<()>,
}

impl Mirrors {
    /// The mirrors under `dir`, for remotes at the URLs `template` names.
    pub(crate) fn new(dir: PathBuf, template: RemoteTemplate) -> Self {
        Self {
            dir,
            template,
            locks: Mutex::new(HashMap::new()),
        }
    }

    /// Takes the mirror of `repository`, creating it when it does not exist yet, and waits when
    /// another request holds it.
    pub(crate) async fn open(&self, repository: &Repository, token: Token) -> Outcome<Mirror> {
        let key = repository.as_str().to_ascii_lowercase();
        let held = lock_for(&self.locks, &key).lock_owned().await;
        let git = Git::at(self.dir.join(format!("{key}.git")));
        ensure_initialized(&git).await?;
        Ok(Mirror {
            git,
            remote: Remote::new(self.template.url_for(repository), token),
            _held: held,
        })
    }
}

impl Mirror {
    /// The mirror's repository.
    pub(crate) fn git(&self) -> &Git {
        &self.git
    }

    /// The repository's remote.
    pub(crate) fn remote(&self) -> &Remote {
        &self.remote
    }

    /// Makes the mirror's branches equal to the remote's.
    pub(crate) async fn sync(&self) -> Outcome<()> {
        let url = self.remote.url();
        let args = [
            "fetch",
            "--quiet",
            "--no-tags",
            "--prune",
            url,
            MIRROR_BRANCHES,
        ];
        let fetched = self.git.run_remote(&self.remote, &args).await;
        fetched
            .map(|_| ())
            .map_err(|failure| sync_refusal(&failure))
    }

    /// Where `branch` points in the mirror, if it exists.
    pub(crate) async fn tip(&self, branch: &str) -> Outcome<Option<ObjectId>> {
        let name = BranchName::try_from(branch.to_owned())
            .map_err(|_| Refusal::not_found(format!("{branch:?} is not a branch name")))?;
        let spec = format!("refs/heads/{}^{{commit}}", name.as_str());
        let answer = self
            .git
            .run(&["rev-parse", "--verify", "--quiet", &spec])
            .await;
        tip_from(answer)
    }

    /// Every branch tip of the mirror.
    pub(crate) async fn tips(&self) -> Outcome<Vec<ObjectId>> {
        let listed = self
            .git
            .run(&["for-each-ref", "--format=%(objectname)", "refs/heads/"])
            .await
            .map_err(|failure| internal("cannot list the mirror", &failure))?;
        String::from_utf8_lossy(&listed)
            .lines()
            .map(|line| parse_object_id(line.as_bytes()))
            .collect()
    }
}

/// Sends the objects of everything the mirror does next to a directory of their own, so objects
/// of a request the Gateway refuses never become part of the mirror. Call [`release_quarantine`]
/// when the request is done, whatever its outcome.
pub(crate) async fn quarantine(mirror: &mut Mirror) -> Outcome<()> {
    let directory = mirror.git.dir().join(QUARANTINE_DIR);
    remove_directory(&directory).await?;
    tokio::fs::create_dir_all(directory.join("pack"))
        .await
        .map_err(|error| Refusal::internal(format!("cannot create the quarantine: {error}")))?;
    mirror.git = mirror.git.quarantined(directory);
    Ok(())
}

/// Throws away what the quarantine holds, and goes back to the mirror's own objects.
pub(crate) async fn release_quarantine(mirror: &mut Mirror) {
    mirror.git = mirror.git.unquarantined();
    let directory = mirror.git.dir().join(QUARANTINE_DIR);
    if let Err(refusal) = remove_directory(&directory).await {
        eprintln!("github-gateway: cannot remove the quarantine: {refusal:?}");
    }
}

async fn remove_directory(directory: &std::path::Path) -> Outcome<()> {
    match tokio::fs::remove_dir_all(directory).await {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(Refusal::internal(
            format!("cannot remove the quarantine: {error}"),
        )),
        Err(_) | Ok(()) => Ok(()),
    }
}

/// The object ID in `output`, a line git printed.
pub(crate) fn parse_object_id(output: &[u8]) -> Outcome<ObjectId> {
    let text = String::from_utf8_lossy(output).trim().to_owned();
    ObjectId::try_from(text)
        .map_err(|_| Refusal::internal("git printed something that is not an object ID"))
}

/// The refusal for a git command of the Gateway's own that failed.
pub(crate) fn internal(what: &str, failure: &GitFailure) -> Refusal {
    Refusal::internal(format!("{what}: {}", failure.stderr))
}

/// The lock of one repository's mirror.
fn lock_for(locks: &Mutex<HashMap<String, Arc<AsyncMutex<()>>>>, key: &str) -> Arc<AsyncMutex<()>> {
    let mut locks = locks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(locks.entry(key.to_owned()).or_default())
}

/// The tip `git rev-parse --verify --quiet` found; it exits 1, silently, for a missing ref.
fn tip_from(answer: Result<Vec<u8>, GitFailure>) -> Outcome<Option<ObjectId>> {
    match answer {
        Ok(output) => parse_object_id(&output).map(Some),
        Err(failure) if failure.code == Some(1) && failure.stderr.is_empty() => Ok(None),
        Err(failure) => Err(internal("cannot read the mirror", &failure)),
    }
}

/// Creates the bare repository of a mirror when it is missing.
async fn ensure_initialized(git: &Git) -> Outcome<()> {
    if git.dir().join("HEAD").exists() {
        return Ok(());
    }
    let parent = git.dir().parent().unwrap_or(git.dir());
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|error| Refusal::internal(format!("cannot create the mirror: {error}")))?;
    let created = git.run(&["init", "--bare", "--quiet"]).await;
    created
        .map(|_| ())
        .map_err(|failure| internal("cannot create the mirror", &failure))
}

/// The refusal for a fetch that failed: a missing repository, or a remote that is out of reach.
fn sync_refusal(failure: &GitFailure) -> Refusal {
    let missing = [
        "not found",
        "does not appear to be a git repository",
        "does not exist",
    ]
    .iter()
    .any(|text| failure.mentions(text));
    if missing {
        Refusal::not_found("the repository does not exist or is not visible to the Gateway")
    } else {
        Refusal::unavailable(format!("cannot fetch from GitHub: {}", failure.stderr))
    }
}
