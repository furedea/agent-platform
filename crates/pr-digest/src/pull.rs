//! A digest row is built from one specific pull request head.

use serde::{Deserialize, Serialize};

use crate::api::Api;
use crate::checks::{self, Checks};
use crate::reviews::{self, Author, Reviews};
use crate::text::clean;

pub(crate) struct Target<'a> {
    pub(crate) api: &'a Api,
    pub(crate) repo: &'a str,
    pub(crate) number: u64,
    pub(crate) now: time::OffsetDateTime,
}

#[derive(Deserialize)]
pub(crate) struct OpenPull {
    pub(crate) number: u64,
    user: Option<Author>,
    draft: bool,
    title: String,
    head: Head,
}

#[derive(Deserialize)]
struct Head {
    sha: String,
}

#[derive(Serialize)]
pub(crate) struct Pull {
    pub(crate) number: u64,
    pub(crate) url: String,
    pub(crate) author: String,
    pub(crate) title: String,
    pub(crate) draft: bool,
    pub(crate) head_sha: String,
    pub(crate) checks: Checks,
    pub(crate) reviews: Reviews,
    pub(crate) action: &'static str,
    pub(crate) hint: String,
}

fn recommend(pr: &OpenPull, checks: &Checks, reviews: &Reviews) -> &'static str {
    if checks.failed > 0 && checks.failures.iter().all(|f| f.waiting) {
        return "7日待機中";
    }
    if checks.failed > 0 {
        return "CI失敗対応が必要";
    }
    if reviews.needs_review() || checks.gate_blocked || reviews.mergeable == "CONFLICTING" {
        return "レビュー指摘対応が必要";
    }
    if pr.draft
        || checks.pending > 0
        || reviews.auto_merge
        || reviews.mergeable != "MERGEABLE"
        || reviews.merge_state != "CLEAN"
        || checks
            .reason
            .as_ref()
            .is_some_and(|s| s.starts_with("Passed: eligible for auto-merge"))
    {
        return "自動マージ待ち";
    }
    "マージ可能"
}

pub(crate) async fn read(target: &Target<'_>, pr: OpenPull) -> Result<Pull, String> {
    let number = pr.number;
    let repo = target.repo;
    let sha = &pr.head.sha;
    if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("head SHA が不正です．".to_owned());
    }
    let mut reviews = reviews::read(target.api, repo, (number, sha)).await?;
    let checks = checks::read(target, sha, &mut reviews).await?;
    let command = if checks.failed == 0 { "view" } else { "checks" };
    let action = recommend(&pr, &checks, &reviews);
    Ok(Pull {
        number,
        url: format!("https://github.com/{repo}/pull/{number}"),
        author: pr
            .user
            .map_or_else(|| "ghost".to_owned(), |u| clean(&u.login, 64)),
        title: clean(&pr.title, 120),
        draft: pr.draft,
        head_sha: pr.head.sha,
        action,
        hint: format!("gh pr {command} {number} --repo {repo}"),
        checks,
        reviews,
    })
}

#[cfg(test)]
mod tests {
    use super::{Checks, Head, OpenPull, Reviews, recommend};

    fn pull() -> OpenPull {
        OpenPull {
            number: 1,
            user: None,
            draft: false,
            title: String::new(),
            head: Head {
                sha: "a".repeat(40),
            },
        }
    }

    fn ready() -> Reviews {
        Reviews {
            mergeable: "MERGEABLE".to_owned(),
            merge_state: "CLEAN".to_owned(),
            ..Reviews::default()
        }
    }

    #[test]
    fn draft_pending_unknown_mergeability_and_automatic_merge_are_not_ready() {
        let mut pr = pull();
        let mut reviews = ready();
        let mut checks = Checks::default();
        assert_eq!(recommend(&pr, &checks, &reviews), "マージ可能");
        pr.draft = true;
        assert_eq!(recommend(&pr, &checks, &reviews), "自動マージ待ち");
        pr.draft = false;
        checks.pending = 1;
        assert_eq!(recommend(&pr, &checks, &reviews), "自動マージ待ち");
        checks.pending = 0;
        reviews.mergeable = "UNKNOWN".to_owned();
        assert_eq!(recommend(&pr, &checks, &reviews), "自動マージ待ち");
        reviews = ready();
        reviews.merge_state = "BEHIND".to_owned();
        assert_eq!(recommend(&pr, &checks, &reviews), "自動マージ待ち");
        reviews = ready();
        reviews.auto_merge = true;
        assert_eq!(recommend(&pr, &checks, &reviews), "自動マージ待ち");
        checks.reason = Some("Passed: eligible for auto-merge (docs)".to_owned());
        assert_eq!(recommend(&pr, &checks, &ready()), "自動マージ待ち");
    }

    #[test]
    fn review_blocks_each_prevent_ready_even_on_a_clean_head() {
        let mut reviews = ready();
        let checks = Checks::default();
        reviews.decision = Some("CHANGES_REQUESTED".to_owned());
        assert_eq!(
            recommend(&pull(), &checks, &reviews),
            "レビュー指摘対応が必要"
        );
        reviews = ready();
        reviews.mergeable = "CONFLICTING".to_owned();
        assert_eq!(
            recommend(&pull(), &checks, &reviews),
            "レビュー指摘対応が必要"
        );
        let blocked = Checks {
            gate_blocked: true,
            ..Checks::default()
        };
        assert_eq!(
            recommend(&pull(), &blocked, &ready()),
            "レビュー指摘対応が必要"
        );
    }
}
