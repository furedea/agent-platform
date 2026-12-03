//! Detection of credentials in text and file content.

use std::sync::LazyLock;

use regex::bytes::Regex;

/// What kind of credential a pattern recognizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SecretKind {
    /// A GitHub token (`ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`, `github_pat_`).
    GithubToken,
    /// A PEM private key header.
    PrivateKey,
    /// An AWS access key ID.
    AwsAccessKey,
    /// A Slack token.
    SlackToken,
    /// A Google API key.
    GoogleApiKey,
    /// An Anthropic or `OpenAI` API key.
    ModelApiKey,
}

/// A pattern for one kind of credential.
struct Pattern {
    kind: SecretKind,
    regex: Regex,
}

/// The regular expression of each kind of credential.
const PATTERN_SOURCES: [(SecretKind, &str); 8] = [
    (
        SecretKind::GithubToken,
        r"(?:^|[^A-Za-z0-9])gh[pousr]_[A-Za-z0-9]{36,255}(?:[^A-Za-z0-9]|$)",
    ),
    (
        SecretKind::GithubToken,
        r"(?:^|[^A-Za-z0-9])github_pat_[A-Za-z0-9_]{22,255}(?:[^A-Za-z0-9_]|$)",
    ),
    (
        SecretKind::PrivateKey,
        r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?-----",
    ),
    (
        SecretKind::AwsAccessKey,
        r"(?:^|[^A-Za-z0-9])(?:AKIA|ASIA|AGPA|AIDA|AROA|ANPA|ANVA|ABIA|ACCA)[A-Z0-9]{16}(?:[^A-Za-z0-9]|$)",
    ),
    (SecretKind::SlackToken, r"xox[abeoprs]-[A-Za-z0-9-]{10,}"),
    (
        SecretKind::GoogleApiKey,
        r"(?:^|[^A-Za-z0-9])AIza[0-9A-Za-z_-]{35}(?:[^0-9A-Za-z_-]|$)",
    ),
    (
        SecretKind::ModelApiKey,
        r"(?:^|[^A-Za-z0-9])sk-(?:ant-|proj-|admin-|svcacct-)[A-Za-z0-9_-]{20,}",
    ),
    (
        SecretKind::ModelApiKey,
        r"(?:^|[^A-Za-z0-9])sk-[A-Za-z0-9]{32,}(?:[^A-Za-z0-9]|$)",
    ),
];

/// Every pattern, compiled once. A pattern that fails to compile is a bug that the tests of this
/// module catch, and it is skipped here instead of aborting the Gateway.
static PATTERNS: LazyLock<Vec<Pattern>> = LazyLock::new(compile_patterns);

impl SecretKind {
    /// A name for the kind, safe to show an agent.
    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::GithubToken => "a GitHub token",
            Self::PrivateKey => "a private key",
            Self::AwsAccessKey => "an AWS access key ID",
            Self::SlackToken => "a Slack token",
            Self::GoogleApiKey => "a Google API key",
            Self::ModelApiKey => "a model provider API key",
        }
    }
}

/// The kind of the first credential found in `content`, which may be any bytes.
pub(crate) fn find_secret(content: &[u8]) -> Option<SecretKind> {
    PATTERNS
        .iter()
        .find(|pattern| pattern.regex.is_match(content))
        .map(|pattern| pattern.kind)
}

fn compile_patterns() -> Vec<Pattern> {
    PATTERN_SOURCES
        .iter()
        .filter_map(|(kind, source)| compile(*kind, source))
        .collect()
}

fn compile(kind: SecretKind, source: &str) -> Option<Pattern> {
    Regex::new(source).ok().map(|regex| Pattern { kind, regex })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Option<SecretKind> {
        find_secret(text.as_bytes())
    }

    #[test]
    fn every_pattern_compiles() {
        assert_eq!(PATTERNS.len(), PATTERN_SOURCES.len());
    }

    #[test]
    fn github_tokens_of_every_prefix_are_found() {
        let body = "x".repeat(36);

        assert_eq!(
            found(&format!("token: ghp_{body} end")),
            Some(SecretKind::GithubToken)
        );
        assert_eq!(found(&format!("gho_{body}")), Some(SecretKind::GithubToken));
        assert_eq!(found(&format!("ghu_{body}")), Some(SecretKind::GithubToken));
        assert_eq!(found(&format!("ghs_{body}")), Some(SecretKind::GithubToken));
        assert_eq!(found(&format!("ghr_{body}")), Some(SecretKind::GithubToken));
        assert_eq!(
            found(&format!("{}{}", "github_pat_", "A1_".repeat(10))),
            Some(SecretKind::GithubToken)
        );
    }

    #[test]
    fn a_token_next_to_an_underscore_or_other_punctuation_is_still_found() {
        let token = format!("ghp_{}", "x".repeat(36));

        assert_eq!(found(&format!("_{token}")), Some(SecretKind::GithubToken));
        assert_eq!(found(&format!("{token}_")), Some(SecretKind::GithubToken));
        assert_eq!(
            found(&format!("key=\"{token}\"")),
            Some(SecretKind::GithubToken)
        );
        assert_eq!(found(&token), Some(SecretKind::GithubToken));
        assert_eq!(found(&format!("a{token}")), None);
    }

    #[test]
    fn private_key_headers_are_found_and_certificates_are_not() {
        let header = |kind: &str| format!("-----BEGIN {kind}PRIVATE{}", " KEY-----");

        assert_eq!(found(&header("")), Some(SecretKind::PrivateKey));
        assert_eq!(found(&header("RSA ")), Some(SecretKind::PrivateKey));
        assert_eq!(found(&header("OPENSSH ")), Some(SecretKind::PrivateKey));
        assert_eq!(found("-----BEGIN CERTIFICATE-----"), None);
    }

    #[test]
    fn aws_slack_google_and_model_keys_are_found() {
        assert_eq!(
            found(&["AKIA", "IOSFODNN7EXAMPLE"].concat()),
            Some(SecretKind::AwsAccessKey)
        );
        assert_eq!(
            found(&["xox", "b-1234567890-abcdef"].concat()),
            Some(SecretKind::SlackToken)
        );
        assert_eq!(
            found(&["AIza", "SyA-1234567890abcdefghijklmnopqrstu"].concat()),
            Some(SecretKind::GoogleApiKey)
        );
        let model_keys = [
            ["sk-", "ant-api03-abcdefghijklmnopqrstu"].concat(),
            ["sk-", "proj-abcdefghijklmnopqrstuvwxyz"].concat(),
            ["sk-", "admin-abcdefghijklmnopqrstuvwx"].concat(),
            ["sk-", "svcacct-abcdefghijklmnopqrstuv"].concat(),
            ["sk-", &"A1b2".repeat(12)].concat(),
        ];
        assert!(
            model_keys
                .iter()
                .all(|key| found(key) == Some(SecretKind::ModelApiKey))
        );
        assert_eq!(found("sk-learn and sk-short are not keys"), None);
    }

    #[test]
    fn ordinary_text_is_not_flagged() {
        let text = "Fix the ghp_ prefix handling; see AKIA docs and github_pat_ notes.";

        assert_eq!(found(text), None);
        assert_eq!(find_secret(&[0xff, 0xfe, 0x00, 0x41]), None);
    }

    #[test]
    fn a_token_inside_binary_data_is_found() {
        let mut data = vec![0u8, 255, 1, 2];
        data.extend_from_slice(format!("ghs_{}", "a".repeat(36)).as_bytes());
        data.extend_from_slice(&[0, 9, 9]);

        assert_eq!(find_secret(&data), Some(SecretKind::GithubToken));
    }
}
