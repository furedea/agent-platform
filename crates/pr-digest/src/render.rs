//! Concise Markdown. Links and commands use only validated identifiers.

use crate::{Digest, pull::Pull};

fn completion(done: bool) -> &'static str {
    if done { "完了" } else { "未確認" }
}

fn pull(row: &Pull, repo: &str) {
    let draft = if row.draft { "（下書き）" } else { "" };
    let reviews = &row.reviews;
    let checks = &row.checks;
    println!(
        "- [{repo}#{}]({}) **{}**{draft} `{}`（`{}`，{}，`{:.8}`）",
        row.number, row.url, row.action, row.title, row.author, reviews.mergeable, row.head_sha
    );
    println!(
        "  - CI 成功 {}，保留 {}，失敗 {}．未解決 {}，Claude {}，Codex {}．`{}`",
        checks.passed,
        checks.pending,
        checks.failed,
        reviews.unresolved,
        completion(reviews.claude),
        completion(reviews.codex),
        row.hint
    );
    if let Some(reason) = &checks.reason {
        println!("  - 自動マージ `{reason}`");
    }
    if reviews.mergeable == "CONFLICTING" {
        println!("  - ベースブランチとの競合を解消してください．");
    } else if checks.gate_blocked && reviews.unresolved == 0 {
        println!("  - レビューゲートの承認条件を確認してください．");
    }
    for failure in &checks.failures {
        println!("  - `{}`  `{}`", failure.name, failure.diagnosis);
    }
}

pub(crate) fn markdown(digest: &Digest) {
    if digest
        .repositories
        .iter()
        .all(|r| r.pulls.is_empty() && r.errors.is_empty())
    {
        println!(
            "全 {} リポジトリで要対応 PR はありません．",
            digest.repositories.len()
        );
    }
    for report in &digest.repositories {
        repository(report);
    }
}

fn repository(report: &crate::Report) {
    let repo = report.repository.as_str();
    for row in &report.pulls {
        pull(row, repo);
    }
    for (id, numbers) in &report.advisories {
        let related = numbers
            .iter()
            .map(|n| format!("#{n}"))
            .collect::<Vec<_>>()
            .join("，");
        println!("- {repo} `{id}`（{related}）");
    }
    for err in &report.errors {
        println!("- {repo} 取得失敗．{err}");
    }
    for issue in &report.mutation.issues {
        println!(
            "- {repo}#{} 未検出の変異，更新 {}．",
            issue.number, issue.updated_at
        );
    }
    if let Some(run) = &report.mutation.run {
        println!("- {repo} mutation.yml {}，{}．", run.conclusion, run.date);
    }
}
