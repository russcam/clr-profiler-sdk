// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

use crate::sys::{AbiTransferable, Interface};
use crate::{
    Error, EventMask, FunctionId, ModuleId, ObjectId, Result, RuntimeKind, Token, error::check, sys,
};
use std::{ffi::c_void, fmt, marker::PhantomData, mem::ManuallyDrop, ptr, sync::Arc};
mod allocation_sample;
mod assemblies;
#[cfg(feature = "il")]
mod assembly_loader;
mod detach;
mod event_payload;
mod event_pipe;
mod event_session;
#[cfg(test)]
pub(crate) mod fake;
mod gate;
mod handles;
mod hook_stubs;
mod hooks;
#[cfg(feature = "il")]
mod il_listing;
mod modules;
mod thread_sample;
pub use allocation_sample::{
    AllocationKind, AllocationSample, AllocationSampleSource, AllocationSampling,
};
pub use assemblies::{AssemblyMetadata, AssemblyReference, AssemblyReferenceKey, AssemblyVersion};
#[cfg(feature = "il")]
pub use assembly_loader::{AssemblyLoader, AssemblyLoaderOptions};
pub use detach::DetachRequester;
pub use event_payload::EventPayload;
pub use event_pipe::{
    EventDefinition, EventField, EventPipeEvent, EventPipeProvider, EventType, EventValue,
};
pub use event_session::{EventPipeContext, EventPipeProviderConfig, EventPipeSession};
#[cfg(test)]
pub(crate) use gate::as_inside_operation;
pub(crate) use gate::inside_operation;
pub use handles::{HandleKind, ObjectHandle};
#[cfg(all(test, not(miri)))]
pub(crate) use hook_stubs::call_as_compiled_code;
pub use hooks::{EnterLeaveHooks, FunctionContext, FunctionMapping};
pub(crate) use hooks::{HOOKED, HookEntries, release as release_hooks};
pub use modules::{MetadataScopeInfo, ModuleInfo, TypeInfo};
pub use thread_sample::{ThreadSample, ThreadSampleKind, ThreadSampling};

/// Metadata table identifier of TypeDef tokens.
const TYPE_DEF: u8 = 0x02;
/// Metadata table identifier of MethodDef tokens.
const METHOD_DEF: u8 = 0x06;

/// A module whose load failed has no metadata to read or change.
const MODULE_NOT_LOADED: Error = Error::InvalidState("the module failed to load");

/// Immutable runtime identity copied during initialization.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct RuntimeInfo {
    /// Runtime version string copied from `GetRuntimeInformation`.
    pub version: String,
    /// Major runtime version component.
    pub major: u16,
    /// Minor runtime version component.
    pub minor: u16,
    /// Runtime build number.
    pub build: u16,
    /// Runtime revision number.
    pub revision: u16,
    /// The kind of runtime, such as CoreCLR or the .NET Framework CLR.
    pub kind: RuntimeKind,
}

/// Interface availability determined by QueryInterface, not version-string guesses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Capabilities {
    /// Highest successfully queried `ICorProfilerInfo` version known to this SDK (up to 15).
    pub profiler_info_version: u8,
    /// Whether `ICorProfilerInfo4` is available. ReJIT still requires its startup event-mask flag.
    pub rejit: bool,
    /// Whether `ICorProfilerInfo5::SetEventMask2` is available for high-word flags.
    pub high_event_mask: bool,
    /// Whether `ICorProfilerInfo13` is available, which makes object handles.
    pub object_handles: bool,
    /// Whether `ICorProfilerInfo12` is available, which makes EventPipe providers,
    /// writes their events and starts sessions.
    pub event_pipe: bool,
}

pub(crate) struct Runtime {
    /// Shared with the values that outlive a callback, which enter it like any other
    /// operation and are refused once shutdown has closed it; see decision 0006.
    operations: Arc<gate::Gate>,
    /// Whether a thread is asking the runtime to detach the profiler, or has been
    /// told that it will.
    detaching: Arc<std::sync::atomic::AtomicBool>,
    pub info: sys::ICorProfilerInfo,
    pub info2: sys::ICorProfilerInfo2,
    pub info3: sys::ICorProfilerInfo3,
    pub info4: Option<sys::ICorProfilerInfo4>,
    pub info5: Option<sys::ICorProfilerInfo5>,
    pub info12: Option<sys::ICorProfilerInfo12>,
    pub info13: Option<sys::ICorProfilerInfo13>,
    pub description: RuntimeInfo,
    pub capabilities: Capabilities,
    /// Whether the runtime loaded the profiler into a process that was already
    /// running, which limits the events that it may ask for.
    pub attached: bool,
    /// The enter and leave hooks of the profiler type that the callback object
    /// dispatches to, which only the dispatch knows.
    hooks: Option<HookEntries>,
}

// SAFETY: ICorProfilerInfo is documented as free-threaded. Interface fields are
// immutable after Initialize; ownership lasts until the last COM reference is
// released. The atomic operation gate drains native use before Shutdown returns.
// Public operations require callback-scoped contexts; raw access is unsafe.
// The hook entries are functions and the address of the callback object that owns
// this value, which is only ever handed to the runtime and compared.
unsafe impl Send for Runtime {}
// SAFETY: interfaces are free-threaded and shared mutable gate state is atomic.
unsafe impl Sync for Runtime {}

/// Query and own one COM reference, preserving failed HRESULTs and null-result checks.
/// # Safety
/// `unknown` must be a live IUnknown pointer. Returned ownership ends with Release.
pub(crate) unsafe fn query<I: Interface>(unknown: &sys::IUnknown) -> Result<I> {
    let mut output: *mut c_void = ptr::null_mut();
    // SAFETY: caller guarantees a live interface; output storage and IID are valid.
    check(unsafe { unknown.QueryInterface(&I::IID, &mut output) })?;
    let pointer = std::ptr::NonNull::new(output).ok_or(Error::InvalidNativeData(
        "QueryInterface succeeded without an interface",
    ))?;
    // SAFETY: successful QI supplies one owned reference with I's vtable and layout.
    Ok(unsafe { std::mem::transmute_copy(&pointer) })
}

