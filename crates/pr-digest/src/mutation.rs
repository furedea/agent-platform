//! Open survivor reports and the latest weekly workflow.

use serde::Serialize;
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::api::Api;

#[derive(Serialize)]
pub(crate) struct Mutation {
    pub(crate) issues: Vec<Issue>,
    pub(crate) run: Option<Run>,
}

#[derive(Serialize)]
pub(crate) struct Issue {
    pub(crate) number: u64,
    pub(crate) updated_at: String,
}

#[derive(Serialize)]
pub(crate) struct Run {
    pub(crate) conclusion: String,
    pub(crate) date: String,
}

fn date(value: Option<&Value>) -> Result<String, String> {
    let timestamp = value.and_then(Value::as_str).ok_or("日時がありません．")?;
    OffsetDateTime::parse(timestamp, &Rfc3339)
        .map(|t| t.date().to_string())
        .map_err(|_| "日時の形式が不正です．".to_owned())
}

pub(crate) async fn issues(api: &Api, repo: &str) -> Result<Vec<Issue>, String> {
    let path = format!("repos/{repo}/issues?state=open");
    let rows: Vec<Value> = api.list(&path, None).await?;
    rows.iter()
        .filter(|v| {
            v.get("pull_request").is_none()
                && v.get("title")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.starts_with("Surviving mutants:"))
        })
        .map(|v| {
            Ok(Issue {
                number: v
                    .get("number")
                    .and_then(Value::as_u64)
                    .ok_or("Issue 番号がありません．")?,
                updated_at: date(v.get("updated_at"))?,
            })
        })
        .collect()
}

pub(crate) async fn run(api: &Api, repo: &str) -> Result<Option<Run>, String> {
    let Some(row) = api.mutation_run(repo).await? else {
        return Ok(None);
    };
    let conclusion = row
        .get("conclusion")
        .and_then(Value::as_str)
        .unwrap_or("pending");
    Ok(Some(Run {
        conclusion: conclusion
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .take(24)
            .collect(),
        date: date(row.get("created_at"))?,
    }))
}
