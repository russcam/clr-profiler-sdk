// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Implementation detail of export_profiler!, exposed only for macro expansion.
use crate::sys::{AbiTransferable, Interface};
use crate::{
    ClassId, Error, EventPipeProviderId, FunctionId, ModuleId, ObjectId, Profiler, Result, Token,
    runtime::*, sys,
};
use std::{
    ffi::c_void,
    marker::PhantomData,
    mem::ManuallyDrop,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::{self, NonNull},
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering, fence},
    },
};
mod generated;
#[cfg(test)]
mod tests;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static LOCKS: AtomicUsize = AtomicUsize::new(0);
const E_FAIL: i32 = 0x80004005u32 as i32;
const E_POINTER: i32 = 0x80004003u32 as i32;
const E_NOINTERFACE: i32 = 0x80004002u32 as i32;
const CLASS_E_CLASSNOTAVAILABLE: i32 = 0x80040111u32 as i32;
const CLASS_E_NOAGGREGATION: i32 = 0x80040110u32 as i32;
const IUNKNOWN: sys::GUID = parse_guid("00000000-0000-0000-C000-000000000046");
const ICLASSFACTORY: sys::GUID = parse_guid("00000001-0000-0000-C000-000000000046");
/// A callback arrived before a successful `Initialize`, so there is no profiler or runtime.
const NOT_INITIALIZED: Error = Error::InvalidState("the profiler is not initialized");
/// The CLR called `Initialize` on an object that already holds a runtime or a profiler.
const ALREADY_INITIALIZED: Error = Error::InvalidState("the profiler is already initialized");
/// `CORPROF_E_PROFILER_NOT_ATTACHABLE`: the profiler does not attach to a live process.
const NOT_ATTACHABLE: sys::HRESULT = 0x8013_1368_u32 as i32;

/// The `count` elements at `pointer`, which may be null when there are none.
///
/// # Safety
/// A pointer that is not null points to `count` initialized elements that live, and
/// are not written, for `'a`.
unsafe fn borrowed<'a, T>(pointer: *const T, count: u32) -> Result<&'a [T]> {
    if count == 0 {
        return Ok(&[]);
    }
    if pointer.is_null() || !pointer.is_aligned() {
        return Err(Error::InvalidNativeData(
            "a buffer of a callback is null or misaligned and its count is not zero",
        ));
    }
    // SAFETY: the caller says so, and the pointer is aligned and not null.
    Ok(unsafe { std::slice::from_raw_parts(pointer, count as usize) })
}

