//! Who sent a request, as the transport knows it.

use tokio::net::unix::UCred;

/// The process on the other end of a connection. A transport that cannot tell, such as a unit
/// test calling the core directly, reports nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Caller {
    /// The caller's user ID.
    pub uid: Option<u32>,
    /// The caller's process ID.
    pub pid: Option<u32>,
}

impl Caller {
    /// A caller the transport cannot identify.
    #[must_use]
    pub fn unknown() -> Self {
        Self::default()
    }
}

impl From<UCred> for Caller {
    fn from(credentials: UCred) -> Self {
        Self {
            uid: Some(credentials.uid()),
            pid: credentials.pid().and_then(|pid| u32::try_from(pid).ok()),
        }
    }
}
