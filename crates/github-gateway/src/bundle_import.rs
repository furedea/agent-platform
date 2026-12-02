//! Taking an agent's bundle into a mirror.
//!
//! A bundle is data: a header naming refs and prerequisite commits, then a pack. The Gateway
//! checks the bundle against the mirror, then indexes the pack with the strictest object checks,
//! so a malformed object never reaches the mirror.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use github_gateway_protocol::{Bundle, ErrorCode, ObjectId};

use crate::error::{Outcome, Refusal};
use crate::git::GitFailure;
use crate::mirror::Mirror;

/// The name of the scratch file a bundle is written to inside the mirror.
const SCRATCH_FILE: &str = "incoming.bundle";

/// Imports `bundle` into `mirror` and confirms it brought the commit `new_oid`.
pub(crate) async fn import_bundle(
    mirror: &Mirror,
    bundle: &Bundle,
    new_oid: &ObjectId,
) -> Outcome<()> {
    let bytes = STANDARD
        .decode(bundle.as_base64())
        .map_err(|_| invalid("the bundle is not valid base64"))?;
    verify_bundle(mirror, &bytes).await?;
    let pack = pack_of(&bytes).ok_or_else(|| invalid("the bundle has no pack"))?;
    let args = ["index-pack", "--stdin", "--fix-thin", "--strict"];
    let indexed = mirror.git().run_with_input(&args, pack).await;
    indexed.map_err(|failure| invalid_object(&failure))?;
    require_commit(mirror, new_oid).await
}

/// Runs `git bundle verify` on `bytes`, which checks that the bundle is well formed and that the
/// mirror holds every prerequisite commit.
async fn verify_bundle(mirror: &Mirror, bytes: &[u8]) -> Outcome<()> {
    let scratch = mirror.git().dir().join(SCRATCH_FILE);
    tokio::fs::write(&scratch, bytes)
        .await
        .map_err(|error| Refusal::internal(format!("cannot store the bundle: {error}")))?;
    let args = ["bundle", "verify", &scratch.to_string_lossy()];
    let verified = mirror.git().run(&args).await;
    // The scratch file is rewritten for every bundle, so a failure to remove it is harmless.
    let _ = tokio::fs::remove_file(&scratch).await;
    verified
        .map(|_| ())
        .map_err(|failure| invalid(&format!("the bundle does not verify: {}", failure.stderr)))
}

/// Confirms the mirror now holds the commit `oid`.
async fn require_commit(mirror: &Mirror, oid: &ObjectId) -> Outcome<()> {
    let spec = format!("{}^{{commit}}", oid.as_str());
    let found = mirror.git().run(&["cat-file", "-e", &spec]).await;
    found
        .map(|_| ())
        .map_err(|_| invalid("the bundle does not contain new_oid"))
}

/// The pack that follows a bundle's header, which ends at the first empty line.
fn pack_of(bundle: &[u8]) -> Option<&[u8]> {
    let end = bundle.windows(2).position(|pair| pair == b"\n\n")?;
    bundle.get(end + 2..)
}

pub(crate) fn invalid(message: &str) -> Refusal {
    Refusal::gateway(ErrorCode::BundleInvalid, message)
}

/// The refusal for a pack that git's strict checks reject.
fn invalid_object(failure: &GitFailure) -> Refusal {
    invalid(&format!(
        "the bundle's objects are rejected: {}",
        failure.stderr
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pack_starts_after_the_headers_empty_line() {
        let bundle = b"# v2 git bundle\n-abc prerequisite\nabc refs/heads/x\n\nPACKDATA";

        assert_eq!(pack_of(bundle), Some(&b"PACKDATA"[..]));
        assert_eq!(pack_of(b"# v2 git bundle\nabc refs/heads/x\n"), None);
    }
}