impl Runtime {
    pub(crate) fn shutdown(&self) {
        self.operations.close_and_wait();
    }
    /// Enter and leave the operation gate: an error once it has been closed.
    #[cfg(test)]
    pub(crate) fn operations_closed(&self) -> Result {
        self.operations.enter().map(drop)
    }
    pub unsafe fn initialize(
        raw: <sys::IUnknown as AbiTransferable>::Abi,
        attached: bool,
        hooks: Option<HookEntries>,
    ) -> Result<Self> {
        // SAFETY: CLR lends a live IUnknown; ManuallyDrop prevents releasing the borrowed reference.
        let unknown = ManuallyDrop::new(unsafe { sys::IUnknown::from_abi(raw) });
        // SAFETY: CLR supplies a live IUnknown for the duration of Initialize.
        let info = unsafe { query::<sys::ICorProfilerInfo>(&unknown) }?;
        // SAFETY: the Initialize argument remains live throughout interface negotiation.
        let info2 = unsafe { query::<sys::ICorProfilerInfo2>(&unknown) }?;
        // SAFETY: the Initialize argument remains live throughout interface negotiation.
        let info3 = unsafe { query::<sys::ICorProfilerInfo3>(&unknown) }?;
        // SAFETY: the Initialize argument remains live; query failure leaves no owned reference.
        let info4 = unsafe { query::<sys::ICorProfilerInfo4>(&unknown) }.ok();
        // SAFETY: the Initialize argument remains live; query failure leaves no owned reference.
        let info5 = unsafe { query::<sys::ICorProfilerInfo5>(&unknown) }.ok();
        // SAFETY: the Initialize argument remains live; query failure leaves no owned reference.
        let info12 = unsafe { query::<sys::ICorProfilerInfo12>(&unknown) }.ok();
        // SAFETY: the Initialize argument remains live; query failure leaves no owned reference.
        let info13 = unsafe { query::<sys::ICorProfilerInfo13>(&unknown) }.ok();
        let mut version = 3;
        macro_rules! probe {
            ($ty:ty, $version:expr) => {
                // SAFETY: the Initialize argument remains live; successful probe ownership is dropped here.
                if unsafe { query::<$ty>(&unknown) }.is_ok() {
                    version = $version;
                }
            };
        }
        probe!(sys::ICorProfilerInfo4, 4);
        probe!(sys::ICorProfilerInfo5, 5);
        probe!(sys::ICorProfilerInfo6, 6);
        probe!(sys::ICorProfilerInfo7, 7);
        probe!(sys::ICorProfilerInfo8, 8);
        probe!(sys::ICorProfilerInfo9, 9);
        probe!(sys::ICorProfilerInfo10, 10);
        probe!(sys::ICorProfilerInfo11, 11);
        probe!(sys::ICorProfilerInfo12, 12);
        probe!(sys::ICorProfilerInfo13, 13);
        probe!(sys::ICorProfilerInfo14, 14);
        probe!(sys::ICorProfilerInfo15, 15);
        let (mut instance, mut major, mut minor, mut build, mut revision, mut length) =
            (0, 0, 0, 0, 0, 0);
        let mut kind = sys::COR_PRF_RUNTIME_TYPE::COR_PRF_CORE_CLR;
        let mut name = vec![0u16; 256];
        // SAFETY: initialized output storage, fixed capacity matches supplied buffer.
        check(unsafe {
            info3.GetRuntimeInformation(
                &mut instance,
                &mut kind,
                &mut major,
                &mut minor,
                &mut build,
                &mut revision,
                name.len() as u32,
                &mut length,
                name.as_mut_ptr(),
            )
        })?;
        if length as usize > name.len() {
            return Err(Error::InvalidNativeData(
                "runtime version string is longer than its buffer",
            ));
        }
        let text = String::from_utf16_lossy(
            &name[..name.iter().position(|&c| c == 0).unwrap_or(name.len())],
        );
        let capabilities = Capabilities {
            profiler_info_version: version,
            rejit: info4.is_some(),
            high_event_mask: info5.is_some(),
            object_handles: info13.is_some(),
            event_pipe: info12.is_some(),
        };
        Ok(Self {
            operations: Arc::default(),
            detaching: Arc::default(),
            info,
            info2,
            info3,
            info4,
            info5,
            info12,
            info13,
            capabilities,
            description: RuntimeInfo {
                version: text,
                major,
                minor,
                build,
                revision,
                kind: RuntimeKind::from(kind),
            },
            attached,
            hooks,
        })
    }
}

/// Initialization-only configuration. This value cannot leave its callback or thread.
///
/// ```compile_fail
/// use clr_profiler::ProfilerContext;
/// fn require_send<T: Send>() {}
/// require_send::<ProfilerContext<'static>>();
/// ```
pub struct ProfilerContext<'a> {
    pub(crate) runtime: &'a Runtime,
    pub(crate) _scope: PhantomData<*mut ()>,
}
impl fmt::Debug for ProfilerContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProfilerContext").finish_non_exhaustive()
    }
}
impl ProfilerContext<'_> {
    /// Obtain a requester for a profiler-owned thread.
    /// # Safety
    /// The requester, its thread and all outstanding calls must finish before
    /// shutdown or detach. COM ownership does not keep the CLR or profiler DLL alive.
    pub unsafe fn rejit_requester(&self) -> Result<RejitRequester> {
        Ok(RejitRequester {
            info: self
                .runtime
                .info4
                .as_ref()
                .ok_or(Error::Unsupported("ReJIT"))?
                .clone(),
        })
    }
    /// Return the runtime identity copied during initialization; no native call is made.
    pub fn runtime_info(&self) -> &RuntimeInfo {
        &self.runtime.description
    }
    /// Return the interface capabilities negotiated during initialization.
    pub fn capabilities(&self) -> Capabilities {
        self.runtime.capabilities
    }
    /// Whether the profiler is being attached to a process that is already running,
    /// which is so in [`Profiler::initialize_for_attach`](crate::Profiler::initialize_for_attach).
    ///
    /// An attached profiler was not there for what happened before: the modules that
    /// are loaded, the methods that are compiled and the objects that are allocated
    /// were not reported to it. It may ask only for the events of
    /// [`EventMask::ALLOWED_AFTER_ATTACH`].
    #[must_use]
    pub fn is_attached(&self) -> bool {
        self.runtime.attached
    }
    /// Require at least `minimum` as the negotiated profiling information interface version.
    ///
    /// Returns [`Error::Unsupported`] if that interface version is unavailable.
    pub fn require_info_version(&self, minimum: u8) -> Result {
        if self.capabilities().profiler_info_version < minimum {
            Err(Error::Unsupported("requested ICorProfilerInfo version"))
        } else {
            Ok(())
        }
    }
    /// Configure profiling events and startup capabilities during initialization.
    ///
    /// Combine [`EventMask`] flags with `|`. This replaces the mask rather than adding to it.
    /// The CLR validates combinations; high-word flags on a runtime without Info5 return
    /// [`Error::Unsupported`]. Native failures are returned as [`Error::HResult`].
    ///
    /// A profiler that is being attached may ask only for the flags of
    /// [`EventMask::ALLOWED_AFTER_ATTACH`]. Any other flag is refused with
    /// [`Error::InvalidInput`] before the runtime is called. With [`EventMask::GC`] the
    /// runtime turns concurrent collection off for as long as the profiler is loaded,
    /// and waits for a collection in progress, for at most the time that the request
    /// to attach allows.
    pub fn set_event_mask(&self, mask: EventMask) -> Result {
        if self.runtime.attached && !EventMask::ALLOWED_AFTER_ATTACH.contains(mask) {
            return Err(Error::InvalidInput(
                "the event mask has flags that an attached profiler cannot ask for",
            ));
        }
        let (low, high) = (mask.low().bits(), mask.high().bits());
        let _operation = self.runtime.operations.enter()?;
        // SAFETY: this context exists only during Initialize, when immutable mask bits may be set.
        unsafe {
            if let Some(info) = &self.runtime.info5 {
                check(info.SetEventMask2(low, high))
            } else if high == 0 {
                check(self.runtime.info.SetEventMask(low))
            } else {
                Err(Error::Unsupported("high event mask"))
            }
        }
    }
}

