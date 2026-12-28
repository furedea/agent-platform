//! How a request reaches the Gateway: one request line out, one response line back, over a Unix
//! domain socket.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The environment variable that names the Gateway's socket.
pub const SOCKET_ENV: &str = "GITHUB_GATEWAY_SOCKET";
/// The socket used when neither `--socket` nor [`SOCKET_ENV`] names one.
pub const DEFAULT_SOCKET: &str = "/var/run/agent-gh-gateway/sock";
/// How long gh-gw waits for the Gateway's answer. An inline step-up prompt can keep the owner
/// answering for up to two minutes, so the client leaves room beyond that.
const RESPONSE_TIMEOUT: Duration = Duration::from_mins(5);

/// Carries one request to the Gateway and brings back its response.
pub trait Transport {
    /// Sends `request` (one line of JSON, without its newline) to the Gateway listening at
    /// `socket` and returns the response line, without its newline.
    ///
    /// # Errors
    ///
    /// Returns the error of connecting, sending, or receiving.
    fn exchange(&self, socket: &Path, request: &[u8]) -> std::io::Result<Vec<u8>>;
}

/// The transport of a running Gateway: a connection to its Unix domain socket.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnixSocket;

impl Transport for UnixSocket {
    fn exchange(&self, socket: &Path, request: &[u8]) -> std::io::Result<Vec<u8>> {
        exchange_over(&UnixStream::connect(socket)?, request)
    }
}

/// Sends `request` as one line on a connected `stream`, closes the sending side, and reads the
/// one response line.
///
/// # Errors
///
/// Returns the error of sending or receiving, and an `UnexpectedEof` error when the Gateway
/// closes the connection without answering.
pub fn exchange_over(stream: &UnixStream, request: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut writer = stream;
    writer.write_all(request)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    stream.shutdown(Shutdown::Write)?;
    stream.set_read_timeout(Some(RESPONSE_TIMEOUT))?;
    let mut response = Vec::new();
    BufReader::new(stream).read_until(b'\n', &mut response)?;
    if response.pop() != Some(b'\n') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "the Gateway closed the connection without a complete response",
        ));
    }
    Ok(response)
}

/// The socket to use: `--socket`, else the [`SOCKET_ENV`] variable when it is set and not
/// empty, else [`DEFAULT_SOCKET`].
#[must_use]
pub fn socket_path(flag: Option<PathBuf>, env: Option<OsString>) -> PathBuf {
    flag.or_else(|| env.filter(|value| !value.is_empty()).map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(DEFAULT_SOCKET))
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    #[test]
    fn the_flag_wins_over_the_environment_which_wins_over_the_default() {
        let flag = Some(PathBuf::from("/flag/sock"));
        let env = Some(OsString::from("/env/sock"));

        assert_eq!(socket_path(flag, env.clone()), Path::new("/flag/sock"));
        assert_eq!(socket_path(None, env), Path::new("/env/sock"));
        assert_eq!(socket_path(None, None), Path::new(DEFAULT_SOCKET));
        assert_eq!(
            socket_path(None, Some(OsString::new())),
            Path::new(DEFAULT_SOCKET)
        );
    }

    #[test]
    fn a_request_goes_out_as_one_line_and_the_response_line_comes_back() {
        let (client, mut server) = UnixStream::pair().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let gateway = std::thread::spawn(move || answer_once(&mut server));

        let response = exchange_over(&client, b"{\"op\":\"run.list\"}").unwrap();

        assert_eq!(response, b"{\"op\":\"x\"}");
        assert_eq!(gateway.join().unwrap(), b"{\"op\":\"run.list\"}\n");
    }

    /// Reads a whole request and answers it with one line.
    fn answer_once(server: &mut UnixStream) -> Vec<u8> {
        let mut received = Vec::new();
        server.read_to_end(&mut received).unwrap();
        server.write_all(b"{\"op\":\"x\"}\n").unwrap();
        received
    }

    #[test]
    fn the_response_timeout_leaves_room_for_an_inline_owner_prompt() {
        assert!(RESPONSE_TIMEOUT >= Duration::from_mins(2));
    }

    #[test]
    fn a_connection_closed_without_a_full_response_line_is_an_error() {
        let (client, server) = UnixStream::pair().unwrap();
        drop(server);

        let error = exchange_over(&client, b"{}").unwrap_err();

        assert!(matches!(
            error.kind(),
            std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::BrokenPipe
        ));
    }
}
