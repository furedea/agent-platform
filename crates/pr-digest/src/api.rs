//! Only GETs and a fixed GraphQL document can reach the wire.

use std::time::Duration;

use reqwest::{Client, RequestBuilder, Response, Url, header::ACCEPT, redirect::Policy};
use serde::de::DeserializeOwned;
use serde_json::Value;

pub(crate) const PAGE_LIMIT: usize = 50;
const LOG_LIMIT: usize = 256 * 1024;
const MAX_REPLY: usize = 16 * 1024 * 1024;

pub(crate) struct Api {
    client: Client,
    base: String,
    token: String,
}

fn validate(base: &str) -> Result<(), String> {
    let invalid = "--api-base には HTTPS またはローカルの HTTP URL を指定してください．";
    let url = Url::parse(base).map_err(|_| invalid)?;
    let local = url.scheme() == "http"
        && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    if !(local || url.scheme() == "https")
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid.to_owned());
    }

    Ok(())
}

impl Api {
    pub(crate) fn new(base: &str, token: String) -> Result<Self, String> {
        validate(base)?;
        let client = Client::builder()
            .user_agent("agent-platform-pr-digest")
            .timeout(Duration::from_secs(20))
            .redirect(Policy::none())
            .build()
            .map_err(|_| "HTTP クライアントを初期化できません．")?;
        Ok(Self {
            client,
            base: base.trim_end_matches('/').to_owned(),
            token,
        })
    }

    fn get(&self, path: &str) -> RequestBuilder {
        self.client.get(format!("{}/{path}", self.base))
    }

    async fn send(&self, request: RequestBuilder) -> Result<Response, String> {
        request
            .bearer_auth(&self.token)
            .header(ACCEPT, "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .send()
            .await
            .map_err(|_| "GitHub 通信エラー".to_owned())
    }

    pub(crate) async fn list<T: DeserializeOwned>(
        &self,
        path: &str,
        key: Option<&str>,
    ) -> Result<Vec<T>, String> {
        list(self, path, key).await
    }

    pub(crate) async fn mutation_run(&self, repo: &str) -> Result<Option<Value>, String> {
        let path = format!("repos/{repo}/actions/workflows/mutation.yml/runs?per_page=1");
        let response = self.send(self.get(&path)).await?;
        latest_run(response).await
    }

    pub(crate) async fn reviews(&self, variables: Value) -> Result<Value, String> {
        let request = self
            .client
            .post(format!("{}/graphql", self.base))
            .json(&serde_json::json!({"query":crate::reviews::QUERY,"variables":variables}));
        pull_data(json_body(self.send(request).await?).await?)
    }

    pub(crate) async fn job_log(&self, repo: &str, job: u64) -> Option<String> {
        let path = format!("repos/{repo}/actions/jobs/{job}/logs");
        let response = self.send(self.get(&path)).await.ok()?;
        let log = log_response(&self.client, response).await?;
        capped_log(log).await
    }
}

async fn latest_run(response: Response) -> Result<Option<Value>, String> {
    if response.status() == 404 {
        return Ok(None);
    }
    let body = json_body(response).await?;
    Ok(body
        .get("workflow_runs")
        .and_then(Value::as_array)
        .ok_or("実行履歴の形式が不正です．")?
        .first()
        .cloned())
}

fn items<T: DeserializeOwned>(mut body: Value, key: Option<&str>) -> Result<Vec<T>, String> {
    let items = match key {
        Some(k) => body.get_mut(k).ok_or("一覧がありません．")?.take(),
        None => body,
    };
    serde_json::from_value(items).map_err(|_| "一覧の形式が不正です．".to_owned())
}

fn append(data: &mut Vec<u8>, chunk: &[u8]) -> Result<(), String> {
    if data.len() + chunk.len() > MAX_REPLY {
        return Err("応答サイズが上限を超えました．".to_owned());
    }
    data.extend_from_slice(chunk);
    Ok(())
}

async fn json_body(mut response: Response) -> Result<Value, String> {
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let mut data = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "応答を読み込めません．")?
    {
        append(&mut data, &chunk)?;
    }
    serde_json::from_slice(&data).map_err(|_| "JSON の形式が不正です．".to_owned())
}

fn pull_data(mut body: Value) -> Result<Value, String> {
    if body.get("errors").is_some() {
        return Err("GraphQL エラー".to_owned());
    }
    body.pointer_mut("/data/repository/pullRequest")
        .map(Value::take)
        .ok_or_else(|| "PR 情報がありません．".to_owned())
}

async fn list<T: DeserializeOwned>(
    api: &Api,
    path: &str,
    key: Option<&str>,
) -> Result<Vec<T>, String> {
    let mut all = Vec::new();
    let mut total = None;
    let mut pages = 1..=PAGE_LIMIT;
    let mut end = false;
    while !end {
        let page = pages.next().ok_or("ページ上限を超えました．")?;
        let request = api.get(path).query(&[("per_page", 100), ("page", page)]);
        let body = json_body(api.send(request).await?).await?;
        total = total.or_else(|| body.get("total_count").and_then(Value::as_u64));
        let rows: Vec<T> = items(body, key)?;
        end = rows.len() < 100;
        all.extend(rows);
    }
    // GitHub can return a short final page even when it counted more items.
    let read = u64::try_from(all.len()).unwrap_or(u64::MAX);
    if let (Some(key), Some(total)) = (key, total)
        && read < total
    {
        return Err(format!(
            "{key} の一覧が不完全です（{total} 件中 {read} 件を取得）．"
        ));
    }
    Ok(all)
}

// GitHub sends a short-lived signed download URL. Never forward the API credential.
async fn log_response(client: &Client, response: Response) -> Option<Response> {
    if response.status().is_success() {
        return Some(response);
    }
    if !response.status().is_redirection() {
        return None;
    }
    let url = Url::parse(
        response
            .headers()
            .get(reqwest::header::LOCATION)?
            .to_str()
            .ok()?,
    )
    .ok()?;
    let host = url.host_str()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || !(host.ends_with(".blob.core.windows.net")
            || host.ends_with(".actions.githubusercontent.com"))
    {
        return None;
    }
    client
        .get(url)
        .send()
        .await
        .ok()
        .filter(|r| r.status().is_success())
}

async fn capped_log(mut response: Response) -> Option<String> {
    let mut data = Vec::new();
    while data.len() < LOG_LIMIT
        && let Some(chunk) = response.chunk().await.ok()?
    {
        let n = chunk.len().min(LOG_LIMIT - data.len());
        data.extend_from_slice(chunk.get(..n)?);
    }
    Some(String::from_utf8_lossy(&data).into_owned())
}
