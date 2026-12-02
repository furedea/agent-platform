//! Whether the GitHub App was the last to push a branch.
//!
//! The Gateway's own ledger answers first. When it has no matching entry, for example after the
//! ledger was lost, GitHub's activity record of the branch answers instead. Anything else, an
//! unreachable GitHub included, means "no": an agent must not overwrite or rerun a branch it
//! cannot show is the App's.

use github_gateway_protocol::ObjectId;
use serde_json::Value;

use crate::config::AppLogin;
use crate::github_client::{GithubClient, repo_path};
use crate::push_ledger::{BranchAddress, PushLedger};

/// Decides whether a branch at a given commit was pushed by the App.
#[derive(Debug)]
pub(crate) struct BranchOwnership {
    ledger: PushLedger,
    github: GithubClient,
    app: AppLogin,
}

impl BranchOwnership {
    pub(crate) fn new(ledger: PushLedger, github: GithubClient, app: AppLogin) -> Self {
        Self {
            ledger,
            github,
            app,
        }
    }

    /// Whether the App's push left `branch` at `tip`.
    pub(crate) async fn is_pushed_by_app(&self, branch: BranchAddress<'_>, tip: &ObjectId) -> bool {
        self.ledger.last_push_was(branch, tip) || self.activity_shows_app_push(branch, tip).await
    }

    /// Records a push the Gateway made.
    pub(crate) fn record_push(&self, branch: BranchAddress<'_>, oid: &ObjectId) {
        report_failure(self.ledger.record(branch, oid));
    }

    /// Whether the newest push event of `branch` on GitHub is the App's and ends at `tip`.
    /// GitHub reports a force push and the creation of a branch as other event types, which this
    /// check does not read; the ledger covers the pushes the Gateway made.
    async fn activity_shows_app_push(&self, branch: BranchAddress<'_>, tip: &ObjectId) -> bool {
        let path = repo_path(branch.repository, "/activity");
        let query = [
            ("ref", branch.branch),
            ("activity_type", "push"),
            ("per_page", "1"),
        ];
        let activity = self.github.get_with_query(&path, &query).await;
        activity.is_ok_and(|events| is_push_by(&self.app, &events, tip))
    }
}

fn report_failure(result: std::io::Result<()>) {
    if let Err(error) = result {
        eprintln!("github-gateway: cannot write the push ledger: {error}");
    }
}

/// Whether the newest of `events`, GitHub's activity list, is a push by `app` ending at `tip`.
fn is_push_by(app: &AppLogin, events: &Value, tip: &ObjectId) -> bool {
    let newest = events.as_array().and_then(|events| events.first());
    let actor = newest.and_then(|event| event.pointer("/actor/login")?.as_str());
    let after = newest.and_then(|event| event.get("after")?.as_str());
    actor.is_some_and(|login| app.matches(login)) && after == Some(tip.as_str())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn tip() -> ObjectId {
        ObjectId::try_from("a".repeat(40)).unwrap()
    }

    fn app() -> AppLogin {
        AppLogin::new("furedea-agent[bot]")
    }

    #[test]
    fn the_newest_push_by_the_app_to_the_tip_counts() {
        let events = json!([{"actor": {"login": "furedea-agent[bot]"}, "after": "a".repeat(40)}]);

        assert!(is_push_by(&app(), &events, &tip()));
    }

    #[test]
    fn another_actor_another_commit_or_no_event_does_not_count() {
        let other = json!([{"actor": {"login": "kaito"}, "after": "a".repeat(40)}]);
        let moved = json!([{"actor": {"login": "furedea-agent[bot]"}, "after": "b".repeat(40)}]);

        assert!(!is_push_by(&app(), &other, &tip()));
        assert!(!is_push_by(&app(), &moved, &tip()));
        assert!(!is_push_by(&app(), &json!([]), &tip()));
        assert!(!is_push_by(
            &app(),
            &json!({"message": "Not Found"}),
            &tip()
        ));
    }
}
