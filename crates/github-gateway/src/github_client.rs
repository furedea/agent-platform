//! Calls to GitHub's REST and GraphQL APIs with the Gateway's write token.

use std::time::Duration;

use github_gateway_protocol::{ErrorCode, Repository};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap};
use reqwest::{Client, Method, RequestBuilder, StatusCode};
use serde_json::{Value, json};

use crate::error::{Outcome, Refusal};
use crate::token::{Token, TokenSource};

/// How long one call to GitHub may take.
const CALL_TIMEOUT: Duration = Duration::from_mins(1);
/// The media type of GitHub's JSON responses.
const JSON_MEDIA_TYPE: &str = "application/vnd.github+json";
/// The items GitHub puts on one page of a list, at most.
const PAGE_SIZE: usize = 100;
/// `PAGE_SIZE` as a query value.
const PAGE_SIZE_TEXT: &str = "100";
/// The most bytes of items the Gateway collects from one list.
const MAX_LIST_BYTES: usize = 32 * 1024 * 1024;
/// The most redirects one call follows.
const MAX_REDIRECTS: usize = 5;
/// The most bytes of any one answer from GitHub the Gateway reads.
const MAX_REPLY_BYTES: usize = 64 * 1024 * 1024;
/// The most pages the Gateway reads of one list.
pub(crate) const MAX_PAGES: usize = 50;
/// The media type that makes GitHub answer with a pull request's unified diff.
const DIFF_MEDIA_TYPE: &str = "application/vnd.github.diff";
/// The most characters of GitHub's own error message the Gateway passes on.
const GITHUB_MESSAGE_MAX_CHARS: usize = 500;
/// The agent string the Gateway identifies itself with.
const USER_AGENT: &str = "agent-platform-github-gateway";

/// A client for one GitHub API.
#[derive(Debug, Clone)]
pub(crate) struct GithubClient {
    http: Client,
    api_url: String,
    token: TokenSource,
}

/// How a 404 answer is reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MissingMeans {
    /// The thing asked about does not exist.
    NotFound,
    /// GitHub refused a change, so the status is the answer.
    Rejected,
}

/// One call to GitHub.
struct Call<'a> {
    method: Method,
    path: &'a str,
    query: &'a [(&'a str, &'a str)],
    accept: &'a str,
    body: Option<&'a Value>,
    missing: MissingMeans,
}

/// GitHub's answer to a call.
struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl<'a> Call<'a> {
    fn read(path: &'a str, query: &'a [(&'a str, &'a str)], accept: &'a str) -> Self {
        Self {
            method: Method::GET,
            path,
            query,
            accept,
            body: None,
            missing: MissingMeans::NotFound,
        }
    }

    fn write(method: Method, path: &'a str, body: Option<&'a Value>) -> Self {
        Self {
            method,
            path,
            query: &[],
            accept: JSON_MEDIA_TYPE,
            body,
            missing: MissingMeans::Rejected,
        }
    }
}

impl GithubClient {
    /// A client for the API at `api_url` that authenticates with the token in `token`.
    pub(crate) fn new(api_url: &str, token: TokenSource) -> Result<Self, reqwest::Error> {
        let http = Client::builder()
            .user_agent(USER_AGENT)
            .timeout(CALL_TIMEOUT)
            .redirect(follow_only_to_another_host())
            .build()?;
        Ok(Self {
            http,
            api_url: api_url.to_owned(),
            token,
        })
    }

    /// The current write token, for the git commands that push with it.
    pub(crate) async fn token(&self) -> Outcome<Token> {
        self.token.read().await
    }

    /// Reads JSON; a missing resource is `not_found`.
    pub(crate) async fn get(&self, path: &str) -> Outcome<Value> {
        self.get_with_query(path, &[]).await
    }

