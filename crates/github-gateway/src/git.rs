//! Running `git` against a repository the Gateway owns, without trusting any configuration.
//!
//! Every command clears the environment, ignores system and global configuration, disables hooks
//! and credential helpers, and allows only the `https` and `file` transports. The credential of a
//! remote travels in the environment as an HTTP header scoped to the remote's URL, never on the
//! command line.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};

use crate::token::Token;

/// The most bytes of git's error output kept in a failure.
const STDERR_MAX_BYTES: usize = 2000;
/// Configuration every command runs with.
const FIXED_CONFIG: [(&str, &str); 6] = [
    ("core.hooksPath", "/dev/null"),
    ("core.fsmonitor", "false"),
    ("credential.helper", ""),
    ("transfer.fsckObjects", "true"),
    ("gc.auto", "0"),
    ("maintenance.auto", "false"),
];

/// A bare repository the Gateway owns.
#[derive(Debug, Clone)]
pub(crate) struct Git {
    git_dir: PathBuf,
}

/// A git remote and the credential for it.
#[derive(Debug, Clone)]
pub(crate) struct Remote {
    url: String,
    token: Token,
}

/// A git command that did not succeed.
#[derive(Debug, Clone)]
pub(crate) struct GitFailure {
    /// What git printed on its error stream, cut to a short length.
    pub(crate) stderr: String,
    /// The exit code, absent when git did not start or was stopped by a signal.
    pub(crate) code: Option<i32>,
}

/// The standard output of a successful command.
pub(crate) type GitOutput = Vec<u8>;

impl Git {
    /// The bare repository at `git_dir`.
    pub(crate) fn at(git_dir: PathBuf) -> Self {
        Self { git_dir }
    }

    /// The repository's directory.
    pub(crate) fn dir(&self) -> &Path {
        &self.git_dir
    }

    /// Runs `git <args>` and returns its output.
    pub(crate) async fn run(&self, args: &[&str]) -> Result<GitOutput, GitFailure> {
        run_to_end(build_command(&self.git_dir, args, None), None).await
    }

    /// Runs `git <args>` with `input` on its standard input.
    pub(crate) async fn run_with_input(
        &self,
        args: &[&str],
        input: &[u8],
    ) -> Result<GitOutput, GitFailure> {
        run_to_end(build_command(&self.git_dir, args, None), Some(input)).await
    }

    /// Runs `git <args>` against `remote`, with its credential.
    pub(crate) async fn run_remote(
        &self,
        remote: &Remote,
        args: &[&str],
    ) -> Result<GitOutput, GitFailure> {
        run_to_end(build_command(&self.git_dir, args, Some(remote)), None).await
    }

    /// The command for `git <args>`, hardened as described in the module documentation.
    #[cfg(test)]
    pub(crate) fn command(&self, args: &[&str], remote: Option<&Remote>) -> Command {
        build_command(&self.git_dir, args, remote)
    }
}

impl Remote {
    /// The remote at `url`, reached with `token`.
    pub(crate) fn new(url: String, token: Token) -> Self {
        Self { url, token }
    }

    /// The remote's URL.
    pub(crate) fn url(&self) -> &str {
        &self.url
    }
}

impl GitFailure {
    /// Whether git's error output contains `text`.
    pub(crate) fn mentions(&self, text: &str) -> bool {
        self.stderr.contains(text)
    }

    fn without_exit(stderr: String) -> Self {
        Self { stderr, code: None }
    }
}

fn build_command(git_dir: &Path, args: &[&str], remote: Option<&Remote>) -> Command {
    let mut command = Command::new("git");
    command
        .env_clear()
        .kill_on_drop(true)
        .envs(base_environment(git_dir))
        .envs(remote.map(credential_environment).unwrap_or_default())
        .arg("--git-dir")
        .arg(git_dir);
    for (key, value) in FIXED_CONFIG {
        command.arg("-c").arg(format!("{key}={value}"));
    }
    command.args(args);
    command
}

/// The environment every git command gets: a search path, and nothing from the caller's own
/// configuration.
fn base_environment(git_dir: &Path) -> Vec<(OsString, OsString)> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    vec![
        ("PATH".into(), path),
        ("HOME".into(), git_dir.into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        ("GIT_ALLOW_PROTOCOL".into(), "https:file".into()),
        ("LC_ALL".into(), "C".into()),
    ]
}

