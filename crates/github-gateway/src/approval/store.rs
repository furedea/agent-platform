//! Approvals on disk: `state_dir/approvals/<id>/`, each with its record, the bundle it binds, the
//! diff of its workflow changes, and an append-only log of its states.
//!
//! A directory appears whole: it is written under a temporary name, synced, and renamed. Every
//! state is appended to `events.jsonl` and synced before the step it records is taken, so a
//! decision, a single use, an expiry, or a replacement holds across a restart. A log that breaks
//! the state rules, or a record whose digest is not the one logged when it was created, makes the
//! approval unusable rather than trusted.

mod log;

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use github_gateway_protocol::{ApprovalId, ApprovalRecord, ApprovalState, Sha256Digest};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use self::log::{Event, append_event, read_events, replay};
use super::canonical::{canonical_record, record_digest};
use super::clock::Clock;
use super::state::{is_final, may_become};

/// The directory of approvals inside the state directory.
const APPROVALS_DIR: &str = "approvals";
/// The prefix of a directory still being written.
const INCOMING_PREFIX: &str = ".incoming-";
const RECORD_FILE: &str = "record.json";
const BUNDLE_FILE: &str = "bundle";
const DIFF_FILE: &str = "workflow.diff";
const EVENTS_FILE: &str = "events.jsonl";
/// The reason logged for an approval the Gateway stopped using before it pushed.
const INTERRUPTED: &str = "the Gateway stopped before the push";

/// The approvals in one state directory.
#[derive(Debug)]
pub(crate) struct ApprovalStore {
    dir: PathBuf,
    clock: Clock,
    /// Held while an approval's state is read and changed, so two decisions cannot both see it
    /// pending.
    changes: Mutex<()>,
}

/// The store while one change holds its lock, at one moment.
struct Locked<'a> {
    dir: &'a Path,
    now: OffsetDateTime,
    _changing: MutexGuard<'a, ()>,
}

/// A state to log, and why for a failure.
#[derive(Debug, Clone, Copy)]
struct Step<'a> {
    to: ApprovalState,
    reason: Option<&'a str>,
}

/// An approval as stored: its record, the record's digest, and where it stands.
#[derive(Debug, Clone)]
pub(crate) struct StoredApproval {
    pub(crate) record: ApprovalRecord,
    pub(crate) digest: Sha256Digest,
    pub(crate) state: ApprovalState,
}

/// What [`ApprovalStore::create`] left pending, and what it superseded.
#[derive(Debug)]
pub(crate) struct Held {
    /// The pending approval of the push: the new one, or one that already bound the same push.
    pub(crate) approval: StoredApproval,
    /// Whether `approval` was created now.
    pub(crate) is_new: bool,
    pub(crate) superseded: Vec<StoredApproval>,
}

/// What a new approval binds besides its record.
#[derive(Debug)]
pub(crate) struct ApprovalContent<'a> {
    pub(crate) record: &'a ApprovalRecord,
    pub(crate) bundle: &'a [u8],
    pub(crate) workflow_diff: &'a [u8],
}

/// A state change to log.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Change<'a> {
    /// The states the approval must be in.
    pub(crate) from: &'a [ApprovalState],
    pub(crate) to: ApprovalState,
    /// Why, for a failure: an error code, never a token or request text.
    pub(crate) reason: Option<&'a str>,
}

/// Why the store did not do what was asked.
#[derive(Debug, thiserror::Error)]
pub(crate) enum StoreError {
    #[error("there is no approval {0}")]
    NotFound(String),
    #[error("the approval is {0:?}, so it cannot be decided or used")]
    NotPending(ApprovalState),
    #[error("the approval's record is not the one that was shown")]
    Mismatch,
    #[error("approval {id} is damaged: {why}")]
    Damaged { id: String, why: String },
    #[error("the approval store cannot be used: {0}")]
    Io(#[from] std::io::Error),
}

impl ApprovalStore {
    /// The approvals under `state_dir`, timed by `clock`, with any directory a crash left half
    /// written removed.
    pub(crate) fn open(state_dir: &Path, clock: Clock) -> std::io::Result<Self> {
        let dir = state_dir.join(APPROVALS_DIR);
        std::fs::create_dir_all(&dir)?;
        remove_incoming(&dir)?;
        Ok(Self {
            dir,
            clock,
            changes: Mutex::new(()),
        })
    }

    /// The current time, as the store reads it.
    pub(crate) fn now(&self) -> OffsetDateTime {
        self.clock.now()
    }

