//! Running `git` against a repository the Gateway owns, without trusting any configuration.
//!
//! Every command clears the environment, ignores system and global configuration, disables hooks
//! and credential helpers, and allows only the `https` and `file` transports. The credential of a
//! remote travels in the environment as an HTTP header scoped to the remote's URL, never on the
//! command line.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, Command};

use crate::token::Token;

/// How long one git command may run before it is killed. A stalled connection to GitHub would
/// otherwise hold a repository's mirror for as long as the Gateway lives.
const GIT_TIMEOUT: Duration = Duration::from_mins(10);
/// What a failure says when a command printed more than it was allowed to.
const OVER_LIMIT: &str = "git printed more than the Gateway allows";
/// The most bytes of each of git's output streams kept in a failure.
const TAIL_MAX_BYTES: usize = 2000;
/// Configuration every command runs with.
const FIXED_CONFIG: [(&str, &str); 11] = [
    ("core.hooksPath", "/dev/null"),
    ("core.fsmonitor", "false"),
    ("credential.helper", ""),
    ("transfer.fsckObjects", "true"),
    // What GitHub holds is trusted, and old repositories hold objects that fail the checks. The
    // objects an agent sends are checked by `index-pack --strict`.
    ("fetch.fsckObjects", "false"),
    ("gc.auto", "0"),
    ("maintenance.auto", "false"),
    // Objects above this size are streamed rather than held in memory, so a small pack that
    // inflates to a huge object cannot use up the Gateway's memory while it is indexed.
    ("core.bigFileThreshold", "1m"),
    // A renamed or transferred repository is redirected by GitHub; the Gateway stops there instead
    // of following it to an owner it has not checked.
    ("http.followRedirects", "false"),
    ("http.lowSpeedLimit", "1000"),
    ("http.lowSpeedTime", "60"),
];

/// A bare repository the Gateway owns, optionally with a quarantine: a directory that receives
/// every object git writes, while the repository's own objects stay readable and unchanged.
#[derive(Debug, Clone)]
pub(crate) struct Git {
    git_dir: PathBuf,
    quarantine: Option<PathBuf>,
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
    /// What git printed on its output stream, cut to a short length. `git push --porcelain`
    /// reports why a ref was rejected here, not on the error stream.
    pub(crate) stdout: String,
    /// The exit code, absent when git did not start or was stopped by a signal.
    pub(crate) code: Option<i32>,
}

/// The standard output of a successful command.
pub(crate) type GitOutput = Vec<u8>;

impl Git {
    /// The bare repository at `git_dir`.
    pub(crate) fn at(git_dir: PathBuf) -> Self {
        Self {
            git_dir,
            quarantine: None,
        }
    }

    /// The same repository, with new objects going to `quarantine`.
    pub(crate) fn quarantined(&self, quarantine: PathBuf) -> Self {
        Self {
            git_dir: self.git_dir.clone(),
            quarantine: Some(quarantine),
        }
    }

    /// The same repository, with new objects going to its own object directory.
    pub(crate) fn unquarantined(&self) -> Self {
        Self::at(self.git_dir.clone())
    }

    /// The repository's directory.
    pub(crate) fn dir(&self) -> &Path {
        &self.git_dir
    }

    /// Runs `git <args>` and returns its output.
    pub(crate) async fn run(&self, args: &[&str]) -> Result<GitOutput, GitFailure> {
        run_to_end(build_command(self, args, None), None).await
    }

    /// Runs `git <args>`, and stops it with a failure when it prints more than `max_bytes`.
    pub(crate) async fn run_capped(
        &self,
        args: &[&str],
        max_bytes: usize,
    ) -> Result<GitOutput, GitFailure> {
        run_capped(build_command(self, args, None), max_bytes, GIT_TIMEOUT).await
    }

    /// Runs `git <args>` with `input` on its standard input.
    pub(crate) async fn run_with_input(
        &self,
        args: &[&str],
        input: &[u8],
    ) -> Result<GitOutput, GitFailure> {
        run_to_end(build_command(self, args, None), Some(input)).await
    }