pub const fn parse_guid(text: &str) -> sys::GUID {
    let bytes = text.as_bytes();
    assert!(bytes.len() == 36, "CLSID must contain 36 characters");
    let mut result = [0u8; 16];
    let (mut i, mut n) = (0, 0);
    while i < 36 {
        if i == 8 || i == 13 || i == 18 || i == 23 {
            assert!(bytes[i] == b'-', "invalid CLSID separators");
            i += 1;
        } else {
            result[n] = (hex(bytes[i]) << 4) | hex(bytes[i + 1]);
            n += 1;
            i += 2;
        }
    }
    sys::GUID {
        data1: u32::from_be_bytes([result[0], result[1], result[2], result[3]]),
        data2: u16::from_be_bytes([result[4], result[5]]),
        data3: u16::from_be_bytes([result[6], result[7]]),
        data4: [
            result[8], result[9], result[10], result[11], result[12], result[13], result[14],
            result[15],
        ],
    }
}
const fn hex(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => panic!("invalid CLSID digit"),
    }
}
/// Call the profiler whose callback object set the enter and leave hooks.
fn hooked<P: Profiler>(f: impl FnOnce(&P)) {
    let object = HOOKED.load(Ordering::Acquire).cast::<Object<P>>();
    // SAFETY: the pointer is null or the object that gave the runtime the hooks of
    // this profiler type, since only `Object::<P>::start` hands them out together with
    // its own address. It is cleared before the object is freed, which the runtime
    // does only for a profiler whose code it no longer calls: one that failed to
    // initialize, before any code was compiled with hooks. A profiler with hooks is
    // not detached.
    if let Some(object) = unsafe { object.as_ref() } {
        object.hook(f);
    }
}
/// `FunctionEnter3WithInfo`. The runtime calls it through a helper that has saved the
/// registers of the function, in cooperative mode and where it cannot collect.
unsafe extern "system" fn function_enter<P: Profiler>(
    function: sys::FunctionIDOrClientID,
    _: sys::COR_PRF_ELT_INFO,
) {
    // SAFETY: both members of the union are an integer of the size of a pointer.
    let id = unsafe { function.clientID };
    hooked::<P>(|user| user.function_enter(id));
}
/// `FunctionLeave3WithInfo`; as [`function_enter`].
unsafe extern "system" fn function_leave<P: Profiler>(
    function: sys::FunctionIDOrClientID,
    _: sys::COR_PRF_ELT_INFO,
) {
    // SAFETY: both members of the union are an integer of the size of a pointer.
    let id = unsafe { function.clientID };
    hooked::<P>(|user| user.function_leave(id));
}
/// `FunctionTailcall3WithInfo`; as [`function_enter`].
unsafe extern "system" fn function_tail_call<P: Profiler>(
    function: sys::FunctionIDOrClientID,
    _: sys::COR_PRF_ELT_INFO,
) {
    // SAFETY: both members of the union are an integer of the size of a pointer.
    let id = unsafe { function.clientID };
    hooked::<P>(|user| user.function_tail_call(id));
}
/// What the stub of `FunctionEnter3` calls, with every register of the function kept:
/// the code of the function calls the stub itself, in cooperative mode and where the
/// runtime cannot collect.
unsafe extern "C" fn direct_enter<P: Profiler>(id: usize) {
    hooked::<P>(|user| user.function_enter(id));
}

/// What the stub of `FunctionLeave3` calls; as [`direct_enter`].
unsafe extern "C" fn direct_leave<P: Profiler>(id: usize) {
    hooked::<P>(|user| user.function_leave(id));
}

/// What the stub of `FunctionTailcall3` calls; as [`direct_enter`].
unsafe extern "C" fn direct_tail_call<P: Profiler>(id: usize) {
    hooked::<P>(|user| user.function_tail_call(id));
}

/// `FunctionIDMapper2`. The runtime calls it while it compiles `function`, with the
/// callback object that was registered with it, and uses the function itself as the
/// value of the hooks when the answer is zero.
unsafe extern "system" fn map_function<P: Profiler>(
    function: sys::FunctionID,
    object: *const c_void,
    hook: *mut sys::BOOL,
) -> sys::UINT_PTR {
    // SAFETY: the runtime passes the object that `Object::<P>::start` registered,
    // which it holds a reference to while it calls the profiler.
    let mapped =
        unsafe { object.cast::<Object<P>>().as_ref() }.and_then(|object| {
            match catch_unwind(AssertUnwindSafe(|| object.map(function))) {
                Ok(mapped) => mapped,
                Err(payload) => {
                    std::mem::forget(payload);
                    None
                }
            }
        });
    // SAFETY: the runtime passes writable storage for the answer, or nothing.
    if let Some(hook) = unsafe { hook.as_mut() } {
        *hook = sys::BOOL::from(mapped.is_some());
    }
    mapped.unwrap_or(function)
}
fn guarded(f: impl FnOnce() -> i32) -> i32 {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(hr) => hr,
        Err(payload) => {
            std::mem::forget(payload);
            E_FAIL
        }
    }
}

