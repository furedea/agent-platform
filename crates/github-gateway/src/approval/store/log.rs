//! The append-only state log of one approval, `events.jsonl`.

use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use github_gateway_protocol::{ApprovalState, Sha256Digest};
use serde::{Deserialize, Serialize};

use crate::approval::state::may_become;

/// One line of the log.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Event {
    pub(super) state: ApprovalState,
    pub(super) at: String,
    /// The record's digest, on the first line only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) record_digest: Option<Sha256Digest>,
    /// Why, for a failure: an error code, never a token or request text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) reason: Option<String>,
}

/// The state the log ends in. It must start pending with the record's digest and follow the
/// state rules.
pub(super) fn replay(
    events: &[Event],
    digest: &Sha256Digest,
) -> Result<ApprovalState, &'static str> {
    let (first, rest) = events.split_first().ok_or("the log is empty")?;
    if first.state != ApprovalState::Pending || first.record_digest.as_ref() != Some(digest) {
        return Err("the record is not the one the approval was created with");
    }
    rest.iter().try_fold(first.state, next_state)
}

/// The state after `event`, if the state rules allow it.
fn next_state(state: ApprovalState, event: &Event) -> Result<ApprovalState, &'static str> {
    (may_become(state, event.state) && event.record_digest.is_none())
        .then_some(event.state)
        .ok_or("the log breaks the state rules")
}

/// The events of the log at `path`. Only a line that ends with a line feed is an event: a last
/// line a crash cut short is ignored, and any whole line that does not parse makes the log
/// unreadable.
pub(super) fn read_events(path: &Path) -> std::io::Result<Vec<Event>> {
    let content = std::fs::read(path)?;
    let whole = content.get(..whole_lines_end(&content)).unwrap_or_default();
    whole
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(parse_event)
        .collect()
}

/// Where the last whole line of `content` ends.
fn whole_lines_end(content: &[u8]) -> usize {
    content
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |end| end + 1)
}

fn parse_event(line: &[u8]) -> std::io::Result<Event> {
    serde_json::from_slice(line).map_err(|_| {
        std::io::Error::other("cannot read the approval state log: a line does not parse")
    })
}

/// Appends `event` to the log at `path` in place of a last line a crash cut short, and syncs it.
pub(super) fn append_event(path: &Path, event: &Event) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(event).map_err(std::io::Error::other)?;
    line.push(b'\n');
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    let mut content = Vec::new();
    file.read_to_end(&mut content)?;
    let whole_lines = u64::try_from(whole_lines_end(&content)).map_err(std::io::Error::other)?;
    file.set_len(whole_lines)?;
    file.seek(SeekFrom::Start(whole_lines))?;
    file.write_all(&line)?;
    file.sync_data()
}