/// Owned metadata snapshot. IDs are opaque and must not be treated as live handles.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct MethodInfo {
    /// Module containing this definition. The copied identifier does not prevent unloading.
    pub module_id: ModuleId,
    /// Metadata definition token scoped to `module_id`; it has no independent lifetime.
    pub token: Token,
    /// Owned definition name copied from metadata.
    pub name: String,
    /// Owned name of the declaring type copied from metadata; enclosing names of nested types
    /// are not expanded.
    pub type_name: String,
    /// Owned ECMA-335 method signature blob; embedded tokens belong to this module.
    pub signature: Vec<u8>,
}

/// A JIT callback scope. Only the currently delivered function is resolved safely.
pub struct JitContext<'a> {
    pub(crate) runtime: &'a Runtime,
    pub(crate) function: FunctionId,
    pub(crate) safe_to_block: bool,
    pub(crate) _scope: PhantomData<*mut ()>,
}
impl fmt::Debug for JitContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JitContext")
            .field("function", &self.function)
            .field("safe_to_block", &self.safe_to_block)
            .finish_non_exhaustive()
    }
}
impl JitContext<'_> {
    /// Borrow the current function's module metadata for this callback.
    /// Returns an error when blocking is disallowed or shutdown has begun.
    pub fn metadata(&self) -> Result<ModuleMetadata<'_>> {
        let _operation = self.runtime.operations.enter()?;
        let method = self.method()?;
        // SAFETY: the current JIT callback protects this module; borrow cannot escape.
        unsafe { ModuleMetadata::new(self.runtime, method.module_id) }
    }
    /// Copy the current complete CLR method body, including its tiny/fat header
    /// and extra sections, while its module is valid in this JIT callback.
    /// This can reflect an earlier initial-IL replacement; it is not guaranteed
    /// to be the on-disk body or a particular ReJIT version. Methods without IL,
    /// disallowed blocking and shutdown return errors. The bytes are owned.
    pub fn il_body(&self) -> Result<Vec<u8>> {
        let _operation = self.runtime.operations.enter()?;
        let method = self.method()?;
        // SAFETY: the current JIT callback protects the resolved module and method through this copy.
        unsafe { get_il(&self.runtime.info, method.module_id, method.token) }
    }
    /// Read the current method's decoded IL instructions with byte offsets.
    ///
    /// Available with the default `il` feature. The first instruction's offset is
    /// zero; offsets exclude the method header. Opcodes, operands and token values
    /// are exposed through each [`crate::il::DecodedInstruction`]. Branch/switch
    /// operands remain relative displacements; tokens are not resolved to names.
    ///
    /// Uses [`Self::il_body`] to copy bytes under the runtime operation gate, then
    /// decodes after releasing it. The owned result can outlive the callback but
    /// does not keep the source module or token targets loaded. Native errors and
    /// callback restrictions propagate; decoding failures return [`Error::InvalidIl`].
    /// Successful decoding does not prove semantic validity of IL.
    ///
    /// ```no_run
    /// # fn inspect(ctx: &clr_profiler::JitContext<'_>) -> clr_profiler::Result {
    /// for decoded in ctx.il_instructions()? {
    ///     println!("IL_{:04x}: {} {:?}", decoded.offset,
    ///         decoded.instruction.opcode.name, decoded.instruction.operand);
    /// }
    /// # Ok(()) }
    /// ```
    #[cfg(feature = "il")]
    pub fn il_instructions(&self) -> Result<Vec<crate::il::DecodedInstruction>> {
        Ok(crate::il::decode_instructions(&self.il_body()?)?)
    }
    /// Install an arbitrary replacement before initial compilation.
    /// # Safety
    /// The body must be semantically valid for this method, with correct stack,
    /// signatures, tokens, control flow, prefixes and exception regions.
    pub unsafe fn set_il(&self, body: &[u8]) -> Result {
        let _operation = self.runtime.operations.enter()?;
        if body.is_empty() {
            return Err(Error::InvalidInput("empty IL body"));
        }
        let method = self.method()?;
        // SAFETY: the JIT callback protects the method; the caller guarantees semantically valid IL.
        unsafe { set_initial_il(&self.runtime.info, method.module_id, method.token, body) }
    }
    /// Return the runtime identity copied during initialization; no native call is made.
    pub fn runtime_info(&self) -> &RuntimeInfo {
        &self.runtime.description
    }
    /// Copy metadata for the method protected by this callback.
    /// JIT callbacks with `safe_to_block == false` and operations after shutdown are rejected.
    pub fn method(&self) -> Result<MethodInfo> {
        let _operation = self.runtime.operations.enter()?;
        if !self.safe_to_block {
            return Err(Error::InvalidState("this JIT callback must not block"));
        }
        let (mut class, mut module, mut token) = (0, 0, 0);
        // SAFETY: function is supplied by the active JIT callback, not a retained arbitrary ID.
        check(unsafe {
            self.runtime.info.GetFunctionInfo(
                self.function.as_raw(),
                &mut class,
                &mut module,
                &mut token,
            )
        })?;
        // SAFETY: the active JIT callback protects the module/token returned by GetFunctionInfo.
        unsafe {
            method_info(
                &self.runtime.info,
                ModuleId::from_raw(module),
                Token::from_raw(token),
            )
        }
    }
    /// Return a constant from a static, parameterless Int32 method.
    /// Other signatures are rejected; this deliberately replaces all original behavior.
    pub fn replace_return_i32(&self, value: i32) -> Result {
        let _operation = self.runtime.operations.enter()?;
        let method = self.method()?;
        if method.signature != [0x00, 0x00, 0x08] {
            return Err(Error::InvalidInput(
                "expected static int32 method with no arguments",
            ));
        }
        let mut body = vec![(6 << 2) | 2, 0x20];
        body.extend(value.to_le_bytes());
        body.push(0x2a);
        // SAFETY: checked signature, complete tiny header, ldc.i4 + ret, max stack 1.
        unsafe { set_initial_il(&self.runtime.info, method.module_id, method.token, &body) }
    }
    /// Access raw profiling interfaces for advanced callback-legal operations.
    /// # Safety
    /// Obey the CLR's callback/thread/GC rules and pointer/identifier lifetimes.
    /// Do not retain the reference or use it after shutdown.
    pub unsafe fn raw_info(&self) -> &sys::ICorProfilerInfo {
        &self.runtime.info
    }
}

