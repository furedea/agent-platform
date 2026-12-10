//! The approval store's contract: a decision, a single use, an expiry, and a replacement each
//! hold across a restart, and a store that was tampered with is not trusted.

use std::fs::OpenOptions;
use std::io::Write;
use std::sync::{Arc, Mutex};

use github_gateway_protocol::{ApprovalId, ApprovalRecord, ApprovalState, ObjectId};
use serde_json::json;
use time::{Duration, OffsetDateTime};

use super::log::{Event, append_event};
use super::*;

const CREATED_AT: &str = "2026-12-10T09:00:00Z";
const EXPIRES_AT: &str = "2026-12-10T09:15:00Z";

fn id(digit: char) -> ApprovalId {
    ApprovalId::try_from(digit.to_string().repeat(32)).unwrap()
}

fn record(approval: char, repository: &str, branch: &str) -> ApprovalRecord {
    serde_json::from_value(json!({
        "schema": "github-gateway/approval-record/v1",
        "approval_id": id(approval).as_str(),
        "repository": repository,
        "branch": branch,
        "lease": {"expect": "absent"},
        "new_oid": "b".repeat(40),
        "commits": ["b".repeat(40)],
        "bundle_sha256": "1".repeat(64),
        "workflow_changes": [
            {"commit": "b".repeat(40), "path": ".github/workflows/ci.yml", "change": "added"}
        ],
        "workflow_diff_sha256": "2".repeat(64),
        "created_at": CREATED_AT,
        "expires_at": EXPIRES_AT,
    }))
    .unwrap()
}

fn at(text: &str) -> OffsetDateTime {
    OffsetDateTime::parse(text, &Rfc3339).unwrap()
}

fn before_expiry() -> OffsetDateTime {
    at(EXPIRES_AT) - Duration::seconds(1)
}

/// The time the stores of a test read, which the test sets; it starts at [`CREATED_AT`].
#[derive(Clone)]
struct Now(Arc<Mutex<OffsetDateTime>>);

impl Now {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(at(CREATED_AT))))
    }

    fn set(&self, time: OffsetDateTime) {
        *self.0.lock().unwrap() = time;
    }

    fn clock(&self) -> Clock {
        let now = self.0.clone();
        Clock::from_fn(move || *now.lock().unwrap())
    }
}

/// A store in `dir` that reads the time from `now`, as one opened after a restart would.
fn open(dir: &Path, now: &Now) -> ApprovalStore {
    ApprovalStore::open(dir, now.clock()).unwrap()
}

fn create(store: &ApprovalStore, record: &ApprovalRecord) -> Sha256Digest {
    let content = ApprovalContent {
        record,
        bundle: b"bundle bytes",
        workflow_diff: b"diff --git a/x b/x\n",
    };
    store.create(&content).unwrap().approval.digest
}

fn events_of(dir: &Path, approval: char) -> PathBuf {
    dir.join("approvals")
        .join(id(approval).as_str())
        .join(EVENTS_FILE)
}

fn state_after_restart(dir: &Path, approval: char) -> ApprovalState {
    open(dir, &Now::new()).load(&id(approval)).unwrap().state
}

#[test]
fn a_new_approval_is_pending_and_reads_back_whole_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let now = Now::new();
    let store = open(dir.path(), &now);
    let digest = create(&store, &record('a', "furedea/repo", "ci/x"));

    let reopened = open(dir.path(), &now);
    let approval = reopened.load(&id('a')).unwrap();

    assert_eq!(approval.state, ApprovalState::Pending);
    assert_eq!(approval.digest, digest);
    assert_eq!(approval.record, record('a', "furedea/repo", "ci/x"));
    assert_eq!(reopened.bundle(&id('a')).unwrap(), b"bundle bytes");
    assert_eq!(
        reopened.workflow_diff(&id('a')).unwrap(),
        b"diff --git a/x b/x\n"
    );
}