    /// Runs `git <args>` against `remote`, with its credential.
    pub(crate) async fn run_remote(
        &self,
        remote: &Remote,
        args: &[&str],
    ) -> Result<GitOutput, GitFailure> {
        run_to_end(build_command(self, args, Some(remote)), None).await
    }

    /// The command for `git <args>`, hardened as described in the module documentation.
    #[cfg(test)]
    pub(crate) fn command(&self, args: &[&str], remote: Option<&Remote>) -> Command {
        build_command(self, args, remote)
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

    /// Whether the command was stopped for printing too much.
    pub(crate) fn is_over_limit(&self) -> bool {
        self.stderr == OVER_LIMIT
    }

    fn without_exit(stderr: String) -> Self {
        Self {
            stderr,
            stdout: String::new(),
            code: None,
        }
    }
}

fn build_command(git: &Git, args: &[&str], remote: Option<&Remote>) -> Command {
    let mut command = Command::new("git");
    command
        .env_clear()
        .kill_on_drop(true)
        .envs(base_environment(git))
        .envs(remote.map(credential_environment).unwrap_or_default())
        .arg("--git-dir")
        .arg(&git.git_dir);
    for (key, value) in FIXED_CONFIG {
        command.arg("-c").arg(format!("{key}={value}"));
    }
    command.args(args);
    command
}

/// The environment every git command gets: a search path, and nothing from the caller's own
/// configuration.
fn base_environment(git: &Git) -> Vec<(OsString, OsString)> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut environment = quarantine_environment(git);
    environment.extend([
        ("PATH".into(), path),
        ("HOME".into(), git.git_dir.clone().into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        ("GIT_ALLOW_PROTOCOL".into(), "https:file".into()),
        ("LC_ALL".into(), "C".into()),
    ]);
    environment
}

/// Makes git write new objects to the quarantine and read the repository's own from there.
fn quarantine_environment(git: &Git) -> Vec<(OsString, OsString)> {
    let Some(quarantine) = &git.quarantine else {
        return Vec::new();
    };
    vec![
        ("GIT_OBJECT_DIRECTORY".into(), quarantine.clone().into()),
        (
            "GIT_ALTERNATE_OBJECT_DIRECTORIES".into(),
            git.git_dir.join("objects").into(),
        ),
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

async fn run_to_end(command: Command, input: Option<&[u8]>) -> Result<GitOutput, GitFailure> {
    run_within(command, input, GIT_TIMEOUT).await
}

/// Runs a command to its end, or kills it when it takes longer than `limit`.
async fn run_within(
    mut command: Command,
    input: Option<&[u8]>,
    limit: Duration,
) -> Result<GitOutput, GitFailure> {
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = command
        .spawn()
        .map_err(|error| GitFailure::without_exit(format!("git did not start: {error}")))?;
    let finished = tokio::time::timeout(limit, finish(child, input))
        .await
        .map_err(|_| GitFailure::without_exit("git did not finish in time".to_owned()))?;
    let output = finished
        .map_err(|error| GitFailure::without_exit(format!("git did not finish: {error}")))?;
    output_of(&output)
}

/// Runs a command that takes no input, and fails when it prints more than `max_bytes`.
async fn run_capped(
    mut command: Command,
    max_bytes: usize,
    limit: Duration,
) -> Result<GitOutput, GitFailure> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| GitFailure::without_exit(format!("git did not start: {error}")))?;
    let timed_out = || GitFailure::without_exit("git did not finish in time".to_owned());
    let captured = tokio::time::timeout(limit, capture(&mut child, max_bytes))
        .await
        .map_err(|_| timed_out())??;
    let finished = tokio::time::timeout(limit, child.wait_with_output())
        .await
        .map_err(|_| timed_out())?;
    let output = finished
        .map_err(|error| GitFailure::without_exit(format!("git did not finish: {error}")))?;
    output_of(&Output {
        stdout: captured,
        ..output
    })
}

/// Reads the standard output of `child`, up to `max_bytes`. A child that prints more is killed
/// when it is dropped.
async fn capture(child: &mut Child, max_bytes: usize) -> Result<Vec<u8>, GitFailure> {
    let Some(stdout) = child.stdout.take() else {
        return Ok(Vec::new());
    };
    let limit = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut captured = Vec::new();
    stdout
        .take(limit)
        .read_to_end(&mut captured)
        .await
        .map_err(|error| GitFailure::without_exit(format!("cannot read git: {error}")))?;
    if captured.len() > max_bytes {
        Err(GitFailure::without_exit(OVER_LIMIT.to_owned()))
    } else {
        Ok(captured)
    }
}

/// Feeds `input` to `child` while reading what it prints, so neither side waits on the other's
/// full pipe, and waits for it to end. A child that is still running when this future is dropped
/// is killed.
async fn finish(mut child: Child, input: Option<&[u8]>) -> std::io::Result<Output> {
    let stdin = child.stdin.take();
    let ((), output) = tokio::join!(feed(stdin, input), child.wait_with_output());
    output
}

/// Writes `input` to a child's standard input, and closes it.
async fn feed(stdin: Option<ChildStdin>, input: Option<&[u8]>) {
    if let (Some(input), Some(mut stdin)) = (input, stdin) {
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
            stdout: tail(&output.stdout),
            code: output.status.code(),
        })
    }
}

