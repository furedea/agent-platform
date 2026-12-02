//! Transports: the Gateway over any byte stream, and over a Unix domain socket.
//!
//! A connection carries one request line and one response line, as newline-delimited JSON.

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, BufReader};
use tokio::net::{UnixListener, UnixStream};

use crate::caller::Caller;
use crate::framing::{read_request_line, write_response_line};
use crate::gateway::Gateway;

/// How long a client may take to send its request.
const READ_TIMEOUT: Duration = Duration::from_mins(1);

/// Accepts connections on `listener` and serves each on its own task, until accepting fails.
///
/// # Errors
///
/// Returns the error that stopped the listener from accepting.
pub async fn serve(listener: UnixListener, gateway: Arc<Gateway>) -> std::io::Result<()> {
    loop {
        let (stream, _address) = listener.accept().await?;
        tokio::spawn(serve_and_report(stream, Arc::clone(&gateway)));
    }
}

/// Reads one request line from `stream`, answers it, and finishes. The request is refused for
/// its size before it is parsed, and a second line is never read.
///
/// # Errors
///
/// Returns the error of reading the request or writing the response, including a request that
/// did not arrive within a minute.
pub async fn serve_stream<S>(stream: S, caller: Caller, gateway: &Gateway) -> std::io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (reader, writer) = tokio::io::split(stream);
    let reading = read_request_line(BufReader::new(reader), gateway.max_payload_bytes());
    let request = tokio::time::timeout(READ_TIMEOUT, reading)
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "no request arrived"))??;
    let response = gateway.handle(&request, caller).await;
    write_response_line(writer, &response).await
}

/// Serves one connection, and reports why it failed if it did.
async fn serve_and_report(stream: UnixStream, gateway: Arc<Gateway>) {
    let caller = stream.peer_cred().map(Caller::from).unwrap_or_default();
    if let Err(error) = serve_stream(stream, caller, &gateway).await {
        eprintln!("github-gateway: connection failed: {error}");
    }
}
