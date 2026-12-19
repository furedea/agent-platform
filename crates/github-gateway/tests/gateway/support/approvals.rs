//! Shared observations of inline workflow pushes.

use super::fake_github::Route;
use super::harness::Harness;

pub(crate) const WORKFLOW: &str = ".github/workflows/ci.yml";

pub(crate) fn revocations(harness: &Harness) -> Vec<Option<String>> {
    harness
        .github
        .calls_to(&Route::delete("/installation/token"))
        .into_iter()
        .map(|call| call.authorization)
        .collect()
}

pub(crate) fn ops_in_audit(harness: &Harness) -> Vec<String> {
    harness
        .audit()
        .iter()
        .filter_map(|record| record["op"].as_str().map(str::to_owned))
        .collect()
}
