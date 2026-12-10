//! The `github-gateway` process: serves the Gateway on the agents' Unix domain socket and, when
//! configured, the owner's admin socket; and the owner's client for that admin socket.

mod admin_client;
mod socket_file;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use github_gateway::{
    DeviceOwnerPrompt, Gateway, OwnerVerifier, ServiceConfig, serve_admin_until, serve_until,
};
use tokio::net::UnixListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::watch;

use crate::admin_client::AdminAction;
use crate::socket_file::BoundSocket;

/// What the command line prints when it is not understood.
const USAGE: &str = "usage: github-gateway --config <path>\n       \
                     github-gateway admin --config <path> (list | show <id> | approve <id> | deny <id>)\n       \
                     github-gateway check-owner-auth";
/// How long `check-owner-auth` waits for the owner.
const CHECK_TIMEOUT: Duration = Duration::from_mins(2);

/// What one run of the program does.
#[derive(Debug, PartialEq, Eq)]
enum Invocation {
    /// Serve the Gateway.
    Serve(PathBuf),
    /// Send the owner's request to the admin socket of the Gateway configured at the path.
    Admin(PathBuf, AdminAction),
    /// Show the device's owner prompt once, to check that it works in this session.
    CheckOwnerAuth,
}

#[tokio::main]
async fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let result = match Invocation::parse(&arguments) {
        Some(Invocation::Serve(config)) => serve(&config).await,
        Some(Invocation::Admin(config, action)) => admin(&config, action),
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
        [command, flag, path, rest @ ..] if command == "admin" && flag == "--config" => {
            AdminAction::parse(rest).map(|action| Invocation::Admin(PathBuf::from(path), action))
        }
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
    let admin = config
        .admin_socket_path
        .as_deref()
        .map(BoundSocket::bind_private)
        .transpose()?;
    let (admin_socket, admin_listener) = admin.unzip();
    let result = serve_until_stopped(agent, admin_listener, gateway).await;
    agent_socket.remove();
    if let Some(admin_socket) = admin_socket {
        admin_socket.remove();
    }
    result
}

/// Serves both sockets until one fails or the process is told to stop, and then lets the
/// requests under way finish.
async fn serve_until_stopped(
    agent: UnixListener,
    admin: Option<UnixListener>,
    gateway: Arc<Gateway>,
) -> Result<(), String> {
    let mut terminate = signal(SignalKind::terminate()).map_err(|error| error.to_string())?;
    let (stop, stopped) = watch::channel(());
    let agents = serve_until(agent, Arc::clone(&gateway), changed(stopped.clone()));
    let owner = async {
        match admin {
            Some(listener) => serve_admin_until(listener, gateway, changed(stopped)).await,
            None => Ok(()),
        }
    };
    let servers = async { tokio::try_join!(agents, owner).map(|_| ()) };
    tokio::pin!(servers);
    let served = tokio::select! {
        served = &mut servers => served,
        _ = terminate.recv() => { let _ = stop.send(()); servers.await }
        _ = tokio::signal::ctrl_c() => { let _ = stop.send(()); servers.await }
    };
    served.map_err(|error| error.to_string())
}

/// Completes when the stop signal is sent.
async fn changed(mut stopped: watch::Receiver<()>) {
    // An error means the sender is gone, which also means stop.
    let _ = stopped.changed().await;
}

fn admin(config_path: &std::path::Path, action: AdminAction) -> Result<(), String> {
    let config = ServiceConfig::load(config_path).map_err(|error| error.to_string())?;
    let socket = config
        .admin_socket_path
        .ok_or_else(|| "the configuration has no admin_socket_path".to_owned())?;
    admin_client::run(&socket, action)
}

fn check_owner_auth() -> Result<(), String> {
    device_owner_auth::confirm("check that the GitHub Gateway can ask you", CHECK_TIMEOUT)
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
    fn the_command_line_names_one_of_the_three_invocations() {
        assert_eq!(
            parse("--config /c.json"),
            Some(Invocation::Serve(PathBuf::from("/c.json")))
        );
        assert_eq!(
            parse("admin --config /c.json list"),
            Some(Invocation::Admin(
                PathBuf::from("/c.json"),
                AdminAction::List
            ))
        );
        assert_eq!(parse("check-owner-auth"), Some(Invocation::CheckOwnerAuth));
        assert_eq!(parse("admin list"), None);
        assert_eq!(parse("--config"), None);
        assert_eq!(parse("--config /c.json extra"), None);
    }
}