pub(crate) unsafe fn metadata(
    info: &sys::ICorProfilerInfo,
    module: ModuleId,
    writable: bool,
) -> Result<sys::IMetaDataImport2> {
    let mut unknown: *mut sys::IUnknown = ptr::null_mut();
    // SAFETY: callers supply a module valid in the callback scope and an output slot.
    check(unsafe {
        info.GetModuleMetaData(
            module.as_raw(),
            if writable { 1 } else { 0 },
            &sys::IMetaDataImport2::IID,
            &mut unknown,
        )
    })?;
    let unknown = std::ptr::NonNull::new(unknown).ok_or(Error::InvalidNativeData(
        "GetModuleMetaData succeeded without an interface",
    ))?;
    // SAFETY: the returned reference has the requested metadata IID and is owned by the caller.
    Ok(unsafe { std::mem::transmute_copy(&unknown) })
}

pub(crate) unsafe fn method_info(
    info: &sys::ICorProfilerInfo,
    module: ModuleId,
    token: Token,
) -> Result<MethodInfo> {
    // SAFETY: the caller keeps the runtime and module valid for this metadata query.
    let import = unsafe { metadata(info, module, false) }?;
    // SAFETY: the live metadata import accepts arbitrary tokens for validation.
    if token.table() != METHOD_DEF || unsafe { import.IsValidToken(token.as_raw()) } == 0 {
        return Err(Error::InvalidInput("invalid MethodDef token"));
    }
    let (mut class, mut count, mut attrs, mut sig_len, mut rva, mut impl_flags) =
        (0, 0, 0, 0, 0, 0);
    let mut signature = ptr::null();
    let mut name = vec![0u16; 512];
    // SAFETY: metadata scope owns the buffers; initialized output slots match the ABI.
    check(unsafe {
        import.GetMethodProps(
            token.as_raw(),
            &mut class,
            name.as_mut_ptr(),
            name.len() as u32,
            &mut count,
            &mut attrs,
            &mut signature,
            &mut sig_len,
            &mut rva,
            &mut impl_flags,
        )
    })?;
    if count as usize > name.len() {
        name.resize(count as usize, 0);
        // SAFETY: the import is live and the resized writable buffer matches the supplied capacity.
        check(unsafe {
            import.GetMethodProps(
                token.as_raw(),
                &mut class,
                name.as_mut_ptr(),
                name.len() as u32,
                &mut count,
                &mut attrs,
                &mut signature,
                &mut sig_len,
                &mut rva,
                &mut impl_flags,
            )
        })?;
    }
    if sig_len > 0 && signature.is_null() {
        return Err(Error::InvalidNativeData("method signature pointer is null"));
    }
    let signature = if sig_len == 0 {
        Vec::new()
    } else {
        // SAFETY: the non-null signature buffer remains owned by the live metadata import during the copy.
        unsafe { std::slice::from_raw_parts(signature, sig_len as usize) }.to_vec()
    };
    let name = utf16(&name);
    let mut type_name = vec![0u16; 512];
    let mut extends = 0;
    // SAFETY: class comes from this metadata scope; all outputs are writable with matching capacity.
    check(unsafe {
        import.GetTypeDefProps(
            class,
            type_name.as_mut_ptr(),
            type_name.len() as u32,
            &mut count,
            &mut attrs,
            &mut extends,
        )
    })?;
    if count as usize > type_name.len() {
        type_name.resize(count as usize, 0);
        // SAFETY: the same live type is queried with the resized buffer and its matching capacity.
        check(unsafe {
            import.GetTypeDefProps(
                class,
                type_name.as_mut_ptr(),
                type_name.len() as u32,
                &mut count,
                &mut attrs,
                &mut extends,
            )
        })?;
    }
    Ok(MethodInfo {
        module_id: module,
        token,
        name,
        type_name: utf16(&type_name),
        signature,
    })
}
fn utf16(value: &[u16]) -> String {
    String::from_utf16_lossy(&value[..value.iter().position(|&x| x == 0).unwrap_or(value.len())])
}

unsafe fn get_il(info: &sys::ICorProfilerInfo, module: ModuleId, token: Token) -> Result<Vec<u8>> {
    let (mut body, mut length) = (ptr::null(), 0);
    // SAFETY: caller supplies a module and method protected by the current callback.
    check(unsafe {
        info.GetILFunctionBody(module.as_raw(), token.as_raw(), &mut body, &mut length)
    })?;
    if body.is_null() || length == 0 {
        return Err(Error::InvalidNativeData(
            "IL body pointer is null or its length is zero",
        ));
    }
    // SAFETY: CLR owns this length-byte body; the copy completes within the callback.
    Ok(unsafe { std::slice::from_raw_parts(body, length as usize) }.to_vec())
}

/// Explicitly scoped native-thread ReJIT access; creating this handle is unsafe.
pub struct RejitRequester {
    info: sys::ICorProfilerInfo4,
}
impl fmt::Debug for RejitRequester {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RejitRequester").finish_non_exhaustive()
    }
}
// SAFETY: ICorProfilerInfo4 is free-threaded. Constructor and methods require the
// caller to enforce CLR lifetime, native-thread rules and module lifetime.
unsafe impl Send for RejitRequester {}
// SAFETY: the interface is free-threaded; no mutable Rust state is shared here.
unsafe impl Sync for RejitRequester {}
impl RejitRequester {
    /// Request recompilation of nonempty `(ModuleID, MethodDef)` pairs.
    ///
    /// A successful request does not mean compilation has finished; observe ReJIT callbacks.
    /// # Safety
    /// Call only on a profiler-owned thread before shutdown, with no CLR/runtime
    /// locks held. Never wait for this call from a managed callback. All modules
    /// must remain loaded throughout the operation. Enable ENABLE_REJIT at startup.
    pub unsafe fn request(&self, methods: &[(ModuleId, Token)]) -> Result {
        let count = u32::try_from(methods.len())
            .map_err(|_| Error::InvalidInput("too many ReJIT methods"))?;
        if count == 0 {
            return Err(Error::InvalidInput("empty ReJIT request"));
        }
        let modules: Vec<_> = methods.iter().map(|x| x.0.as_raw()).collect();
        let tokens: Vec<_> = methods.iter().map(|x| x.1.as_raw()).collect();
        // SAFETY: caller supplies a profiler-owned thread and stable module/token pairs.
        check(unsafe { self.info.InitializeCurrentThread() })?;
        // SAFETY: the caller guarantees runtime/module lifetime and thread restrictions; both arrays have count elements.
        check(unsafe {
            self.info
                .RequestReJIT(count, modules.as_ptr(), tokens.as_ptr())
        })
    }
}

