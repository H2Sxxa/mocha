//! Frozen control-channel wire versions.
//!
//! Add `v2.rs` for a wire-incompatible handshake/frame/result format, then
//! switch `control/version.rs` to the new latest re-export.

pub mod v1;
