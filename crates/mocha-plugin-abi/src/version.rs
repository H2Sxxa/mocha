//! Latest published ABI re-export.
//!
//! Switch this module to the new version when adding a wire-incompatible ABI.
//! Downstream code that needs a fixed layout should import
//! `mocha_plugin_abi::versions::v1` directly.

pub use crate::versions::v1::*;

pub const LATEST_ABI_VERSION: u32 = crate::versions::v1::ABI_VERSION;