/// The last bytes of one of git's output streams, as text.
fn tail(stream: &[u8]) -> String {
    let start = stream.len().saturating_sub(TAIL_MAX_BYTES);
    String::from_utf8_lossy(stream.get(start..).unwrap_or_default())
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;
    use crate::test_support::block_on;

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
    fn a_quarantine_redirects_new_objects_and_keeps_the_repository_s_own_readable() {
        let command = git()
            .quarantined(PathBuf::from("/q"))
            .command(&["status"], None);

        assert_eq!(
            env_of(&command, "GIT_OBJECT_DIRECTORY").as_deref(),
            Some("/q")
        );
        assert_eq!(
            env_of(&command, "GIT_ALTERNATE_OBJECT_DIRECTORIES").as_deref(),
            Some("/mirror.git/objects")
        );
        assert_eq!(
            env_of(&git().command(&["status"], None), "GIT_OBJECT_DIRECTORY"),
            None
        );
    }

    #[test]
    fn a_stalled_command_is_killed_when_it_exceeds_the_limit() {
        let mut sleeper = Command::new("sleep");
        sleeper.arg("30");

        let started = std::time::Instant::now();
        let failure = block_on(run_within(sleeper, None, Duration::from_millis(200))).unwrap_err();

        assert!(failure.mentions("in time"), "{}", failure.stderr);
        assert!(!failure.is_over_limit());
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_command_that_prints_as_much_as_it_is_fed_does_not_deadlock() {
        let input = vec![b'x'; 8 * 1024 * 1024];

        let output = block_on(run_within(
            Command::new("cat"),
            Some(&input),
            Duration::from_mins(1),
        ));

        assert_eq!(output.unwrap().len(), input.len());
    }

    #[test]
    fn a_command_that_prints_without_end_is_stopped_at_the_cap() {
        let started = std::time::Instant::now();

        let failure = block_on(run_capped(
            Command::new("yes"),
            1000,
            Duration::from_mins(1),
        ))
        .unwrap_err();

        assert!(failure.is_over_limit(), "{}", failure.stderr);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    fn echo_with_cap(cap: usize) -> Result<GitOutput, GitFailure> {
        let mut echo = Command::new("echo");
        echo.arg("hello");
        block_on(run_capped(echo, cap, Duration::from_mins(1)))
    }

    #[test]
    fn the_output_cap_includes_the_last_byte_but_refuses_one_more() {
        assert_eq!(echo_with_cap(1000).unwrap(), b"hello\n");
        assert_eq!(echo_with_cap(6).unwrap(), b"hello\n");
        assert!(echo_with_cap(5).unwrap_err().is_over_limit());
    }

    #[test]
    fn a_local_remote_gets_no_credential() {
        let remote = Remote::new("/srv/o/r.git".to_owned(), Token::for_test("ghs_x"));

        let command = git().command(&["fetch", remote.url()], Some(&remote));

        assert_eq!(env_of(&command, "GIT_CONFIG_COUNT"), None);
    }
}
