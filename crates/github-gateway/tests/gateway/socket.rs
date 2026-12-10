//! The transports: the Gateway over any byte stream, and over a Unix domain socket with the
//! caller's identity from the kernel.

use std::os::unix::fs::MetadataExt;
use std::sync::Arc;
use std::time::Duration;

use github_gateway::{Caller, serve, serve_admin_stream, serve_stream};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

use crate::support::harness::{Harness, Options};

/// Serves one connection over an in-memory stream and returns what the client reads.
async fn exchange_in_memory(harness: &Harness, caller: Caller, bytes: &[u8]) -> String {
    let (client, server) = tokio::io::duplex(64 * 1024);
    let gateway = Arc::clone(&harness.gateway);
    tokio::spawn(async move { serve_stream(server, caller, &gateway).await });
    converse(client, bytes).await
}

/// Sends `bytes` on an in-memory stream that the Gateway serves as its admin socket.
async fn exchange_admin_in_memory(harness: &Harness, bytes: &[u8]) -> String {
    let (client, server) = tokio::io::duplex(64 * 1024);
    let gateway = Arc::clone(&harness.gateway);
    tokio::spawn(async move { serve_admin_stream(server, Caller::unknown(), &gateway).await });
    converse(client, bytes).await
}

/// Sends `bytes`, closes the sending side, and reads everything the Gateway answers.
async fn converse<S>(mut stream: S, bytes: &[u8]) -> String
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // The Gateway may answer and finish before it has read everything the client sends.
    let _ = stream.write_all(bytes).await;
    let _ = stream.shutdown().await;
    let mut answer = String::new();
    let read = tokio::time::timeout(Duration::from_secs(20), stream.read_to_string(&mut answer));
    let _ = read.await.unwrap();
    answer
}

fn code_of(answer: &str) -> String {
    let reply: Value = serde_json::from_str(answer).unwrap();
    reply["code"].as_str().unwrap_or_default().to_owned()
}

#[tokio::test]
async fn a_request_line_gets_one_response_line() {
    let harness = Harness::start().await;

    let answer = exchange_in_memory(&harness, Caller::unknown(), b"{\"op\":\"pr.merge\"}\n").await;

    assert!(answer.ends_with('\n'), "{answer:?}");
    assert_eq!(answer.matches('\n').count(), 1);
    assert_eq!(code_of(&answer), "invalid_request");
}

#[tokio::test]
async fn only_the_first_line_of_a_connection_is_a_request() {
    let harness = Harness::start().await;

    let answer = exchange_in_memory(
        &harness,
        Caller::unknown(),
        b"not json\n{\"op\":\"pr.merge\"}\n",
    )
    .await;

    assert_eq!(answer.matches('\n').count(), 1, "{answer:?}");
    assert_eq!(harness.audit().len(), 1);
}

#[tokio::test]
async fn a_request_without_a_final_newline_is_read_to_the_end_of_the_stream() {
    let harness = Harness::start().await;

    let answer = exchange_in_memory(&harness, Caller::unknown(), b"{\"op\":\"pr.merge\"}").await;

    assert_eq!(code_of(&answer), "invalid_request");
}

#[tokio::test]
async fn an_oversized_line_is_refused_by_its_size_whatever_it_holds() {
    let harness = Harness::start_with(&Options {
        max_payload_bytes: 1024,
        ..Options::default()
    })
    .await;
    let mut line = vec![b'x'; 4096];
    line.push(b'\n');

    let answer = exchange_in_memory(&harness, Caller::unknown(), &line).await;

    assert_eq!(code_of(&answer), "payload_too_large");
    assert_eq!(harness.audit()[0]["outcome"], "payload_too_large");
}

#[tokio::test]
async fn the_audit_log_records_the_caller_the_transport_reports() {
    let harness = Harness::start().await;
    let caller = Caller {
        uid: Some(501),
        pid: Some(4242),
    };
    let request = json!({ "op": "run.list", "params": { "repository": "mallory/x" } });

    exchange_in_memory(&harness, caller, format!("{request}\n").as_bytes()).await;

    let record = &harness.audit()[0];
    assert_eq!(record["caller_uid"], 501);
    assert_eq!(record["caller_pid"], 4242);
    assert_eq!(record["outcome"], "repository_not_allowed");
}

/// Listens on a Unix domain socket. `None` where the environment forbids creating sockets, such
/// as an agent's sandbox: the same tests run where it does not, such as CI.
fn listen(harness: &Harness) -> Option<std::path::PathBuf> {
    let path = harness.dir.path().join("gateway.sock");
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => return None,
        Err(error) => panic!("cannot listen on {}: {error}", path.display()),
    };
    tokio::spawn(serve(listener, Arc::clone(&harness.gateway)));
    Some(path)
}

#[tokio::test]
async fn over_a_unix_socket_the_audit_log_records_the_uid_and_pid_the_kernel_reports() {
    over_a_unix_socket(&Harness::start().await).await;
}

async fn over_a_unix_socket(harness: &Harness) {
    let Some(socket) = listen(harness) else {
        eprintln!("skipped: this environment forbids creating Unix domain sockets");
        return;
    };
    let request = json!({ "op": "run.list", "params": { "repository": "mallory/x" } });
    let stream = UnixStream::connect(&socket).await.unwrap();

    let answer = converse(stream, format!("{request}\n").as_bytes()).await;

    assert_eq!(code_of(&answer), "repository_not_allowed");
    let record = &harness.audit()[0];
    let my_uid = std::fs::metadata(harness.dir.path()).unwrap().uid();
    assert_eq!(record["caller_uid"], my_uid);
    assert_eq!(record["caller_pid"], std::process::id());
}

#[tokio::test]
async fn the_admin_socket_answers_the_owner_s_requests() {
    let harness = Harness::start().await;

    let answer =
        exchange_admin_in_memory(&harness, b"{\"op\":\"approval.list\",\"params\":{}}\n").await;

    let reply: Value = serde_json::from_str(&answer).unwrap();
    assert_eq!(reply["op"], "approval.list", "{answer}");
    assert_eq!(harness.audit()[0]["op"], "approval.list");
}

#[tokio::test]
async fn the_admin_socket_does_not_parse_an_agent_s_request() {
    let harness = Harness::start().await;
    let request = json!({ "op": "run.list", "params": { "repository": "furedea/platform" } });

    let answer = exchange_admin_in_memory(&harness, format!("{request}\n").as_bytes()).await;

    assert_eq!(code_of(&answer), "invalid_request");
}

#[tokio::test]
async fn the_agent_socket_does_not_parse_an_owner_s_request() {
    let harness = Harness::start().await;

    let answer = exchange_in_memory(
        &harness,
        Caller::unknown(),
        b"{\"op\":\"approval.list\",\"params\":{}}\n",
    )
    .await;

    assert_eq!(code_of(&answer), "invalid_request");
}
