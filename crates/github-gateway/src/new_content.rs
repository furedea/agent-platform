//! Scanning what a push would add to the remote for credentials.

use github_gateway_protocol::{ErrorCode, ObjectId};

use crate::bundle_import::invalid;
use crate::error::{Outcome, Refusal};
use crate::mirror::{Mirror, internal};
use crate::secrets::find_secret;

/// The most objects read from git in one command, to bound memory.
const BATCH_SIZE: usize = 256;

/// An object a push would add, and the path it was found at.
struct NewObject {
    oid: String,
    path: String,
}

/// Refuses the push when a commit message or file it adds contains a credential. Objects the
/// remote already holds are not scanned.
pub(crate) async fn refuse_secrets_in_new_content(
    mirror: &Mirror,
    new_oid: &ObjectId,
) -> Outcome<()> {
    let objects = new_objects(mirror, new_oid).await?;
    for batch in objects.chunks(BATCH_SIZE) {
        refuse_secrets_in_batch(mirror, batch).await?;
    }
    Ok(())
}

/// The objects reachable from `new_oid` that no branch of the mirror reaches. A missing object
/// means the bundle did not bring the whole history it claims.
async fn new_objects(mirror: &Mirror, new_oid: &ObjectId) -> Outcome<Vec<NewObject>> {
    let args = [
        "rev-list",
        "--objects",
        new_oid.as_str(),
        "--not",
        "--branches",
    ];
    let listed = mirror.git().run(&args).await.map_err(|failure| {
        invalid(&format!(
            "the bundle's history is incomplete: {}",
            failure.stderr
        ))
    })?;
    Ok(String::from_utf8_lossy(&listed)
        .lines()
        .map(new_object)
        .collect())
}

fn new_object(line: &str) -> NewObject {
    let (oid, path) = line.split_once(' ').unwrap_or((line, ""));
    NewObject {
        oid: oid.to_owned(),
        path: path.to_owned(),
    }
}

async fn refuse_secrets_in_batch(mirror: &Mirror, batch: &[NewObject]) -> Outcome<()> {
    let input: String = batch
        .iter()
        .flat_map(|object| [object.oid.as_str(), "\n"])
        .collect();
    let output = mirror
        .git()
        .run_with_input(&["cat-file", "--batch"], input.as_bytes())
        .await
        .map_err(|failure| internal("cannot read pushed objects", &failure))?;
    batch
        .iter()
        .try_fold(output.as_slice(), refuse_secret_in_next)
        .map(|_| ())
}

/// Refuses when the next object of a `git cat-file --batch` stream holds a credential, and
/// returns the rest of the stream.
fn refuse_secret_in_next<'a>(stream: &'a [u8], object: &NewObject) -> Outcome<&'a [u8]> {
    let (content, rest) = next_object(stream)
        .ok_or_else(|| Refusal::internal("git answered with a malformed object stream"))?;
    match content.and_then(find_secret) {
        Some(kind) => Err(Refusal::gateway(
            ErrorCode::SecretDetected,
            format!("{} was found in {}", kind.description(), describe(object)),
        )),
        None => Ok(rest),
    }
}

/// The content of the next object of a `git cat-file --batch` stream, absent for a tree, and the
/// rest of the stream.
fn next_object(stream: &[u8]) -> Option<(Option<&[u8]>, &[u8])> {
    let newline = stream.iter().position(|byte| *byte == b'\n')?;
    let (header, after_header) = stream.split_at_checked(newline)?;
    let mut fields = std::str::from_utf8(header).ok()?.split(' ');
    let (_oid, kind, size) = (fields.next()?, fields.next()?, fields.next()?);
    let size: usize = size.parse().ok()?;
    let (content, after_content) = after_header.get(1..)?.split_at_checked(size)?;
    let scanned = matches!(kind, "blob" | "commit" | "tag").then_some(content);
    Some((scanned, after_content.get(1..)?))
}

/// Where a finding is, in words for the agent.
fn describe(object: &NewObject) -> String {
    if object.path.is_empty() {
        format!("the object {}", object.oid)
    } else {
        format!("the file {}", object.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: &str, content: &str) -> Vec<u8> {
        format!("{} {kind} {}\n{content}\n", "a".repeat(40), content.len()).into_bytes()
    }

    fn stream(objects: &[(&str, &str)]) -> Vec<u8> {
        objects
            .iter()
            .flat_map(|(kind, content)| entry(kind, content))
            .collect()
    }

    fn named(index: usize) -> NewObject {
        NewObject {
            oid: "a".repeat(40),
            path: format!("file{index}"),
        }
    }

    fn scan(output: &[u8], count: usize) -> Outcome<()> {
        let batch: Vec<NewObject> = (0..count).map(named).collect();
        batch
            .iter()
            .try_fold(output, refuse_secret_in_next)
            .map(|_| ())
    }

    #[test]
    fn a_stream_without_credentials_is_accepted_and_trees_are_skipped() {
        let token = format!("ghp_{}", "a".repeat(36));
        let output = stream(&[("blob", "hello\n"), ("tree", &token), ("commit", "msg")]);

        assert!(scan(&output, 3).is_ok());
    }

    #[test]
    fn a_credential_in_a_later_object_is_found_and_named_by_path() {
        let token = format!("ghp_{}", "a".repeat(36));
        let output = stream(&[("blob", "fine"), ("blob", &token)]);

        let message = scan(&output, 2)
            .unwrap_err()
            .into_response()
            .unwrap()
            .message;

        assert!(message.as_str().contains("file1"));
        assert!(!message.as_str().contains(&token));
    }

    #[test]
    fn a_truncated_stream_is_an_internal_failure() {
        let mut output = stream(&[("blob", "content")]);
        output.truncate(output.len() - 5);

        assert!(scan(&output, 1).is_err());
    }
}
