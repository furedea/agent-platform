//! Transports: the Gateway over any byte stream, and over a Unix domain socket.
//!
//! A connection carries one request line and one response line as newline-delimited JSON.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::caller::Caller;
use crate::framing::{read_request_line, write_response_line};
use crate::gateway::Gateway;

/// The most connections served at once. Each can hold a request of `max_payload_bytes`.
const MAX_CONNECTIONS: usize = 8;
/// How long to wait before accepting again after an error that goes away.
const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(100);
/// How long a client may take to receive its response.
const WRITE_TIMEOUT: Duration = Duration::from_mins(1);
/// How long a client may take to send its request.
const READ_TIMEOUT: Duration = Duration::from_mins(1);

/// Accepts connections on `listener` and serves each on its own task, at most
/// [`MAX_CONNECTIONS`] at a time so that no client can use up the Gateway's memory or file
/// descriptors, until the listener is gone for good.
///
/// # Errors
///
/// Returns the error that stopped the listener from accepting, if it is not one that passes.
pub async fn serve(listener: UnixListener, gateway: Arc<Gateway>) -> std::io::Result<()> {
    serve_until(listener, gateway, std::future::pending()).await
}

/// Like [`serve`], and when `shutdown` completes stops accepting and waits for the requests under
/// way to finish, so that an effect on GitHub is not left without its
/// response, audit record, or ledger entry.
///
/// # Errors
///
/// Returns the error that stopped the listener from accepting, if it is not one that passes.
pub async fn serve_until<S>(
    listener: UnixListener,
    gateway: Arc<Gateway>,
    shutdown: S,
) -> std::io::Result<()>
where
    S: Future<Output = ()>,
{
    let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let accepting = Accepting {
        listener: &listener,
        gateway: &gateway,
        permits: &permits,
    };
    let result = tokio::select! {
        served = accept_forever(&accepting) => served,
        () = shutdown => Ok(()),
    };
    drain(&permits).await;
    result
}

/// What the accept loop of one socket works with.
struct Accepting<'a> {
    listener: &'a UnixListener,
    gateway: &'a Arc<Gateway>,
    permits: &'a Arc<Semaphore>,
}

async fn accept_forever(accepting: &Accepting<'_>) -> std::io::Result<()> {
    loop {
        accept_one(accepting).await?;
    }
}

/// Waits until every connection task has returned its permit. Each step of a request has a time
/// limit of its own, so the wait ends; a supervisor that cannot wait kills the process.
async fn drain(permits: &Arc<Semaphore>) {
    let all = u32::try_from(MAX_CONNECTIONS).unwrap_or(u32::MAX);
    // The permits are not needed again: the process is about to exit.
    let _ = permits.acquire_many(all).await;
}

/// Waits for room for one more connection, then accepts and serves one.
async fn accept_one(accepting: &Accepting<'_>) -> std::io::Result<()> {
    let permit = Arc::clone(accepting.permits)
        .acquire_owned()
        .await
        .map_err(std::io::Error::other)?;
    match accepting.listener.accept().await {
        Ok((stream, _address)) => {
            tokio::spawn(serve_and_report(
                stream,
                Arc::clone(accepting.gateway),
                permit,
            ));
            Ok(())
        }
        Err(error) => retry_accept(error).await,
    }
}

/// Whether an `accept` error is one that goes away: a connection that was aborted, or a limit on
/// descriptors that other connections will release.
fn passes(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::OutOfMemory
    ) || is_out_of_descriptors(error)
}

/// `EMFILE` and `ENFILE`, which Rust reports as no particular kind.
fn is_out_of_descriptors(error: &std::io::Error) -> bool {
    matches!(error.raw_os_error(), Some(23 | 24))
}

async fn retry_accept(error: std::io::Error) -> std::io::Result<()> {
    if !passes(&error) {
        return Err(error);
    }
    eprintln!("github-gateway: cannot accept a connection: {error}");
    tokio::time::sleep(ACCEPT_RETRY_DELAY).await;
    Ok(())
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
    tokio::time::timeout(WRITE_TIMEOUT, write_response_line(writer, &response))
        .await
        .map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::TimedOut, "the response was not read")
        })?
}

/// Serves one connection, and reports why it failed if it did. The permit is returned when the
/// connection is done.
async fn serve_and_report(
    stream: UnixStream,
    gateway: Arc<Gateway>,
    _permit: OwnedSemaphorePermit,
) {
    let caller = stream.peer_cred().map(Caller::from).unwrap_or_default();
    if let Err(error) = serve_stream(stream, caller, &gateway).await {
        eprintln!("github-gateway: connection failed: {error}");
    }
}

#[cfg(test)]
mod tests;