#[repr(C)]
pub(super) struct Object<P: Profiler> {
    vtable: *const sys::ICorProfilerCallback11VTable,
    refs: AtomicU32,
    // Set once by a successful Initialize, before `active`; never replaced.
    user: OnceLock<P>,
    runtime: OnceLock<Runtime>,
    active: AtomicBool,
    disabled: AtomicBool,
}
impl<P: Profiler> Object<P> {
    fn new() -> Box<Self> {
        let value = Box::new(Self {
            vtable: &Self::ICORPROFILERCALLBACK11,
            refs: AtomicU32::new(1),
            user: OnceLock::new(),
            runtime: OnceLock::new(),
            active: AtomicBool::new(false),
            disabled: AtomicBool::new(false),
        });
        LIVE.fetch_add(1, Ordering::Relaxed);
        value
    }
    fn invoke(&self, lifecycle: bool, f: impl FnOnce() -> Result) -> i32 {
        if !lifecycle
            && (!self.active.load(Ordering::Acquire) || self.disabled.load(Ordering::Acquire))
        {
            return 0;
        }
        match catch_unwind(AssertUnwindSafe(f)) {
            Ok(Ok(())) => 0,
            Ok(Err(error)) => error.hresult(),
            Err(payload) => {
                self.disabled.store(true, Ordering::Release);
                std::mem::forget(payload);
                E_FAIL
            }
        }
    }
    /// Call the profiler from a hook of compiled code, which has no way to report a
    /// failure: an inactive or disabled profiler is not called, and a panic disables it.
    fn hook(&self, f: impl FnOnce(&P)) {
        if !self.active.load(Ordering::Acquire) || self.disabled.load(Ordering::Acquire) {
            return;
        }
        let Some(user) = self.user.get() else { return };
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| f(user))) {
            self.disabled.store(true, Ordering::Release);
            std::mem::forget(payload);
        }
    }
    /// Ask the profiler whether the function that the runtime is about to compile
    /// calls the hooks, and with which value. A failure leaves the function alone.
    fn map(&self, function: usize) -> Option<usize> {
        let mut mapping = FunctionMapping::Skip;
        self.invoke(false, || {
            let function = FunctionId::from_raw(function);
            let context = FunctionContext::new(self.runtime()?, function);
            mapping = self.user()?.map_function(&context, function)?;
            Ok(())
        });
        match mapping {
            FunctionMapping::Skip => None,
            FunctionMapping::Hook => Some(function),
            FunctionMapping::HookAs(value) => Some(value.get()),
        }
    }
    fn user(&self) -> Result<&P> {
        self.user.get().ok_or(NOT_INITIALIZED)
    }
    fn runtime(&self) -> Result<&Runtime> {
        self.runtime.get().ok_or(NOT_INITIALIZED)
    }
    unsafe fn initialize(&self, raw: <sys::IUnknown as AbiTransferable>::Abi) -> Result {
        // SAFETY: Initialize supplies a live borrowed IUnknown for this synchronous callback.
        unsafe { self.start(raw, None) }
    }
    /// The data is what the program that asked for the attach sent with the request,
    /// which the runtime lends for this callback.
    unsafe fn initialize_for_attach(
        &self,
        raw: <sys::IUnknown as AbiTransferable>::Abi,
        data: *const c_void,
        length: u32,
    ) -> Result {
        // SAFETY: InitializeForAttach supplies a live borrowed IUnknown and a buffer of
        // `length` bytes for this synchronous callback.
        unsafe {
            let data = borrowed(data.cast::<u8>(), length)?;
            self.start(raw, Some(data))
        }
        // The runtime and the program that asked know this status as the answer of a
        // profiler that does not attach.
        .map_err(|error| match error {
            crate::Error::Unsupported(_) => crate::Error::native(NOT_ATTACHABLE),
            error => error,
        })
    }
    /// Create the profiler, at startup or with the data of a request to attach.
    unsafe fn start(
        &self,
        raw: <sys::IUnknown as AbiTransferable>::Abi,
        attach: Option<&[u8]>,
    ) -> Result {
        let hooks = HookEntries {
            object: NonNull::from(self).cast(),
            enter: function_enter::<P>,
            leave: function_leave::<P>,
            tail_call: function_tail_call::<P>,
            direct: [direct_enter::<P>, direct_leave::<P>, direct_tail_call::<P>],
            mapper: map_function::<P>,
        };
        // SAFETY: the caller supplies a live borrowed IUnknown for this synchronous callback.
        let runtime = unsafe { Runtime::initialize(raw, attach.is_some(), Some(hooks)) }?;
        self.runtime.set(runtime).map_err(|_| ALREADY_INITIALIZED)?;
        let context = ProfilerContext {
            runtime: self.runtime()?,
            _scope: PhantomData,
        };
        let user = match attach {
            None => P::initialize(&context),
            Some(data) => P::initialize_for_attach(&context, data),
        }?;
        self.user.set(user).map_err(|_| ALREADY_INITIALIZED)?;
        self.active.store(true, Ordering::Release);
        Ok(())
    }
    fn shutdown(&self) -> Result {
        let was_active = self.active.swap(false, Ordering::AcqRel);
        if let Some(runtime) = self.runtime.get() {
            runtime.shutdown();
        }
        if was_active && !self.disabled.load(Ordering::Acquire) {
            self.user()?.shutdown()
        } else {
            Ok(())
        }
    }
    /// The runtime calls this once, when it has waited for the callbacks of a profiler
    /// that asked to be detached, and releases the object next.
    fn detach_succeeded(&self) -> Result {
        let was_active = self.active.swap(false, Ordering::AcqRel);
        if let Some(runtime) = self.runtime.get() {
            // A request of the SDK closed the gate without waiting, and one through a
            // raw interface closed nothing. No lock that an operation needs is held
            // here, so wait for what is still in the runtime.
            runtime.shutdown();
        }
        if was_active && !self.disabled.load(Ordering::Acquire) {
            self.user()?.detach_succeeded()
        } else {
            Ok(())
        }
    }
    fn allocated(&self, object: usize, class: usize) -> Result {
        let object = ObjectId::from_raw(object);
        let context = ObjectContext {
            runtime: self.runtime()?,
            object,
            _scope: PhantomData,
        };
        self.user()?.object_allocated(
            &context,
            crate::ObjectAllocated {
                object_id: object,
                class_id: ClassId::from_raw(class),
            },
        )
    }
    /// Tell the profiler of something that the runtime reports from inside the call
    /// that causes it, unless this thread is inside such a call of the SDK: the profiler
    /// is not called under the operation gate. See decisions 0003 and 0006.
    fn unless_reentrant(&self, tell: impl FnOnce(&P) -> Result) -> Result {
        if crate::runtime::inside_operation() {
            return Ok(());
        }
        tell(self.user()?)
    }
    /// The provider and the event are those of the callback, and so are the buffers.
    /// The description and the values hold as many bytes as their counts say, and
    /// the stack holds as many bytes as `stack_size` says.
    #[allow(
        clippy::too_many_arguments,
        reason = "the arguments are those of the native callback"
    )]
    unsafe fn event_delivered(
        &self,
        provider: usize,
        event_id: u32,
        event_version: u32,
        metadata_length: u32,
        metadata: *const u8,
        data_length: u32,
        data: *const u8,
        activity: *const sys::GUID,
        related: *const sys::GUID,
        thread: usize,
        stack_size: u32,
        stack: *const usize,
    ) -> Result {
        // The runtime delivers an event from inside the call that writes it, on the
        // writing thread. An event that an operation of the SDK makes the runtime
        // write is not passed on: the profiler is not called under the gate.
        if crate::runtime::inside_operation() {
            return Ok(());
        }
        let user = self.user()?;
        // The interface names this argument the number of frames, and the runtime
        // passes the size of the frames in bytes. A count taken at its word reads
        // past the end of the runtime's buffer.
        const FRAME: u32 = size_of::<usize>() as u32;
        if !stack_size.is_multiple_of(FRAME) {
            return Err(Error::InvalidNativeData(
                "the stack of an event is not a whole number of frames",
            ));
        }
        let frames = stack_size / FRAME;
        let provider = EventPipeProviderId::from_raw(provider);
        let context = EventPipeContext {
            runtime: self.runtime()?,
            provider,
            _scope: PhantomData,
        };
        // SAFETY: the runtime supplies each buffer with its size, of which the stack's
        // is turned into a count above, and each activity as null or one live GUID,
        // for the length of this callback.
        let event = unsafe {
            crate::EventPipeEventDelivered {
                provider,
                event_id,
                event_version,
                metadata: borrowed(metadata, metadata_length)?,
                data: borrowed(data, data_length)?,
                activity_id: activity.as_ref().copied(),
                related_activity_id: related.as_ref().copied(),
                thread: crate::ThreadId::from_raw(thread),
                stack: crate::EventStack::new(borrowed(stack, frames)?),
            }
        };
        user.event_pipe_event_delivered(&context, event)
    }
    fn provider_created(&self, provider: usize) -> Result {
        // The runtime reports a provider from inside the call that creates it.
        if crate::runtime::inside_operation() {
            return Ok(());
        }
        let provider = EventPipeProviderId::from_raw(provider);
        let context = EventPipeContext {
            runtime: self.runtime()?,
            provider,
            _scope: PhantomData,
        };
        self.user()?
            .event_pipe_provider_created(&context, crate::EventPipeProviderCreated { provider })
    }
    fn exception(&self, object: usize) -> Result {
        let object = ObjectId::from_raw(object);
        let context = ObjectContext {
            runtime: self.runtime()?,
            object,
            _scope: PhantomData,
        };
        self.user()?
            .exception_thrown(&context, crate::ExceptionThrown { object_id: object })
    }
    fn jit_started(&self, function: usize, safe_to_block: bool) -> Result {
        let function = FunctionId::from_raw(function);
        let context = JitContext {
            runtime: self.runtime()?,
            function,
            safe_to_block,
            _scope: PhantomData,
        };
        self.user()?.jit_compilation_started(
            &context,
            crate::JitCompilationStarted {
                function_id: function,
                safe_to_block,
            },
        )
    }
    fn module_loaded(&self, module: usize, status: i32) -> Result {
        let module = ModuleId::from_raw(module);
        let context = ModuleContext {
            runtime: self.runtime()?,
            module,
            loaded: status >= 0,
            _scope: PhantomData,
        };
        self.user()?.module_load_finished(
            &context,
            crate::ModuleLoadFinished {
                module_id: module,
                status: crate::HResult::from_raw(status),
            },
        )
    }
    unsafe fn gc_started(
        &self,
        count: i32,
        pointer: *const i32,
        reason: sys::COR_PRF_GC_REASON,
    ) -> Result {
        if count < 0 || (count > 0 && pointer.is_null()) {
            return Err(Error::InvalidNativeData(
                "GC generation array is null or its count is negative",
            ));
        }
        let generations = if count == 0 {
            &[]
        } else {
            // SAFETY: CLR supplies count initialized generation flags for the duration of this callback.
            unsafe { std::slice::from_raw_parts(pointer, count as usize) }
        };
        self.user()?
            .garbage_collection_started(crate::GarbageCollectionStarted {
                generations: crate::CollectedGenerations::new(generations),
                reason: reason.into(),
            })
    }
    unsafe fn rejit_parameters(
        &self,
        module: usize,
        token: u32,
        control: <sys::ICorProfilerFunctionControl as AbiTransferable>::Abi,
    ) -> Result {
        // SAFETY: CLR lends a live function control; ManuallyDrop prevents releasing the borrowed reference.
        let control =
            ManuallyDrop::new(unsafe { sys::ICorProfilerFunctionControl::from_abi(control) });
        let context = RejitContext {
            runtime: self.runtime()?,
            module: ModuleId::from_raw(module),
            token: Token::from_raw(token),
            control: &control,
            _scope: PhantomData,
        };
        self.user()?.get_rejit_parameters(&context)
    }
}

