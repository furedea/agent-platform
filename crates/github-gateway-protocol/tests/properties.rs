//! Property-based tests of the protocol's validation and wire-form invariants.
//!
//! The fixed instances in `protocol_examples.rs` pin named boundary cases. These properties
//! generate inputs across each documented domain instead: validation accepts exactly the strings
//! and numbers the type documentation allows, and a generated valid request, response, or
//! approval record parses from JSON and serializes back to the same value. The expected lengths,
//! ranges, codes, and states below are stated from those documented values, not from the parsing
//! code under test.

#![cfg(test)]

use std::ops::RangeInclusive;

use github_gateway_protocol::{
    ApprovalId, ApprovalRecord, AutoMergeKind, ErrorResponse, HttpStatus, Label, ObjectId, Request,
    Response, RunLimit, Sha256Digest, Title,
};
use proptest::prelude::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// Every `code` an [`ErrorResponse`] may carry on the wire.
const ERROR_CODES: [&str; 17] = [
    "invalid_request",
    "payload_too_large",
    "repository_not_allowed",
    "ref_not_allowed",
    "lease_mismatch",
    "bundle_invalid",
    "secret_detected",
    "not_app_authored",
    "not_found",
    "github_unavailable",
    "approval_not_pending",
    "approval_mismatch",
    "agent_run_on_create",
    "owner_not_verified",
    "auto_merge_disabled",
    "internal",
    "github_rejected",
];

/// Every `state` an approval status may carry on the wire.
const APPROVAL_STATES: [&str; 9] = [
    "pending",
    "consumed",
    "dispatched",
    "pushed",
    "failed",
    "unknown",
    "denied",
    "expired",
    "superseded",
];

/// Every `change` a workflow change may carry on the wire.
const WORKFLOW_CHANGE_KINDS: [&str; 5] = [
    "added",
    "modified",
    "mode_changed",
    "type_changed",
    "deleted",
];

/// The characters a hexadecimal candidate is drawn from: valid lowercase hex digits, uppercase
/// digits, and one letter past `f`.
const HEX_CANDIDATE_DIGITS: &[u8] = b"0123456789abcdefABCDEFg";

/// The characters a label is drawn from: cased ASCII and non-ASCII letters (accented, Greek
/// with its final sigma, Cyrillic, fullwidth, and letters whose lowercase form expands or is
/// not their uppercase form), uncased letters, and the non-letters `Label` accepts.
const LABEL_ALPHABET: &[char] = &[
    'a', 'b', 'y', 'z', 'A', 'B', 'Y', 'Z', '0', '9', '-', '_', ' ', 'À', 'É', 'Î', 'Ñ', 'Ö', 'Þ',
    'à', 'é', 'î', 'ñ', 'ö', 'þ', 'ß', 'ﬀ', 'Ā', 'ā', 'Œ', 'œ', 'İ', 'ı', 'Σ', 'σ', 'ς', 'Ω', 'ω',
    'Ж', 'ж', 'Я', 'я', 'Ａ', 'Ｂ', 'ａ', 'ｂ', '\u{212A}', '中', '文', '🦀',
];

