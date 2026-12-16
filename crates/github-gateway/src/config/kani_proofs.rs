//! Bounded Kani proofs for the Gateway configuration.

use super::*;

#[kani::proof]
#[kani::unwind(16)]
fn an_owner_not_in_the_allowlist_is_always_denied() {
    let trusted: [u8; 4] = kani::any();
    let other: [u8; 4] = kani::any();
    kani::assume(trusted.iter().all(|byte| byte.is_ascii_lowercase()));
    kani::assume(other.iter().all(|byte| byte.is_ascii_lowercase()));
    let trusted_owner = String::from_utf8(trusted.to_vec()).unwrap_or_default();
    let other_owner = String::from_utf8(other.to_vec()).unwrap_or_default();
    kani::assume(!trusted_owner.eq_ignore_ascii_case(&other_owner));

    if let Ok(owners) = TrustedOwners::try_from(vec![trusted_owner])
        && let Ok(repo) = Repository::try_from(format!("{other_owner}/repo"))
    {
        assert!(!owners.allows(&repo));
    }
}
