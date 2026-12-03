//! The GitHub Gateway: the resident process that alone holds the GitHub write credential and
//! carries out the closed list of operations of `github-gateway-protocol`.
//!
//! The core, [`Gateway`], turns the bytes of a request into the bytes of a response and knows
//! nothing of how they travel; [`serve`] is the Unix domain socket transport around it.

mod audit;
mod branch_ownership;
mod bundle_import;
mod caller;
mod config;
mod error;
mod framing;
mod gateway;
mod git;
mod github_client;
mod history;
mod mirror;
mod mirror_transfer;
mod new_content;
mod operations;
mod push_ledger;
mod request_summary;
mod secrets;
mod server;
#[cfg(test)]
mod test_support;
mod token;

pub use caller::Caller;
pub use config::{
    AppLogin, ConfigError, GatewayConfig, RemoteTemplate, ServiceConfig, TrustedOwners,
};
pub use gateway::Gateway;
pub use operations::StartupError;
pub use server::{serve, serve_stream, serve_until};
