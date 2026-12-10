//! What the tests share: a fake GitHub, local git remotes, and a Gateway wired to them.

pub(crate) use github_gateway_test_support::{fake_github, git_fixture};

pub(crate) mod approvals;
pub(crate) mod harness;
pub(crate) mod scenario;