/// Object access is restricted to the allocation or exception callback that supplied it.
pub struct ObjectContext<'a> {
    pub(crate) runtime: &'a Runtime,
    pub(crate) object: ObjectId,
    pub(crate) _scope: PhantomData<*mut ()>,
}
impl fmt::Debug for ObjectContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObjectContext")
            .field("object", &self.object)
            .finish_non_exhaustive()
    }
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
/// Owned type metadata copied during an object callback. IDs are observations, not lifetime leases.
#[non_exhaustive]
pub struct ClassInfo {
    /// Module containing this definition. The copied identifier does not prevent unloading.
    pub module_id: ModuleId,
    /// Metadata definition token scoped to `module_id`; it has no independent lifetime.
    pub token: Token,
    /// Owned definition name copied from metadata.
    pub name: String,
}
impl ObjectContext<'_> {
    /// Synchronously snapshot this managed callback's current thread into a reused buffer.
    /// Enable [`EventMask::ENABLE_STACK_SNAPSHOT`] at startup. A frame's numeric IDs are observations,
    /// not roots or persistent handles. No allocation or user callback occurs in the walker.
    pub fn stack_snapshot(&self, frames: &mut [StackFrame]) -> Result<StackSnapshotSummary> {
        let _operation = self.runtime.operations.enter()?;
        struct Capture<'a> {
            frames: &'a mut [StackFrame],
            count: usize,
            truncated: bool,
        }
        unsafe extern "system" fn frame(
            function: usize,
            ip: usize,
            _frame: usize,
            _size: u32,
            _context: *const u8,
            client: *const c_void,
        ) -> i32 {
            // SAFETY: DoStackSnapshot invokes this synchronously on the calling thread;
            // client points to unique live Capture storage until it returns.
            let capture = unsafe { &mut *client.cast_mut().cast::<Capture<'_>>() };
            if let Some(slot) = capture.frames.get_mut(capture.count) {
                *slot = StackFrame {
                    function_id: FunctionId::from_raw(function),
                    instruction_pointer: ip,
                };
                capture.count += 1;
            } else {
                capture.truncated = true;
            }
            0
        }
        let mut capture = Capture {
            frames,
            count: 0,
            truncated: false,
        };
        // SAFETY: current thread only, synchronous ObjectAllocated/ExceptionThrown;
        // no suspension, context seed, user closures, locks or allocation in frame().
        check(unsafe {
            self.runtime.info2.DoStackSnapshot(
                0,
                Some(frame),
                0,
                (&mut capture as *mut Capture<'_>).cast(),
                ptr::null(),
                0,
            )
        })?;
        Ok(StackSnapshotSummary {
            frames: capture.count,
            truncated: capture.truncated,
        })
    }
    /// Return the callback object's size in bytes, excluding objects reachable through its references.
    ///
    /// Uses `GetObjectSize2` when available and the older 32-bit size API otherwise.
    /// Native errors and attempts after shutdown are returned to the caller.
    pub fn size(&self) -> Result<usize> {
        let _operation = self.runtime.operations.enter()?;
        let mut size = 0;
        if let Some(info) = &self.runtime.info4 {
            // SAFETY: object belongs to the active callback; no GC-suspending calls intervene.
            check(unsafe { info.GetObjectSize2(self.object.as_raw(), &mut size) })?;
        } else {
            let mut small = 0;
            // SAFETY: the active callback protects the object and small is writable ULONG storage.
            check(unsafe {
                self.runtime
                    .info
                    .GetObjectSize(self.object.as_raw(), &mut small)
            })?;
            size = small as usize;
        }
        Ok(size)
    }
    /// Copy the callback object's type definition name, module and token.
    ///
    /// This uses `GetClassIDInfo`; array types and generic instantiations may require
    /// advanced native APIs and can return a native error here.
    pub fn class(&self) -> Result<ClassInfo> {
        let _operation = self.runtime.operations.enter()?;
        let (mut class, mut module, mut token) = (0, 0, 0);
        // SAFETY: the native object is valid during the synchronous callback.
        check(unsafe {
            self.runtime
                .info
                .GetClassFromObject(self.object.as_raw(), &mut class)
        })?;
        // SAFETY: class was obtained from the callback object; output IDs are copied before returning.
        check(unsafe {
            self.runtime
                .info
                .GetClassIDInfo(class, &mut module, &mut token)
        })?;
        let module = ModuleId::from_raw(module);
        // SAFETY: the current object callback protects its class and containing module.
        let import = unsafe { metadata(&self.runtime.info, module, false) }?;
        let (mut count, mut flags, mut extends) = (0, 0, 0);
        let mut name = vec![0u16; 256];
        // SAFETY: the callback protects the type; the name buffer and other outputs match the ABI.
        check(unsafe {
            import.GetTypeDefProps(
                token,
                name.as_mut_ptr(),
                name.len() as u32,
                &mut count,
                &mut flags,
                &mut extends,
            )
        })?;
        if count as usize > name.len() {
            name.resize(count as usize, 0);
            // SAFETY: the same live type is queried with the resized buffer and its matching capacity.
            check(unsafe {
                import.GetTypeDefProps(
                    token,
                    name.as_mut_ptr(),
                    name.len() as u32,
                    &mut count,
                    &mut flags,
                    &mut extends,
                )
            })?;
        }
        Ok(ClassInfo {
            module_id: module,
            token: Token::from_raw(token),
            name: utf16(&name),
        })
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
/// One observed stack frame. Addresses and IDs must not be reused as persistent CLR handles.
#[non_exhaustive]
pub struct StackFrame {
    /// CLR function identifier; a null identifier denotes an unmanaged frame in a stack snapshot.
    pub function_id: FunctionId,
    /// Observed native instruction address, copied without retaining the code allocation.
    pub instruction_pointer: usize,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
/// Amount of a synchronous stack snapshot retained in the caller's buffer.
#[non_exhaustive]
pub struct StackSnapshotSummary {
    /// Number of initialized entries written at the beginning of the frame buffer.
    pub frames: usize,
    /// Whether the walker encountered frames beyond the supplied buffer capacity.
    pub truncated: bool,
}

pub(crate) unsafe fn set_initial_il(
    info: &sys::ICorProfilerInfo,
    module: ModuleId,
    token: Token,
    body: &[u8],
) -> Result {
    let length = u32::try_from(body.len()).map_err(|_| Error::InvalidInput("IL body too large"))?;
    let mut allocator: *mut sys::IMethodMalloc = ptr::null_mut();
    // SAFETY: the caller protects module lifetime; allocator is writable output storage.
    check(unsafe { info.GetILFunctionBodyAllocator(module.as_raw(), &mut allocator) })?;
    let allocator = std::ptr::NonNull::new(allocator).ok_or(Error::InvalidNativeData(
        "GetILFunctionBodyAllocator succeeded without an allocator",
    ))?;
    // SAFETY: the successful query transferred one non-null IMethodMalloc reference to this wrapper.
    let allocator: sys::IMethodMalloc = unsafe { std::mem::transmute_copy(&allocator) };
    // SAFETY: the allocator is owned and live; length is the checked native allocation size.
    let memory = unsafe { allocator.Alloc(length) };
    if memory.is_null() {
        return Err(Error::native(sys::E_OUTOFMEMORY));
    }
    // SAFETY: CLR allocator returned length writable bytes; runtime takes ownership, not Rust.
    unsafe { ptr::copy_nonoverlapping(body.as_ptr(), memory.cast(), body.len()) };
    // SAFETY: memory belongs to the CLR allocator and contains the body whose validity the caller guarantees.
    check(unsafe { info.SetILFunctionBody(module.as_raw(), token.as_raw(), memory.cast()) })
}

/// Metadata access during a successful module-load callback.
pub struct ModuleContext<'a> {
    pub(crate) runtime: &'a Runtime,
    pub(crate) module: ModuleId,
    pub(crate) loaded: bool,
    pub(crate) _scope: PhantomData<*mut ()>,
}
impl fmt::Debug for ModuleContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModuleContext")
            .field("module", &self.module)
            .field("loaded", &self.loaded)
            .finish_non_exhaustive()
    }
}
impl ModuleContext<'_> {
    /// Borrow metadata for this module; failed loads and shutdown return an error.
    pub fn metadata(&self) -> Result<ModuleMetadata<'_>> {
        if !self.loaded {
            return Err(MODULE_NOT_LOADED);
        }
        // SAFETY: a successful ModuleLoadFinished callback protects this module until it returns.
        unsafe { ModuleMetadata::new(self.runtime, self.module) }
    }
    /// Copy a method definition from this module, validating its MethodDef token.
    /// Failed loads, invalid tokens, native failures and shutdown return an error.
    pub fn method(&self, token: Token) -> Result<MethodInfo> {
        let _operation = self.runtime.operations.enter()?;
        if !self.loaded {
            return Err(MODULE_NOT_LOADED);
        }
        // SAFETY: the module-load callback protects the module; method_info validates the token.
        unsafe { method_info(&self.runtime.info, self.module, token) }
    }
    /// Borrow the raw profiling interface for advanced operations during this callback.
    /// # Safety
    /// Respect module lifetime, callback restrictions and the raw interface contract.
    pub unsafe fn raw_info(&self) -> &sys::ICorProfilerInfo {
        &self.runtime.info
    }
}