    /// Stores a new pending approval, and then marks every other pending approval of the same
    /// branch superseded. A pending approval of the same push is kept and returned instead, so
    /// pushing the same commits again does not replace what the owner may be approving.
    pub(crate) fn create(&self, content: &ApprovalContent<'_>) -> Result<Held, StoreError> {
        create_in(&self.locked(), content)
    }

    /// The approval `id`.
    pub(crate) fn load(&self, id: &ApprovalId) -> Result<StoredApproval, StoreError> {
        read_approval(&self.dir, id)
    }

    /// Every approval that can be read, oldest first.
    pub(crate) fn list(&self) -> Result<Vec<StoredApproval>, StoreError> {
        list_in(&self.dir)
    }

    /// The bundle approval `id` binds, while it is not final.
    pub(crate) fn bundle(&self, id: &ApprovalId) -> Result<Vec<u8>, StoreError> {
        Ok(std::fs::read(dir_of(&self.dir, id).join(BUNDLE_FILE))?)
    }

    /// The diff of approval `id`'s workflow changes.
    pub(crate) fn workflow_diff(&self, id: &ApprovalId) -> Result<Vec<u8>, StoreError> {
        Ok(std::fs::read(dir_of(&self.dir, id).join(DIFF_FILE))?)
    }

    /// Uses approval `id` once: it must be pending, unexpired, and have the record `digest`.
    pub(crate) fn consume(
        &self,
        id: &ApprovalId,
        digest: &Sha256Digest,
    ) -> Result<StoredApproval, StoreError> {
        consume_in(&self.locked(), id, digest)
    }

    /// Refuses approval `id`, which must be pending and unexpired.
    pub(crate) fn deny(&self, id: &ApprovalId) -> Result<StoredApproval, StoreError> {
        let locked = self.locked();
        let approval = unexpired_pending(&locked, id)?;
        append(&locked, approval, Step::to(ApprovalState::Denied))
    }

    /// Moves approval `id` as `change` says, if it is in one of `change.from`.
    pub(crate) fn advance(
        &self,
        id: &ApprovalId,
        change: Change<'_>,
    ) -> Result<StoredApproval, StoreError> {
        advance_in(&self.locked(), id, change)
    }

    /// Marks every pending approval whose time is up expired, and returns them.
    pub(crate) fn expire_due(&self) -> Result<Vec<StoredApproval>, StoreError> {
        expire_due_in(&self.locked())
    }

    /// Ends what a stopped Gateway left under way, and returns those approvals.
    pub(crate) fn recover(&self) -> Result<Vec<StoredApproval>, StoreError> {
        recover_in(&self.locked())
    }

    fn locked(&self) -> Locked<'_> {
        let changing = self.changes.lock().unwrap_or_else(PoisonError::into_inner);
        Locked {
            dir: &self.dir,
            now: self.clock.now(),
            _changing: changing,
        }
    }
}

impl Step<'_> {
    fn to(state: ApprovalState) -> Self {
        Self {
            to: state,
            reason: None,
        }
    }
}

fn create_in(locked: &Locked<'_>, content: &ApprovalContent<'_>) -> Result<Held, StoreError> {
    let record = content.record;
    if let Some(existing) = pending_of_same_push(locked, record)? {
        return Ok(Held {
            approval: existing,
            is_new: false,
            superseded: Vec::new(),
        });
    }
    let digest = record_digest(record).map_err(std::io::Error::other)?;
    let incoming = locked
        .dir
        .join(format!("{INCOMING_PREFIX}{}", record.approval_id.as_str()));
    write_new_approval(&incoming, content, &digest)?;
    std::fs::rename(&incoming, dir_of(locked.dir, &record.approval_id))?;
    sync_directory(locked.dir)?;
    Ok(Held {
        superseded: supersede(locked, record)?,
        is_new: true,
        approval: StoredApproval {
            record: record.clone(),
            digest,
            state: ApprovalState::Pending,
        },
    })
}

/// The unexpired pending approval that binds the same push as `record`, if there is one.
fn pending_of_same_push(
    locked: &Locked<'_>,
    record: &ApprovalRecord,
) -> Result<Option<StoredApproval>, StoreError> {
    Ok(pending(locked.dir)?
        .into_iter()
        .filter(|approval| !is_due(approval, locked.now))
        .find(|approval| is_same_push(&approval.record, record)))
}

