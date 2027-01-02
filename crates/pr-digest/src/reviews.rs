//! Head-pinned mergeability, feedback and bot review completion.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::{Api, PAGE_LIMIT};
use crate::text::clean;

pub(crate) const QUERY: &str = r"query DigestReviews($owner:String!, $name:String!, $number:Int!, $after:String, $reviews:String) {
  repository(owner:$owner, name:$name) {
    pullRequest(number:$number) {
      headRefOid mergeable mergeStateStatus reviewDecision autoMergeRequest { enabledAt }
      reviewThreads(first:100, after:$after) {
        nodes { isResolved }
        pageInfo { hasNextPage endCursor }
      }
      reviews(first:100, after:$reviews) {
        nodes { author { login } state commit { oid } }
        pageInfo { hasNextPage endCursor }
      }
    }
  }
}";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    head_ref_oid: String,
    mergeable: String,
    merge_state_status: String,
    review_decision: Option<String>,
    auto_merge_request: Option<Value>,
    review_threads: Connection<Thread>,
    reviews: Connection<Review>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection<T> {
    nodes: Vec<T>,
    page_info: PageInfo,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

fn next(info: PageInfo) -> Result<Option<String>, String> {
    if info.has_next_page {
        return info
            .end_cursor
            .map(Some)
            .ok_or_else(|| "ページ情報が不完全です．".to_owned());
    }
    Ok(None)
}

#[derive(Deserialize)]
struct Thread {
    #[serde(rename = "isResolved")]
    resolved: bool,
}

#[derive(Deserialize)]
struct Review {
    author: Option<Author>,
    state: String,
    commit: Option<Commit>,
}

#[derive(Deserialize)]
pub(crate) struct Author {
    pub(crate) login: String,
}

#[derive(Deserialize)]
struct Commit {
    oid: String,
}

#[derive(Serialize, Default)]
pub(crate) struct Reviews {
    pub(crate) mergeable: String,
    pub(crate) merge_state: String,
    pub(crate) unresolved: usize,
    pub(crate) claude: bool,
    pub(crate) codex: bool,
    pub(crate) decision: Option<String>,
    pub(crate) auto_merge: bool,
}

fn bots(result: &mut Reviews, reviews: &[Review], sha: &str) {
    let authors: Vec<_> = reviews
        .iter()
        .filter(|r| {
            r.commit.as_ref().is_some_and(|c| c.oid == sha)
                && matches!(
                    r.state.as_str(),
                    "APPROVED" | "COMMENTED" | "CHANGES_REQUESTED"
                )
        })
        .filter_map(|r| r.author.as_ref())
        .map(|a| a.login.strip_suffix("[bot]").unwrap_or(&a.login))
        .collect();
    result.claude |= authors.contains(&"github-actions");
    result.codex |= authors.contains(&"chatgpt-codex-connector");
}

impl Reviews {
    pub(crate) fn needs_review(&self) -> bool {
        self.unresolved > 0
            || matches!(
                self.decision.as_deref(),
                Some("CHANGES_REQUESTED" | "REVIEW_REQUIRED")
            )
    }
}

pub(crate) async fn read(api: &Api, repo: &str, head: (u64, &str)) -> Result<Reviews, String> {
    let (number, sha) = head;
    let (owner, name) = repo.split_once('/').ok_or("リポジトリ名が不正です．")?;
    let mut cursor = Cursor::default();
    let mut result = Reviews::default();
    let mut pages = 1..=PAGE_LIMIT;
    while !cursor.done() {
        pages.next().ok_or("レビューのページ上限を超えました．")?;
        let vars = json!({"owner":owner,"name":name,"number":number,"after":cursor.threads,"reviews":cursor.reviews});
        let page: Page = serde_json::from_value(api.reviews(vars).await?)
            .map_err(|_| "レビュー情報が不完全です．")?;
        record(&mut result, &mut cursor, (page, sha))?;
    }
    Ok(result)
}

#[derive(Default)]
struct Cursor {
    started: bool,
    threads: Option<String>,
    reviews: Option<String>,
}

impl Cursor {
    fn done(&self) -> bool {
        self.started && self.threads.is_none() && self.reviews.is_none()
    }
}

fn record(
    result: &mut Reviews,
    cursor: &mut Cursor,
    (page, sha): (Page, &str),
) -> Result<(), String> {
    if page.head_ref_oid != sha {
        return Err("取得中に head が更新されました．".to_owned());
    }
    result.mergeable = clean(&page.mergeable, 32);
    result.merge_state = clean(&page.merge_state_status, 32);
    result.decision = page.review_decision.filter(|s| {
        matches!(
            s.as_str(),
            "APPROVED" | "REVIEW_REQUIRED" | "CHANGES_REQUESTED"
        )
    });
    result.auto_merge = page.auto_merge_request.is_some();
    if !cursor.started || cursor.threads.is_some() {
        result.unresolved += page
            .review_threads
            .nodes
            .iter()
            .filter(|t| !t.resolved)
            .count();
        cursor.threads = next(page.review_threads.page_info)?;
    }
    if !cursor.started || cursor.reviews.is_some() {
        bots(result, &page.reviews.nodes, sha);
        cursor.reviews = next(page.reviews.page_info)?;
    }
    cursor.started = true;
    Ok(())
}
