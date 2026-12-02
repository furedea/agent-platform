//! Types of the GitHub Gateway protocol, generated from its JSON Schema.
//!
//! `schema/github/gateway.schema.json` is the source of truth (ADR-0002). The generated types do
//! not carry every schema constraint, so an untrusted request must pass validation against
//! [`SCHEMA_JSON`], whose root is `$defs/Request`, before it is deserialized into them.

/// The GitHub Gateway JSON Schema document the types are generated from.
pub const SCHEMA_JSON: &str = include_str!("../../../schema/github/gateway.schema.json");

/// Types generated from the `$defs` of [`SCHEMA_JSON`].
#[expect(
    missing_docs,
    reason = "generated items are documented only where the schema has a description"
)]
pub mod types {
    typify_macro::import_types!(schema = "../../schema/github/gateway.schema.json");
}