/// Whether two records bind the same push: everything but their ID and times is equal.
fn is_same_push(record: &ApprovalRecord, other: &ApprovalRecord) -> bool {
    is_for_same_branch(record, other)
        && record.lease == other.lease
        && record.new_oid == other.new_oid
        && record.commits == other.commits
        && record.bundle_sha256 == other.bundle_sha256
        && record.workflow_changes == other.workflow_changes
        && record.workflow_diff_sha256 == other.workflow_diff_sha256
}

fn consume_in(
    locked: &Locked<'_>,
    id: &ApprovalId,
    digest: &Sha256Digest,
) -> Result<StoredApproval, StoreError> {
    let approval = unexpired_pending(locked, id)?;
    if &approval.digest != digest {
        return Err(StoreError::Mismatch);
    }
    append(locked, approval, Step::to(ApprovalState::Consumed))
}

fn advance_in(
    locked: &Locked<'_>,
    id: &ApprovalId,
    change: Change<'_>,
) -> Result<StoredApproval, StoreError> {
    let approval = read_approval(locked.dir, id)?;
    if !change.from.contains(&approval.state) || !may_become(approval.state, change.to) {
        return Err(StoreError::NotPending(approval.state));
    }
    let step = Step {
        to: change.to,
        reason: change.reason,
    };
    append(locked, approval, step)
}

fn expire_due_in(locked: &Locked<'_>) -> Result<Vec<StoredApproval>, StoreError> {
    pending(locked.dir)?
        .into_iter()
        .filter(|approval| is_due(approval, locked.now))
        .map(|approval| append(locked, approval, Step::to(ApprovalState::Expired)))
        .collect()
}

fn recover_in(locked: &Locked<'_>) -> Result<Vec<StoredApproval>, StoreError> {
    list_in(locked.dir)?
        .into_iter()
        .filter_map(|approval| interrupted_end(approval.state).map(|to| (approval, to)))
        .map(|(approval, to)| {
            let step = Step {
                to,
                reason: Some(INTERRUPTED),
            };
            append(locked, approval, step)
        })
        .collect()
}

/// Marks the pending approvals of `record`'s branch, other than `record`'s own, superseded.
fn supersede(
    locked: &Locked<'_>,
    record: &ApprovalRecord,
) -> Result<Vec<StoredApproval>, StoreError> {
    pending(locked.dir)?
        .into_iter()
        .filter(|approval| approval.record.approval_id != record.approval_id)
        .filter(|approval| is_for_same_branch(&approval.record, record))
        .map(|approval| append(locked, approval, Step::to(ApprovalState::Superseded)))
        .collect()
}

/// The approval `id` if it is pending and unexpired; one whose time is up is marked expired.
fn unexpired_pending(locked: &Locked<'_>, id: &ApprovalId) -> Result<StoredApproval, StoreError> {
    let approval = read_approval(locked.dir, id)?;
    if approval.state != ApprovalState::Pending {
        return Err(StoreError::NotPending(approval.state));
    }
    if is_due(&approval, locked.now) {
        append(locked, approval, Step::to(ApprovalState::Expired))?;
        return Err(StoreError::NotPending(ApprovalState::Expired));
    }
    Ok(approval)
}

/// Logs that `approval` is now in `step.to`, and drops its bundle once it is final.
fn append(
    locked: &Locked<'_>,
    mut approval: StoredApproval,
    step: Step<'_>,
) -> Result<StoredApproval, StoreError> {
    let dir = dir_of(locked.dir, &approval.record.approval_id);
    let event = Event {
        state: step.to,
        at: rfc3339(locked.now),
        record_digest: None,
        reason: step.reason.map(str::to_owned),
    };
    append_event(&dir.join(EVENTS_FILE), &event)?;
    approval.state = step.to;
    if is_final(step.to) {
        remove_bundle(&dir)?;
    }
    Ok(approval)
}

/// Every approval in `dir` that can be read, oldest first.
fn list_in(dir: &Path) -> Result<Vec<StoredApproval>, StoreError> {
    let mut approvals: Vec<StoredApproval> = ids_in(dir)?
        .iter()
        .filter_map(|id| read_approval(dir, id).map_err(report_unreadable).ok())
        .collect();
    approvals.sort_by(|left, right| left.record.created_at.cmp(&right.record.created_at));
    Ok(approvals)
}

fn pending(dir: &Path) -> Result<Vec<StoredApproval>, StoreError> {
    Ok(list_in(dir)?
        .into_iter()
        .filter(|approval| approval.state == ApprovalState::Pending)
        .collect())
}

