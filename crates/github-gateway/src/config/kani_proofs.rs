//! Bounded Kani proofs for the Gateway configuration.

use super::*;

#[kani::proof]
#[kani::unwind(12)]
fn an_owner_not_in_the_allowlist_is_always_denied() {
    let trusted: [u8; 1] = kani::any();
    let other: [u8; 1] = kani::any();
    kani::assume(
        trusted
            .iter()
            .all(|&byte| matches!(byte, b'a' | b'A' | b'b')),
    );
    kani::assume(other.iter().all(|&byte| matches!(byte, b'a' | b'A' | b'b')));
    let trusted_owner = core::str::from_utf8(&trusted).unwrap_or_default();
    let other_owner = core::str::from_utf8(&other).unwrap_or_default();
    kani::assume(!trusted_owner.eq_ignore_ascii_case(other_owner));
    let repository_bytes = [other[0], b'/', b'r', b'e', b'p', b'o'];
    let repository = core::str::from_utf8(&repository_bytes).unwrap_or_default();

    if let Ok(owners) = TrustedOwners::try_from(vec![trusted_owner.to_owned()])
        && let Ok(repo) = Repository::try_from(repository.to_owned())
    {
        assert!(!owners.allows(&repo));
    }
}
