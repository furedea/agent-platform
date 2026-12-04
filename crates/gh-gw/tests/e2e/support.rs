//! What the tests share: a Gateway wired to a fake GitHub and local remotes, and a way to run
//! gh-gw against it.

pub(crate) use github_gateway_test_support::{fake_github, git_fixture};

pub(crate) mod harness;
pub(crate) mod invocation;