proptest! {
    #[test]
    fn title_accepts_exactly_non_empty_text_of_at_most_256_characters(
        text in prop_oneof![
            arbitrary_text(0..=300),
            prop::sample::select(vec![0_usize, 1, 256, 257])
                .prop_flat_map(|length| arbitrary_text(length..=length)),
        ],
    ) {
        let accepted = Title::try_from(text.clone());

        prop_assert_eq!(accepted.is_ok(), (1..=256).contains(&text.chars().count()));
        if let Ok(title) = accepted {
            prop_assert_eq!(title.as_str(), text.as_str());
            prop_assert_eq!(json_round_trip::<Title>(&json!(text)), Ok(json!(text)));
        }
    }

    #[test]
    fn label_equality_is_reflexive_symmetric_and_ascii_case_invariant(
        first in label_text(),
        second in label_text(),
    ) {
        let first_label = label(&first);
        let second_label = label(&second);
        let same_as_first = label(&first);

        prop_assert!(first_label == same_as_first);
        prop_assert_eq!(first_label == second_label, second_label == first_label);
        prop_assert!(first_label == label(&first.to_ascii_uppercase()));
        prop_assert!(first_label == label(&first.to_ascii_lowercase()));
    }

    #[test]
    fn hex_identifiers_accept_only_lowercase_hex_at_their_lengths(candidate in hex_candidate()) {
        prop_assert_eq!(
            ApprovalId::try_from(candidate.clone()).is_ok(),
            is_lowercase_hex(&candidate, &[32])
        );
        prop_assert_eq!(
            ObjectId::try_from(candidate.clone()).is_ok(),
            is_lowercase_hex(&candidate, &[40, 64])
        );
        prop_assert_eq!(
            Sha256Digest::try_from(candidate.clone()).is_ok(),
            is_lowercase_hex(&candidate, &[64])
        );
    }

    #[test]
    fn hex_identifiers_accept_valid_hex_at_their_lengths(
        hex in prop::sample::select(vec![32_usize, 40, 64]).prop_flat_map(lowercase_hex),
    ) {
        let length = hex.len();

        prop_assert_eq!(
            ApprovalId::try_from(hex.clone()).is_ok_and(|id| id.as_str() == hex),
            length == 32
        );
        prop_assert_eq!(
            ObjectId::try_from(hex.clone()).is_ok_and(|id| id.as_str() == hex),
            length == 40 || length == 64
        );
        prop_assert_eq!(
            Sha256Digest::try_from(hex.clone())
                .is_ok_and(|digest| digest.as_str() == hex.as_str()),
            length == 64
        );
    }

    #[test]
    fn http_status_accepts_exactly_100_to_599(
        status in prop_oneof![
            any::<u16>(),
            prop::sample::select(vec![0_u16, 99, 100, 101, 599, 600, u16::MAX]),
        ],
    ) {
        let accepted = HttpStatus::try_from(status);

        prop_assert_eq!(accepted.is_ok(), (100..=599).contains(&status));
        if let Ok(parsed) = accepted {
            prop_assert_eq!(parsed.get(), status);
            prop_assert_eq!(
                json_round_trip::<HttpStatus>(&json!(status)),
                Ok(json!(status))
            );
        }
    }

    #[test]
    fn run_limit_accepts_exactly_1_to_100(
        limit in prop_oneof![
            any::<u8>(),
            prop::sample::select(vec![0_u8, 1, 2, 99, 100, 101, u8::MAX]),
        ],
    ) {
        let accepted = RunLimit::try_from(limit);

        prop_assert_eq!(accepted.is_ok(), (1..=100).contains(&limit));
        if let Ok(parsed) = accepted {
            prop_assert_eq!(parsed.get(), limit);
            prop_assert_eq!(json_round_trip::<RunLimit>(&json!(limit)), Ok(json!(limit)));
        }
    }

    #[test]
    fn pr_create_request_round_trips_through_json(
        fields in (arbitrary_text(1..=64), arbitrary_text(1..=64), any::<bool>()),
    ) {
        let (title, body, draft) = fields;
        let wire = json!({
            "op": "pr.create",
            "params": {
                "repository": "furedea/agent-platform",
                "title": title,
                "body": body,
                "base": "main",
                "head": "feat/property-test",
                "draft": draft,
            },
        });

        prop_assert_eq!(json_round_trip::<Request>(&wire), Ok(wire.clone()));
    }

    #[test]
    fn approval_status_response_round_trips_through_json(
        fields in (
            lowercase_hex(32),
            agent_branch(),
            lowercase_hex(40),
            select_str(&APPROVAL_STATES),
            arbitrary_text(1..=32),
        ),
    ) {
        let (approval_id, branch, new_oid, state, expires_at) = fields;
        let wire = json!({
            "op": "approval.status",
            "result": {
                "approval_id": approval_id,
                "branch": branch,
                "new_oid": new_oid,
                "state": state,
                "expires_at": expires_at,
            },
        });

        prop_assert_eq!(json_round_trip::<Response>(&wire), Ok(wire.clone()));
    }

    #[test]
    fn approval_record_round_trips_through_json(
        fields in (
            lowercase_hex(32),
            agent_branch(),
            lowercase_hex(40),
            any::<bool>(),
            lowercase_hex(40),
            proptest::collection::vec(lowercase_hex(40), 0..=3),
            lowercase_hex(64),
            proptest::collection::vec(
                (
                    lowercase_hex(40),
                    arbitrary_text(1..=32),
                    select_str(&WORKFLOW_CHANGE_KINDS),
                ),
                0..=3,
            ),
            lowercase_hex(64),
            arbitrary_text(1..=32),
            arbitrary_text(1..=32),
        ),
    ) {
        let (
            approval_id,
            branch,
            lease_oid,
            lease_at,
            new_oid,
            commits,
            bundle_sha256,
            workflow_changes,
            workflow_diff_sha256,
            created_at,
            expires_at,
        ) = fields;
        let lease = if lease_at {
            json!({ "expect": "at", "oid": lease_oid })
        } else {
            json!({ "expect": "absent" })
        };
        let changes: Vec<Value> = workflow_changes
            .into_iter()
            .map(|(commit, path, change)| json!({ "commit": commit, "path": path, "change": change }))
            .collect();
        let wire = json!({
            "schema": "github-gateway/approval-record/v1",
            "approval_id": approval_id,
            "repository": "furedea/agent-platform",
            "branch": branch,
            "lease": lease,
            "new_oid": new_oid,
            "commits": commits,
            "bundle_sha256": bundle_sha256,
            "workflow_changes": changes,
            "workflow_diff_sha256": workflow_diff_sha256,
            "created_at": created_at,
            "expires_at": expires_at,
        });

        prop_assert_eq!(json_round_trip::<ApprovalRecord>(&wire), Ok(wire.clone()));
    }

    #[test]
    fn auto_merge_kind_round_trips_only_its_lowercase_names(
        kind in prop::sample::select(vec![
            AutoMergeKind::Docs,
            AutoMergeKind::Test,
            AutoMergeKind::Refactor,
            AutoMergeKind::Renovate,
        ]),
    ) {
        let name = kind.as_str();
        prop_assert!(matches!(name, "docs" | "test" | "refactor" | "renovate"));
        prop_assert_eq!(json_round_trip::<AutoMergeKind>(&json!(name)), Ok(json!(name)));
    }

    #[test]
    fn error_response_requires_http_status_exactly_for_github_rejected(
        fields in (
            select_str(&ERROR_CODES),
            proptest::option::of(prop_oneof![
                any::<u16>(),
                prop::sample::select(vec![0_u16, 99, 100, 599, 600]),
            ]),
            arbitrary_text(1..=32),
        ),
    ) {
        let (code, status, message) = fields;
        let mut wire = json!({ "code": code, "message": message });
        if let Some(status) = status {
            wire.as_object_mut()
                .unwrap_or_else(|| panic!("an object literal is missing"))
                .insert("github_status".to_owned(), json!(status));
        }
        let status_valid = status.is_none_or(|status| (100..=599).contains(&status));
        let expected = status_valid && (code == "github_rejected") == status.is_some();
        let round_tripped = json_round_trip::<ErrorResponse>(&wire);

        prop_assert_eq!(round_tripped.is_ok(), expected);
        if expected {
            prop_assert_eq!(round_tripped, Ok(wire.clone()));
        }
    }
}

