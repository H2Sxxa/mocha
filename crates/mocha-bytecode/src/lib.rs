//! High-level JVM classfile synthesis.
//!
//! This crate is the Rust-side replacement for hand-written Java helper classes. It builds a
//! `ClassFile` from a fluent description and serializes it to bytes that can be handed to
//! `JNIEnv::define_class`.
//!
//! Method signatures can be described with [`MethodSig`] and [`Type`] instead of raw
//! descriptors. [`CodeBuilder`] provides argument and local-variable access, numeric operations,
//! and structured `if` / `while` blocks; labels remain available for custom control flow.
//!
//! # Branching
//!
//! Labels and branches are supported at any classfile version. For versions 50 and above this
//! crate computes a `StackMapTable` from a type-aware data-flow analysis; [`JAVA_5`] output omits
//! the attribute because classfiles before version 50 must not contain one.

mod annotation;
mod bootstrap;
mod class;
mod code;
mod error;
mod hierarchy;
mod jar;
mod package;
mod patch;
mod patcher;
mod types;

pub use annotation::{AnnotationSpec, AnnotationValue};
pub use bootstrap::{BootstrapArgument, BootstrapSpec, MethodHandleKind, MethodHandleSpec};
pub use class::{ClassBuilder, FieldSpec, MethodSpec};
pub use code::{BranchOp, CodeBuilder, FieldOp, Insn, InvokeOp, Label};
pub use error::BuildError;
pub use hierarchy::ClassHierarchy;
pub use jar::{CompressionMethod, JarBuilder, JarError};
pub use mocha_patch_schema::transform::{
    ClassAccessWiden, ClassWiden, FieldAccessWiden, FieldWiden, MethodAccessWiden, MethodWiden,
};
pub use package::{PackageBuildError, PluginPackageBuilder};
pub use patch::{PatchBuilder, PatchError, PatchStage, PatchStageMode};
pub use patcher::{ClassPatcher, FieldInfo, InsertPoint, MethodInfo, SiteSelection};
pub use ristretto_classfile::{
    ClassAccessFlags, FieldAccessFlags, JAVA_5, JAVA_8, MethodAccessFlags, Version,
    attributes::{ArrayType, Attribute, Instruction},
};
pub use types::{IntoDescriptor, LocalKind, MethodSig, Type};
