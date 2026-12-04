//! Frozen ABI layouts.
//!
//! Each submodule owns one wire-compatible ABI version. Never edit an
//! already-published version in place; add `v2`, `v3`, ... and switch
//! `version.rs` to the new latest re-export.

pub mod v1;
