//! Running gh-gw against a [`Harness`] and capturing what it prints.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gh_gw::{Environment, Report, SOCKET_ENV, Transport, exchange_over, execute};
use github_gateway::{Caller, Gateway, serve_stream};
use tokio::runtime::Handle;

use super::harness::{Harness, Mode};

/// What a run of gh-gw printed, and its exit code.
#[derive(Debug)]
pub(crate) struct Run {
    pub(crate) code: i32,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

/// How gh-gw is told where the socket is.
#[derive(Clone, Copy)]
enum SocketBy {
    Flag,
    Environment,
}

/// One command line, run in `dir`, with the socket at `socket`.
struct Invocation<'a> {
    dir: &'a Path,
    args: &'a [&'a str],
    socket: &'a Path,
    by: SocketBy,
}

/// A command line for gh-gw running in this process.
struct InProcessCall {
    args: Vec<OsString>,
    socket_env: Option<OsString>,
    working_dir: PathBuf,
}

/// The transport of a gh-gw that runs in this process: a socket pair whose other end the Gateway
/// serves as it serves a connection to its socket. A socket path other than the Gateway's is not
/// there, as it would not be for a real connection.
struct SocketPair {
    gateway: Arc<Gateway>,
    runtime: Handle,
    socket: PathBuf,
}

impl Run {
    pub(crate) fn is_success(&self) -> bool {
        self.code == 0
    }
}

impl Harness {
    /// Runs gh-gw in `dir` with `--socket` naming the Gateway's socket.
    pub(crate) async fn gh_gw(&self, dir: &Path, args: &[&str]) -> Run {
        self.invoke(Invocation {
            dir,
            args,
            socket: &self.socket,
            by: SocketBy::Flag,
        })
        .await
    }

    /// Runs gh-gw in `dir` with the Gateway's socket named by `GITHUB_GATEWAY_SOCKET` only.
    pub(crate) async fn gh_gw_by_environment(&self, dir: &Path, args: &[&str]) -> Run {
        self.invoke(Invocation {
            dir,
            args,
            socket: &self.socket,
            by: SocketBy::Environment,
        })
        .await
    }

    /// Runs the gh-gw binary with `--socket` naming `socket`, where nothing listens. Connecting
    /// needs no socket of this process's own, so this runs the binary and its Unix socket
    /// transport in every environment, an agent's sandbox included.
    pub(crate) async fn gh_gw_binary_at(&self, socket: &Path, args: &[&str]) -> Run {
        run_binary(&Invocation {
            dir: self.dir.path(),
            args,
            socket,
            by: SocketBy::Flag,
        })
        .await
    }

    async fn invoke(&self, invocation: Invocation<'_>) -> Run {
        match self.mode {
            Mode::Binary => run_binary(&invocation).await,
            Mode::InProcess => self.run_in_process(&invocation).await,
        }
    }

    async fn run_in_process(&self, invocation: &Invocation<'_>) -> Run {
        let transport = SocketPair {
            gateway: Arc::clone(&self.gateway),
            runtime: Handle::current(),
            socket: self.socket.clone(),
        };
        let (args, socket_env) = command_line(invocation);
        let call = InProcessCall {
            args,
            socket_env,
            working_dir: invocation.dir.to_path_buf(),
        };
        let report = tokio::task::spawn_blocking(move || call.run(&transport))
            .await
            .unwrap();
        Run {
            code: i32::from(report.status.code()),
            stdout: report.stdout,
            stderr: report.stderr,
        }
    }
}

impl InProcessCall {
    fn run(self, transport: &SocketPair) -> Report {
        let mut stdin = std::io::empty();
        let mut environment = Environment {
            working_dir: self.working_dir,
            socket_env: self.socket_env,
            stdin: &mut stdin,
        };
        execute(self.args, &mut environment, transport)
    }
}

impl Transport for SocketPair {
    fn exchange(&self, socket: &Path, request: &[u8]) -> std::io::Result<Vec<u8>> {
        (socket == self.socket)
            .then_some(())
            .ok_or(std::io::ErrorKind::NotFound)?;
        let (client, server) = std::os::unix::net::UnixStream::pair()?;
        server.set_nonblocking(true)?;
        self.runtime
            .spawn(serve_pair_end(server, Arc::clone(&self.gateway)));
        exchange_over(&client, request)
    }
}

/// Serves the Gateway's end of a socket pair as it serves a connection to its socket.
async fn serve_pair_end(server: std::os::unix::net::UnixStream, gateway: Arc<Gateway>) {
    let server = tokio::net::UnixStream::from_std(server).unwrap();
    let caller = server.peer_cred().map(Caller::from).unwrap_or_default();
    serve_stream(server, caller, &gateway).await.unwrap();
}

/// The arguments, with the program name first, and the socket variable gh-gw sees.
fn command_line(invocation: &Invocation<'_>) -> (Vec<OsString>, Option<OsString>) {
    let mut args = vec![OsString::from("gh-gw")];
    let socket_env = match invocation.by {
        SocketBy::Flag => {
            args.push("--socket".into());
            args.push(invocation.socket.into());
            None
        }
        SocketBy::Environment => Some(invocation.socket.into()),
    };
    args.extend(invocation.args.iter().map(OsString::from));
    (args, socket_env)
}

async fn run_binary(invocation: &Invocation<'_>) -> Run {
    let (args, socket_env) = command_line(invocation);
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_gh-gw"));
    command
        .current_dir(invocation.dir)
        .args(args.iter().skip(1))
        .env_remove(SOCKET_ENV);
    if let Some(socket) = socket_env {
        command.env(SOCKET_ENV, socket);
    }
    let output = command.output().await.unwrap();
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}