/// Metadata import/emission borrowed from a callback that protects the module.
/// Returned tokens are meaningful only in that module and are not lifetime leases.
pub struct ModuleMetadata<'a> {
    runtime: &'a Runtime,
    module: ModuleId,
    import: sys::IMetaDataImport2,
}
impl fmt::Debug for ModuleMetadata<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModuleMetadata")
            .field("module", &self.module)
            .finish_non_exhaustive()
    }
}
impl<'a> ModuleMetadata<'a> {
    unsafe fn new(runtime: &'a Runtime, module: ModuleId) -> Result<Self> {
        let _operation = runtime.operations.enter()?;
        Ok(Self {
            runtime,
            module,
            // SAFETY: the constructor caller keeps this module live for the returned borrow.
            import: unsafe { metadata(&runtime.info, module, false) }?,
        })
    }
    /// Publish metadata additions made after `ModuleLoadFinished` to the CLR.
    ///
    /// Call after emitting AssemblyRef/TypeRef/MemberRef/signature/user-string
    /// records during JIT instrumentation, before using them. Requires
    /// `ICorProfilerInfo7`; unsupported runtimes, shutdown and native failures
    /// return errors. Metadata emitted before ModuleLoadFinished returns does not
    /// need this call. This is not permission to change loaded type layouts or
    /// add unsupported records. No managed assembly is loaded by this operation.
    /// This synchronous native operation can trigger GC and acquire metadata/loader
    /// locks; do not hold user locks. Use only the callback-scoped metadata view.
    pub fn apply_changes(&self) -> Result {
        let _operation = self.runtime.operations.enter()?;
        if self.runtime.capabilities.profiler_info_version < 7 {
            return Err(Error::Unsupported(
                "ApplyMetaData requires ICorProfilerInfo7",
            ));
        }
        let info = self
            .runtime
            .info
            .query_interface::<sys::ICorProfilerInfo7>()
            .map_err(Error::native)?;
        // SAFETY: callback protects this module; the operation gate holds the
        // runtime through this call and release of the queried interface.
        check(unsafe { info.ApplyMetaData(self.module.as_raw()) })
    }
    /// Find a top-level type definition by its metadata name in this module.
    ///
    /// Returns `None` when the module defines no top-level type with this name. Nested
    /// types require the advanced metadata API with an enclosing token.
    ///
    /// # Errors
    /// A name with an interior NUL character is rejected, and native failures other
    /// than a missing record are returned.
    ///
    /// # Examples
    /// ```no_run
    /// # fn inspect(metadata: &clr_profiler::ModuleMetadata<'_>) -> clr_profiler::Result {
    /// if let Some(program) = metadata.find_type("App.Program")? {
    ///     println!("{} methods", metadata.methods(program)?.len());
    /// }
    /// # Ok(()) }
    /// ```
    pub fn find_type(&self, name: &str) -> Result<Option<Token>> {
        let _operation = self.runtime.operations.enter()?;
        let name = native_name(name)?;
        let mut token = 0;
        // SAFETY: null-terminated UTF16 and initialized output; metadata remains live.
        let status = unsafe { self.import.FindTypeDefByName(name.as_ptr(), 0, &mut token) };
        found(
            status,
            token,
            TYPE_DEF,
            "FindTypeDefByName returned a token that is not a TypeDef",
        )
    }
    /// Find a method by declaring type name and method name, without signature matching.
    ///
    /// Returns `None` when the module defines no such top-level type, or the type has no
    /// method with this name. For overloaded names, use [`Self::methods`] and examine
    /// each signature instead.
    ///
    /// # Errors
    /// A name with an interior NUL character is rejected, and native failures other
    /// than a missing record are returned.
    ///
    /// # Examples
    /// ```no_run
    /// # fn inspect(metadata: &clr_profiler::ModuleMetadata<'_>) -> clr_profiler::Result {
    /// match metadata.find_method("App.Program", "Main")? {
    ///     Some(main) => println!("Main is {}", main.token),
    ///     None => println!("this module has no App.Program.Main"),
    /// }
    /// # Ok(()) }
    /// ```
    pub fn find_method(&self, type_name: &str, name: &str) -> Result<Option<MethodInfo>> {
        let _operation = self.runtime.operations.enter()?;
        let Some(class) = self.find_type(type_name)? else {
            return Ok(None);
        };
        let name = native_name(name)?;
        let mut token = 0;
        // SAFETY: class is from this scope; name is terminated UTF16 and token is writable output storage.
        let status = unsafe {
            self.import
                .FindMethod(class.as_raw(), name.as_ptr(), ptr::null(), 0, &mut token)
        };
        let Some(token) = found(
            status,
            token,
            METHOD_DEF,
            "FindMethod returned a token that is not a MethodDef",
        )?
        else {
            return Ok(None);
        };
        // SAFETY: the enclosing callback protects this module and FindMethod returned its method token.
        unsafe { method_info(&self.runtime.info, self.module, token) }.map(Some)
    }
    /// Enumerate definitions of a type; the native enumeration is always closed.
    pub fn methods(&self, type_token: Token) -> Result<Vec<MethodInfo>> {
        let _operation = self.runtime.operations.enter()?;
        if type_token.table() != TYPE_DEF
            // SAFETY: the live metadata import accepts arbitrary tokens for validation.
            || unsafe { self.import.IsValidToken(type_token.as_raw()) } == 0
        {
            return Err(Error::InvalidInput("invalid TypeDef token"));
        }
        struct Enumeration<'a> {
            import: &'a sys::IMetaDataImport2,
            handle: sys::HCORENUM,
        }
        impl Drop for Enumeration<'_> {
            fn drop(&mut self) {
                if !self.handle.is_null() {
                    // SAFETY: enumeration belongs to this live import and closes once.
                    unsafe {
                        self.import.CloseEnum(self.handle);
                    }
                }
            }
        }
        let mut enumeration = Enumeration {
            import: &self.import,
            handle: ptr::null_mut(),
        };
        let mut result = Vec::new();
        loop {
            let mut batch = [0u32; 64];
            let mut count = 0;
            // SAFETY: the enumeration belongs to this live import; batch capacity and count output match the ABI.
            check(unsafe {
                self.import.EnumMethods(
                    &mut enumeration.handle,
                    type_token.as_raw(),
                    batch.as_mut_ptr(),
                    batch.len() as u32,
                    &mut count,
                )
            })?;
            if count as usize > batch.len() {
                return Err(Error::InvalidNativeData(
                    "EnumMethods returned more tokens than requested",
                ));
            }
            for &token in &batch[..count as usize] {
                // SAFETY: the enumeration returned a method token in this callback-protected metadata scope.
                result.push(unsafe {
                    method_info(&self.runtime.info, self.module, Token::from_raw(token))
                }?);
            }
            if count == 0 {
                break;
            }
        }
        Ok(result)
    }
    fn emitter(&self) -> Result<sys::IMetaDataEmit2> {
        let mut raw: *mut sys::IUnknown = ptr::null_mut();
        // SAFETY: callback keeps module live; ofWrite is required for metadata emission.
        check(unsafe {
            self.runtime.info.GetModuleMetaData(
                self.module.as_raw(),
                1,
                &sys::IMetaDataEmit2::IID,
                &mut raw,
            )
        })?;
        let raw = std::ptr::NonNull::new(raw).ok_or(Error::InvalidNativeData(
            "GetModuleMetaData succeeded without an interface",
        ))?;
        // SAFETY: successful native query transferred one reference with the requested IID.
        Ok(unsafe { std::mem::transmute_copy(&raw) })
    }
    /// Emit a UTF-16 user string and return its module-scoped `mdString` token for `ldstr`.
    ///
    /// Embedded NUL characters are preserved. Strings exceeding the metadata heap
    /// limit are rejected; the CLR may reject emission for a nonwritable module.
    pub fn define_user_string(&self, value: &str) -> Result<Token> {
        let _operation = self.runtime.operations.enter()?;
        // The native emitter computes UTF16 byte length plus a trailing marker
        // using ULONG. Bound it to the 24-bit user-string heap before calling it.
        const MAX_UNITS: usize = (0x00ff_ffff - 1) / 2;
        let value: Vec<_> = value.encode_utf16().take(MAX_UNITS + 1).collect();
        if value.len() > MAX_UNITS {
            return Err(Error::InvalidInput(
                "user string exceeds metadata heap limit",
            ));
        }
        let length =
            u32::try_from(value.len()).map_err(|_| Error::InvalidInput("user string too large"))?;
        let mut token = 0;
        // SAFETY: bounded UTF16 storage lives through the call and the scope is
        // live. CLR's public RW metadata bridge enables MDThreadSafetyOn; the
        // emitter takes LOCKWRITE. See docs/safety.md for the pinned source trace.
        check(unsafe {
            self.emitter()?
                .DefineUserString(value.as_ptr(), length, &mut token)
        })?;
        Ok(Token::from_raw(token))
    }
    /// Emit a TypeRef token naming a type in the supplied resolution scope.
    ///
    /// The name is a metadata full name (namespace plus top-level type name).
    /// Native failures and shutdown propagate; embedded NUL characters are rejected.
    /// # Safety
    /// `scope` must be a valid Module, ModuleRef, AssemblyRef or enclosing TypeRef
    /// token in this module. The name and scope must identify the intended type.
    /// Emission does not load the assembly or prove that the type can be resolved.
    pub unsafe fn define_type_ref(&self, scope: Token, name: &str) -> Result<Token> {
        let _operation = self.runtime.operations.enter()?;
        let name = native_name(name)?;
        let mut token = 0;
        // SAFETY: caller supplies a valid scope/name; the terminated buffer and
        // token output remain live. The emitter is released before the gate guard.
        check(unsafe {
            self.emitter()?
                .DefineTypeRefByName(scope.as_raw(), name.as_ptr(), &mut token)
        })?;
        Ok(Token::from_raw(token))
    }
    /// Emit a MemberRef token for the specified parent, member name and signature.
    /// # Safety
    /// Parent token, member name and signature must identify a valid member in this
    /// metadata scope. Signature type tokens and calling convention must be valid.
    pub unsafe fn define_member_ref(
        &self,
        parent: Token,
        name: &str,
        signature: &[u8],
    ) -> Result<Token> {
        let _operation = self.runtime.operations.enter()?;
        let name = native_name(name)?;
        let length = u32::try_from(signature.len())
            .map_err(|_| Error::InvalidInput("signature too large"))?;
        let mut token = 0;
        // SAFETY: the caller guarantees parent/signature validity; buffers stay live with checked lengths.
        check(unsafe {
            self.emitter()?.DefineMemberRef(
                parent.as_raw(),
                name.as_ptr(),
                signature.as_ptr(),
                length,
                &mut token,
            )
        })?;
        Ok(Token::from_raw(token))
    }
    /// Copy the signature blob that a StandAloneSig token names.
    ///
    /// A method body names the signature of its locals with such a token, which
    /// `MethodEditor::local_signature` returns for a parsed body. To give a body one
    /// more local, read its signature here, add the local with `LocalSignature`, and
    /// define a token for the result with [`Self::define_local_signature`].
    ///
    /// The blob is copied while the operation gate is held and belongs to the caller.
    /// The read takes the metadata read lock of the module, so do not hold a lock that
    /// another callback needs.
    ///
    /// # Errors
    /// A nil token and a token of another table are rejected before the native call.
    /// A token that names no row, other native failures and shutdown are returned.
    ///
    /// # Examples
    /// ```no_run
    /// # fn inspect(
    /// #     metadata: &clr_profiler::ModuleMetadata<'_>,
    /// #     locals: clr_profiler::Token,
    /// # ) -> clr_profiler::Result {
    /// let blob = metadata.standalone_signature(locals)?;
    /// // A local-variable signature starts with its tag and the number of locals.
    /// assert_eq!(blob[0], 0x07);
    /// # Ok(()) }
    /// ```
    pub fn standalone_signature(&self, token: Token) -> Result<Vec<u8>> {
        let _operation = self.runtime.operations.enter()?;
        if token.table() != 0x11 || token.is_nil() {
            return Err(Error::InvalidInput("expected a StandAloneSig token"));
        }
        // SAFETY: the callback that lent this view keeps the import live, and the
        // call reads no caller storage.
        if unsafe { self.import.IsValidToken(token.as_raw()) } == 0 {
            return Err(Error::InvalidInput("invalid metadata token"));
        }
        let mut blob = ptr::null();
        let mut length = 0;
        // SAFETY: a valid StandAloneSig token of this scope and two initialized output
        // slots. RegMeta::GetSigFromToken takes the metadata read lock and returns a
        // pointer into the blob heap, which stays mapped while the module is live.
        check(unsafe {
            self.import
                .GetSigFromToken(token.as_raw(), &mut blob, &mut length)
        })?;
        // SAFETY: the successful query returned `length` readable bytes of this live
        // scope, which are copied before the gate is released.
        unsafe { assemblies::copy_blob(blob.cast_mut().cast(), length) }
    }
    /// Emit a StandAloneSig token suitable for a method body's local signature.
    /// # Safety
    /// The blob must be a valid local variable signature with live type tokens in
    /// this module. Syntax alone does not prove metadata or type validity.
    pub unsafe fn define_local_signature(&self, signature: &[u8]) -> Result<Token> {
        let _operation = self.runtime.operations.enter()?;
        let length = u32::try_from(signature.len())
            .map_err(|_| Error::InvalidInput("signature too large"))?;
        let mut token = 0;
        // SAFETY: the caller guarantees a valid signature; its buffer stays live with a checked length.
        check(unsafe {
            self.emitter()?
                .GetTokenFromSig(signature.as_ptr(), length, &mut token)
        })?;
        Ok(Token::from_raw(token))
    }
}
fn native_name(value: &str) -> Result<Vec<u16>> {
    if value.contains('\0') {
        return Err(Error::InvalidInput("metadata name contains NUL"));
    }
    Ok(value.encode_utf16().chain(Some(0)).collect())
}

