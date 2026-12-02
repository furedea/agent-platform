//! Executable specification of the GitHub Gateway schema (`schema/github/`).
//!
//! The requirement source is the operation list decided in furedea/agent-config#291: the schema
//! must admit exactly those operations, reject merge, approval, and arbitrary API relay, and
//! carry the checks that need no GitHub state. Each example file under `schema/github/examples/`
//! maps a `$defs` entry to `valid` instances and `invalid` instances; an invalid instance names the
//! JSON Pointer where validation must fail, so it cannot pass for an unrelated reason.

#![cfg(test)]

use std::any::type_name;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use github_gateway_protocol::SCHEMA_JSON;
use github_gateway_protocol::types::{Error, Request, Response};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The operations the Gateway exposes (furedea/agent-config#291 §2 and its decision comment).
const GATEWAY_OPS: [&str; 16] = [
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
];

/// One example file: `$defs` name to its examples.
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
    definition: String,
    example: E,
}

impl<E> Case<E> {
    fn label(&self, description: &str) -> String {
        format!(
            "{}: {}: {description:?}",
            self.file.display(),
            self.definition
        )
    }
}

#[test]
fn request_and_response_ops_are_exactly_the_gateway_operation_list() {
    let expected: BTreeSet<String> = GATEWAY_OPS.iter().map(|op| (*op).to_owned()).collect();

    assert_eq!(variant_ops("Request"), expected);
    assert_eq!(variant_ops("Response"), expected);
}

#[test]
fn every_object_schema_rejects_unknown_properties() {
    let schema = schema();
    let open_objects: Vec<String> = subschemas(&schema)
        .into_iter()
        .filter(|(_, node)| is_open_object(node))
        .map(|(pointer, _)| pointer)
        .collect();

    assert!(
        open_objects.is_empty(),
        "object schemas without additionalProperties: false: {open_objects:?}"
    );
}

#[test]
fn every_op_has_accepted_and_rejected_examples() {
    for op in GATEWAY_OPS {
        let file = load(&examples_dir().join(format!("{op}.json")));
        let request = &file["Request"];
        let response = &file["Response"];

        assert!(!request.valid.is_empty(), "{op}: no valid request");
        assert!(!request.invalid.is_empty(), "{op}: no rejected request");
        assert!(!response.valid.is_empty(), "{op}: no valid response");
        assert!(!response.invalid.is_empty(), "{op}: no rejected response");
    }
}

#[test]
fn the_schema_document_validates_requests_at_its_root() {
    let root = jsonschema::validator_for(&schema()).expect("the schema compiles");

    for case in valid_cases()
        .iter()
        .filter(|case| case.definition == "Request")
    {
        assert!(
            root.is_valid(&case.example.instance),
            "{} was rejected at the root",
            case.label(&case.example.description)
        );
    }
    for case in invalid_cases()
        .iter()
        .filter(|case| case.definition == "Request")
    {
        assert!(
            !root.is_valid(&case.example.instance),
            "{} was accepted at the root",
            case.label(&case.example.description)
        );
    }
}

#[test]
fn valid_examples_are_accepted() {
    for case in valid_cases() {
        let errors: Vec<String> = validator_for(&case.definition)
            .iter_errors(&case.example.instance)
            .map(|error| format!("{}: {error}", error.instance_path()))
            .collect();

        assert!(
            errors.is_empty(),
            "{} was rejected: {errors:?}",
            case.label(&case.example.description)
        );
    }
}

#[test]
fn invalid_examples_are_rejected_where_they_break_the_schema() {
    for case in invalid_cases() {
        let instance = &case.example.instance;
        let label = case.label(&case.example.description);
        assert!(
            !validator_for(&case.definition).is_valid(instance),
            "{label} was accepted"
        );

        // Other oneOf variants report unrelated locations, so locate the error in the
        // variant that the instance's op selects.
        let locations: BTreeSet<String> = validator_for(&variant_for(&case.definition, instance))
            .evaluate(instance)
            .iter_errors()
            .map(|error| error.instance_location.as_str().to_owned())
            .collect();
        assert!(
            locations.contains(&case.example.rejected_at),
            "{label} was not rejected at {:?} but at {locations:?}",
            case.example.rejected_at
        );
    }
}