    /// Reads JSON with query parameters; a missing resource is `not_found`.
    pub(crate) async fn get_with_query(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Outcome<Value> {
        self.json(Call::read(path, query, JSON_MEDIA_TYPE)).await
    }

    /// Reads a pull request's unified diff, refusing one larger than `max_bytes`; a missing
    /// resource is `not_found`.
    pub(crate) async fn get_diff(&self, path: &str, max_bytes: usize) -> Outcome<String> {
        let token = self.token.read().await?;
        let call = Call::read(path, &[], DIFF_MEDIA_TYPE);
        let response = self
            .request_for(&call, &token)
            .send()
            .await
            .map_err(|_| Refusal::unavailable("GitHub could not be reached"))?;
        limited_body(response, BodyLimit::Cap(max_bytes)).await
    }

    /// Reads text, keeping only its last `limit` bytes or so, without holding all of it in memory;
    /// a missing resource is `not_found`.
    pub(crate) async fn get_tail(&self, path: &str, limit: usize) -> Outcome<String> {
        let token = self.token.read().await?;
        let call = Call::read(path, &[], JSON_MEDIA_TYPE);
        let response = self
            .request_for(&call, &token)
            .send()
            .await
            .map_err(|_| Refusal::unavailable("GitHub could not be reached"))?;
        limited_body(response, BodyLimit::Tail(limit)).await
    }

    /// Creates something; GitHub's refusal, including 404, is reported with its status.
    pub(crate) async fn post(&self, path: &str, body: &Value) -> Outcome<Value> {
        self.json(Call::write(Method::POST, path, Some(body))).await
    }

    /// Changes something; GitHub's refusal, including 404, is reported with its status.
    pub(crate) async fn patch(&self, path: &str, body: &Value) -> Outcome<Value> {
        self.json(Call::write(Method::PATCH, path, Some(body)))
            .await
    }

    /// Replaces or acts on something; GitHub's refusal, including 404, is reported with its
    /// status.
    pub(crate) async fn put(&self, path: &str, body: &Value) -> Outcome<Value> {
        self.json(Call::write(Method::PUT, path, Some(body))).await
    }

    /// Removes something; GitHub's refusal, including 404, is reported with its status.
    pub(crate) async fn delete(&self, path: &str) -> Outcome<Value> {
        self.json(Call::write(Method::DELETE, path, None)).await
    }

    /// Runs a GraphQL query or mutation and returns its `data`.
    pub(crate) async fn graphql(&self, query: &str, variables: &Value) -> Outcome<Value> {
        let body = json!({ "query": query, "variables": variables });
        let reply = self
            .json(Call::write(Method::POST, "/graphql", Some(&body)))
            .await?;
        graphql_data(&reply)
    }

    /// Reads JSON with `token` in place of the write token; a missing resource is `not_found`.
    pub(crate) async fn get_as(&self, path: &str, token: &Token) -> Outcome<Value> {
        let call = Call::read(path, &[], JSON_MEDIA_TYPE);
        parse_json(&self.execute_as(call, token).await?)
    }

    /// Removes something with `token` in place of the write token; GitHub's refusal, including
    /// 404, is reported with its status.
    pub(crate) async fn delete_as(&self, path: &str, token: &Token) -> Outcome<Value> {
        let call = Call::write(Method::DELETE, path, None);
        parse_json(&self.execute_as(call, token).await?)
    }

    async fn json(&self, call: Call<'_>) -> Outcome<Value> {
        parse_json(&self.execute(call).await?)
    }

    async fn execute(&self, call: Call<'_>) -> Outcome<String> {
        let token = self.token.read().await?;
        self.execute_as(call, &token).await
    }

    async fn execute_as(&self, call: Call<'_>, token: &Token) -> Outcome<String> {
        let response = self
            .request_for(&call, token)
            .send()
            .await
            .map_err(|_| Refusal::unavailable("GitHub could not be reached"))?;
        outcome_of(Reply::read(response).await?, call.missing)
    }

    /// The HTTP request for a call.
    fn request_for(&self, call: &Call<'_>, token: &Token) -> RequestBuilder {
        let request = self
            .http
            .request(
                call.method.clone(),
                format!("{}{}", self.api_url, call.path),
            )
            .query(call.query)
            .header(ACCEPT, call.accept)
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header(AUTHORIZATION, format!("Bearer {}", token.reveal()));
        match call.body {
            Some(body) => request.json(body),
            None => request,
        }
    }
}

impl Reply {
    async fn read(response: reqwest::Response) -> Outcome<Self> {
        let status = response.status();
        let headers = response.headers().clone();
        let body = read_capped(response, MAX_REPLY_BYTES).await?;
        Ok(Self {
            status,
            headers,
            body,
        })
    }
}

/// A list GitHub serves a page at a time.
struct PagedList<'a> {
    client: &'a GithubClient,
    path: &'a str,
    items_key: Option<&'a str>,
}

