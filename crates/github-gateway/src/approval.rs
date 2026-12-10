//! Step-up approval of pushes that change workflow files (furedea/agent-platform#13): the record
//! that binds an approval, the rules of its states, and the store that keeps them.

mod canonical;
mod clock;
mod state;
mod store;

pub(crate) use canonical::sha256_digest;
pub(crate) use clock::Clock;
pub(crate) use store::{
    ApprovalContent, ApprovalStore, Change, StoreError, StoredApproval, rfc3339,
};
