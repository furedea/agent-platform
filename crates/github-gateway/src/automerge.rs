//! Pure policy, path-classification, size-limit, suppression-scan, and version-bump core for
//! `pr.auto_merge` (Phase 2-2 PR 1: no merge capability is wired yet).

#![allow(
    dead_code,
    reason = "PR 1 introduces and tests the pure auto-merge core before PR 2/3 wire it into Gateway operations"
)]

pub(crate) mod classify;
pub(crate) mod diff_scan;
pub(crate) mod floors;
pub(crate) mod glob;
pub(crate) mod limits;
pub(crate) mod policy;
pub(crate) mod version_bump;
