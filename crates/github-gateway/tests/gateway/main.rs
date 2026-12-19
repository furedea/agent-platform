//! Executable specification of the GitHub Gateway.
//!
//! The requirement sources are the closed list of operations, the Gateway-side checks in
//! `crates/github-gateway-protocol/README.md`, and the acceptance criteria of
//! furedea/agent-config#291. Each test starts a Gateway against a fake GitHub HTTP server and
//! local bare git repositories, so nothing reaches the network.

#![cfg(test)]

mod approval_detection;
mod approval_flow;
mod approval_inline;
mod approval_review;
mod audit;
mod auto_merge;
mod auto_merge_merge;
mod auto_merge_policy;
mod boundary;
mod comments;
mod fetch;
mod issues;
mod pagination;
mod pull_requests;
mod push;
mod push_bundles;
mod push_quarantine;
mod push_refusals;
mod review_threads;
mod runs;
mod socket;
mod support;
