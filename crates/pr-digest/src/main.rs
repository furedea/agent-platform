//! Command-line entry point for pr-digest.

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    pr_digest::run().await
}