unsafe extern "system" fn object_query<P: Profiler>(
    this: NonNull<NonNull<sys::IUnknownVTable>>,
    iid: *const sys::GUID,
    output: *mut *mut c_void,
) -> i32 {
    if output.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM callers supply writable output storage; null was rejected above.
    unsafe { *output = ptr::null_mut() };
    if iid.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM callers supply a readable GUID; null was rejected above.
    let requested = unsafe { &*iid };
    if !sys::ICorProfilerCallback11::is_iid_in_inheritance_chain(requested) {
        return E_NOINTERFACE;
    }
    // SAFETY: this is a live Object<P>; the checked output receives one new COM reference.
    unsafe {
        object_add_ref::<P>(this);
        *output = this.as_ptr().cast();
    }
    0
}
fn add_ref(refs: &AtomicU32) -> u32 {
    let previous = refs.fetch_add(1, Ordering::Relaxed);
    if previous >= i32::MAX as u32 {
        std::process::abort();
    }
    previous + 1
}
unsafe extern "system" fn object_add_ref<P: Profiler>(
    this: NonNull<NonNull<sys::IUnknownVTable>>,
) -> u32 {
    // SAFETY: COM passes the first field of a live repr(C) Object<P> with its matching vtable.
    let object = unsafe { &*this.as_ptr().cast::<Object<P>>() };
    add_ref(&object.refs)
}
unsafe extern "system" fn object_release<P: Profiler>(
    this: NonNull<NonNull<sys::IUnknownVTable>>,
) -> u32 {
    let pointer = this.as_ptr().cast::<Object<P>>();
    // SAFETY: the caller owns a reference to this live Object<P>; the counter is atomic.
    let previous = unsafe { (*pointer).refs.fetch_sub(1, Ordering::Release) };
    if previous == 1 {
        fence(Ordering::Acquire);
        // The hooks of compiled code find the object through a static.
        release_hooks(pointer.cast());
        guarded(|| {
            // SAFETY: the final Release uniquely reclaims the allocation created by Box::into_raw.
            unsafe {
                drop(Box::from_raw(pointer));
            }
            0
        });
        LIVE.fetch_sub(1, Ordering::Release);
    }
    previous - 1
}

