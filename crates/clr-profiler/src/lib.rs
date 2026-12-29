// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "il")]
pub use clr_profiler_il as il;
pub use clr_profiler_sys as sys;

#[doc(hidden)]
pub mod dispatch;
mod error;
mod event_mask;
mod events;
mod hresult;
mod ids;
mod raw_callbacks;
mod runtime;
mod values;
pub use error::{Error, Result};
pub use event_mask::EventMask;
pub use events::*;
pub use hresult::HResult;
pub use ids::{
    AssemblyId, ClassId, EventPipeProviderId, FunctionId, ModuleId, ObjectId, RejitId, ThreadId,
};
pub use raw_callbacks::Profiler;
pub use runtime::{
    AllocationKind, AllocationSample, AllocationSampleSource, AllocationSampling, AssemblyMetadata,
    AssemblyReference, AssemblyReferenceKey, AssemblyVersion, Capabilities, ClassInfo,
    DetachRequester, EnterLeaveHooks, EventDefinition, EventField, EventPayload, EventPipeContext,
    EventPipeEvent, EventPipeProvider, EventPipeProviderConfig, EventPipeSession, EventType,
    EventValue, FunctionContext, FunctionMapping, HandleKind, JitContext, MetadataScopeInfo,
    MethodInfo, ModuleContext, ModuleInfo, ModuleMetadata, ObjectContext, ObjectHandle,
    ProfilerContext, RejitContext, RejitRequester, RuntimeInfo, StackFrame, StackSnapshotSummary,
    ThreadSample, ThreadSampleKind, ThreadSampling, TypeInfo,
};
#[cfg(feature = "il")]
pub use runtime::{AssemblyLoader, AssemblyLoaderOptions};
pub use sys::Token;
pub use values::{EventLevel, GcGeneration, GcReason, RuntimeKind};

/// Export the CLR class-factory and unload entry points for one [`Profiler`] type.
///
/// Invoke once at crate scope in a `cdylib`. `clsid` must be a canonical GUID string
/// without braces; invalid strings fail at compile time. Configure the CLR with
/// the same CLSID and the absolute path to the built native library.
/// On Windows/MSVC, use the consumer build script from the crate-level guide to
/// mark these exports `PRIVATE` in the import library and avoid LNK4104.
///
/// ```
/// use clr_profiler::{Result, prelude::*};
/// struct MyProfiler;
/// impl Profiler for MyProfiler {
///     fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
///         context.set_event_mask(EventMask::JIT_COMPILATION)?;
///         Ok(Self)
///     }
/// }
/// export_profiler!(MyProfiler, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
/// ```
#[macro_export]
macro_rules! export_profiler {
    ($profiler:ty, clsid = $clsid:literal) => {
        /// CLR entry point returning the requested interface on this profiler's class factory.
        ///
        /// # Safety
        /// Non-null `class` and `iid` must point to readable GUIDs. `output` must
        /// point to writable pointer storage. The caller owns and must release
        /// the COM reference returned on success.
        #[unsafe(no_mangle)]
        pub unsafe extern "system" fn DllGetClassObject(
            class: *const $crate::sys::GUID,
            iid: *const $crate::sys::GUID,
            output: *mut *mut ::core::ffi::c_void,
        ) -> i32 {
            const CLSID: $crate::sys::GUID = $crate::dispatch::parse_guid($clsid);
            // SAFETY: forwarded native entry contract; null pointers are checked internally.
            unsafe { $crate::dispatch::get_class_object::<$profiler>(&CLSID, class, iid, output) }
        }
        /// Report whether native COM objects or server locks prevent unloading.
        /// Returns `S_OK` (zero) when none remain and `S_FALSE` (one) otherwise.
        #[unsafe(no_mangle)]
        pub extern "system" fn DllCanUnloadNow() -> i32 {
            $crate::dispatch::can_unload()
        }
    };
}

/// Everything needed to write a [`Profiler`] implementation, for a glob import.
///
/// It holds the trait, [`export_profiler!`], [`EventMask`] and every context and event
/// type that appears in a callback signature.
///
/// [`Result`] and [`Error`] are deliberately left out. A glob import of an alias named
/// `Result` would replace the standard `Result` in the importing module, so any
/// `Result<T, E>` written there would stop compiling. Import them by name instead:
///
/// ```
/// use clr_profiler::{Error, Result, prelude::*};
/// ```
///
/// With the glob import alone, the standard `Result` is untouched:
///
/// ```
/// use clr_profiler::prelude::*;
///
/// fn parse(text: &str) -> Result<u32, std::num::ParseIntError> {
///     text.parse()
/// }
/// assert_eq!(parse("42"), Ok(42));
/// ```
pub mod prelude {
    pub use crate::{
        EventMask, EventPipeContext, EventPipeEventDelivered, EventPipeProviderCreated,
        ExceptionThrown, FunctionContext, FunctionId, FunctionMapping, GarbageCollectionStarted,
        JitCompilationFinished, JitCompilationStarted, JitContext, ModuleContext,
        ModuleLoadFinished, ObjectAllocated, ObjectContext, Profiler, ProfilerContext,
        RejitCompilationFinished, RejitContext, export_profiler,
    };
}
