//! Optional fields that are either absent or hold a value, never `null`.

use serde::{Deserialize, Deserializer};

/// Deserializes an optional field that is present, so `null` fails as the value's own type
/// would, instead of reading as absent. Use with `#[serde(default)]`.
pub(crate) fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}