#[repr(C)]
struct FactoryVtable {
    query: unsafe extern "system" fn(*mut c_void, *const sys::GUID, *mut *mut c_void) -> i32,
    add: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    create: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const sys::GUID,
        *mut *mut c_void,
    ) -> i32,
    lock: unsafe extern "system" fn(*mut c_void, i32) -> i32,
}
#[repr(C)]
struct Factory<P: Profiler> {
    vtable: *const FactoryVtable,
    refs: AtomicU32,
    _type: PhantomData<P>,
}
impl<P: Profiler> Factory<P> {
    const VTABLE: FactoryVtable = FactoryVtable {
        query: factory_query::<P>,
        add: factory_add::<P>,
        release: factory_release::<P>,
        create: factory_create::<P>,
        lock: factory_lock,
    };
}
unsafe extern "system" fn factory_query<P: Profiler>(
    this: *mut c_void,
    iid: *const sys::GUID,
    output: *mut *mut c_void,
) -> i32 {
    if output.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM callers supply writable output storage; null was rejected above.
    unsafe {
        *output = ptr::null_mut();
    }
    if iid.is_null() || this.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM callers supply a readable GUID; null was rejected above.
    if unsafe { *iid != IUNKNOWN && *iid != ICLASSFACTORY } {
        return E_NOINTERFACE;
    }
    // SAFETY: this is a live Factory<P>; the checked output receives one new COM reference.
    unsafe {
        factory_add::<P>(this);
        *output = this;
    }
    0
}
unsafe extern "system" fn factory_add<P: Profiler>(this: *mut c_void) -> u32 {
    // SAFETY: the factory vtable is called with its live repr(C) Factory<P> allocation.
    add_ref(unsafe { &(*this.cast::<Factory<P>>()).refs })
}
unsafe extern "system" fn factory_release<P: Profiler>(this: *mut c_void) -> u32 {
    // SAFETY: the caller owns a factory reference and the reference counter is atomic.
    let previous = unsafe {
        (*this.cast::<Factory<P>>())
            .refs
            .fetch_sub(1, Ordering::Release)
    };
    if previous == 1 {
        fence(Ordering::Acquire);
        // SAFETY: the final Release uniquely reclaims the factory created by Box::into_raw.
        unsafe {
            drop(Box::from_raw(this.cast::<Factory<P>>()));
        }
        LIVE.fetch_sub(1, Ordering::Release);
    }
    previous - 1
}
unsafe extern "system" fn factory_create<P: Profiler>(
    _this: *mut c_void,
    outer: *mut c_void,
    iid: *const sys::GUID,
    output: *mut *mut c_void,
) -> i32 {
    if output.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM callers supply writable output storage; null was rejected above.
    unsafe {
        *output = ptr::null_mut();
    }
    if iid.is_null() {
        return E_POINTER;
    }
    if !outer.is_null() {
        return CLASS_E_NOAGGREGATION;
    }
    guarded(|| {
        let object = Box::into_raw(Object::<P>::new());
        // SAFETY: newly allocated object has one initial reference and a complete vtable.
        let this = unsafe { NonNull::new_unchecked(object.cast()) };
        // SAFETY: the new object is live; iid and output retain the caller-provided COM validity.
        let hr = unsafe { object_query::<P>(this, iid, output) };
        // SAFETY: release the creation reference; successful QueryInterface has its own reference.
        unsafe {
            object_release::<P>(this);
        }
        hr
    })
}
unsafe extern "system" fn factory_lock(_this: *mut c_void, lock: i32) -> i32 {
    if lock != 0 {
        LOCKS.fetch_add(1, Ordering::Relaxed);
        0
    } else if LOCKS
        .try_update(Ordering::AcqRel, Ordering::Acquire, |value| {
            value.checked_sub(1)
        })
        .is_ok()
    {
        0
    } else {
        E_FAIL
    }
}
/// # Safety
/// Non-null arguments must point to valid native GUIDs and writable output storage.
pub unsafe fn get_class_object<P: Profiler>(
    expected: &sys::GUID,
    class: *const sys::GUID,
    iid: *const sys::GUID,
    output: *mut *mut c_void,
) -> i32 {
    if output.is_null() {
        return E_POINTER;
    }
    // SAFETY: DllGetClassObject requires writable output storage; null was rejected above.
    unsafe {
        *output = ptr::null_mut();
    }
    if class.is_null() || iid.is_null() {
        return E_POINTER;
    }
    // SAFETY: class was checked non-null and the caller supplies a readable CLSID.
    if unsafe { *class != *expected } {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    guarded(|| {
        let factory = Box::new(Factory::<P> {
            vtable: &Factory::<P>::VTABLE,
            refs: AtomicU32::new(1),
            _type: PhantomData,
        });
        LIVE.fetch_add(1, Ordering::Relaxed);
        let pointer = Box::into_raw(factory).cast();
        // SAFETY: the new factory is live; iid and output retain the caller-provided COM validity.
        let result = unsafe { factory_query::<P>(pointer, iid, output) };
        // SAFETY: release the creation reference; successful QueryInterface has its own reference.
        unsafe {
            factory_release::<P>(pointer);
        }
        result
    })
}
pub fn can_unload() -> i32 {
    if LIVE.load(Ordering::Acquire) == 0 && LOCKS.load(Ordering::Acquire) == 0 {
        0
    } else {
        1
    }
}
