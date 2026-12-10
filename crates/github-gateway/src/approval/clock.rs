//! Where the approval store reads the time, so tests can set it.

use std::fmt;

use time::OffsetDateTime;

/// A source of the current time.
pub(crate) struct Clock(Box<dyn Fn() -> OffsetDateTime + Send + Sync>);

impl Clock {
    /// The system's clock, in UTC.
    pub(crate) fn system() -> Self {
        Self(Box::new(OffsetDateTime::now_utc))
    }

    /// A clock that reads the time from `now`.
    #[cfg(test)]
    pub(crate) fn from_fn(now: impl Fn() -> OffsetDateTime + Send + Sync + 'static) -> Self {
        Self(Box::new(now))
    }

    /// The current time.
    pub(crate) fn now(&self) -> OffsetDateTime {
        (self.0)()
    }
}

impl fmt::Debug for Clock {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Clock")
    }
}
