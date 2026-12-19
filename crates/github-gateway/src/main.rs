//! Serve the GitHub Gateway on the agents' Unix domain socket.

mod socket_file;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use github_gateway::{DeviceOwnerPrompt, Gateway, OwnerVerifier, ServiceConfig, serve_until};
use tokio::net::UnixListener;
use tokio::signal::unix::{SignalKind, signal};

use crate::socket_file::BoundSocket;

/// What the command line prints when it is not understood.
const USAGE: &str = "usage: github-gateway --config <path>\n       \
                     github-gateway check-owner-auth";

/// What one run of the program does.
#[derive(Debug, PartialEq, Eq)]
enum Invocation {
    /// Serve the Gateway.
    Serve(PathBuf),
    /// Show the device's owner prompt once, to check that it works in this session.
    CheckOwnerAuth,
}

#[tokio::main]
async fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let result = match Invocation::parse(&arguments) {
        Some(Invocation::Serve(config)) => serve(&config).await,
        Some(Invocation::CheckOwnerAuth) => check_owner_auth(),
        None => Err(USAGE.to_owned()),
    };
    result.map_or_else(|message| report(&message), |()| ExitCode::SUCCESS)
}

impl Invocation {
    fn parse(arguments: &[String]) -> Option<Self> {
        parse_invocation(arguments)
    }
}

fn parse_invocation(arguments: &[String]) -> Option<Invocation> {
    match arguments {
        [flag, path] if flag == "--config" => Some(Invocation::Serve(PathBuf::from(path))),
        [command] if command == "check-owner-auth" => Some(Invocation::CheckOwnerAuth),
        _ => None,
    }
}

fn report(message: &str) -> ExitCode {
    eprintln!("github-gateway: {message}");
    ExitCode::FAILURE
}

async fn serve(config_path: &std::path::Path) -> Result<(), String> {
    let config = ServiceConfig::load(config_path).map_err(|error| error.to_string())?;
    let verifier: Arc<dyn OwnerVerifier> = Arc::new(DeviceOwnerPrompt);
    let gateway =
        Arc::new(Gateway::new(&config.gateway, verifier).map_err(|error| error.to_string())?);
    let (agent_socket, agent) = BoundSocket::bind(&config.socket_path)?;
    let result = serve_until_stopped(agent, gateway).await;
    agent_socket.remove();
    result
}

async fn serve_until_stopped(listener: UnixListener, gateway: Arc<Gateway>) -> Result<(), String> {
    let mut terminate = signal(SignalKind::terminate()).map_err(|error| error.to_string())?;
    let shutdown = async {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    };
    serve_until(listener, gateway, shutdown)
        .await
        .map_err(|error| error.to_string())
}

fn check_owner_auth() -> Result<(), String> {
    DeviceOwnerPrompt
        .verify("check that the GitHub Gateway can ask you")
        .map_err(|error| error.to_string())?;
    println!("the owner prompt works in this session");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Option<Invocation> {
        let words: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
        Invocation::parse(&words)
    }

    #[test]
    fn the_command_line_accepts_only_serving_and_checking_owner_auth() {
        assert_eq!(
            parse("--config /c.json"),
            Some(Invocation::Serve(PathBuf::from("/c.json")))
        );
        assert_eq!(parse("admin --config /c.json list"), None);
        assert_eq!(parse("check-owner-auth"), Some(Invocation::CheckOwnerAuth));
        assert_eq!(parse("admin list"), None);
        assert_eq!(parse("--config"), None);
        assert_eq!(parse("--config /c.json extra"), None);
    }
}
