use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use github_gateway_protocol::{ErrorCause, ErrorCode};

use super::{OwnerGate, OwnerNotVerified, OwnerVerifier, VerificationFailure};

const PROMPT_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug)]
struct BlockingVerifier {
    started: mpsc::Sender<()>,
    release: std::sync::Mutex<mpsc::Receiver<()>>,
    calls: AtomicUsize,
}

impl OwnerVerifier for BlockingVerifier {
    fn verify(&self, _reason: &str) -> Result<(), OwnerNotVerified> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let _ = self.started.send(());
        self.release
            .lock()
            .unwrap()
            .recv_timeout(PROMPT_WAIT)
            .unwrap();
        Ok(())
    }
}

async fn verify_owned(
    gate: Arc<OwnerGate>,
    reason: &'static str,
) -> Result<(), VerificationFailure> {
    gate.verify(reason.to_owned()).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_owner_prompts_are_refused_without_stacking_dialogs() {
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let verifier = Arc::new(BlockingVerifier {
        started: started_tx,
        release: std::sync::Mutex::new(release_rx),
        calls: AtomicUsize::new(0),
    });
    let gate = Arc::new(OwnerGate::new(verifier.clone()));

    let first = tokio::spawn(verify_owned(Arc::clone(&gate), "first"));
    tokio::task::spawn_blocking(move || started_rx.recv_timeout(PROMPT_WAIT).unwrap())
        .await
        .unwrap();

    let second = gate.verify("second".to_owned()).await.unwrap_err();
    assert!(matches!(second, VerificationFailure::Busy(_)));
    let response = second.into_refusal().into_response().unwrap();
    assert_eq!(
        response.cause,
        ErrorCause::Gateway(ErrorCode::OwnerNotVerified)
    );
    assert!(response.message.as_str().contains("already in progress"));
    assert_eq!(verifier.calls.load(Ordering::SeqCst), 1);

    release_tx.send(()).unwrap();
    assert!(first.await.unwrap().is_ok());

    release_tx.send(()).unwrap();
    assert!(gate.verify("third".to_owned()).await.is_ok());
    assert_eq!(verifier.calls.load(Ordering::SeqCst), 2);
}