/// Reads every item of a paginated list: the array GitHub answers with, or the array under
/// `items_key` in the object it answers with. A list too long to read is refused, so a result
/// never silently lacks items.
pub(crate) async fn get_pages(
    client: &GithubClient,
    path: &str,
    items_key: Option<&str>,
) -> Outcome<Vec<Value>> {
    let list = PagedList {
        client,
        path,
        items_key,
    };
    let mut items = Vec::new();
    let mut total = None;
    let mut bytes = 0;
    let mut page = 1;
    let mut more = true;
    while more && page <= MAX_PAGES && bytes <= MAX_LIST_BYTES {
        let (batch, counted) = get_page(&list, page).await?;
        total = total.or(counted);
        more = batch.len() == PAGE_SIZE;
        bytes += batch
            .iter()
            .map(|item| item.to_string().len())
            .sum::<usize>();
        items.extend(batch);
        page += 1;
    }
    // A full last page may be the end of the list: only another item shows it is not.
    let beyond = more && bytes <= MAX_LIST_BYTES && !get_page(&list, page).await?.0.is_empty();
    if bytes > MAX_LIST_BYTES {
        Err(Refusal::gateway(
            ErrorCode::PayloadTooLarge,
            "the list holds more data than the Gateway returns",
        ))
    } else if beyond || is_short_of(&items, total) {
        Err(Refusal::unavailable(
            "the list is too long for the Gateway to read, or GitHub lists only part of it",
        ))
    } else {
        Ok(items)
    }
}

/// Whether GitHub counted more items than were read: it cuts some lists short, without an error.
fn is_short_of(items: &[Value], total: Option<u64>) -> bool {
    let read = u64::try_from(items.len()).unwrap_or(u64::MAX);
    total.is_some_and(|total| read < total)
}

/// One page of a list, and the `total_count` GitHub reports with it, if it does.
async fn get_page(list: &PagedList<'_>, page: usize) -> Outcome<(Vec<Value>, Option<u64>)> {
    let page = page.to_string();
    let query = [("per_page", PAGE_SIZE_TEXT), ("page", page.as_str())];
    let answer = list.client.get_with_query(list.path, &query).await?;
    let items = list.items_key.map_or(Some(&answer), |key| answer.get(key));
    let items = items
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| Refusal::unavailable("GitHub answered a list with something else"))?;
    Ok((items, answer.get("total_count").and_then(Value::as_u64)))
}

/// A redirect to another host, such as the download of a job log, is followed. A redirect on the
/// API's own host is not: GitHub redirects a repository that was renamed or transferred, and the
/// Gateway must not follow it to a repository whose owner it has not checked.
fn follow_only_to_another_host() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(decide_redirect)
}

fn decide_redirect(attempt: reqwest::redirect::Attempt<'_>) -> reqwest::redirect::Action {
    let first_host = attempt.previous().first().and_then(|url| url.host_str());
    let same_host = first_host == attempt.url().host_str();
    if same_host || attempt.previous().len() > MAX_REDIRECTS {
        attempt.stop()
    } else {
        attempt.follow()
    }
}

/// The path of a repository's API resource: `/repos/{owner}/{name}{tail}`.
pub(crate) fn repo_path(repository: &Repository, tail: &str) -> String {
    format!("/repos/{}{tail}", repository.as_str())
}

