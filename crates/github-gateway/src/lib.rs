//! The GitHub Gateway: the resident process that alone holds the GitHub write credential and
//! carries out the closed list of operations of `github-gateway-protocol`.
//!
//! The core, [`Gateway`], turns the bytes of a request into the bytes of a response and knows
//! nothing of how they travel; [`serve`] is the Unix domain socket transport around it.

mod approval;
mod audit;
mod automerge;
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
mod owner_verification;
mod push_ledger;
mod request_summary;
mod secrets;
mod server;
mod step_up;
#[cfg(test)]
mod test_support;
mod token;
mod visible;
mod workflow_changes;

pub use caller::Caller;
pub use config::{
    AppLogin, AutoMergeConfig, ConfigError, GatewayConfig, MintCommand, RemoteTemplate,
    ServiceConfig, ServiceConfigError, StepUpConfig, StepUpMode, TrustedOwners,
};
pub use gateway::Gateway;
pub use operations::StartupError;
pub use owner_verification::{DeviceOwnerPrompt, NoOwnerVerifier, OwnerNotVerified, OwnerVerifier};
pub use server::{serve, serve_admin_stream, serve_admin_until, serve_stream, serve_until};
pub use visible::visible_text;
