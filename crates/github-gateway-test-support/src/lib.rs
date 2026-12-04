//! Test doubles shared by the tests of the GitHub Gateway and `gh-gw`: a fake GitHub HTTP server
//! and local bare git repositories standing in for GitHub's remotes.
//!
//! This crate is a dev-dependency only. A setup step that fails panics, which fails the test that
//! called it.
#![expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    reason = "test support fails the calling test on any setup error"
)]

pub mod fake_github;
pub mod git_fixture;
