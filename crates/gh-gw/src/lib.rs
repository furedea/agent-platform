//! gh-gw: the thin client agents use to ask the GitHub Gateway for GitHub operations.
//!
//! [`execute`] turns a command line into one request of `github-gateway-protocol`, sends it
//! through a [`Transport`] ([`UnixSocket`] for a running Gateway), and returns what to print and
//! the exit [`Status`]. The `gh-gw` binary is a thin `main` around it. gh-gw holds no GitHub token
//! and decides nothing; the commands, output, and exit codes are described in the crate's
//! README.

mod app;
mod cli;
mod config;
mod failure;
mod git;
mod pr_body;
mod pr_title;
mod render;
mod reply;
mod request;
mod transport;

pub use app::{Environment, Report, Status, execute};
pub use git::GitError;
pub use transport::{
    DEFAULT_SOCKET, SOCKET_ENV, Transport, UnixSocket, exchange_over, socket_path,
};
