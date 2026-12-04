//! The `gh-gw` command.

use std::io::Write;
use std::process::ExitCode;

use gh_gw::{Environment, SOCKET_ENV, UnixSocket, execute};

fn main() -> ExitCode {
    let working_dir = match std::env::current_dir() {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("gh-gw: cannot read the current directory: {error}");
            return ExitCode::from(3);
        }
    };
    let mut stdin = std::io::stdin();
    let mut environment = Environment {
        working_dir,
        socket_env: std::env::var_os(SOCKET_ENV),
        stdin: &mut stdin,
    };
    let report = execute(std::env::args_os(), &mut environment, &UnixSocket);
    // Output that cannot be written, such as to a closed pipe, leaves nothing else to report.
    let _ = std::io::stdout().write_all(report.stdout.as_bytes());
    let _ = std::io::stderr().write_all(report.stderr.as_bytes());
    ExitCode::from(report.status.code())
}
