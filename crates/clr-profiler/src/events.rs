// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Callback values. IDs are opaque and may be invalid immediately after a callback.
//!
//! The SDK creates these values, and later versions may add fields: each type is
//! `#[non_exhaustive]`, so other crates read the fields but cannot build one with a
//! struct expression or match it without `..`.
use crate::{ClassId, FunctionId, ModuleId, ObjectId, RejitId};

#[derive(Debug, Clone, Copy)]
/// A function is about to be compiled; use the accompanying [`crate::JitContext`] for metadata or IL.
#[non_exhaustive]
pub struct JitCompilationStarted {
    /// Opaque CLR `FunctionID`; observing it does not keep the function or module alive.
    pub function_id: FunctionId,
    /// Whether the CLR permits this callback to block. Metadata operations reject `false`.
    pub safe_to_block: bool,
}
#[derive(Debug, Clone, Copy)]
/// A JIT compilation attempt has completed. A function can be compiled more than once.
#[non_exhaustive]
pub struct JitCompilationFinished {
    /// Opaque CLR `FunctionID`; observing it does not keep the function or module alive.
    pub function_id: FunctionId,
    /// Native HRESULT: negative values indicate failure; nonnegative values indicate success.
    pub status: i32,
}
#[derive(Debug, Clone, Copy)]
/// A module load attempt has completed; inspect `status` before treating it as loaded.
#[non_exhaustive]
pub struct ModuleLoadFinished {
    /// Opaque CLR `ModuleID`; this value does not prevent unloading.
    pub module_id: ModuleId,
    /// Native HRESULT: negative values indicate failure; nonnegative values indicate success.
    pub status: i32,
}
#[derive(Debug, Clone, Copy)]
/// An allocation observed by the CLR allocation callback.
#[non_exhaustive]
pub struct ObjectAllocated {
    /// Callback-scoped CLR `ObjectID`. It is not a GC root and may move or become invalid.
    pub object_id: ObjectId,
    /// CLR `ClassID` of the allocated object; retaining it does not retain the type.
    pub class_id: ClassId,
}
#[derive(Debug, Clone, Copy)]
/// A managed exception has been thrown, whether or not it will be caught.
#[non_exhaustive]
pub struct ExceptionThrown {
    /// Callback-scoped CLR `ObjectID`. It is not a GC root and may move or become invalid.
    pub object_id: ObjectId,
}
#[derive(Debug, Clone, Copy)]
/// A ReJIT compilation attempt has completed for one function and recompilation ID.
#[non_exhaustive]
pub struct RejitCompilationFinished {
    /// Opaque CLR `FunctionID`; observing it does not keep the function or module alive.
    pub function_id: FunctionId,
    /// CLR `ReJITID` identifying this recompilation of the function.
    pub rejit_id: RejitId,
    /// Native HRESULT: negative values indicate failure; nonnegative values indicate success.
    pub status: i32,
}
#[derive(Debug)]
/// The generations and reason reported at the start of a garbage collection.
#[non_exhaustive]
pub struct GarbageCollectionStarted<'a> {
    /// Borrowed native BOOL array indexed by generation; nonzero entries identify collected generations.
    pub generations: &'a [i32],
    /// Native `COR_PRF_GC_REASON` value, retained as an integer for forward compatibility.
    pub reason: u32,
}