#[test]
fn generated_types_round_trip_every_valid_example() {
    for case in valid_cases() {
        let instance = &case.example.instance;
        let round_tripped = match case.definition.as_str() {
            "Request" => round_trip::<Request>(instance),
            "Response" => round_trip::<Response>(instance),
            "Error" => round_trip::<Error>(instance),
            other => Err(format!("round-tripping {other}: no generated type")),
        };

        assert_eq!(
            round_tripped.as_ref(),
            Ok(instance),
            "{} did not round-trip through the generated type unchanged",
            case.label(&case.example.description)
        );
    }
}

fn round_trip<T: DeserializeOwned + Serialize>(instance: &Value) -> Result<Value, String> {
    let typed: T = serde_json::from_value(instance.clone())
        .map_err(|error| format!("deserializing into {}: {error}", type_name::<T>()))?;
    serde_json::to_value(typed)
        .map_err(|error| format!("serializing {}: {error}", type_name::<T>()))
}

fn schema() -> Value {
    serde_json::from_str(SCHEMA_JSON).expect("the schema is JSON")
}

/// A validator for one `$defs` entry, resolved inside the schema document itself.
fn validator_for(definition: &str) -> jsonschema::Validator {
    let mut root = schema();
    root["$ref"] = json!(format!("#/$defs/{definition}"));
    jsonschema::validator_for(&root).expect("the schema compiles")
}

/// The `op` constants of the variants of a `oneOf` definition.
fn variant_ops(definition: &str) -> BTreeSet<String> {
    op_variants(definition)
        .into_iter()
        .map(|(op, _)| op)
        .collect()
}

/// The variant of `definition` whose `op` matches the instance's, or `definition` itself when
/// it has no op variants or the op is unknown.
fn variant_for(definition: &str, instance: &Value) -> String {
    op_variants(definition)
        .into_iter()
        .find(|(op, _)| instance.get("op") == Some(&json!(op)))
        .map_or_else(|| definition.to_owned(), |(_, variant)| variant)
}

/// (op constant, `$defs` name) of each variant of a `oneOf` definition.
fn op_variants(definition: &str) -> Vec<(String, String)> {
    let root = schema();
    let defs = &root["$defs"];
    let Some(variants) = defs[definition]["oneOf"].as_array() else {
        return Vec::new();
    };
    variants
        .iter()
        .filter_map(|variant| {
            let name = variant["$ref"].as_str()?.trim_start_matches("#/$defs/");
            let op = defs[name]["properties"]["op"]["const"].as_str()?;
            Some((op.to_owned(), name.to_owned()))
        })
        .collect()
}

/// Every JSON value in the document with its JSON Pointer.
fn subschemas(root: &Value) -> Vec<(String, &Value)> {
    let mut found = Vec::new();
    let mut pending = vec![(String::new(), root)];
    while let Some((pointer, node)) = pending.pop() {
        pending.extend(children(&pointer, node));
        found.push((pointer, node));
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

fn is_open_object(node: &Value) -> bool {
    let is_object_schema = node.get("type") == Some(&json!("object"))
        || node.get("properties").is_some_and(Value::is_object);
    is_object_schema && node.get("additionalProperties") != Some(&json!(false))
}

fn examples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schema/github/examples")
}

fn load(path: &Path) -> ExampleFile {
    let text =
        fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// Every example file's sections as (file, `$defs` name, examples).
fn sections() -> Vec<(PathBuf, String, Examples)> {
    let mut files: Vec<PathBuf> = fs::read_dir(examples_dir())
        .expect("the examples directory exists")
        .map(|entry| entry.expect("a directory entry").path())
        .collect();
    files.sort();
    files
        .into_iter()
        .flat_map(|file| {
            load(&file)
                .into_iter()
                .map(move |(definition, examples)| (file.clone(), definition, examples))
        })
        .collect()
}

fn valid_cases() -> Vec<Case<ValidExample>> {
    sections()
        .into_iter()
        .flat_map(|(file, definition, examples)| {
            examples.valid.into_iter().map(move |example| Case {
                file: file.clone(),
                definition: definition.clone(),
                example,
            })
        })
        .collect()
}

fn invalid_cases() -> Vec<Case<InvalidExample>> {
    sections()
        .into_iter()
        .flat_map(|(file, definition, examples)| {
            examples.invalid.into_iter().map(move |example| Case {
                file: file.clone(),
                definition: definition.clone(),
                example,
            })
        })
        .collect()
}
