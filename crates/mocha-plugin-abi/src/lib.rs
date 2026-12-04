#![allow(non_camel_case_types)]

//! Stable C ABI shared by the Mocha agent and external engine/module plugins.
//!
//! `version` re-exports the latest published ABI. Use `versions::v1` when a
//! plugin must pin a specific wire layout.

mod version;

pub mod versions;

pub use version::*;
