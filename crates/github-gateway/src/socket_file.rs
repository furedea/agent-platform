//! The socket files the `github-gateway` process listens on.

use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use tokio::net::UnixListener;

/// Only the Gateway's user may connect to the owner's admin socket.
const PRIVATE_SOCKET_MODE: u32 = 0o600;

/// A socket this process bound, with the lock that keeps another process off its path.
#[derive(Debug)]
pub(crate) struct BoundSocket {
    path: PathBuf,
    identity: Option<(u64, u64)>,
    _lock: std::fs::File,
}

impl BoundSocket {
    /// Listens on `path`, replacing a socket a previous run left behind but nothing else.
    pub(crate) fn bind(path: &Path) -> Result<(Self, UnixListener), String> {
        let lock = lock_socket(path)?;
        remove_stale_socket(path)?;
        let listener = UnixListener::bind(path)
            .map_err(|error| format!("cannot listen on {}: {error}", path.display()))?;
        let bound = Self {
            path: path.to_owned(),
            identity: socket_identity(path),
            _lock: lock,
        };
        Ok((bound, listener))
    }

    /// Like [`BoundSocket::bind`], and makes the socket usable by this user alone.
    pub(crate) fn bind_private(path: &Path) -> Result<(Self, UnixListener), String> {
        let (bound, listener) = Self::bind(path)?;
        let private = std::fs::Permissions::from_mode(PRIVATE_SOCKET_MODE);
        std::fs::set_permissions(path, private)
            .map_err(|error| format!("cannot restrict {}: {error}", path.display()))?;
        Ok((bound, listener))
    }

    /// Removes the socket file this process bound, and no other: a replacement that started while
    /// this process was stopping has bound its own at the same path.
    pub(crate) fn remove(self) {
        remove_own_socket(&self.path, self.identity);
    }
}

/// Removes the socket file at `path` if it is still the one with `identity`.
fn remove_own_socket(path: &Path, identity: Option<(u64, u64)>) {
    if identity.is_some() && socket_identity(path) == identity {
        // The socket file is recreated at the next start, so a failure to remove it is harmless.
        let _ = std::fs::remove_file(path);
    }
}

/// Takes a lock beside the socket for as long as the process runs, so that two processes for the
/// same socket path cannot both replace a stale socket, or one replace the other's live one.
fn lock_socket(path: &Path) -> Result<std::fs::File, String> {
    let mut lock_path = path.as_os_str().to_owned();
    lock_path.push(".lock");
    let file = std::fs::File::create(&lock_path)
        .map_err(|error| format!("cannot create the lock of {}: {error}", path.display()))?;
    file.try_lock()
        .map_err(|_| format!("another process is serving {}", path.display()))?;
    Ok(file)
}

/// The device and inode of the socket file at `path`, which tell it from one a later process
/// binds at the same path.
fn socket_identity(path: &Path) -> Option<(u64, u64)> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    Some((metadata.dev(), metadata.ino()))
}

/// Removes a socket file left by a previous run, and refuses to remove any other kind of file or
/// a socket that something is still listening on.
fn remove_stale_socket(path: &Path) -> Result<(), String> {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return Ok(());
    };
    if !metadata.file_type().is_socket() {
        return Err(format!("{} exists and is not a socket", path.display()));
    }
    match std::os::unix::net::UnixStream::connect(path) {
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
            std::fs::remove_file(path).map_err(|error| error.to_string())
        }
        Ok(_) => Err(format!(
            "another process is listening on {}",
            path.display()
        )),
        Err(error) => Err(format!(
            "cannot tell whether {} is in use: {error}",
            path.display()
        )),
    }
}
