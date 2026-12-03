//! The `github-gateway` process: serves the Gateway on a Unix domain socket.

use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use github_gateway::{Gateway, ServiceConfig, serve_until};
use tokio::net::UnixListener;
use tokio::signal::unix::{SignalKind, signal};

#[tokio::main]
async fn main() -> ExitCode {
    exit_code_of(run().await)
}

fn exit_code_of(result: Result<(), String>) -> ExitCode {
    result.map_or_else(|message| report(&message), |()| ExitCode::SUCCESS)
}

fn report(message: &str) -> ExitCode {
    eprintln!("github-gateway: {message}");
    ExitCode::FAILURE
}

async fn run() -> Result<(), String> {
    let config_path = config_path_from_arguments()?;
    let config = ServiceConfig::load(&config_path).map_err(|error| error.to_string())?;
    let gateway = Gateway::new(&config.gateway).map_err(|error| error.to_string())?;
    let _socket_lock = lock_socket(&config.socket_path)?;
    let listener = bind(&config.socket_path)?;
    let bound = socket_identity(&config.socket_path);
    let result = serve_until_stopped(listener, gateway).await;
    remove_own_socket(&config.socket_path, bound);
    result
}

/// Takes a lock beside the socket for as long as the process runs, so that two processes for the
/// same socket path cannot both replace a stale socket, or one replace the other's live one.
fn lock_socket(path: &Path) -> Result<std::fs::File, String> {
    let mut lock_path = path.as_os_str().to_owned();
    lock_path.push(".lock");
    let file = std::fs::File::create(&lock_path)
        .map_err(|error| format!("cannot create the lock of {}: {error}", path.display()))?;
    file.try_lock()
        .map_err(|_| format!("another process is serving {}", path.display()))?;
    Ok(file)
}

/// The device and inode of the socket file at `path`, which tell it from one a later process
/// binds at the same path.
fn socket_identity(path: &Path) -> Option<(u64, u64)> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    Some((metadata.dev(), metadata.ino()))
}

/// Removes the socket file this process bound, and no other: a replacement that started while
/// this process was stopping has bound its own at the same path.
fn remove_own_socket(path: &Path, bound: Option<(u64, u64)>) {
    if bound.is_some() && socket_identity(path) == bound {
        // The socket file is recreated at the next start, so a failure to remove it is harmless.
        let _ = std::fs::remove_file(path);
    }
}

/// Serves until the listener fails or the process is told to stop, and then lets the requests
/// under way finish.
async fn serve_until_stopped(listener: UnixListener, gateway: Gateway) -> Result<(), String> {
    let mut terminate = signal(SignalKind::terminate()).map_err(|error| error.to_string())?;
    let stopped = async {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    };
    serve_until(listener, Arc::new(gateway), stopped)
        .await
        .map_err(|error| error.to_string())
}

/// The configuration path given as `--config <path>`.
fn config_path_from_arguments() -> Result<PathBuf, String> {
    let mut arguments = std::env::args().skip(1);
    match (
        arguments.next().as_deref(),
        arguments.next(),
        arguments.next(),
    ) {
        (Some("--config"), Some(path), None) => Ok(PathBuf::from(path)),
        _ => Err("usage: github-gateway --config <path>".to_owned()),
    }
}

/// Listens on `path`, replacing a socket a previous run left behind but nothing else.
fn bind(path: &Path) -> Result<UnixListener, String> {
    remove_stale_socket(path)?;
    UnixListener::bind(path)
        .map_err(|error| format!("cannot listen on {}: {error}", path.display()))
}

/// Removes a socket file left by a previous run, and refuses to remove any other kind of file or
/// a socket that something is still listening on.
fn remove_stale_socket(path: &Path) -> Result<(), String> {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return Ok(());
    };
    if !metadata.file_type().is_socket() {
        return Err(format!("{} exists and is not a socket", path.display()));
    }
    match std::os::unix::net::UnixStream::connect(path) {
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
            std::fs::remove_file(path).map_err(|error| error.to_string())
        }
        Ok(_) => Err(format!(
            "another process is listening on {}",
            path.display()
        )),
        Err(error) => Err(format!(
            "cannot tell whether {} is in use: {error}",
            path.display()
        )),
    }
}
