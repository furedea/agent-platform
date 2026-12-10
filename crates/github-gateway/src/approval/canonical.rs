//! The digest that binds an approval to its record: `SHA256(RFC8785_JCS(record))`.
//!
//! An [`ApprovalRecord`] holds only strings, arrays, and objects, so RFC 8785 reduces to sorting
//! object members by their names' UTF-16 code units and writing strings as ECMAScript's
//! `JSON.stringify` does, which is how `serde_json` escapes them. A number, whose canonical form
//! needs ECMAScript number formatting, is refused instead of formatted.

use github_gateway_protocol::{ApprovalRecord, Sha256Digest};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Why a value has no canonical form here.
#[derive(Debug, thiserror::Error)]
pub(crate) enum CanonicalError {
    /// The value holds a number.
    #[error("a canonical record holds no numbers")]
    Number,
    /// The value cannot be written as JSON.
    #[error("the record cannot be written as JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// `SHA256(RFC8785_JCS(record))`.
pub(crate) fn record_digest(record: &ApprovalRecord) -> Result<Sha256Digest, CanonicalError> {
    Ok(sha256_digest(&canonical_record(record)?))
}

/// The RFC 8785 form of `record`.
pub(crate) fn canonical_record(record: &ApprovalRecord) -> Result<Vec<u8>, CanonicalError> {
    canonical_json(&serde_json::to_value(record)?)
}

/// The SHA-256 of `bytes`.
pub(crate) fn sha256_digest(bytes: &[u8]) -> Sha256Digest {
    Sha256Digest::try_from(format!("{:x}", Sha256::digest(bytes)))
        .unwrap_or_else(|_| unreachable!("SHA-256 in hexadecimal has 64 lowercase digits"))
}

/// The RFC 8785 form of a value without numbers.
fn canonical_json(value: &Value) -> Result<Vec<u8>, CanonicalError> {
    let mut out = Vec::new();
    write_canonical(value, &mut out)?;
    Ok(out)
}

fn write_canonical(value: &Value, out: &mut Vec<u8>) -> Result<(), CanonicalError> {
    match value {
        Value::Number(_) => return Err(CanonicalError::Number),
        Value::Null | Value::Bool(_) | Value::String(_) => serde_json::to_writer(&mut *out, value)?,
        Value::Array(items) => write_array(items, out)?,
        Value::Object(members) => write_object(members, out)?,
    }
    Ok(())
}

fn write_array(items: &[Value], out: &mut Vec<u8>) -> Result<(), CanonicalError> {
    out.push(b'[');
    items.iter().enumerate().try_for_each(|(index, item)| {
        out.extend_from_slice(separator(index));
        write_canonical(item, out)
    })?;
    out.push(b']');
    Ok(())
}

fn write_object(
    members: &serde_json::Map<String, Value>,
    out: &mut Vec<u8>,
) -> Result<(), CanonicalError> {
    let mut sorted: Vec<(&String, &Value)> = members.iter().collect();
    sorted.sort_by(|(left, _), (right, _)| left.encode_utf16().cmp(right.encode_utf16()));
    out.push(b'{');
    sorted
        .into_iter()
        .enumerate()
        .try_for_each(|(index, member)| {
            out.extend_from_slice(separator(index));
            write_member(member, out)
        })?;
    out.push(b'}');
    Ok(())
}

fn write_member((name, value): (&String, &Value), out: &mut Vec<u8>) -> Result<(), CanonicalError> {
    serde_json::to_writer(&mut *out, name)?;
    out.push(b':');
    write_canonical(value, out)
}

/// What goes before the item at `index` of an array or object.
fn separator(index: usize) -> &'static [u8] {
    if index == 0 { b"" } else { b"," }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn canonical_text(value: &Value) -> String {
        String::from_utf8(canonical_json(value).unwrap()).unwrap()
    }

    #[test]
    fn members_are_sorted_by_utf16_code_units_as_rfc_8785_section_3_2_3_sorts_them() {
        let value = json!({
            "\u{20ac}": "Euro Sign",
            "\r": "Carriage Return",
            "\u{fb33}": "Hebrew Letter Dalet With Dagesh",
            "1": "One",
            "\u{1f600}": "Emoji: Grinning Face",
            "\u{80}": "Control",
            "\u{f6}": "Latin Small Letter O With Diaeresis",
        });

        assert_eq!(
            canonical_text(&value),
            "{\"\\r\":\"Carriage Return\",\"1\":\"One\",\"\u{80}\":\"Control\",\
             \"\u{f6}\":\"Latin Small Letter O With Diaeresis\",\"\u{20ac}\":\"Euro Sign\",\
             \"\u{1f600}\":\"Emoji: Grinning Face\",\
             \"\u{fb33}\":\"Hebrew Letter Dalet With Dagesh\"}"
        );
    }

    #[test]
    fn strings_are_escaped_as_ecmascript_writes_them_without_whitespace() {
        let value = json!({"b": ["\u{f}\n\"\\/", "\u{20ac}\u{7f}"], "a": {"c": null, "d": true}});

        assert_eq!(
            canonical_text(&value),
            "{\"a\":{\"c\":null,\"d\":true},\"b\":[\"\\u000f\\n\\\"\\\\/\",\"\u{20ac}\u{7f}\"]}"
        );
    }

    #[test]
    fn a_number_has_no_canonical_form_here() {
        assert!(matches!(
            canonical_json(&json!({"a": [1]})),
            Err(CanonicalError::Number)
        ));
    }

    #[test]
    fn the_record_digest_is_the_sha256_of_the_sorted_compact_record() {
        let record: ApprovalRecord = serde_json::from_value(json!({
            "schema": "github-gateway/approval-record/v1",
            "approval_id": "0123456789abcdef0123456789abcdef",
            "repository": "furedea/agent-platform",
            "branch": "ci/pin-actions",
            "lease": {"expect": "at", "oid": "a".repeat(40)},
            "new_oid": "b".repeat(40),
            "commits": ["b".repeat(40)],
            "bundle_sha256": "1".repeat(64),
            "workflow_changes": [
                {"commit": "b".repeat(40), "path": ".github/workflows/ci.yml", "change": "modified"}
            ],
            "workflow_diff_sha256": "2".repeat(64),
            "created_at": "2026-12-10T09:00:00Z",
            "expires_at": "2026-12-10T09:15:00Z",
        }))
        .unwrap();

        assert_eq!(
            record_digest(&record).unwrap().as_str(),
            "ca914b829e43652b3779151875c74494a5286499cf4841019e59e41c9300de68"
        );
    }
}