#[test]
fn an_approval_is_consumed_once_even_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let now = Now::new();
    let store = open(dir.path(), &now);
    let digest = create(&store, &record('a', "furedea/repo", "ci/x"));

    store.consume(&id('a'), &digest).unwrap();
    let again = open(dir.path(), &now).consume(&id('a'), &digest);

    assert!(matches!(
        again,
        Err(StoreError::NotPending(ApprovalState::Consumed))
    ));
    assert_eq!(
        state_after_restart(dir.path(), 'a'),
        ApprovalState::Consumed
    );
}

#[test]
fn a_digest_of_another_record_does_not_consume_the_approval() {
    let dir = tempfile::tempdir().unwrap();
    let now = Now::new();
    let store = open(dir.path(), &now);
    create(&store, &record('a', "furedea/repo", "ci/x"));
    let other = record_digest(&record('b', "furedea/repo", "ci/x")).unwrap();

    let consumed = store.consume(&id('a'), &other);

    assert!(matches!(consumed, Err(StoreError::Mismatch)));
    assert_eq!(state_after_restart(dir.path(), 'a'), ApprovalState::Pending);
}

#[test]
fn an_approval_used_at_its_expiry_expires_instead_and_stays_expired_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let now = Now::new();
    let store = open(dir.path(), &now);
    let digest = create(&store, &record('a', "furedea/repo", "ci/x"));

    now.set(at(EXPIRES_AT));
    let consumed = store.consume(&id('a'), &digest);
    now.set(before_expiry());
    let later = open(dir.path(), &now).consume(&id('a'), &digest);

    assert!(matches!(
        consumed,
        Err(StoreError::NotPending(ApprovalState::Expired))
    ));
    assert!(matches!(
        later,
        Err(StoreError::NotPending(ApprovalState::Expired))
    ));
    assert!(store.bundle(&id('a')).is_err(), "the bundle was kept");
}

#[test]
fn due_approvals_expire_in_a_sweep_and_others_stay_pending() {
    let dir = tempfile::tempdir().unwrap();
    let now = Now::new();
    let store = open(dir.path(), &now);
    create(&store, &record('a', "furedea/repo", "ci/x"));

    now.set(before_expiry());
    let early = store.expire_due().unwrap();
    now.set(at(EXPIRES_AT));
    let due = store.expire_due().unwrap();

    assert!(early.is_empty());
    assert_eq!(due.len(), 1);
    assert_eq!(state_after_restart(dir.path(), 'a'), ApprovalState::Expired);
}

#[test]
fn a_new_approval_supersedes_the_pending_ones_of_its_branch_only() {
    let dir = tempfile::tempdir().unwrap();
    let now = Now::new();
    let store = open(dir.path(), &now);
    create(&store, &record('a', "furedea/repo", "ci/x"));
    create(&store, &record('b', "furedea/repo", "ci/other"));

    let mut newer = record('c', "Furedea/Repo", "ci/x");
    newer.new_oid = ObjectId::try_from("c".repeat(40)).unwrap();
    let content = ApprovalContent {
        record: &newer,
        bundle: b"newer",
        workflow_diff: b"",
    };
    let superseded = store.create(&content).unwrap().superseded;

    assert_eq!(superseded.len(), 1);
    assert_eq!(superseded[0].record.approval_id, id('a'));
    assert_eq!(
        state_after_restart(dir.path(), 'a'),
        ApprovalState::Superseded
    );
    assert_eq!(state_after_restart(dir.path(), 'b'), ApprovalState::Pending);
    assert_eq!(state_after_restart(dir.path(), 'c'), ApprovalState::Pending);
}

#[test]
fn a_denied_approval_cannot_be_used_or_denied_again() {
    let dir = tempfile::tempdir().unwrap();
    let now = Now::new();
    let store = open(dir.path(), &now);
    let digest = create(&store, &record('a', "furedea/repo", "ci/x"));

    store.deny(&id('a')).unwrap();

    assert!(matches!(
        store.consume(&id('a'), &digest),
        Err(StoreError::NotPending(ApprovalState::Denied))
    ));
    assert!(store.deny(&id('a')).is_err());
}