/// Encodes a ref name for a URL path, keeping the `/` between its components, so `#` and `?`
/// stay part of the name.
pub(crate) fn encode_ref(name: &str) -> String {
    name.split('/')
        .map(encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

/// Encodes one path segment, such as a label name, so `/` and `?` stay inside it.
pub(crate) fn encode_segment(segment: &str) -> String {
    utf8_percent_encode(segment, NON_ALPHANUMERIC).to_string()
}

/// How much of a response body is kept.
#[derive(Debug, Clone, Copy)]
enum BodyLimit {
    /// The end of the body, this many bytes.
    Tail(usize),
    /// The whole body, which must not be longer than this.
    Cap(usize),
}

/// The body of a successful answer, kept as `limit` says, or the refusal for an unsuccessful one.
async fn limited_body(response: reqwest::Response, limit: BodyLimit) -> Outcome<String> {
    if !response.status().is_success() {
        return Err(refusal_for(
            &Reply::read(response).await?,
            MissingMeans::NotFound,
        ));
    }
    match limit {
        BodyLimit::Tail(bytes) => read_tail(response, bytes).await,
        BodyLimit::Cap(bytes) => read_capped(response, bytes).await,
    }
}

/// A response body of at most `max_bytes`, read chunk by chunk; a longer one is refused.
async fn read_capped(mut response: reqwest::Response, max_bytes: usize) -> Outcome<String> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| Refusal::unavailable("GitHub's answer could not be read"))?
    {
        body.extend_from_slice(&chunk);
        refuse_over(max_bytes, body.len())?;
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// Refuses a length over `max_bytes`.
pub(crate) fn refuse_over(max_bytes: usize, length: usize) -> Outcome<()> {
    if length > max_bytes {
        Err(Refusal::gateway(
            ErrorCode::PayloadTooLarge,
            format!("GitHub's answer is larger than the {max_bytes} bytes the Gateway returns"),
        ))
    } else {
        Ok(())
    }
}

/// The end of a response body, at most `limit` bytes, read chunk by chunk.
async fn read_tail(mut response: reqwest::Response, limit: usize) -> Outcome<String> {
    let mut tail = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| Refusal::unavailable("GitHub's answer could not be read"))?
    {
        tail.extend_from_slice(&chunk);
        keep_end(&mut tail, limit * 2);
    }
    keep_end(&mut tail, limit);
    Ok(String::from_utf8_lossy(without_partial_character(&tail)).into_owned())
}

/// Drops the start of `bytes` until at most `limit` bytes are left.
fn keep_end(bytes: &mut Vec<u8>, limit: usize) {
    let excess = bytes.len().saturating_sub(limit);
    bytes.drain(..excess);
}

/// `bytes` without the tail of a UTF-8 character that was cut at its start.
fn without_partial_character(bytes: &[u8]) -> &[u8] {
    let partial = bytes
        .iter()
        .take_while(|byte| **byte & 0xC0 == 0x80)
        .count();
    bytes.get(partial..).unwrap_or_default()
}

/// The body of a successful answer, or the refusal for an unsuccessful one.
fn outcome_of(reply: Reply, missing: MissingMeans) -> Outcome<String> {
    if reply.status.is_success() {
        Ok(reply.body)
    } else {
        Err(refusal_for(&reply, missing))
    }
}

/// Parses a response body; an empty body is `null`.
fn parse_json(text: &str) -> Outcome<Value> {
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(text)
        .map_err(|_| Refusal::unavailable("GitHub answered with something that is not JSON"))
}

/// The `data` of a GraphQL answer, or why there is none.
fn graphql_data(reply: &Value) -> Outcome<Value> {
    let errors = reply
        .get("errors")
        .and_then(Value::as_array)
        .filter(|errors| !errors.is_empty());
    match errors {
        Some(errors) => Err(graphql_refusal(errors)),
        None => reply
            .get("data")
            .cloned()
            .ok_or_else(|| Refusal::unavailable("GitHub's GraphQL answer has no data")),
    }
}

/// The refusal for GraphQL errors: `not_found` when GitHub says a node is missing.
fn graphql_refusal(errors: &[Value]) -> Refusal {
    let message = errors
        .iter()
        .filter_map(|error| error.get("message").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("; ");
    let is_missing = errors
        .iter()
        .any(|error| error.get("type").and_then(Value::as_str) == Some("NOT_FOUND"));
    let is_rate_limited = errors
        .iter()
        .any(|error| error.get("type").and_then(Value::as_str) == Some("RATE_LIMITED"));
    if is_missing {
        Refusal::not_found(clip(&message))
    } else if is_rate_limited {
        Refusal::unavailable(format!(
            "GitHub is rate limiting the Gateway: {}",
            clip(&message)
        ))
    } else {
        Refusal::github_rejected(StatusCode::OK.as_u16(), clip(&message))
    }
}

/// The refusal for an unsuccessful answer.
fn refusal_for(reply: &Reply, missing: MissingMeans) -> Refusal {
    let message = clip(&github_message(&reply.body));
    if reply.status == StatusCode::NOT_FOUND && missing == MissingMeans::NotFound {
        Refusal::not_found(message)
    } else if is_rate_limited(reply) || reply.status.is_server_error() {
        Refusal::unavailable(format!("GitHub answered {}: {message}", reply.status))
    } else {
        Refusal::github_rejected(reply.status.as_u16(), message)
    }
}

/// Whether GitHub is rate limiting the Gateway.
fn is_rate_limited(reply: &Reply) -> bool {
    let exhausted = reply
        .headers
        .get("x-ratelimit-remaining")
        .is_some_and(|remaining| remaining == "0");
    let asked_to_wait = reply.headers.contains_key("retry-after");
    let says_so = github_message(&reply.body)
        .to_lowercase()
        .contains("rate limit");
    reply.status == StatusCode::TOO_MANY_REQUESTS
        || (reply.status == StatusCode::FORBIDDEN && (exhausted || asked_to_wait || says_so))
}

/// The `message` GitHub put in an error body, or the body itself.
fn github_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| value.get("message")?.as_str().map(str::to_owned))
        .unwrap_or_else(|| body.to_owned())
}

