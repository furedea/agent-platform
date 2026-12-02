//! `pr.comment`, `issue.comment`, and `comment.edit`.

use github_gateway_protocol::{CommentEditParams, CommentRef, NumberedComment};
use serde_json::{Value, json};

use super::{Operations, from_github, number_at, refuse_secret, require_app_author, text_at};
use crate::error::Outcome;
use crate::github_client::repo_path;

/// Comments on an Issue or pull request; both are Issues to GitHub's comment API.
pub(super) async fn comment_on(ops: &Operations, params: &NumberedComment) -> Outcome<CommentRef> {
    refuse_secret("body", params.body.as_str())?;
    let target = repo_path(
        &params.repository,
        &format!("/issues/{}", params.number.get()),
    );
    ops.github.get(&target).await?;
    let body = json!({ "body": params.body.as_str() });
    let comment = ops
        .github
        .post(&format!("{target}/comments"), &body)
        .await?;
    comment_ref(&comment)
}

pub(super) async fn edit(ops: &Operations, params: &CommentEditParams) -> Outcome<CommentRef> {
    let id = params.comment_id.get();
    let path = repo_path(&params.repository, &format!("/issues/comments/{id}"));
    let comment = ops.github.get(&path).await?;
    let author = comment.pointer("/user/login").and_then(Value::as_str);
    require_app_author(&ops.app, &format!("comment {id}"), author)?;
    refuse_secret("body", params.body.as_str())?;
    let edited = ops
        .github
        .patch(&path, &json!({ "body": params.body.as_str() }))
        .await?;
    comment_ref(&edited)
}

/// A comment as the protocol names it.
fn comment_ref(comment: &Value) -> Outcome<CommentRef> {
    from_github(json!({
        "comment_id": number_at(comment, "/id")?,
        "url": text_at(comment, "/html_url")?,
    }))
}
