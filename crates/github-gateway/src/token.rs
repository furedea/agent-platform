//! The GitHub write token, read from a file the Gateway's launcher keeps fresh.

use std::fmt;
use std::path::PathBuf;

use crate::error::{Outcome, Refusal};

/// The Gateway reads its rotating file on every request. CI keeps its token in memory.
#[derive(Debug, Clone)]
pub(crate) enum TokenSource {
    File(PathBuf),
    Environment(Token),
}

/// A GitHub token. It never appears in `Debug` output or in an error message.
#[derive(Clone)]
pub(crate) struct Token(String);

impl TokenSource {
    /// The token stored at `path`.
    pub(crate) fn at(path: PathBuf) -> Self {
        Self::File(path)
    }

    pub(crate) fn environment() -> Outcome<Self> {
        let text = std::env::var("GITHUB_TOKEN")
            .map_err(|_| Refusal::internal("GITHUB_TOKEN is required"))?;
        token_in(&text).map(Self::Environment)
    }

    /// Reads the current token.
    pub(crate) async fn read(&self) -> Outcome<Token> {
        let path = match self {
            Self::Environment(token) => return Ok(token.clone()),
            Self::File(path) => path,
        };
        let text = tokio::fs::read_to_string(path)
            .await
            .map_err(|error| Refusal::internal(format!("cannot read the write token: {error}")))?;
        token_in(&text)
    }
}

impl Token {
    /// The token's text, for the places that send it to GitHub.
    pub(crate) fn reveal(&self) -> &str {
        &self.0
    }

    /// A token with the given text, for tests of the code that handles tokens.
    #[cfg(test)]
    pub(crate) fn for_test(text: &str) -> Self {
        Self(text.to_owned())
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Token(<redacted>)")
    }
}

/// The token in the text of a token file.
fn token_in(text: &str) -> Outcome<Token> {
    match text.trim() {
        "" => Err(Refusal::internal("the write token file is empty")),
        token => Ok(Token(token.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::block_on;

    async fn read_after_writes(first: &str, second: &str) -> (String, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        let file = TokenSource::at(path.clone());
        std::fs::write(&path, first).unwrap();
        let before = file.read().await.unwrap().reveal().to_owned();
        std::fs::write(&path, second).unwrap();
        let after = file.read().await.unwrap().reveal().to_owned();
        (before, after)
    }

    #[test]
    fn the_token_is_read_again_after_the_file_changes() {
        let (first, second) = block_on(read_after_writes("ghs_first\n", "ghs_second\n"));

        assert_eq!(
            (first.as_str(), second.as_str()),
            ("ghs_first", "ghs_second")
        );
    }

    #[test]
    fn a_missing_token_file_is_an_internal_failure() {
        let file = TokenSource::at(PathBuf::from("/nonexistent/token"));

        assert!(block_on(file.read()).is_err());
    }

    #[test]
    fn an_empty_token_is_an_internal_failure() {
        assert!(token_in("  \n").is_err());
        assert_eq!(token_in("ghs_x\n").unwrap().reveal(), "ghs_x");
    }

    #[test]
    fn the_debug_form_hides_the_token() {
        let token = Token::for_test("ghs_secret");

        assert_eq!(format!("{token:?}"), "Token(<redacted>)");
    }
}