/// The environment that makes git send the token to this remote and to no other. Remotes that are
/// not HTTP, such as a local path in a test, get no credential.
fn credential_environment(remote: &Remote) -> Vec<(String, String)> {
    let is_http = remote.url.starts_with("https://") || remote.url.starts_with("http://");
    if !is_http {
        return Vec::new();
    }
    let login = STANDARD.encode(format!("x-access-token:{}", remote.token.reveal()));
    vec![
        ("GIT_CONFIG_COUNT".to_owned(), "1".to_owned()),
        (
            "GIT_CONFIG_KEY_0".to_owned(),
            format!("http.{}.extraHeader", remote.url),
        ),
        (
            "GIT_CONFIG_VALUE_0".to_owned(),
            format!("Authorization: Basic {login}"),
        ),
    ]
}

async fn run_to_end(mut command: Command, input: Option<&[u8]>) -> Result<GitOutput, GitFailure> {
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| GitFailure::without_exit(format!("git did not start: {error}")))?;
    feed(&mut child, input).await;
    let output = child
        .wait_with_output()
        .await
        .map_err(|error| GitFailure::without_exit(format!("git did not finish: {error}")))?;
    output_of(&output)
}

/// Writes `input` to the standard input of `child`, and closes it.
async fn feed(child: &mut Child, input: Option<&[u8]>) {
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        // A command that stops reading early closes the pipe; its exit status tells why.
        let _ = stdin.write_all(input).await;
    }
}

fn output_of(output: &Output) -> Result<GitOutput, GitFailure> {
    if output.status.success() {
        Ok(output.stdout.clone())
    } else {
        Err(GitFailure {
            stderr: tail(&output.stderr),
            code: output.status.code(),
        })
    }
}

/// The last bytes of git's error output, as text.
fn tail(stderr: &[u8]) -> String {
    let start = stderr.len().saturating_sub(STDERR_MAX_BYTES);
    String::from_utf8_lossy(stderr.get(start..).unwrap_or_default())
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    fn git() -> Git {
        Git::at(PathBuf::from("/mirror.git"))
    }

    fn args_of(command: &Command) -> Vec<String> {
        command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    fn env_of(command: &Command, key: &str) -> Option<String> {
        command
            .as_std()
            .get_envs()
            .find(|(name, _)| *name == OsStr::new(key))
            .and_then(|(_, value)| value.map(|value| value.to_string_lossy().into_owned()))
    }

    #[test]
    fn every_command_ignores_user_and_system_configuration_and_hooks() {
        let command = git().command(&["status"], None);
        let args = args_of(&command);

        assert_eq!(
            env_of(&command, "GIT_CONFIG_NOSYSTEM").as_deref(),
            Some("1")
        );
        assert_eq!(
            env_of(&command, "GIT_CONFIG_GLOBAL").as_deref(),
            Some("/dev/null")
        );
        assert!(args.contains(&"core.hooksPath=/dev/null".to_owned()));
        assert!(args.contains(&"transfer.fsckObjects=true".to_owned()));
        assert!(args.contains(&"credential.helper=".to_owned()));
        assert_eq!(args.last().map(String::as_str), Some("status"));
    }

    #[test]
    fn the_token_goes_in_the_environment_for_http_remotes_and_never_in_the_arguments() {
        let token = Token::for_test("ghs_secret_value");
        let remote = Remote::new("https://github.com/o/r.git".to_owned(), token);
        let login = STANDARD.encode("x-access-token:ghs_secret_value");

        let command = git().command(&["fetch", remote.url()], Some(&remote));
        let args = args_of(&command).join(" ");

        assert!(!args.contains("ghs_secret_value") && !args.contains(&login));
        assert_eq!(
            env_of(&command, "GIT_CONFIG_KEY_0").as_deref(),
            Some("http.https://github.com/o/r.git.extraHeader")
        );
        assert_eq!(
            env_of(&command, "GIT_CONFIG_VALUE_0"),
            Some(format!("Authorization: Basic {login}"))
        );
    }

    #[test]
    fn a_local_remote_gets_no_credential() {
        let remote = Remote::new("/srv/o/r.git".to_owned(), Token::for_test("ghs_x"));

        let command = git().command(&["fetch", remote.url()], Some(&remote));

        assert_eq!(env_of(&command, "GIT_CONFIG_COUNT"), None);
    }
}
