//! A worktree whose git configuration is poisoned. The Gateway never reads the agent's worktree:
//! it receives a bundle and pushes from its own mirror with its own credential. So a hook, file
//! system monitor, credential helper, or transport command the worktree configures never runs
//! for a push, and the Gateway's token never reaches the agent, the bundle, or the pushed
//! objects (furedea/agent-config#291, acceptance criteria).

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::support::git_fixture::{Work, git};
use crate::support::harness::{BRANCH, REPO, TOKEN, with_repository};

/// The hooks a push, a fetch, or a ref update could run on either side.
const HOOKS: [&str; 10] = [
    "pre-commit",
    "pre-push",
    "pre-receive",
    "update",
    "post-receive",
    "post-update",
    "reference-transaction",
    "push-to-checkout",
    "post-checkout",
    "post-merge",
];

/// Configuration entries that make git run a program, each pointing at a sentinel script.
const PROGRAM_SETTINGS: [&str; 8] = [
    "core.fsmonitor",
    "core.sshCommand",
    "core.askPass",
    "core.gitProxy",
    "credential.helper",
    "uploadpack.packObjectsHook",
    "remote.origin.receivepack",
    "remote.origin.uploadpack",
];

/// Writes an executable script that records, in `sentinels`, that it ran as `name`.
fn sentinel_script(dir: &Path, sentinels: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    let record = sentinels.join(name);
    let script = format!("#!/bin/sh\necho ran >> '{}'\nexit 0\n", record.display());
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// Points every hook and every program setting of `work` at a sentinel script.
fn poison(work: &Work, root: &Path, sentinels: &Path) {
    let hooks = root.join("poisoned-hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    for hook in HOOKS {
        sentinel_script(&hooks, sentinels, hook);
    }
    work.git(&["config", "core.hooksPath", &hooks.to_string_lossy()]);
    for setting in PROGRAM_SETTINGS {
        let script = sentinel_script(root, sentinels, setting);
        work.git(&["config", setting, &script.to_string_lossy()]);
    }
}

/// The names of the scripts that ran.
fn ran(sentinels: &Path) -> Vec<String> {
    std::fs::read_dir(sentinels)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

/// Every file under `dir` that holds `needle`.
fn files_holding(dir: &Path, needle: &str) -> Vec<PathBuf> {
    files_under(dir)
        .into_iter()
        .filter(|file| String::from_utf8_lossy(&std::fs::read(file).unwrap()).contains(needle))
        .collect()
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).unwrap();
    entries
        .map(|entry| entry.unwrap().path())
        .flat_map(|path| files_at(&path))
        .collect()
}

/// The file at `path`, or every file under it when it is a directory.
fn files_at(path: &Path) -> Vec<PathBuf> {
    if path.is_dir() {
        files_under(path)
    } else {
        vec![path.to_path_buf()]
    }
}

/// Forgets which scripts ran so far.
fn clear(sentinels: &Path) {
    std::fs::remove_dir_all(sentinels).unwrap();
    std::fs::create_dir_all(sentinels).unwrap();
}

#[tokio::test]
async fn a_poisoned_worktree_runs_nothing_for_a_push_and_the_token_never_leaks() {
    let (harness, work) = with_repository().await;
    let root = harness.dir.path().join("poison");
    let sentinels = root.join("sentinels");
    std::fs::create_dir_all(&sentinels).unwrap();
    work.branch_from(BRANCH, "main");
    work.commit("a.txt", "one\n");
    poison(&work, &root, &sentinels);
    let tip = work.commit("b.txt", "two\n");
    assert!(
        ran(&sentinels).contains(&"pre-commit".to_owned()),
        "the poison must be live: {:?}",
        ran(&sentinels)
    );
    clear(&sentinels);

    let run = harness
        .gh_gw(
            work.dir(),
            &["git", "push", "--repo", REPO, "--branch", BRANCH],
        )
        .await;

    assert!(run.is_success(), "{run:?}");
    assert_eq!(harness.remotes.tip(REPO, BRANCH), Some(tip));
    assert!(ran(&sentinels).is_empty(), "ran: {:?}", ran(&sentinels));
    assert!(!run.stdout.contains(TOKEN) && !run.stderr.contains(TOKEN));
    let remote = harness.remotes.path(REPO);
    let objects = git(&remote, &["cat-file", "--batch-all-objects", "--batch"]);
    assert!(!objects.contains(TOKEN));
    assert_eq!(files_holding(&remote, TOKEN), Vec::<PathBuf>::new());
    assert_eq!(
        files_holding(&harness.dir.path().join("mirrors"), TOKEN),
        Vec::<PathBuf>::new()
    );
    assert_eq!(files_holding(work.dir(), TOKEN), Vec::<PathBuf>::new());
}