/// Named boundary cases for [`Title`]: the length limit is exactly 256 characters, counted
/// in characters rather than bytes, so 0 and 257 characters are rejected.
#[test]
fn title_accepts_exactly_1_to_256_characters_at_the_boundaries() {
    for length in [0_usize, 1, 256, 257] {
        let text = "\u{00e9}".repeat(length);
        let accepted_text = Title::try_from(text.clone())
            .ok()
            .map(|title| title.as_str().to_owned());
        let expected_text = (1..=256).contains(&length).then(|| text.clone());

        assert_eq!(
            accepted_text, expected_text,
            "a title of {length} characters must be accepted exactly when within 1 to 256"
        );
    }
}

/// Named boundary cases for [`Label`] equality: pairs that differ only in Unicode case are
/// equal even when folding changes the character count, while pairs that fold to different
/// strings stay distinct, however an ASCII-only or uppercase folding would treat them.
#[test]
fn label_equality_folds_unicode_case() {
    let equal = [
        ("ÀÉÎ-123", "àéî-123"),
        ("Éclair", "ÉCLAIR"),
        ("Œuvre", "œuvre"),
        ("ΟΣ", "ος"),
        ("ΣΣ", "σς"),
        ("İ", "i\u{0307}"),
        ("\u{212A}", "k"),
        ("ＡＢ", "ａｂ"),
        ("Bug-123", "BUG-123"),
    ];
    let distinct = [
        ("straße", "STRASSE"),
        ("ß", "SS"),
        ("ﬀ", "FF"),
        ("ı", "I"),
        ("é", "e"),
        ("Bug-123", "Bug-124"),
        ("a-b", "ab"),
    ];

    for (first, second) in equal {
        assert!(
            label(first) == label(second),
            "{first:?} and {second:?} must be equal under Unicode case folding"
        );
    }
    for (first, second) in distinct {
        assert!(
            label(first) != label(second),
            "{first:?} and {second:?} must stay distinct under Unicode case folding"
        );
    }
}