/// The approvals in `dir`, by the names of their directories.
fn ids_in(dir: &Path) -> Result<Vec<ApprovalId>, StoreError> {
    let names = std::fs::read_dir(dir)?
        .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
        .collect::<std::io::Result<Vec<String>>>()?;
    Ok(names
        .into_iter()
        .filter_map(|name| ApprovalId::try_from(name).ok())
        .collect())
}

fn dir_of(dir: &Path, id: &ApprovalId) -> PathBuf {
    dir.join(id.as_str())
}

/// Where an approval a stopped Gateway left in `state` ends: a consumed one never reached the push,
/// and a dispatched one may have.
fn interrupted_end(state: ApprovalState) -> Option<ApprovalState> {
    match state {
        ApprovalState::Consumed => Some(ApprovalState::Failed),
        ApprovalState::Dispatched => Some(ApprovalState::Unknown),
        ApprovalState::Pending
        | ApprovalState::Pushed
        | ApprovalState::Failed
        | ApprovalState::Unknown
        | ApprovalState::Denied
        | ApprovalState::Expired
        | ApprovalState::Superseded => None,
    }
}

/// Writes the files of a new approval into `incoming` and syncs them.
fn write_new_approval(
    incoming: &Path,
    content: &ApprovalContent<'_>,
    digest: &Sha256Digest,
) -> Result<(), StoreError> {
    std::fs::create_dir_all(incoming)?;
    let record = canonical_record(content.record).map_err(std::io::Error::other)?;
    write_synced(&incoming.join(RECORD_FILE), &record)?;
    write_synced(&incoming.join(BUNDLE_FILE), content.bundle)?;
    write_synced(&incoming.join(DIFF_FILE), content.workflow_diff)?;
    let created = Event {
        state: ApprovalState::Pending,
        at: content.record.created_at.clone(),
        record_digest: Some(digest.clone()),
        reason: None,
    };
    append_event(&incoming.join(EVENTS_FILE), &created)?;
    sync_directory(incoming)?;
    Ok(())
}

/// Reads and checks approval `id` among the approvals in `dir`.
fn read_approval(dir: &Path, id: &ApprovalId) -> Result<StoredApproval, StoreError> {
    let dir = dir_of(dir, id);
    let damaged = |why: &str| StoreError::Damaged {
        id: id.as_str().to_owned(),
        why: why.to_owned(),
    };
    let bytes = match std::fs::read(dir.join(RECORD_FILE)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(StoreError::NotFound(id.as_str().to_owned()));
        }
        read => read?,
    };
    let record: ApprovalRecord =
        serde_json::from_slice(&bytes).map_err(|_| damaged("the record does not parse"))?;
    if &record.approval_id != id {
        return Err(damaged("the record is another approval's"));
    }
    let digest = record_digest(&record).map_err(|_| damaged("the record has no digest"))?;
    let state = replay(&read_events(&dir.join(EVENTS_FILE))?, &digest).map_err(damaged)?;
    Ok(StoredApproval {
        record,
        digest,
        state,
    })
}

fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn sync_directory(dir: &Path) -> std::io::Result<()> {
    File::open(dir)?.sync_all()
}

/// Removes the bundle of an approval that has ended; it is never pushed again.
fn remove_bundle(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(dir.join(BUNDLE_FILE)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        Err(_) | Ok(()) => Ok(()),
    }
}

/// Removes directories a crash left half written.
fn remove_incoming(dir: &Path) -> std::io::Result<()> {
    let paths = std::fs::read_dir(dir)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<PathBuf>>>()?;
    paths
        .iter()
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(INCOMING_PREFIX))
        })
        .try_for_each(std::fs::remove_dir_all)
}

/// Whether `approval`, pending, has reached its expiry. An expiry that does not parse counts as
/// reached.
fn is_due(approval: &StoredApproval, now: OffsetDateTime) -> bool {
    OffsetDateTime::parse(&approval.record.expires_at, &Rfc3339)
        .map_or(true, |expires_at| now >= expires_at)
}

/// Whether two records push to the same branch; repository names compare ignoring case.
fn is_for_same_branch(record: &ApprovalRecord, other: &ApprovalRecord) -> bool {
    record
        .repository
        .as_str()
        .eq_ignore_ascii_case(other.repository.as_str())
        && record.branch == other.branch
}

fn report_unreadable(error: StoreError) -> StoreError {
    eprintln!("github-gateway: skipping an approval: {error}");
    error
}

/// The time as RFC 3339.
pub(crate) fn rfc3339(time: OffsetDateTime) -> String {
    time.format(&Rfc3339).unwrap_or_default()
}

#[cfg(test)]
mod tests;
