//! Scanning what a push would add to the remote for credentials.

use github_gateway_protocol::{ErrorCode, ObjectId};

use crate::bundle_import::invalid;
use crate::error::{Outcome, Refusal};
use crate::git::GitFailure;
use crate::mirror::{Mirror, internal};
use crate::secrets::find_secret;

/// The most objects read from git in one command, to bound memory.
const BATCH_OBJECTS: usize = 256;
/// The most objects whose sizes are asked of git in one command.
const SIZE_CHECK_OBJECTS: usize = 4096;
/// The most content read from git in one command, unless one object alone is larger.
const BATCH_BYTES: u64 = 16 * 1024 * 1024;
/// The largest file or message the Gateway scans. A bundle that is small compressed can hold a
/// blob that is far larger, so the size of what a push adds is bounded, not only the request's.
const MAX_OBJECT_BYTES: u64 = 32 * 1024 * 1024;
/// The most bytes of object listing, about a quarter of a million objects, that a push may add.
const MAX_LISTING_BYTES: usize = 16 * 1024 * 1024;
/// The most content, in total, that a push may add.
const MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;

/// An object a push would add: where it was found, and how large it is.
struct NewObject {
    oid: String,
    path: String,
    size: u64,
    is_tree: bool,
}

/// Refuses the push when a commit message or file it adds contains a credential, or when it adds
/// more than the Gateway can scan. Objects the remote already holds are not scanned.
pub(crate) async fn refuse_secrets_in_new_content(
    mirror: &Mirror,
    new_oid: &ObjectId,
) -> Outcome<()> {
    let listed = new_objects(mirror, new_oid).await?;
    refuse_secrets_in_names(&listed)?;
    let scanned = scanned_objects(mirror, listed).await?;
    refuse_oversized(&scanned)?;
    for batch in batches(scanned) {
        refuse_secrets_in_batch(mirror, &batch).await?;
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
    let listed = mirror
        .git()
        .run_capped(&args, MAX_LISTING_BYTES)
        .await
        .map_err(|failure| listing_refusal(&failure))?;
    Ok(String::from_utf8_lossy(&listed)
        .lines()
        .map(new_object)
        .collect())
}

/// Refuses a push that adds a file or directory whose name holds a credential. The name is not
/// repeated in the refusal.
fn refuse_secrets_in_names(objects: &[NewObject]) -> Outcome<()> {
    let found = objects
        .iter()
        .find_map(|object| find_secret(object.path.as_bytes()));
    match found {
        Some(kind) => Err(Refusal::gateway(
            ErrorCode::SecretDetected,
            format!(
                "{} was found in a file or directory name",
                kind.description()
            ),
        )),
        None => Ok(()),
    }
}

/// The refusal for a listing that failed: too long, or the bundle's history is incomplete.
fn listing_refusal(failure: &GitFailure) -> Refusal {
    if failure.is_over_limit() {
        Refusal::gateway(ErrorCode::PayloadTooLarge, "the push adds too many objects")
    } else {
        invalid(&format!(
            "the bundle's history is incomplete: {}",
            failure.stderr
        ))
    }
}

fn new_object(line: &str) -> NewObject {
    let (oid, path) = line.split_once(' ').unwrap_or((line, ""));
    NewObject {
        oid: oid.to_owned(),
        path: path.to_owned(),
        size: 0,
        is_tree: false,
    }
}

/// The objects that can hold a credential (commits, tags, files, and directories, whose entries
/// hold names), with their sizes, which git reports without reading their content.
async fn scanned_objects(mirror: &Mirror, mut listed: Vec<NewObject>) -> Outcome<Vec<NewObject>> {
    let mut scanned = Vec::new();
    while !listed.is_empty() {
        let chunk = listed.split_off(listed.len().saturating_sub(SIZE_CHECK_OBJECTS));
        scanned.extend(sized_chunk(mirror, chunk).await?);
    }
    Ok(scanned)
}

/// The objects of `chunk` that can hold a credential, with their sizes.
async fn sized_chunk(mirror: &Mirror, chunk: Vec<NewObject>) -> Outcome<Vec<NewObject>> {
    let input: String = chunk
        .iter()
        .flat_map(|object| [object.oid.as_str(), "\n"])
        .collect();
    let args = ["cat-file", "--batch-check=%(objecttype) %(objectsize)"];
    let answer = mirror
        .git()
        .run_with_input(&args, input.as_bytes())
        .await
        .map_err(|failure| internal("cannot read pushed objects", &failure))?;
    let lines = String::from_utf8_lossy(&answer).into_owned();
    let sized: Outcome<Vec<Option<NewObject>>> = chunk
        .into_iter()
        .zip(lines.lines())
        .map(|(object, line)| with_size(object, line))
        .collect();
    Ok(sized?.into_iter().flatten().collect())
}

/// `object` with the kind and size on `line`, or nothing for an unscanned kind.
fn with_size(object: NewObject, line: &str) -> Outcome<Option<NewObject>> {
    let (kind, size) = line.split_once(' ').unwrap_or((line, ""));
    let size = size
        .parse()
        .map_err(|_| Refusal::internal("git answered with a malformed object size"))?;
    let holds_text = matches!(kind, "blob" | "commit" | "tag" | "tree");
    let is_tree = kind == "tree";
    Ok(holds_text.then_some(NewObject {
        size,
        is_tree,
        ..object
    }))
}

/// Refuses a push whose content is too large to scan.
fn refuse_oversized(objects: &[NewObject]) -> Outcome<()> {
    let total: u64 = objects.iter().map(|object| object.size).sum();
    let largest = objects.iter().map(|object| object.size).max().unwrap_or(0);
    if largest > MAX_OBJECT_BYTES || total > MAX_TOTAL_BYTES {
        Err(Refusal::gateway(
            ErrorCode::PayloadTooLarge,
            "the push adds more content than the Gateway scans for secrets",
        ))
    } else {
        Ok(())
    }
}

/// Groups objects so that no group holds many objects or much content.
fn batches(objects: Vec<NewObject>) -> Vec<Vec<NewObject>> {
    objects.into_iter().fold(Vec::new(), add_to_batches)
}

fn add_to_batches(mut batches: Vec<Vec<NewObject>>, object: NewObject) -> Vec<Vec<NewObject>> {
    if let Some(batch) = batches.last_mut().filter(|batch| has_room(batch, &object)) {
        batch.push(object);
    } else {
        batches.push(vec![object]);
    }
    batches
}

fn has_room(batch: &[NewObject], object: &NewObject) -> bool {
    let bytes: u64 = batch.iter().map(|member| member.size).sum();
    batch.len() < BATCH_OBJECTS && bytes + object.size <= BATCH_BYTES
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

/// The content of the next object of a `git cat-file --batch` stream, and the rest of the stream.
fn next_object(stream: &[u8]) -> Option<(Option<&[u8]>, &[u8])> {
    let newline = stream.iter().position(|byte| *byte == b'\n')?;
    let (header, after_header) = stream.split_at_checked(newline)?;
    let mut fields = std::str::from_utf8(header).ok()?.split(' ');
    let (_oid, kind, size) = (fields.next()?, fields.next()?, fields.next()?);
    let size: usize = size.parse().ok()?;
    let (content, after_content) = after_header.get(1..)?.split_at_checked(size)?;
    let scanned = matches!(kind, "blob" | "commit" | "tag" | "tree").then_some(content);
    Some((scanned, after_content.get(1..)?))
}

/// Where a finding is, in words for the agent.
fn describe(object: &NewObject) -> String {
    if object.is_tree {
        "a file or directory name".to_owned()
    } else if object.path.is_empty() {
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
        sized(index, 1)
    }

    fn sized(index: usize, size: u64) -> NewObject {
        NewObject {
            oid: "a".repeat(40),
            path: format!("file{index}"),
            size,
            is_tree: false,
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
    fn a_stream_without_credentials_is_accepted() {
        let output = stream(&[
            ("blob", "hello\n"),
            ("tree", "100644 a.txt"),
            ("commit", "msg"),
        ]);

        assert!(scan(&output, 3).is_ok());
    }

    #[test]
    fn a_credential_in_the_name_of_a_directory_entry_is_found_without_echoing_the_name() {
        let token = format!("ghp_{}", "a".repeat(36));
        let content = format!("100644 {token}");
        let output = entry("tree", &content);
        let tree = with_size(named(0), &format!("tree {}", content.len()))
            .unwrap()
            .unwrap();

        let message = refuse_secret_in_next(&output, &tree)
            .unwrap_err()
            .into_response()
            .unwrap()
            .message;

        assert!(message.as_str().contains("name"));
        assert!(!message.as_str().contains(&token));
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

    #[test]
    fn the_object_listing_is_capped_at_sixteen_mib() {
        assert_eq!(MAX_LISTING_BYTES, 16_777_216);
    }

    #[test]
    fn batches_are_bounded_by_object_count_and_by_content_but_never_split_an_object() {
        let many: Vec<NewObject> = (0..=BATCH_OBJECTS).map(named).collect();
        let mib = 1 << 20;
        let large = vec![
            sized(0, 8 * mib),
            sized(1, 8 * mib),
            sized(2, 1),
            sized(3, 17 * mib),
        ];

        let by_count: Vec<usize> = batches(many).iter().map(Vec::len).collect();
        let by_bytes: Vec<usize> = batches(large).iter().map(Vec::len).collect();

        assert_eq!(by_count, vec![BATCH_OBJECTS, 1]);
        assert_eq!(by_bytes, vec![2, 1, 1]);
    }

    #[test]
    fn a_push_with_an_oversized_object_or_total_is_refused_by_size() {
        let mut objects: Vec<_> = (0..8)
            .map(|index| with_size(named(index), "blob 33554432").unwrap().unwrap())
            .collect();
        refuse_oversized(&objects).unwrap();

        objects.push(sized(8, 1));
        assert_too_large(&objects);
        assert_too_large(&[sized(0, (32 << 20) + 1)]);
    }

    fn assert_too_large(objects: &[NewObject]) {
        let refusal = refuse_oversized(objects).unwrap_err();
        assert_eq!(
            refusal.cause(),
            github_gateway_protocol::ErrorCause::Gateway(ErrorCode::PayloadTooLarge)
        );
    }
}