/// Named boundary cases for the hex identifiers: one invalid digit in an otherwise valid
/// lowercase hex string of the right length must be rejected, for each identifier.
#[test]
fn hex_identifiers_reject_one_invalid_digit_in_otherwise_valid_hex() {
    for invalid in ['g', 'A'] {
        let at32 = format!("{invalid}{}", "0".repeat(31));
        let at40 = format!("{invalid}{}", "0".repeat(39));
        let at64 = format!("{invalid}{}", "0".repeat(63));

        assert!(
            ApprovalId::try_from(at32).is_err(),
            "ApprovalId must reject {invalid:?} in otherwise valid hex"
        );
        assert!(
            ObjectId::try_from(at40).is_err(),
            "ObjectId must reject {invalid:?} in otherwise valid hex at 40 digits"
        );
        assert!(
            ObjectId::try_from(at64.clone()).is_err(),
            "ObjectId must reject {invalid:?} in otherwise valid hex at 64 digits"
        );
        assert!(
            Sha256Digest::try_from(at64).is_err(),
            "Sha256Digest must reject {invalid:?} in otherwise valid hex"
        );
    }
}

/// A string of `length` random characters, character count included.
fn arbitrary_text(length: RangeInclusive<usize>) -> impl Strategy<Value = String> {
    proptest::collection::vec(any::<char>(), length).prop_map(|chars| chars.into_iter().collect())
}

/// A lowercase hexadecimal string of exactly `length` digits.
fn lowercase_hex(length: usize) -> impl Strategy<Value = String> {
    proptest::collection::vec(0u8..16, length).prop_map(|digits| {
        digits
            .into_iter()
            .map(|digit| char::from_digit(u32::from(digit), 16).unwrap_or_default())
            .collect()
    })
}

/// A hexadecimal candidate at a boundary length, mixing valid and invalid digits.
fn hex_candidate() -> impl Strategy<Value = String> {
    prop::sample::select(vec![0_usize, 31, 32, 33, 39, 40, 41, 63, 64, 65]).prop_flat_map(
        |length| {
            proptest::collection::vec(prop::sample::select(HEX_CANDIDATE_DIGITS), length)
                .prop_map(hex_candidate_string)
        },
    )
}

/// The candidate string for digits drawn from [`HEX_CANDIDATE_DIGITS`].
fn hex_candidate_string(digits: Vec<u8>) -> String {
    digits.into_iter().map(char::from).collect()
}

/// An agent branch name: a Conventional Commits type and a kebab-case subject.
fn agent_branch() -> impl Strategy<Value = String> {
    proptest::collection::vec("[a-z][a-z0-9]{0,7}", 1..=3)
        .prop_map(|words| format!("feat/{}", words.join("-")))
}

/// Selects one of the given wire strings.
fn select_str(values: &'static [&'static str]) -> impl Strategy<Value = &'static str> {
    prop::sample::select(values)
}

/// Whether `text` is lowercase hex at one of `lengths`.
fn is_lowercase_hex(text: &str, lengths: &[usize]) -> bool {
    lengths.contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Parses `wire` as `T` and serializes it back, describing a failure as its message.
fn json_round_trip<T>(wire: &Value) -> Result<Value, String>
where
    T: DeserializeOwned + Serialize,
{
    let parsed: T = serde_json::from_value(wire.clone()).map_err(|error| error.to_string())?;
    serde_json::to_value(parsed).map_err(|error| error.to_string())
}

/// A label drawn from [`LABEL_ALPHABET`], 1 to 50 characters long.
fn label_text() -> impl Strategy<Value = String> {
    proptest::collection::vec(prop::sample::select(LABEL_ALPHABET), 1..=50)
        .prop_map(|chars| chars.into_iter().collect())
}

/// The label a generated string must form.
fn label(text: &str) -> Label {
    Label::try_from(text.to_owned())
        .unwrap_or_else(|_| panic!("generated label {text:?} must be valid"))
}