/// Cuts a message from GitHub to a length worth passing on.
fn clip(message: &str) -> String {
    message.chars().take(GITHUB_MESSAGE_MAX_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use github_gateway_protocol::{ErrorCause, ErrorCode};
    use reqwest::header::{HeaderName, HeaderValue};

    use super::*;

    fn header(name: &'static str, value: &'static str) -> (HeaderName, HeaderValue) {
        (
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        )
    }

    fn reply(status: u16, headers: &[(&'static str, &'static str)]) -> Reply {
        Reply {
            status: StatusCode::from_u16(status).unwrap(),
            headers: headers
                .iter()
                .map(|(name, value)| header(name, value))
                .collect(),
            body: r#"{"message":"m"}"#.to_owned(),
        }
    }

    fn cause(status: u16, missing: MissingMeans) -> ErrorCause {
        refusal_for(&reply(status, &[]), missing).cause()
    }

    fn rejected_with(cause: ErrorCause, status: u16) -> bool {
        matches!(cause, ErrorCause::GithubRejected(found) if found.get() == status)
    }

    #[test]
    fn a_missing_resource_is_not_found_when_reading_and_rejected_when_changing() {
        assert_eq!(
            cause(404, MissingMeans::NotFound),
            ErrorCause::Gateway(ErrorCode::NotFound)
        );
        assert!(rejected_with(cause(404, MissingMeans::Rejected), 404));
    }

    #[test]
    fn client_errors_are_rejections_and_server_errors_are_unavailability() {
        let unavailable = ErrorCause::Gateway(ErrorCode::GithubUnavailable);

        assert!(rejected_with(cause(422, MissingMeans::Rejected), 422));
        assert_eq!(cause(502, MissingMeans::Rejected), unavailable);
        assert_eq!(cause(429, MissingMeans::Rejected), unavailable);
    }

    #[test]
    fn a_forbidden_answer_with_no_rate_limit_left_is_unavailability() {
        let limited = reply(403, &[("x-ratelimit-remaining", "0")]);

        assert_eq!(
            refusal_for(&limited, MissingMeans::Rejected).cause(),
            ErrorCause::Gateway(ErrorCode::GithubUnavailable)
        );
        assert!(rejected_with(cause(403, MissingMeans::Rejected), 403));
    }

    #[test]
    fn a_secondary_rate_limit_is_unavailability_however_it_is_announced() {
        let unavailable = ErrorCause::Gateway(ErrorCode::GithubUnavailable);
        let waiting = reply(403, &[("retry-after", "60")]);
        let mut worded = reply(403, &[]);
        worded.body = r#"{"message":"You have exceeded a secondary rate limit."}"#.to_owned();

        assert_eq!(
            refusal_for(&waiting, MissingMeans::Rejected).cause(),
            unavailable
        );
        assert_eq!(
            refusal_for(&worded, MissingMeans::Rejected).cause(),
            unavailable
        );
    }

    #[test]
    fn a_graphql_rate_limit_is_unavailability() {
        let limited = graphql_refusal(&[json!({"type": "RATE_LIMITED", "message": "slow down"})]);

        assert_eq!(
            limited.cause(),
            ErrorCause::Gateway(ErrorCode::GithubUnavailable)
        );
    }

    #[test]
    fn graphql_errors_are_not_found_only_for_a_missing_node() {
        let missing = graphql_refusal(&[json!({"type": "NOT_FOUND", "message": "gone"})]);
        let other = graphql_refusal(&[json!({"type": "FORBIDDEN", "message": "no"})]);

        assert_eq!(missing.cause(), ErrorCause::Gateway(ErrorCode::NotFound));
        assert!(matches!(other.cause(), ErrorCause::GithubRejected(_)));
    }

    #[test]
    fn a_reply_at_the_byte_limit_is_allowed_and_one_more_byte_is_refused() {
        assert!(refuse_over(4, 4).is_ok());
        assert_eq!(
            refuse_over(4, 5).unwrap_err().cause(),
            ErrorCause::Gateway(ErrorCode::PayloadTooLarge)
        );
    }

    #[test]
    fn the_end_of_a_long_body_is_kept_without_a_cut_character() {
        let mut bytes = "あ".repeat(10).into_bytes();
        keep_end(&mut bytes, 7);

        let kept = without_partial_character(&bytes);

        assert_eq!(String::from_utf8_lossy(kept), "ああ");
        assert_eq!(kept.len(), 6);
    }

    #[test]
    fn a_ref_name_keeps_its_slashes_and_encodes_the_rest() {
        assert_eq!(encode_ref("feat/a#b?c"), "feat/a%23b%3Fc");
    }

    #[test]
    fn path_segments_keep_slashes_inside_them() {
        assert_eq!(encode_segment("feat/a b"), "feat%2Fa%20b");
    }
}