/// Interpret the result of a metadata lookup by name.
///
/// A missing record is `None` rather than an error. Any other failure is returned, and
/// a success must supply a non-nil token of the expected `table`.
fn found(
    status: sys::HRESULT,
    token: u32,
    table: u8,
    wrong_table: &'static str,
) -> Result<Option<Token>> {
    if status == sys::CLDB_E_RECORD_NOTFOUND {
        return Ok(None);
    }
    check(status)?;
    let token = Token::from_raw(token);
    if token.table() != table || token.is_nil() {
        return Err(Error::InvalidNativeData(wrong_table));
    }
    Ok(Some(token))
}

/// The scope in which CLR accepts a replacement ReJIT body.
pub struct RejitContext<'a> {
    pub(crate) runtime: &'a Runtime,
    pub(crate) module: ModuleId,
    pub(crate) token: Token,
    pub(crate) control: &'a sys::ICorProfilerFunctionControl,
    pub(crate) _scope: PhantomData<*mut ()>,
}
impl fmt::Debug for RejitContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RejitContext")
            .field("module", &self.module)
            .field("token", &self.token)
            .finish_non_exhaustive()
    }
}
impl RejitContext<'_> {
    /// Copy metadata for the method protected by this callback.
    /// Returns native lookup errors or [`Error::Shutdown`] after shutdown begins.
    pub fn method(&self) -> Result<MethodInfo> {
        let _operation = self.runtime.operations.enter()?;
        // SAFETY: GetReJITParameters protects this module and method for the callback duration.
        unsafe { method_info(&self.runtime.info, self.module, self.token) }
    }
    /// Supply replacement IL for this ReJIT request; the CLR copies the supplied bytes.
    /// # Safety
    /// IL must be semantically valid for this method, including stack, metadata tokens and exception regions.
    pub unsafe fn set_il(&self, body: &[u8]) -> Result {
        let _operation = self.runtime.operations.enter()?;
        let length =
            u32::try_from(body.len()).map_err(|_| Error::InvalidInput("IL body too large"))?;
        if length == 0 {
            return Err(Error::InvalidInput("empty IL body"));
        }
        // SAFETY: caller guarantees valid IL; CLR copies the buffer during this call.
        check(unsafe { self.control.SetILFunctionBody(length, body.as_ptr()) })
    }
    /// Return a constant from a static, parameterless Int32 method.
    /// Other signatures are rejected; this deliberately replaces all original behavior.
    pub fn replace_return_i32(&self, value: i32) -> Result {
        let _operation = self.runtime.operations.enter()?;
        if self.method()?.signature != [0, 0, 8] {
            return Err(Error::InvalidInput(
                "expected static int32 method with no arguments",
            ));
        }
        let mut body = vec![26, 0x20];
        body.extend(value.to_le_bytes());
        body.push(0x2a);
        // SAFETY: the checked signature matches ldc.i4/ret, with a tiny header and sufficient stack.
        unsafe { self.set_il(&body) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lookup_reports_only_a_missing_record_as_none() {
        const WRONG: &str = "not a TypeDef";
        assert_eq!(
            found(sys::CLDB_E_RECORD_NOTFOUND, 0, TYPE_DEF, WRONG),
            Ok(None)
        );
        // Any other failure stays an error, so a broken scope is not mistaken for a miss.
        assert_eq!(
            found(sys::E_FAIL, 0, TYPE_DEF, WRONG),
            Err(Error::native(sys::E_FAIL))
        );
        assert_eq!(
            found(0, 0x0200_0002, TYPE_DEF, WRONG),
            Ok(Some(Token::from_raw(0x0200_0002)))
        );
        // A success must name a record of the table that was searched.
        assert_eq!(
            found(0, 0x0200_0000, TYPE_DEF, WRONG),
            Err(Error::InvalidNativeData(WRONG))
        );
        assert_eq!(
            found(0, 0x0600_0001, TYPE_DEF, WRONG),
            Err(Error::InvalidNativeData(WRONG))
        );
        assert_eq!(
            found(0, 0x0600_0001, METHOD_DEF, WRONG),
            Ok(Some(Token::from_raw(0x0600_0001)))
        );
    }
}