#[test]
fn a_restart_fails_a_consumed_approval_and_makes_a_dispatched_one_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let now = Now::new();
    let store = open(dir.path(), &now);
    let first = create(&store, &record('a', "furedea/repo", "ci/x"));
    let second = create(&store, &record('b', "furedea/repo", "ci/y"));
    store.consume(&id('a'), &first).unwrap();
    store.consume(&id('b'), &second).unwrap();
    let dispatch = Change {
        from: &[ApprovalState::Consumed],
        to: ApprovalState::Dispatched,
        reason: None,
    };
    store.advance(&id('b'), dispatch).unwrap();

    let recovered = open(dir.path(), &now).recover().unwrap();

    assert_eq!(recovered.len(), 2);
    assert_eq!(state_after_restart(dir.path(), 'a'), ApprovalState::Failed);
    assert_eq!(state_after_restart(dir.path(), 'b'), ApprovalState::Unknown);
}

#[test]
fn a_change_that_breaks_the_state_rules_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let now = Now::new();
    let store = open(dir.path(), &now);
    create(&store, &record('a', "furedea/repo", "ci/x"));
    let skip_ahead = Change {
        from: &[ApprovalState::Pending],
        to: ApprovalState::Pushed,
        reason: None,
    };

    assert!(store.advance(&id('a'), skip_ahead).is_err());
    assert_eq!(state_after_restart(dir.path(), 'a'), ApprovalState::Pending);
}

#[test]
fn a_record_changed_on_disk_makes_the_approval_unusable() {
    let dir = tempfile::tempdir().unwrap();
    let now = Now::new();
    let store = open(dir.path(), &now);
    let digest = create(&store, &record('a', "furedea/repo", "ci/x"));
    let path = dir
        .path()
        .join("approvals")
        .join(id('a').as_str())
        .join(RECORD_FILE);
    let tampered = std::fs::read_to_string(&path)
        .unwrap()
        .replace(&"b".repeat(40), &"c".repeat(40));
    std::fs::write(&path, tampered).unwrap();

    assert!(matches!(
        store.consume(&id('a'), &digest),
        Err(StoreError::Damaged { .. })
    ));
}

#[test]
fn a_log_line_that_skips_the_rules_makes_the_approval_unusable() {
    let dir = tempfile::tempdir().unwrap();
    let now = Now::new();
    let store = open(dir.path(), &now);
    create(&store, &record('a', "furedea/repo", "ci/x"));
    let events = dir
        .path()
        .join("approvals")
        .join(id('a').as_str())
        .join(EVENTS_FILE);
    let forged = Event {
        state: ApprovalState::Pushed,
        at: CREATED_AT.to_owned(),
        record_digest: None,
        reason: None,
    };
    append_event(&events, &forged).unwrap();

    assert!(matches!(
        store.load(&id('a')),
        Err(StoreError::Damaged { .. })
    ));
}

#[test]
fn a_last_log_line_cut_short_by_a_crash_is_ignored_and_replaced_by_the_next_state() {
    let dir = tempfile::tempdir().unwrap();
    let now = Now::new();
    let store = open(dir.path(), &now);
    let digest = create(&store, &record('a', "furedea/repo", "ci/x"));
    let events = events_of(dir.path(), 'a');
    let mut file = OpenOptions::new().append(true).open(&events).unwrap();
    file.write_all(b"{\"state\":\"consu").unwrap();

    let cut_short = store.load(&id('a')).unwrap().state;
    store.consume(&id('a'), &digest).unwrap();

    assert_eq!(cut_short, ApprovalState::Pending);
    assert_eq!(
        state_after_restart(dir.path(), 'a'),
        ApprovalState::Consumed
    );
}

