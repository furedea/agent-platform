//! Extract facts from untrusted CI output. Never print raw logs or comments.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

use crate::pull::{Pull, Target};
use crate::text::clean;

pub(crate) struct Evidence {
    pub(crate) name: String,
    pub(crate) body: String,
    pub(crate) job: Option<u64>,
}

#[derive(Serialize)]
pub(crate) struct Failure {
    pub(crate) name: String,
    pub(crate) diagnosis: String,
    pub(crate) waiting: bool,
    #[serde(skip)]
    ids: BTreeSet<String>,
}

pub(crate) type Advisories = BTreeMap<String, BTreeSet<u64>>;

pub(crate) fn advisories(pulls: &[Pull]) -> Advisories {
    let mut index = Advisories::new();
    for pull in pulls {
        let ids = pull.checks.failures.iter().flat_map(|f| &f.ids);
        add_to_index(&mut index, pull.number, ids);
    }
    index
}

fn add_to_index<'a>(index: &mut Advisories, number: u64, ids: impl Iterator<Item = &'a String>) {
    for id in ids {
        index.entry(id.clone()).or_default().insert(number);
    }
}

#[derive(Deserialize)]
struct Comment {
    user: Option<crate::reviews::Author>,
    body: String,
}

async fn renovate(target: &Target<'_>) -> Option<String> {
    let path = format!("repos/{}/issues/{}/comments", target.repo, target.number);
    let comments: Vec<Comment> = target.api.list(&path, None).await.ok()?;
    comments
        .into_iter()
        .rev()
        .filter(|c| {
            c.user
                .as_ref()
                .is_some_and(|u| matches!(u.login.as_str(), "renovate[bot]" | "renovate"))
        })
        .map(|c| c.body)
        .find(|body| release(body).is_some() || age_message(body))
}

pub(crate) async fn diagnose(target: &Target<'_>, mut input: Evidence) -> Failure {
    let summary = clean(input.body.lines().next().unwrap_or_default(), 100);
    if let Some(job) = input.job
        && let Some(log) = target.api.job_log(target.repo, job).await
    {
        input.body.push('\n');
        input.body.push_str(&log);
    }
    let name = input.name.to_ascii_lowercase();
    if name == "renovate/artifacts"
        && release(&input.body).is_none()
        && let Some(comment) = renovate(target).await
    {
        input.body.push('\n');
        input.body.push_str(&comment);
    }
    let mut result = Failure {
        name: clean(&input.name, 80),
        diagnosis: String::new(),
        waiting: false,
        ids: BTreeSet::new(),
    };
    result.diagnosis = if age_message(&input.body)
        || (name == "renovate/artifacts" && release(&input.body).is_some())
    {
        cooldown(&mut result, &input.body, target.now)
    } else if name.contains("audit") || input.body.contains("pnpm audit") {
        audit(&mut result, &input.body)
    } else if summary.is_empty() {
        "失敗したジョブを確認してください．".to_owned()
    } else {
        format!("{summary}．失敗箇所を確認してください．")
    };
    result
}

fn age_message(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("minimumreleaseage")
        || lower.contains("minimum release age")
        || lower.contains("err_pnpm_no_mature_matching_version")
}

fn release(text: &str) -> Option<OffsetDateTime> {
    // Ignore Actions line prefixes and the comparison cutoff printed by pnpm.
    static RELEASE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:published|released|release|publish)",
            r#"(?:[ _-]?(?:at|on|date|time|timestamp))?[ \t"':=`|]+"#,
            r"(\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d))"
        ))
        .ok()
    });
    RELEASE
        .as_ref()?
        .captures_iter(text)
        .filter_map(|c| OffsetDateTime::parse(c.get(1)?.as_str(), &Rfc3339).ok())
        .max()
}

fn unlock(text: &str) -> Option<OffsetDateTime> {
    let instant = release(text)?.checked_add(Duration::days(7))?;
    instant.checked_to_offset(UtcOffset::from_hms(9, 0, 0).ok()?)
}

