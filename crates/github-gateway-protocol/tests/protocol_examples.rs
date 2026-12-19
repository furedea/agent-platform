//! Executable specification of the GitHub Gateway protocol types.
//!
//! The requirement source is the operation list decided in furedea/agent-config#291: the protocol
//! must admit exactly those operations, reject merge, approval, and arbitrary API relay, and carry
//! the checks that need no GitHub state. Each file under `tests/examples/` maps a type name to
//! `valid` instances, which parse and serialize back unchanged, and `invalid` instances, which fail
//! to parse; an invalid instance names the JSON Pointer of the value parsing rejects, so it cannot
//! fail for an unrelated reason. serde reports the enclosing object instead when the rule spans
//! several fields (a change set, an error's `github_status`) or the object is internally tagged
//! (a push `lease`, a `git.push` result).
//!
//! The owner's operations on step-up approvals (furedea/agent-platform#13) are a second closed
//! list, `AdminRequest`, which only the owner's admin socket parses: none of them is a `Request`.

#![cfg(test)]

use std::any::type_name;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use github_gateway_protocol::{
    AdminRequest, AdminResponse, ApprovalRecord, ErrorResponse, Request, Response,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use serde_path_to_error::Segment;

/// The operations the Gateway exposes to agents (furedea/agent-config#291 §2 and its decision
/// comment, and the read-only `approval.status` of furedea/agent-platform#13).
const GATEWAY_OPS: [&str; 18] = [
    "git.push",
    "pr.create",
    "pr.edit",
    "pr.comment",
    "issue.comment",
    "comment.edit",
    "issue.create",
    "issue.edit",
    "review_thread.reply",
    "review_thread.resolve",
    "pr.read",
    "run.list",
    "run.view",
    "run.logs",
    "run.rerun_failed",
    "repo.fetch",
    "approval.status",
    "pr.auto_merge",
];

/// The operations the owner's admin socket accepts (furedea/agent-platform#13).
const ADMIN_OPS: [&str; 4] = [
    "approval.list",
    "approval.show",
    "approval.approve",
    "approval.deny",
];

/// One example file: type name to its examples.
type ExampleFile = BTreeMap<String, Examples>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Examples {
    valid: Vec<ValidExample>,
    invalid: Vec<InvalidExample>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ValidExample {
    description: String,
    instance: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InvalidExample {
    description: String,
    rejected_at: String,
    instance: Value,
}

/// One example together with where it came from.
struct Case<E> {
    file: PathBuf,
    type_name: String,
    example: E,
}

impl<E> Case<E> {
    fn label(&self, description: &str) -> String {
        format!(
            "{}: {}: {description:?}",
            self.file.display(),
            self.type_name
        )
    }
}

/// Why parsing an instance failed: the JSON Pointer serde reports and its message.
#[derive(Debug)]
struct Rejection {
    pointer: String,
    message: String,
}

#[test]
fn request_and_response_ops_are_exactly_the_gateway_operation_list() {
    let expected: BTreeSet<String> = GATEWAY_OPS.iter().map(|op| (*op).to_owned()).collect();

    assert_eq!(accepted_ops::<Request>(), expected);
    assert_eq!(accepted_ops::<Response>(), expected);
}

#[test]
fn admin_request_and_response_ops_are_exactly_the_admin_operation_list() {
    let expected: BTreeSet<String> = ADMIN_OPS.iter().map(|op| (*op).to_owned()).collect();

    assert_eq!(accepted_ops::<AdminRequest>(), expected);
    assert_eq!(accepted_ops::<AdminResponse>(), expected);
}

#[test]
fn no_admin_op_is_an_agent_op() {
    let agent_ops = accepted_ops::<Request>();

    for op in ADMIN_OPS {
        assert!(!agent_ops.contains(op), "{op} is an agent op");
    }
}

#[test]
fn every_op_has_accepted_and_rejected_examples() {
    let agent = GATEWAY_OPS
        .iter()
        .flat_map(|op| ["Request", "Response"].map(|type_name| (*op, type_name)));
    let admin = ADMIN_OPS
        .iter()
        .flat_map(|op| ["AdminRequest", "AdminResponse"].map(|type_name| (*op, type_name)));
    for (op, type_name) in agent.chain(admin) {
        let file = load(&examples_dir().join(format!("{op}.json")));
        let examples = file
            .get(type_name)
            .unwrap_or_else(|| panic!("{op}: no {type_name} examples"));

        assert!(!examples.valid.is_empty(), "{op}: no valid {type_name}");
        assert!(
            !examples.invalid.is_empty(),
            "{op}: no rejected {type_name}"
        );
    }
}

#[test]
fn valid_examples_parse_and_serialize_unchanged() {
    let failures: Vec<String> = valid_cases()
        .iter()
        .filter_map(|case| {
            let label = case.label(&case.example.description);
            match round_trip(&case.type_name, &case.example.instance) {
                Ok(output) if output == case.example.instance => None,
                Ok(output) => Some(format!("{label} serialized back as {output}")),
                Err(rejection) => Some(format!(
                    "{label} was rejected at {:?}: {}",
                    rejection.pointer, rejection.message
                )),
            }
        })
        .collect();

    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn invalid_examples_are_rejected_where_they_break_the_protocol() {
    let failures: Vec<String> = invalid_cases()
        .iter()
        .filter_map(|case| {
            let label = case.label(&case.example.description);
            match round_trip(&case.type_name, &case.example.instance) {
                Ok(_) => Some(format!("{label} was accepted")),
                Err(rejection) if rejection.pointer == case.example.rejected_at => None,
                Err(rejection) => Some(format!(
                    "{label} was rejected at {:?}, not {:?}: {}",
                    rejection.pointer, case.example.rejected_at, rejection.message
                )),
            }
        })
        .collect();

    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn every_object_in_a_valid_example_rejects_an_unknown_property() {
    let failures: Vec<String> = valid_cases()
        .iter()
        .flat_map(unknown_property_failures)
        .collect();

    assert!(failures.is_empty(), "{failures:#?}");
}

/// A failure for each object in the example that accepts an unknown property.
fn unknown_property_failures(case: &Case<ValidExample>) -> Vec<String> {
    let label = case.label(&case.example.description);
    object_pointers(&case.example.instance)
        .into_iter()
        .filter(|pointer| accepts_unknown_property_at(case, pointer))
        .map(|pointer| format!("{label} accepted an unknown property at {pointer:?}"))
        .collect()
}

/// Whether the example still parses after an unknown property is added to the object at
/// `pointer`.
fn accepts_unknown_property_at(case: &Case<ValidExample>, pointer: &str) -> bool {
    let mut instance = case.example.instance.clone();
    if let Some(Value::Object(object)) = instance.pointer_mut(pointer) {
        object.insert("unexpected".to_owned(), json!(true));
    }
    round_trip(&case.type_name, &instance).is_ok()
}

/// Parses `instance` as the named protocol type and serializes it back.
fn round_trip(type_name: &str, instance: &Value) -> Result<Value, Rejection> {
    match type_name {
        "Request" => round_trip_as::<Request>(instance),
        "Response" => round_trip_as::<Response>(instance),
        "ErrorResponse" => round_trip_as::<ErrorResponse>(instance),
        "AdminRequest" => round_trip_as::<AdminRequest>(instance),
        "AdminResponse" => round_trip_as::<AdminResponse>(instance),
        "ApprovalRecord" => round_trip_as::<ApprovalRecord>(instance),
        other => panic!("round-tripping {other}: no protocol type of that name"),
    }
}

fn round_trip_as<T: DeserializeOwned + Serialize>(instance: &Value) -> Result<Value, Rejection> {
    let parsed: T = serde_path_to_error::deserialize(instance).map_err(|error| Rejection {
        pointer: json_pointer(error.path()),
        message: format!("parsing {}: {}", type_name::<T>(), error.inner()),
    })?;
    Ok(serde_json::to_value(parsed)
        .unwrap_or_else(|error| panic!("serializing {}: {error}", type_name::<T>())))
}

/// The `op` values a tagged protocol enum accepts, read from serde's unknown-variant message.
fn accepted_ops<T: DeserializeOwned>() -> BTreeSet<String> {
    let message = match serde_json::from_value::<T>(json!({ "op": "", "params": {} })) {
        Ok(_) => panic!("parsing {}: the empty op was accepted", type_name::<T>()),
        Err(error) => error.to_string(),
    };
    let (_, expected) = message
        .split_once("expected")
        .unwrap_or_else(|| panic!("parsing {}: {message}", type_name::<T>()));
    expected
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// The JSON Pointer of a serde error path; the empty pointer is the root.
fn json_pointer(path: &serde_path_to_error::Path) -> String {
    path.iter()
        .map(|segment| match segment {
            Segment::Seq { index } => format!("/{index}"),
            Segment::Map { key } | Segment::Enum { variant: key } => format!("/{key}"),
            Segment::Unknown => "/?".to_owned(),
        })
        .collect()
}

/// The JSON Pointers of every object in `value`, the root included.
fn object_pointers(value: &Value) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![(String::new(), value)];
    while let Some((pointer, node)) = pending.pop() {
        pending.extend(children(&pointer, node));
        found.extend(node.is_object().then_some(pointer));
    }
    found
}

/// The direct children of a JSON value with their JSON Pointers.
fn children<'a>(pointer: &str, node: &'a Value) -> Vec<(String, &'a Value)> {
    match node {
        Value::Object(map) => map
            .iter()
            .map(|(key, child)| (format!("{pointer}/{key}"), child))
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(index, child)| (format!("{pointer}/{index}"), child))
            .collect(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Vec::new(),
    }
}

fn examples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/examples")
}

fn load(path: &Path) -> ExampleFile {
    let text =
        fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// Every example file's sections as (file, type name, examples).
fn sections() -> Vec<(PathBuf, String, Examples)> {
    let mut files: Vec<PathBuf> = fs::read_dir(examples_dir())
        .expect("the examples directory exists")
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    files.sort();
    files
        .into_iter()
        .flat_map(|file| {
            load(&file)
                .into_iter()
                .map(move |(type_name, examples)| (file.clone(), type_name, examples))
        })
        .collect()
}

fn valid_cases() -> Vec<Case<ValidExample>> {
    sections()
        .into_iter()
        .flat_map(|(file, type_name, examples)| {
            examples.valid.into_iter().map(move |example| Case {
                file: file.clone(),
                type_name: type_name.clone(),
                example,
            })
        })
        .collect()
}

fn invalid_cases() -> Vec<Case<InvalidExample>> {
    sections()
        .into_iter()
        .flat_map(|(file, type_name, examples)| {
            examples.invalid.into_iter().map(move |example| Case {
                file: file.clone(),
                type_name: type_name.clone(),
                example,
            })
        })
        .collect()
}
