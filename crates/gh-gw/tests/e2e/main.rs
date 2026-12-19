//! End-to-end specification of `gh-gw`: the command line against a running GitHub Gateway.
//!
//! The requirement sources are the operations of `crates/github-gateway-protocol`, the gh-gw
//! contract in `crates/gh-gw/README.md`, and the acceptance criteria of furedea/agent-config#291.
//! Each test starts a Gateway against a fake GitHub HTTP server and local bare git repositories,
//! then runs gh-gw in an agent's working copy. Where the environment allows Unix domain sockets
//! (CI), gh-gw is the compiled binary talking to the Gateway's socket; where it forbids them (an
//! agent's sandbox), the same command line runs in this process over a socket pair.

#![cfg(test)]

mod approvals;
mod auto_merge;
mod cli;
mod fetch;
mod issues;
mod malicious_worktree;
mod pull_requests;
mod push;
mod review_threads;
mod runs;
mod support;