fn jst(time: OffsetDateTime) -> String {
    let mut value = format!("{} {:02}:{:02}", time.date(), time.hour(), time.minute());
    if time.second() != 0 || time.nanosecond() != 0 {
        value = format!("{value}:{:02}", time.second());
    }
    if time.nanosecond() != 0 {
        value.push_str(format!(".{:09}", time.nanosecond()).trim_end_matches('0'));
    }
    format!("{value} JST")
}

fn cooldown(failure: &mut Failure, body: &str, now: OffsetDateTime) -> String {
    let Some(time) = unlock(body) else {
        return "minimumReleaseAge の対象と公開日時を確認してください．".to_owned();
    };
    failure.waiting = now < time;
    let date = jst(time);
    if failure.waiting {
        format!("7 日間の待機は {date} に終了します．")
    } else {
        format!("{date} に待機終了．再実行結果を確認してください．")
    }
}

fn matches(text: &str, pattern: &str) -> BTreeSet<String> {
    let Ok(regex) = Regex::new(pattern) else {
        return BTreeSet::new();
    };
    regex
        .captures_iter(text)
        .filter_map(|caps| caps.get(1).map(|m| m.as_str().to_owned()))
        .take(64)
        .collect()
}

fn audit(failure: &mut Failure, text: &str) -> String {
    let ansi = Regex::new(r"\x1b\[[0-9;]*m").ok();
    let stripped = ansi.as_ref().map(|re| re.replace_all(text, ""));
    let body = stripped.as_deref().unwrap_or(text);
    failure.ids = matches(
        body,
        r"\b(GHSA-[a-zA-Z0-9]{4}-[a-zA-Z0-9]{4}-[a-zA-Z0-9]{4})\b",
    );
    let packages = matches(
        body,
        r#"(?i)\b(?:package|module_name)\b["\s:│|`]+((?:@[a-z0-9._-]+/)?[a-z0-9._-]+)"#,
    );
    let counts = matches(
        body,
        r"(?i)\b([0-9]+)\s+(?:(?:low|moderate|high|critical)(?: severity)?\s+)?vulnerabilit(?:ies|y)\b",
    );
    let count = counts
        .iter()
        .filter_map(|n| n.parse::<u64>().ok())
        .max()
        .map_or(String::new(), |n| format!("脆弱性 {n} 件．"));
    let names = packages
        .iter()
        .take(6)
        .map(|s| clean(s, 80))
        .collect::<Vec<_>>()
        .join("，");
    let packages = if names.is_empty() {
        "パッケージ"
    } else {
        &names
    };
    format!("{count}{packages} の修正版と依存経路を確認してください．")
}

#[cfg(test)]
mod tests {
    use super::{age_message, jst, unlock};

    #[test]
    fn only_explicit_release_times_start_the_seven_day_clock() {
        assert!(
            unlock("2027-01-02T00:01:02Z minimumReleaseAge cutoff (2026-12-26T00:01:02Z)")
                .is_none()
        );
        assert!(unlock("published at 2027-02-31T12:00:00Z").is_none());
        let date = unlock("published at 2028-02-22T11:45:00.125-04:00").unwrap();
        assert_eq!(jst(date), "2028-03-01 00:45:00.125 JST");
        assert_eq!(
            jst(unlock("releaseTimestamp: 2026-12-01T07:11:00Z").unwrap()),
            "2026-12-08 16:11 JST"
        );
    }

    #[test]
    fn actions_line_prefixes_do_not_start_a_cooldown() {
        let log = "2027-01-02T09:20:00.0000000Z Run pnpm publish\n\
                   2027-01-02T09:20:01.0000000Z Preparing release\r\n\
                   2027-01-02T09:20:02.0000000Z Nothing published\r\
                   2027-01-02T09:20:03.0000000Z ERR_PNPM_NO_MATURE_MATCHING_VERSION";
        assert_eq!(unlock(log), None);
    }

    #[test]
    fn pnpm_age_errors_must_have_a_specific_marker() {
        assert!(age_message("ERR_PNPM_NO_MATURE_MATCHING_VERSION"));
        assert!(age_message("minimum release age"));
        assert!(age_message("minimumReleaseAge"));
        assert!(!age_message("artifact update failed"));
    }
}
