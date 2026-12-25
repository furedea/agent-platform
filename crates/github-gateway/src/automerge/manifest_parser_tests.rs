use super::*;
use crate::automerge::version_bump::all_bumps_are_patch_or_minor;

#[test]
fn json_version_lines_must_be_single_named_dependencies() {
    for line in [
        r#""": "1.2.3""#,
        r#""version": "1.2.3""#,
        r#""foo"bar": "1.2.3""#,
        r#""foo": " 1.2.3""#,
    ] {
        assert_eq!(extract_named_version("package.json", line), None, "{line}");
    }
}

#[test]
fn go_bumps_preserve_direct_or_indirect_dependency_identity() {
    let bump = |old: &str, new: &str| {
        all_bumps_are_patch_or_minor(&format!(
            "--- a/go.mod\n+++ b/go.mod\n@@ -1 +1 @@\n-\tgithub.com/foo/bar {old}\n+\tgithub.com/foo/bar {new}\n"
        ))
    };
    assert!(bump("v1.2.3", "v1.2.4"));
    assert!(bump("v1.2.3 // indirect", "v1.2.4 // indirect"));
    assert!(!bump("v1.2.3", "v1.2.4 // indirect"));
    assert!(!bump("v1.2.3 // note", "v1.2.4 // note"));
    assert!(!bump("v1.2.3", "1.2.4"));
    assert!(!bump("v1.2.3", "v1.2.4 extra"));
}

#[test]
fn target_dependency_tables_require_both_the_target_and_an_allowed_suffix() {
    for (table, allowed) in [
        ("[target.'cfg(unix)'.dependencies]", true),
        ("[target.'cfg(unix)'.dev-dependencies]", true),
        ("[target.'cfg(unix)'.build-dependencies]", false),
        ("[package.metadata.dependencies]", false),
    ] {
        let diff = format!(
            "+++ b/Cargo.toml\n@@ -1,2 +1,2 @@\n {table}\n-foo = \"1.0.0\"\n+foo = \"1.0.1\"\n"
        );
        assert_eq!(all_bumps_are_patch_or_minor(&diff), allowed, "{table}");
    }
}

#[test]
fn cargo_bumps_require_a_complete_dependency_entry() {
    for line in [
        r#"foo = " 1.2.3""#,
        r#"version = { version = "1.2.3" }"#,
        r#"foo = { version = "1.2.3", "#,
        r#"foo = { version = " 1.2.3" }"#,
    ] {
        assert_eq!(extract_named_version("Cargo.toml", line), None, "{line}");
    }
}

#[test]
fn the_last_dependency_line_cannot_authorize_a_hunk_beyond_end_of_file() {
    let entry = r#"foo = "1.0.0""#;
    let contents = format!("[dependencies]\n{entry}\n");
    let cargo = RenovateEcosystem::Cargo;
    assert!(toml_line_in_allowed_table(cargo, &contents, 2, entry));
    assert!(!toml_line_in_allowed_table(cargo, &contents, 3, entry));
}

#[test]
fn toml_section_tracking_distinguishes_table_headers_from_nested_array_values() {
    let entry = r#"foo = "1.0.0""#;
    for (context, allowed) in [("[[bin]]", false), ("matrix = [[1, 2]]", true)] {
        let contents = format!("[dependencies]\n{context}\n{entry}");
        assert_eq!(
            toml_line_in_allowed_table(RenovateEcosystem::Cargo, &contents, 3, entry),
            allowed,
            "{context}"
        );
        let diff = format!(
            "+++ b/Cargo.toml\n@@ -1,3 +1,3 @@\n [dependencies]\n {context}\n-{entry}\n+foo = \"1.0.1\"\n"
        );
        assert_eq!(all_bumps_are_patch_or_minor(&diff), allowed, "{context}");
    }
}
