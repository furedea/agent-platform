//! The append-only state log of one approval, `events.jsonl`.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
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

/// The events of the log at `path`. A last line cut short by a crash is ignored; any other line
/// that does not parse makes the log unreadable.
pub(super) fn read_events(path: &Path) -> std::io::Result<Vec<Event>> {
    let lines: Vec<Vec<u8>> = BufReader::new(File::open(path)?)
        .split(b'\n')
        .collect::<Result<_, _>>()?;
    let last = lines.len().saturating_sub(1);
    lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| parse_event(line, index == last))
        .collect()
}

/// The event on `line`; nothing for a last line that does not parse.
fn parse_event(line: &[u8], is_last: bool) -> Option<std::io::Result<Event>> {
    match serde_json::from_slice(line) {
        Ok(event) => Some(Ok(event)),
        Err(_) if is_last => None,
        Err(_) => Some(Err(std::io::Error::other(
            "a state log line does not parse",
        ))),
    }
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
    let whole_lines = content
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |end| end + 1);
    let whole_lines = u64::try_from(whole_lines).map_err(std::io::Error::other)?;
    file.set_len(whole_lines)?;
    file.seek(SeekFrom::Start(whole_lines))?;
    file.write_all(&line)?;
    file.sync_data()
}