#[test]
fn a_whole_log_line_that_does_not_parse_makes_the_approval_unusable() {
    let dir = tempfile::tempdir().unwrap();
    let now = Now::new();
    let store = open(dir.path(), &now);
    create(&store, &record('a', "furedea/repo", "ci/x"));
    let events = events_of(dir.path(), 'a');
    let mut file = OpenOptions::new().append(true).open(&events).unwrap();
    file.write_all(b"not an event\n").unwrap();

    assert!(store.load(&id('a')).is_err());
    assert!(store.deny(&id('a')).is_err());
}

#[test]
fn a_directory_a_crash_left_half_written_is_removed_and_not_listed() {
    let dir = tempfile::tempdir().unwrap();
    let incoming = dir
        .path()
        .join("approvals")
        .join(format!("{INCOMING_PREFIX}{}", id('a').as_str()));
    std::fs::create_dir_all(&incoming).unwrap();

    let now = Now::new();
    let store = open(dir.path(), &now);

    assert!(!incoming.exists());
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn pushing_the_same_commits_again_keeps_the_pending_approval_the_owner_may_be_approving() {
    let dir = tempfile::tempdir().unwrap();
    let now = Now::new();
    let store = open(dir.path(), &now);
    let digest = create(&store, &record('a', "furedea/repo", "ci/x"));

    let content = ApprovalContent {
        record: &record('b', "furedea/repo", "ci/x"),
        bundle: b"bundle bytes",
        workflow_diff: b"",
    };
    let again = store.create(&content).unwrap();

    assert!(!again.is_new);
    assert!(again.superseded.is_empty());
    assert_eq!(again.approval.digest, digest);
    assert_eq!(state_after_restart(dir.path(), 'a'), ApprovalState::Pending);
    assert!(store.load(&id('b')).is_err());
}

#[test]
fn an_unknown_approval_is_not_found_rather_than_damaged() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), &Now::new());

    assert!(matches!(store.load(&id('a')), Err(StoreError::NotFound(_))));
}

#[test]
fn an_approval_whose_bundle_is_already_gone_still_ends() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), &Now::new());
    create(&store, &record('a', "furedea/repo", "ci/x"));
    let bundle = dir
        .path()
        .join("approvals")
        .join(id('a').as_str())
        .join(BUNDLE_FILE);
    std::fs::remove_file(bundle).unwrap();

    assert!(store.deny(&id('a')).is_ok());
}

#[test]
fn a_last_line_without_its_line_feed_is_not_an_event_even_when_it_parses() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), &Now::new());
    create(&store, &record('a', "furedea/repo", "ci/x"));
    let events = events_of(dir.path(), 'a');
    let mut file = OpenOptions::new().append(true).open(&events).unwrap();
    file.write_all(br#"{"state":"denied","at":"2026-12-10T09:01:00Z"}"#)
        .unwrap();

    let before = store.load(&id('a')).unwrap().state;
    store.deny(&id('a')).unwrap();

    assert_eq!(before, ApprovalState::Pending);
    assert_eq!(state_after_restart(dir.path(), 'a'), ApprovalState::Denied);
}

#[test]
fn pushing_the_same_commits_again_after_the_approval_expired_holds_a_fresh_one() {
    let dir = tempfile::tempdir().unwrap();
    let now = Now::new();
    let store = open(dir.path(), &now);
    create(&store, &record('a', "furedea/repo", "ci/x"));
    now.set(at(EXPIRES_AT));

    let content = ApprovalContent {
        record: &record('b', "furedea/repo", "ci/x"),
        bundle: b"bundle bytes",
        workflow_diff: b"",
    };
    let again = store.create(&content).unwrap();

    assert!(again.is_new);
    assert_eq!(again.approval.record.approval_id, id('b'));
    assert_ne!(state_after_restart(dir.path(), 'a'), ApprovalState::Pending);
}
