//! Which state an approval may move to from which: once it leaves `pending`, it is used at
//! most once and ends in exactly one final state.

use github_gateway_protocol::ApprovalState;

/// Whether an approval in `from` may move to `to`.
pub(crate) fn may_become(from: ApprovalState, to: ApprovalState) -> bool {
    use ApprovalState::{
        Consumed, Denied, Dispatched, Expired, Failed, Pending, Pushed, Superseded, Unknown,
    };
    match from {
        Pending => matches!(to, Consumed | Denied | Expired | Superseded),
        Consumed => matches!(to, Dispatched | Failed),
        Dispatched => matches!(to, Pushed | Failed | Unknown),
        Pushed | Failed | Unknown | Denied | Expired | Superseded => false,
    }
}

/// Whether an approval in `state` has ended.
pub(crate) fn is_final(state: ApprovalState) -> bool {
    use ApprovalState::{
        Consumed, Denied, Dispatched, Expired, Failed, Pending, Pushed, Superseded, Unknown,
    };
    match state {
        Pending | Consumed | Dispatched => false,
        Pushed | Failed | Unknown | Denied | Expired | Superseded => true,
    }
}

#[cfg(test)]
mod tests {
    use ApprovalState::{
        Consumed, Denied, Dispatched, Expired, Failed, Pending, Pushed, Superseded, Unknown,
    };

    use super::*;

    const ALL: [ApprovalState; 9] = [
        Pending, Consumed, Dispatched, Pushed, Failed, Unknown, Denied, Expired, Superseded,
    ];

    fn successors(from: ApprovalState) -> Vec<ApprovalState> {
        ALL.into_iter().filter(|to| may_become(from, *to)).collect()
    }

    #[test]
    fn a_pending_approval_is_decided_once_by_approval_denial_expiry_or_a_newer_push() {
        assert_eq!(
            successors(Pending),
            vec![Consumed, Denied, Expired, Superseded]
        );
    }

    #[test]
    fn a_consumed_approval_is_dispatched_or_fails_and_never_waits_again() {
        assert_eq!(successors(Consumed), vec![Dispatched, Failed]);
        assert_eq!(successors(Dispatched), vec![Pushed, Failed, Unknown]);
    }

    #[test]
    fn a_final_state_has_no_successor() {
        let final_with_successors: Vec<ApprovalState> = ALL
            .into_iter()
            .filter(|state| is_final(*state) && !successors(*state).is_empty())
            .collect();

        assert!(
            final_with_successors.is_empty(),
            "{final_with_successors:?}"
        );
        assert_eq!(ALL.into_iter().filter(|state| !is_final(*state)).count(), 3);
    }
}

#[cfg(kani)]
mod kani_proofs {
    use ApprovalState::{
        Consumed, Denied, Dispatched, Expired, Failed, Pending, Pushed, Superseded, Unknown,
    };
    use github_gateway_protocol::ApprovalState;

    use super::{is_final, may_become};

    fn any_approval_state() -> ApprovalState {
        let value: u8 = kani::any();
        kani::assume(value < 9);
        match value {
            0 => Pending,
            1 => Consumed,
            2 => Dispatched,
            3 => Pushed,
            4 => Failed,
            5 => Unknown,
            6 => Denied,
            7 => Expired,
            8 => Superseded,
            _ => unreachable!("the value is bounded to the nine ApprovalState variants"),
        }
    }

    #[kani::proof]
    #[kani::unwind(1)]
    fn final_states_never_transition() {
        let from = any_approval_state();
        let to = any_approval_state();
        kani::assume(is_final(from));
        assert!(!may_become(from, to));
    }

    #[kani::proof]
    #[kani::unwind(1)]
    fn no_transition_returns_to_pending() {
        let from = any_approval_state();
        let to = any_approval_state();
        kani::assume(may_become(from, to));
        assert_ne!(to, Pending);
    }

    #[kani::proof]
    #[kani::unwind(1)]
    fn pending_only_moves_to_consumed_denied_expired_or_superseded() {
        let to = any_approval_state();
        let allowed = matches!(to, Consumed | Denied | Expired | Superseded);
        assert_eq!(may_become(Pending, to), allowed);
    }

    #[kani::proof]
    #[kani::unwind(1)]
    fn consumed_only_moves_to_dispatched_or_failed() {
        let to = any_approval_state();
        let allowed = matches!(to, Dispatched | Failed);
        assert_eq!(may_become(Consumed, to), allowed);
    }

    #[kani::proof]
    #[kani::unwind(1)]
    fn dispatched_only_moves_to_pushed_failed_or_unknown() {
        let to = any_approval_state();
        let allowed = matches!(to, Pushed | Failed | Unknown);
        assert_eq!(may_become(Dispatched, to), allowed);
    }
}
