// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

use super::*;
use crate::EventMask;
static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Empty;
impl Profiler for Empty {
    fn initialize(_: &ProfilerContext<'_>) -> Result<Self> {
        Ok(Self)
    }
}

/// An object in the state a successful `Initialize` leaves it in. A real `Initialize`
/// needs the CLR, so the integration suites cover `Profiler::initialize` itself.
fn initialized<P: Profiler>(user: P) -> Box<Object<P>> {
    let object = Object::<P>::new();
    assert!(object.user.set(user).is_ok());
    object.active.store(true, Ordering::Release);
    object
}

#[test]
fn factory_contract_and_panic_containment() {
    let _serial = TEST_LOCK.lock().unwrap();
    // SAFETY: test supplies valid native-style storage and balances every owned reference.
    unsafe {
        let clsid = parse_guid("B74E3B42-182D-4E43-89C0-37E954B81820");
        let unknown = parse_guid("11111111-2222-3333-4444-555555555555");
        let mut output = ptr::dangling_mut::<c_void>();
        assert_eq!(
            get_class_object::<Empty>(&clsid, ptr::null(), &ICLASSFACTORY, &mut output),
            E_POINTER
        );
        assert!(output.is_null());
        assert_eq!(
            get_class_object::<Empty>(&clsid, &unknown, &ICLASSFACTORY, &mut output),
            CLASS_E_CLASSNOTAVAILABLE
        );
        assert!(output.is_null());
        assert_eq!(
            get_class_object::<Empty>(&clsid, &clsid, &ICLASSFACTORY, &mut output),
            0
        );
        let factory = output;
        let table = &**factory.cast::<*const FactoryVtable>();
        assert_eq!(
            (table.create)(factory, ptr::dangling_mut(), &IUNKNOWN, &mut output),
            CLASS_E_NOAGGREGATION
        );
        assert!(output.is_null());
        assert_eq!(
            (table.create)(factory, ptr::null_mut(), &unknown, &mut output),
            E_NOINTERFACE
        );
        assert!(output.is_null());
        assert_eq!(
            (table.create)(
                factory,
                ptr::null_mut(),
                &sys::ICorProfilerCallback9::IID,
                &mut output
            ),
            0
        );
        let object = NonNull::new(output.cast()).unwrap();
        let mut identity = ptr::null_mut();
        assert_eq!(object_query::<Empty>(object, &IUNKNOWN, &mut identity), 0);
        assert_eq!(identity, output);
        assert_eq!(object_release::<Empty>(object), 1);
        assert_eq!(object_release::<Empty>(object), 0);
        assert_eq!((table.release)(factory), 0);
        assert_eq!(can_unload(), 0);
    }
    let object = initialized(Empty);
    assert_eq!(object.invoke(true, || panic!("callback failure")), E_FAIL);
    assert!(object.disabled.load(Ordering::Acquire));
    assert_eq!(
        object.invoke(false, || panic!("must not dispatch again")),
        0
    );
    // Balance manually because Object is normally destroyed by Release.
    drop(object);
    LIVE.fetch_sub(1, Ordering::Release);
}

static SHUTDOWNS: AtomicUsize = AtomicUsize::new(0);
struct Uninitialized;
impl Profiler for Uninitialized {
    fn initialize(_: &ProfilerContext<'_>) -> Result<Self> {
        Ok(Self)
    }
    fn shutdown(&self) -> Result {
        SHUTDOWNS.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}
#[test]
fn callbacks_and_shutdown_before_initialize_do_not_reach_the_profiler() {
    let _serial = TEST_LOCK.lock().unwrap();
    let object = Box::into_raw(Object::<Uninitialized>::new());
    let this = NonNull::new(object.cast()).unwrap();
    let unknown = NonNull::new(object.cast()).unwrap();
    // SAFETY: the test owns the only reference to this live object until the final release.
    unsafe {
        // The class factory creates the callback object without running profiler code.
        assert!((*object).user.get().is_none());
        assert_eq!(
            (Object::<Uninitialized>::ICORPROFILERCALLBACK.ThreadCreated)(this, 1),
            0
        );
        assert_eq!(
            (Object::<Uninitialized>::ICORPROFILERCALLBACK.Shutdown)(this),
            0
        );
        assert_eq!(SHUTDOWNS.load(Ordering::Relaxed), 0);
        // A callback that slips past the active check still finds no profiler to call.
        assert_eq!((*object).user().err(), Some(NOT_INITIALIZED));
        assert_eq!(object_release::<Uninitialized>(unknown), 0);
    }
    assert_eq!(can_unload(), 0);
}

#[derive(Default)]
struct Counting {
    calls: AtomicUsize,
    address: std::sync::atomic::AtomicPtr<Object<Counting>>,
}
impl Profiler for Counting {
    fn initialize(_: &ProfilerContext<'_>) -> Result<Self> {
        Ok(Self::default())
    }
    unsafe fn raw_thread_created(&self, thread_id: usize) -> Result {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if thread_id == 1 {
            let this = NonNull::new(self.address.load(Ordering::Relaxed).cast()).unwrap();
            // SAFETY: the test retains its COM reference throughout nested dispatch.
            unsafe {
                (Object::<Self>::ICORPROFILERCALLBACK.ThreadCreated)(this, 2);
            }
        }
        Ok(())
    }
}
#[test]
fn concurrent_reentrant_dispatch_and_reference_release() {
    let _serial = TEST_LOCK.lock().unwrap();
    let object = Box::into_raw(initialized(Counting::default()));
    // SAFETY: initial COM reference keeps the object valid through all worker joins.
    unsafe {
        (*object)
            .user()
            .unwrap()
            .address
            .store(object, Ordering::Relaxed);
        (Object::<Counting>::ICORPROFILERCALLBACK.ThreadCreated)(
            NonNull::new(object.cast()).unwrap(),
            1,
        );
    }
    let mut workers = Vec::new();
    let shared = std::sync::Arc::new(std::sync::atomic::AtomicPtr::new(object));
    for _ in 0..8 {
        let shared = std::sync::Arc::clone(&shared);
        // SAFETY: this extra reference belongs to the worker and is released by it.
        unsafe {
            object_add_ref::<Counting>(NonNull::new(object.cast()).unwrap());
        }
        workers.push(std::thread::spawn(move || {
            let pointer = shared.load(Ordering::Relaxed);
            for _ in 0..5000 {
                assert_eq!(
                    // SAFETY: this worker owns a native reference and Counting is Send + Sync.
                    unsafe {
                        (Object::<Counting>::ICORPROFILERCALLBACK.ThreadCreated)(
                            NonNull::new(pointer.cast()).unwrap(),
                            3,
                        )
                    },
                    0
                );
            }
            // SAFETY: this worker releases exactly the extra reference acquired before it was spawned.
            unsafe {
                object_release::<Counting>(NonNull::new(pointer.cast()).unwrap());
            }
        }));
    }
    for worker in workers {
        worker.join().unwrap();
    }
    // SAFETY: workers have joined and the test still owns the original reference.
    unsafe {
        assert_eq!(
            (*object).user().unwrap().calls.load(Ordering::Relaxed),
            40_002
        );
        assert_eq!(
            object_release::<Counting>(NonNull::new(object.cast()).unwrap()),
            0
        );
    }
    assert_eq!(can_unload(), 0);
}

struct PanickingDrop;
impl Profiler for PanickingDrop {
    fn initialize(_: &ProfilerContext<'_>) -> Result<Self> {
        Ok(Self)
    }
}
impl Drop for PanickingDrop {
    fn drop(&mut self) {
        panic!("destructor failure");
    }
}
#[test]
fn destructor_panic_does_not_escape_release() {
    let _serial = TEST_LOCK.lock().unwrap();
    let object = Box::into_raw(initialized(PanickingDrop));
    assert_eq!(
        // SAFETY: release consumes the sole reference created for this test object.
        unsafe { object_release::<PanickingDrop>(NonNull::new(object.cast()).unwrap()) },
        0
    );
    assert_eq!(can_unload(), 0);
}

#[derive(Default)]
struct HandleEvents {
    created: AtomicUsize,
    destroyed: AtomicUsize,
}
impl Profiler for HandleEvents {
    fn initialize(_: &ProfilerContext<'_>) -> Result<Self> {
        Ok(Self::default())
    }
    unsafe fn raw_handle_created(&self, _: usize, _: usize) -> Result {
        self.created.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    unsafe fn raw_handle_destroyed(&self, _: usize) -> Result {
        self.destroyed.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}
#[test]
fn a_profiler_is_not_told_about_the_handles_that_the_sdk_makes_for_it() {
    let _serial = TEST_LOCK.lock().unwrap();
    let object = Box::into_raw(initialized(HandleEvents::default()));
    let this = NonNull::new(object.cast()).unwrap();
    let table = &Object::<HandleEvents>::ICORPROFILERCALLBACK2;
    let counts = || {
        // SAFETY: the test owns the reference that keeps the object alive.
        let user = unsafe { (*object).user().unwrap() };
        (
            user.created.load(Ordering::Relaxed),
            user.destroyed.load(Ordering::Relaxed),
        )
    };
    // SAFETY: the object is live, and the callbacks only count.
    unsafe {
        // A handle of the application, or of the runtime, is reported.
        assert_eq!((table.HandleCreated)(this, 0x10, 0x20), 0);
        assert_eq!((table.HandleDestroyed)(this, 0x10), 0);
        assert_eq!(counts(), (1, 1));
        // The runtime reports a handle of the SDK from inside the call that makes or
        // destroys it. The callback succeeds and the profiler is not called.
        crate::runtime::as_inside_operation(|| {
            assert_eq!((table.HandleCreated)(this, 0x30, 0x40), 0);
            assert_eq!((table.HandleDestroyed)(this, 0x30), 0);
        });
        assert_eq!(counts(), (1, 1));
        // Another thread is not inside that call.
        crate::runtime::as_inside_operation(|| {
            let object = std::sync::atomic::AtomicPtr::new(object);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    let this = NonNull::new(object.load(Ordering::Relaxed).cast()).unwrap();
                    assert_eq!((table.HandleCreated)(this, 0x50, 0x60), 0);
                });
            });
        });
        assert_eq!(counts(), (2, 1));
        assert_eq!((table.HandleDestroyed)(this, 0x50), 0);
        assert_eq!(counts(), (2, 2));
        assert_eq!(object_release::<HandleEvents>(this.cast()), 0);
    }
    assert_eq!(can_unload(), 0);
}

/// An event as the profiler received it, with what its context said.
#[derive(Debug, PartialEq)]
struct Delivered {
    context: EventPipeProviderId,
    provider: EventPipeProviderId,
    event_id: u32,
    event_version: u32,
    metadata: Vec<u8>,
    data: Vec<u8>,
    activity_id: Option<sys::GUID>,
    related_activity_id: Option<sys::GUID>,
    thread: crate::ThreadId,
    stack: Vec<usize>,
    /// The first value of the payload and the name in the description, as the readers
    /// of the event give them.
    read: (Result<u32>, Result<String>),
}
#[derive(Default)]
struct EventPipeReports {
    created: std::sync::Mutex<Vec<(EventPipeProviderId, EventPipeProviderId)>>,
    delivered: std::sync::Mutex<Vec<Delivered>>,
}
impl Profiler for EventPipeReports {
    fn initialize(_: &ProfilerContext<'_>) -> Result<Self> {
        Ok(Self::default())
    }
    fn event_pipe_provider_created(
        &self,
        context: &EventPipeContext<'_>,
        event: crate::EventPipeProviderCreated,
    ) -> Result {
        assert!(!crate::runtime::inside_operation());
        self.created
            .lock()
            .unwrap()
            .push((context.provider(), event.provider));
        Ok(())
    }
    fn event_pipe_event_delivered(
        &self,
        context: &EventPipeContext<'_>,
        event: crate::EventPipeEventDelivered<'_>,
    ) -> Result {
        assert!(!crate::runtime::inside_operation());
        let mut description = event.description();
        let name = description.u32().and_then(|_| description.string());
        self.delivered.lock().unwrap().push(Delivered {
            context: context.provider(),
            provider: event.provider,
            event_id: event.event_id,
            event_version: event.event_version,
            metadata: event.metadata.to_vec(),
            data: event.data.to_vec(),
            activity_id: event.activity_id,
            related_activity_id: event.related_activity_id,
            thread: event.thread,
            stack: event.stack.frames().to_vec(),
            read: (event.payload().u32(), name),
        });
        Ok(())
    }
}

/// A profiling interface that no test calls, for the runtime of a callback context.
fn uncalled_fake() -> Box<crate::runtime::fake::Object> {
    use crate::runtime::fake;
    static TABLE: OnceLock<Box<fake::Table>> = OnceLock::new();
    // SAFETY: no function is written to the table.
    let table = TABLE.get_or_init(|| unsafe { fake::table(|_| {}) });
    Box::new(fake::Object::new(table))
}

/// An object that `Initialize` has given a profiler and a runtime that refers to `fake`.
///
/// The fake stays where the test has it. The runtime holds pointers to it, and moving
/// the box that owns it would end what those pointers may do.
fn event_pipe_object(fake: &crate::runtime::fake::Object) -> *mut Object<EventPipeReports> {
    // SAFETY: the object is its own fake, and the test keeps it until it has released
    // the object that holds the runtime.
    let runtime = unsafe { crate::runtime::fake::Object::runtime(fake, true) };
    let object = initialized(EventPipeReports::default());
    assert!(object.runtime.set(runtime).is_ok());
    Box::into_raw(object)
}

#[test]
fn an_event_reaches_the_profiler_as_the_runtime_delivers_it() {
    let _serial = TEST_LOCK.lock().unwrap();
    let fake = uncalled_fake();
    let object = event_pipe_object(&fake);
    let this = NonNull::new(object.cast()).unwrap();
    let table = &Object::<EventPipeReports>::ICORPROFILERCALLBACK10;
    let activity = parse_guid("176FBED1-A55C-4796-98CA-A9DA0EF883E7");
    let related = parse_guid("B74E3B42-182D-4E43-89C0-37E954B81820");
    // The number of the event and its name, as a description starts.
    let metadata = [3, 0, 0, 0, b'H', 0, b'i', 0, 0, 0];
    let data = [7, 0, 0, 0, 9];
    let mut stack = [0x1000_usize, 0x2000, 0x3000];
    // SAFETY: the object is live, and every buffer holds what its count says.
    unsafe {
        let delivered = (table.EventPipeEventDelivered)(
            this,
            0x10,
            3,
            2,
            metadata.len() as u32,
            metadata.as_ptr(),
            data.len() as u32,
            data.as_ptr(),
            &activity,
            &related,
            0x77,
            // The runtime gives the size of the stack in bytes, and not the number of
            // frames that the interface asks for.
            size_of_val(&stack) as u32,
            stack.as_mut_ptr(),
        );
        assert_eq!(delivered, 0);
        // A size that is not a whole number of frames is refused, and the profiler
        // is not called.
        let delivered = (table.EventPipeEventDelivered)(
            this,
            0x10,
            3,
            2,
            0,
            ptr::null(),
            0,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            0x77,
            size_of_val(&stack) as u32 - 1,
            stack.as_mut_ptr(),
        );
        assert_eq!(delivered, E_FAIL);
        // An event without a description, values, activities, a thread or a stack. The
        // runtime gives no buffer where it gives no count.
        let delivered = (table.EventPipeEventDelivered)(
            this,
            0x20,
            1,
            0,
            0,
            ptr::null(),
            0,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            0,
            0,
            ptr::null_mut(),
        );
        assert_eq!(delivered, 0);
        // A count without a buffer is not read, and the profiler is not called.
        let invalid = Error::InvalidNativeData("").hresult();
        for (metadata_length, data_length, frames) in [(1, 0, 0), (0, 1, 0), (0, 0, 1)] {
            let delivered = (table.EventPipeEventDelivered)(
                this,
                0x30,
                1,
                0,
                metadata_length,
                ptr::null(),
                data_length,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                0,
                frames,
                ptr::null_mut(),
            );
            assert_eq!(delivered, invalid);
        }
        assert_eq!((table.EventPipeProviderCreated)(this, 0x40), 0);

        let user = (*object).user().unwrap();
        let id = EventPipeProviderId::from_raw;
        assert_eq!(
            *user.delivered.lock().unwrap(),
            [
                Delivered {
                    context: id(0x10),
                    provider: id(0x10),
                    event_id: 3,
                    event_version: 2,
                    metadata: metadata.to_vec(),
                    data: data.to_vec(),
                    activity_id: Some(activity),
                    related_activity_id: Some(related),
                    thread: crate::ThreadId::from_raw(0x77),
                    stack: stack.to_vec(),
                    read: (Ok(7), Ok("Hi".into())),
                },
                Delivered {
                    context: id(0x20),
                    provider: id(0x20),
                    event_id: 1,
                    event_version: 0,
                    metadata: vec![],
                    data: vec![],
                    activity_id: None,
                    related_activity_id: None,
                    thread: crate::ThreadId::from_raw(0),
                    stack: vec![],
                    read: (
                        Err(Error::InvalidNativeData(
                            "an EventPipe payload ends inside a value"
                        )),
                        Err(Error::InvalidNativeData(
                            "an EventPipe payload ends inside a value"
                        )),
                    ),
                },
            ]
        );
        assert_eq!(*user.created.lock().unwrap(), [(id(0x40), id(0x40))]);
        assert_eq!(object_release::<EventPipeReports>(this.cast()), 0);
    }
    assert_eq!(can_unload(), 0);
}

#[test]
fn a_profiler_is_not_told_about_the_providers_and_events_that_the_sdk_makes_for_it() {
    let _serial = TEST_LOCK.lock().unwrap();
    let fake = uncalled_fake();
    let object = event_pipe_object(&fake);
    let this = NonNull::new(object.cast()).unwrap();
    let table = &Object::<EventPipeReports>::ICORPROFILERCALLBACK10;
    let counts = || {
        // SAFETY: the test owns the reference that keeps the object alive.
        let user = unsafe { (*object).user().unwrap() };
        (
            user.created.lock().unwrap().len(),
            user.delivered.lock().unwrap().len(),
        )
    };
    // SAFETY: the object is live, and the callbacks only record.
    let report = |this| unsafe {
        assert_eq!((table.EventPipeProviderCreated)(this, 0x10), 0);
        let (none, id) = (ptr::null(), ptr::null());
        let delivered = (table.EventPipeEventDelivered)(
            this,
            0x10,
            1,
            0,
            0,
            none,
            0,
            none,
            id,
            id,
            0,
            0,
            ptr::null_mut(),
        );
        assert_eq!(delivered, 0);
    };
    // A provider of the application, and an event of it, are reported.
    report(this);
    assert_eq!(counts(), (1, 1));
    // The runtime reports a provider of the SDK from inside the call that creates it,
    // and delivers an event of the SDK from inside the call that writes it. The
    // callbacks succeed and the profiler is not called.
    crate::runtime::as_inside_operation(|| report(this));
    assert_eq!(counts(), (1, 1));
    // Another thread is not inside that call.
    crate::runtime::as_inside_operation(|| {
        let object = std::sync::atomic::AtomicPtr::new(object);
        std::thread::scope(|scope| {
            scope.spawn(|| report(NonNull::new(object.load(Ordering::Relaxed).cast()).unwrap()));
        });
    });
    assert_eq!(counts(), (2, 2));
    // SAFETY: the reference that the test owns is the last one.
    unsafe {
        assert_eq!(object_release::<EventPipeReports>(this.cast()), 0);
    }
    assert_eq!(can_unload(), 0);
}

/// A profiling interface that answers what an initialization asks of the runtime, and
/// keeps the event masks that it is given.
#[repr(C)]
struct Loading {
    object: crate::runtime::fake::Object,
    masks: std::sync::Mutex<Vec<(u32, u32)>>,
    /// The waits of the requests to detach, which the fake accepts.
    detaches: std::sync::Mutex<Vec<u32>>,
    /// The hooks and the function mapper that it was given last.
    hooks: std::sync::Mutex<Option<Hooks>>,
    fast_hooks: std::sync::Mutex<Option<FastHooks>>,
    mapper: std::sync::Mutex<Option<sys::FunctionIDMapper2>>,
    /// What the mapper is to be called with: a pointer, so that it stays one.
    mapper_data: std::sync::atomic::AtomicPtr<c_void>,
    /// What it answers the next requests to set hooks with, the last one first,
    /// before it accepts every request. Zero accepts one.
    refusals: std::sync::Mutex<Vec<i32>>,
}

type Hooks = (
    Option<sys::FunctionEnter3WithInfo>,
    Option<sys::FunctionLeave3WithInfo>,
    Option<sys::FunctionTailcall3WithInfo>,
);

type FastHooks = (
    Option<sys::FunctionEnter3>,
    Option<sys::FunctionLeave3>,
    Option<sys::FunctionTailcall3>,
);

unsafe extern "system" fn get_event_mask(
    this: NonNull<NonNull<sys::ICorProfilerInfoVTable>>,
    events: *mut u32,
) -> i32 {
    // SAFETY: the test keeps the fake alive while a reference to it exists, and the
    // SDK supplies writable storage.
    unsafe {
        let fake: &Loading = crate::runtime::fake::fake(this);
        *events = fake.masks.lock().unwrap().last().map_or(0, |mask| mask.0);
    }
    0
}

/// The fake knows of no function.
unsafe extern "system" fn get_function_info(
    _: NonNull<NonNull<sys::ICorProfilerInfoVTable>>,
    _: usize,
    _: *mut usize,
    _: *mut usize,
    _: *mut u32,
) -> i32 {
    E_FAIL
}

unsafe extern "system" fn set_hooks(
    this: NonNull<NonNull<sys::ICorProfilerInfo3VTable>>,
    enter: Option<sys::FunctionEnter3WithInfo>,
    leave: Option<sys::FunctionLeave3WithInfo>,
    tail_call: Option<sys::FunctionTailcall3WithInfo>,
) -> i32 {
    // SAFETY: the test keeps the fake alive while a reference to it exists.
    let fake: &Loading = unsafe { crate::runtime::fake::fake(this) };
    if let Some(refusal) = fake.refusals.lock().unwrap().pop()
        && refusal != 0
    {
        return refusal;
    }
    *fake.hooks.lock().unwrap() = Some((enter, leave, tail_call));
    0
}

unsafe extern "system" fn set_fast_hooks(
    this: NonNull<NonNull<sys::ICorProfilerInfo3VTable>>,
    enter: Option<sys::FunctionEnter3>,
    leave: Option<sys::FunctionLeave3>,
    tail_call: Option<sys::FunctionTailcall3>,
) -> i32 {
    // SAFETY: the test keeps the fake alive while a reference to it exists.
    let fake: &Loading = unsafe { crate::runtime::fake::fake(this) };
    if let Some(refusal) = fake.refusals.lock().unwrap().pop()
        && refusal != 0
    {
        return refusal;
    }
    *fake.fast_hooks.lock().unwrap() = Some((enter, leave, tail_call));
    0
}

unsafe extern "system" fn set_mapper(
    this: NonNull<NonNull<sys::ICorProfilerInfo3VTable>>,
    mapper: Option<sys::FunctionIDMapper2>,
    data: *const c_void,
) -> i32 {
    // SAFETY: the test keeps the fake alive while a reference to it exists.
    let fake: &Loading = unsafe { crate::runtime::fake::fake(this) };
    *fake.mapper.lock().unwrap() = mapper;
    fake.mapper_data.store(data.cast_mut(), Ordering::Release);
    0
}

#[allow(
    clippy::too_many_arguments,
    reason = "the arguments are those of the native function"
)]
unsafe extern "system" fn runtime_information(
    _: NonNull<NonNull<sys::ICorProfilerInfo3VTable>>,
    instance: *mut u16,
    kind: *mut sys::COR_PRF_RUNTIME_TYPE,
    major: *mut u16,
    minor: *mut u16,
    build: *mut u16,
    revision: *mut u16,
    capacity: u32,
    length: *mut u32,
    version: *mut u16,
) -> i32 {
    let text: Vec<u16> = "11.0.1\0".encode_utf16().collect();
    assert!(text.len() <= capacity as usize);
    // SAFETY: the SDK supplies writable storage for each value and a buffer of
    // `capacity` units.
    unsafe {
        *instance = 1;
        *kind = sys::COR_PRF_RUNTIME_TYPE::COR_PRF_CORE_CLR;
        (*major, *minor, *build, *revision) = (11, 0, 1, 0);
        *length = text.len() as u32;
        ptr::copy_nonoverlapping(text.as_ptr(), version, text.len());
    }
    0
}

unsafe extern "system" fn set_event_mask(
    this: NonNull<NonNull<sys::ICorProfilerInfo5VTable>>,
    low: u32,
    high: u32,
) -> i32 {
    // SAFETY: the test keeps the fake alive while a reference to it exists.
    let fake: &Loading = unsafe { crate::runtime::fake::fake(this) };
    fake.masks.lock().unwrap().push((low, high));
    0
}

unsafe extern "system" fn request_detach(
    this: NonNull<NonNull<sys::ICorProfilerInfo3VTable>>,
    milliseconds: u32,
) -> i32 {
    // SAFETY: the test keeps the fake alive while a reference to it exists.
    let fake: &Loading = unsafe { crate::runtime::fake::fake(this) };
    fake.detaches.lock().unwrap().push(milliseconds);
    0
}

impl Loading {
    fn new() -> Box<Self> {
        use crate::runtime::fake;
        static TABLE: OnceLock<Box<fake::Table>> = OnceLock::new();
        // SAFETY: each function has the signature of the slot that it is written to;
        // the table of a newer interface starts with the table of each older one.
        let table = TABLE.get_or_init(|| unsafe {
            fake::table(|table| {
                let first = table.cast::<sys::ICorProfilerInfoVTable>();
                (&raw mut (*first).GetEventMask).write(get_event_mask);
                (&raw mut (*first).GetFunctionInfo).write(get_function_info);
                let third = table.cast::<sys::ICorProfilerInfo3VTable>();
                (&raw mut (*third).GetRuntimeInformation).write(runtime_information);
                (&raw mut (*third).RequestProfilerDetach).write(request_detach);
                (&raw mut (*third).SetEnterLeaveFunctionHooks3WithInfo).write(set_hooks);
                (&raw mut (*third).SetEnterLeaveFunctionHooks3).write(set_fast_hooks);
                (&raw mut (*third).SetFunctionIDMapper2).write(set_mapper);
                let fifth = table.cast::<sys::ICorProfilerInfo5VTable>();
                (&raw mut (*fifth).SetEventMask2).write(set_event_mask);
            })
        });
        Box::new(Self {
            object: fake::Object::new(table),
            masks: std::sync::Mutex::default(),
            detaches: std::sync::Mutex::default(),
            hooks: std::sync::Mutex::default(),
            fast_hooks: std::sync::Mutex::default(),
            mapper: std::sync::Mutex::default(),
            mapper_data: std::sync::atomic::AtomicPtr::default(),
            refusals: std::sync::Mutex::default(),
        })
    }

    /// The fake as the interface that the runtime lends to an initialization.
    fn unknown(&self) -> NonNull<NonNull<sys::IUnknownVTable>> {
        NonNull::from(self).cast()
    }

    fn masks(&self) -> Vec<(u32, u32)> {
        self.masks.lock().unwrap().clone()
    }
}

/// A profiler that attaches, and keeps what it was given.
struct Attaching {
    attached: bool,
    data: Vec<u8>,
    completed: AtomicU32,
}
const ATTACH_MASK: EventMask = EventMask::EXCEPTIONS.union(EventMask::EVENT_PIPE);
impl Profiler for Attaching {
    fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
        assert!(!context.is_attached());
        // At startup every flag can be asked for.
        context.set_event_mask(EventMask::OBJECT_ALLOCATED | EventMask::ENABLE_OBJECT_ALLOCATED)?;
        Ok(Self {
            attached: false,
            data: Vec::new(),
            completed: AtomicU32::new(0),
        })
    }
    fn initialize_for_attach(context: &ProfilerContext<'_>, data: &[u8]) -> Result<Self> {
        assert!(context.is_attached());
        assert_eq!(context.runtime_info().version, "11.0.1");
        // A flag that cannot be turned on in a running process does not reach the runtime.
        assert_eq!(
            context.set_event_mask(ATTACH_MASK | EventMask::OBJECT_ALLOCATED),
            Err(Error::InvalidInput(
                "the event mask has flags that an attached profiler cannot ask for"
            ))
        );
        context.set_event_mask(ATTACH_MASK)?;
        if data == b"no" {
            return Err(Error::InvalidInput("the request says no"));
        }
        Ok(Self {
            attached: true,
            data: data.to_vec(),
            completed: AtomicU32::new(0),
        })
    }
    fn attach_complete(&self) -> Result {
        self.completed.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

#[test]
fn a_profiler_that_was_not_written_for_attach_refuses_it() {
    let _serial = TEST_LOCK.lock().unwrap();
    let fake = Loading::new();
    let object = Box::into_raw(Object::<Empty>::new());
    let this = NonNull::new(object.cast()).unwrap();
    let table = &Object::<Empty>::ICORPROFILERCALLBACK3;
    // SAFETY: the object and the fake are live, and the buffer holds what its count says.
    unsafe {
        let data = [1_u8, 2, 3];
        assert_eq!(
            (table.InitializeForAttach)(this, fake.unknown(), data.as_ptr().cast(), 3),
            NOT_ATTACHABLE
        );
        // No profiler was made, and nothing is called on what is not there.
        assert!((*object).user.get().is_none());
        assert_eq!((table.ProfilerAttachComplete)(this), 0);
        assert_eq!(object_release::<Empty>(this.cast()), 0);
    }
    assert!(fake.masks().is_empty());
    assert_eq!(fake.object.references(), 0);
    assert_eq!(can_unload(), 0);
}

#[test]
fn an_attached_profiler_gets_the_data_of_the_request_and_the_events_that_attach_allows() {
    let _serial = TEST_LOCK.lock().unwrap();
    let table = &Object::<Attaching>::ICORPROFILERCALLBACK3;
    let allowed = (ATTACH_MASK.low().bits(), ATTACH_MASK.high().bits());

    // SAFETY: each object and fake is live until its release, and each buffer holds
    // what its count says.
    unsafe {
        // The data of the request reaches the profiler, and an empty request is empty
        // whatever its pointer is.
        for (data, length) in [(b"abc".as_ptr(), 3), (ptr::null(), 0), (b"x".as_ptr(), 0)] {
            let fake = Loading::new();
            let object = Box::into_raw(Object::<Attaching>::new());
            let this = NonNull::new(object.cast()).unwrap();
            assert_eq!(
                (table.InitializeForAttach)(this, fake.unknown(), data.cast(), length),
                0
            );
            let user = (*object).user.get().unwrap();
            assert!(user.attached);
            assert_eq!(user.data, &b"abc"[..length as usize]);
            assert_eq!(fake.masks(), [allowed]);

            // The runtime says when the callbacks are on, once.
            assert_eq!(user.completed.load(Ordering::Relaxed), 0);
            assert_eq!((table.ProfilerAttachComplete)(this), 0);
            assert_eq!(user.completed.load(Ordering::Relaxed), 1);
            assert_eq!(object_release::<Attaching>(this.cast()), 0);
            assert_eq!(fake.object.references(), 0);
        }

        // A request that the profiler refuses, and one whose data is not there, make
        // no profiler; the first fails with the error of the profiler.
        for (data, length) in [(b"no".as_ptr(), 2), (ptr::null(), 2)] {
            let fake = Loading::new();
            let object = Box::into_raw(Object::<Attaching>::new());
            let this = NonNull::new(object.cast()).unwrap();
            assert_eq!(
                (table.InitializeForAttach)(this, fake.unknown(), data.cast(), length),
                E_FAIL
            );
            assert!((*object).user.get().is_none());
            assert_eq!((table.ProfilerAttachComplete)(this), 0);
            assert_eq!(object_release::<Attaching>(this.cast()), 0);
            assert_eq!(fake.object.references(), 0);
        }

        // The same profiler at startup is not attached and may ask for every event.
        let fake = Loading::new();
        let object = Box::into_raw(Object::<Attaching>::new());
        let this: NonNull<NonNull<sys::ICorProfilerCallbackVTable>> =
            NonNull::new(object.cast()).unwrap();
        assert_eq!(
            (Object::<Attaching>::ICORPROFILERCALLBACK.Initialize)(this, fake.unknown()),
            0
        );
        assert!(!(*object).user.get().unwrap().attached);
        let startup = EventMask::OBJECT_ALLOCATED | EventMask::ENABLE_OBJECT_ALLOCATED;
        assert_eq!(
            fake.masks(),
            [(startup.low().bits(), startup.high().bits())]
        );
        assert_eq!(object_release::<Attaching>(this.cast()), 0);
        assert_eq!(fake.object.references(), 0);
    }
    assert_eq!(can_unload(), 0);
}

/// A profiler that asks to be detached when it is told of its second thread.
struct Detaching {
    detach: crate::DetachRequester,
    threads: AtomicU32,
    detached: AtomicU32,
}
static DETACHING_SHUTDOWNS: AtomicUsize = AtomicUsize::new(0);
static DETACHING_DROPS: AtomicUsize = AtomicUsize::new(0);
const DETACH_WAIT: std::time::Duration = std::time::Duration::from_millis(500);
impl Drop for Detaching {
    fn drop(&mut self) {
        DETACHING_DROPS.fetch_add(1, Ordering::Relaxed);
    }
}
impl Profiler for Detaching {
    fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
        context.set_event_mask(EventMask::THREADS)?;
        Ok(Self {
            detach: context.detach_requester(),
            threads: AtomicU32::new(0),
            detached: AtomicU32::new(0),
        })
    }
    unsafe fn raw_thread_created(&self, thread_id: usize) -> Result {
        self.threads.fetch_add(1, Ordering::Relaxed);
        if thread_id == 2 {
            // SAFETY: nothing is unloaded in a test.
            unsafe { self.detach.request_detach(DETACH_WAIT) }?;
        }
        Ok(())
    }
    fn detach_succeeded(&self) -> Result {
        self.detached.fetch_add(1, Ordering::Relaxed);
        // SAFETY: nothing is unloaded in a test.
        let late = unsafe { self.detach.request_detach(DETACH_WAIT) };
        assert_eq!(late, Err(Error::Shutdown));
        Ok(())
    }
    fn shutdown(&self) -> Result {
        DETACHING_SHUTDOWNS.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

#[test]
fn a_detached_profiler_is_told_once_and_then_neither_called_nor_shut_down() {
    let _serial = TEST_LOCK.lock().unwrap();
    let fake = Loading::new();
    let object = Box::into_raw(Object::<Detaching>::new());
    let this: NonNull<NonNull<sys::ICorProfilerCallbackVTable>> =
        NonNull::new(object.cast()).unwrap();
    let first = &Object::<Detaching>::ICORPROFILERCALLBACK;
    let third = &Object::<Detaching>::ICORPROFILERCALLBACK3;
    let counts = |object: *mut Object<Detaching>| {
        // SAFETY: the test holds the reference that keeps the object alive.
        let user = unsafe { (*object).user.get().unwrap() };
        (
            user.threads.load(Ordering::Relaxed),
            user.detached.load(Ordering::Relaxed),
        )
    };
    // SAFETY: the object and the fake are live until the release at the end.
    unsafe {
        assert_eq!((first.Initialize)(this, fake.unknown()), 0);
        assert_eq!((first.ThreadCreated)(this, 1), 0);
        assert!(fake.detaches.lock().unwrap().is_empty());

        // The runtime accepts the request that the second thread makes. The SDK
        // then refuses its own operations, and still passes on the callbacks that
        // the runtime had under way.
        assert_eq!((first.ThreadCreated)(this, 2), 0);
        assert_eq!(*fake.detaches.lock().unwrap(), [500]);
        assert!(matches!(
            (*object).runtime().unwrap().operations_closed(),
            Err(Error::Shutdown)
        ));
        assert_eq!((first.ThreadCreated)(this, 3), 0);
        assert_eq!(counts(object), (3, 0));

        // The runtime says that the profiler is detached, which is the last callback.
        assert_eq!((third.ProfilerDetachSucceeded)(this.cast()), 0);
        assert_eq!(counts(object), (3, 1));
        assert_eq!((first.ThreadCreated)(this, 4), 0);
        assert_eq!((third.ProfilerDetachSucceeded)(this.cast()), 0);
        assert_eq!((first.Shutdown)(this), 0);
        assert_eq!(counts(object), (3, 1));
        assert_eq!(DETACHING_SHUTDOWNS.load(Ordering::Relaxed), 0);
        assert_eq!(*fake.detaches.lock().unwrap(), [500]);

        // The runtime releases the object, which drops the profiler and what it kept.
        assert_eq!(DETACHING_DROPS.load(Ordering::Relaxed), 0);
        assert_eq!(object_release::<Detaching>(this.cast()), 0);
        assert_eq!(DETACHING_DROPS.load(Ordering::Relaxed), 1);
    }
    assert_eq!(fake.object.references(), 0);
    assert_eq!(can_unload(), 0);
}

const HOOK_MASK: EventMask = EventMask::ENTERLEAVE.union(EventMask::ENABLE_FRAME_INFO);

/// What the last initialization of [`Hooking`] was told when it set its hooks.
static HOOKS_SET: std::sync::Mutex<Option<Result>> = std::sync::Mutex::new(None);

/// A profiler with enter and tail-call hooks, which keeps what its hooks are given.
#[derive(Default)]
struct Hooking {
    entered: std::sync::Mutex<Vec<usize>>,
    left: AtomicU32,
    tail_calls: std::sync::Mutex<Vec<usize>>,
    mapped: std::sync::Mutex<Vec<usize>>,
}
impl Profiler for Hooking {
    fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
        // The hooks need their flags first, and at least one hook.
        let early = context.set_enter_leave_hooks(EnterLeaveHooks::all());
        assert!(matches!(early, Err(Error::InvalidInput(_))), "{early:?}");
        context.set_event_mask(EventMask::ENTERLEAVE)?;
        let slow_path = context.set_enter_leave_hooks(EnterLeaveHooks::all());
        assert!(
            matches!(slow_path, Err(Error::InvalidInput(_))),
            "{slow_path:?}"
        );
        context.set_event_mask(HOOK_MASK)?;
        let none = context.set_enter_leave_hooks(EnterLeaveHooks::empty());
        assert!(matches!(none, Err(Error::InvalidInput(_))), "{none:?}");
        let set =
            context.set_enter_leave_hooks(EnterLeaveHooks::ENTER | EnterLeaveHooks::TAIL_CALL);
        *HOOKS_SET.lock().unwrap() = Some(set);
        set?;
        Ok(Self::default())
    }
    fn initialize_for_attach(context: &ProfilerContext<'_>, _: &[u8]) -> Result<Self> {
        let attached = context.set_enter_leave_hooks(EnterLeaveHooks::all());
        assert!(
            matches!(attached, Err(Error::InvalidState(_))),
            "{attached:?}"
        );
        Ok(Self::default())
    }
    fn map_function(
        &self,
        context: &FunctionContext<'_>,
        function: FunctionId,
    ) -> Result<FunctionMapping> {
        self.mapped.lock().unwrap().push(function.as_raw());
        assert!(format!("{context:?}").starts_with("FunctionContext { function: "));
        assert_eq!(context.runtime_info().major, 11);
        match function.as_raw() {
            7 => Ok(FunctionMapping::Skip),
            8 => Ok(FunctionMapping::HookAs(80.try_into().unwrap())),
            // The fake has no metadata for the function.
            9 => context.method().map(|_| FunctionMapping::Hook),
            10 => panic!("intentional test panic"),
            _ => Ok(FunctionMapping::Hook),
        }
    }
    fn function_enter(&self, id: usize) {
        self.entered.lock().unwrap().push(id);
        assert_ne!(id, 13, "intentional test panic");
    }
    fn function_leave(&self, _: usize) {
        self.left.fetch_add(1, Ordering::Relaxed);
    }
    fn function_tail_call(&self, id: usize) {
        self.tail_calls.lock().unwrap().push(id);
    }
}

#[test]
fn compiled_code_reaches_the_profiler_through_the_hooks_that_it_set() {
    let _serial = TEST_LOCK.lock().unwrap();
    let fake = Loading::new();
    let object = Box::into_raw(Object::<Hooking>::new());
    let this: NonNull<NonNull<sys::ICorProfilerCallbackVTable>> =
        NonNull::new(object.cast()).unwrap();
    let first = &Object::<Hooking>::ICORPROFILERCALLBACK;
    let id = |value: usize| sys::FunctionIDOrClientID { clientID: value };
    // SAFETY: the object and the fake are live until the releases at the end, and the
    // functions that the fake was given are those of the dispatch.
    unsafe {
        assert_eq!((first.Initialize)(this, fake.unknown()), 0);
        assert_eq!(*HOOKS_SET.lock().unwrap(), Some(Ok(())));
        // The runtime was given the hooks that the profiler selected, and the
        // callback object with the mapper.
        let (enter, leave, tail_call) = fake.hooks.lock().unwrap().unwrap();
        let (enter, tail_call) = (enter.unwrap(), tail_call.unwrap());
        assert!(leave.is_none());
        let mapper = fake.mapper.lock().unwrap().unwrap();
        let data = fake.mapper_data.load(Ordering::Acquire).cast_const();
        assert_eq!(data, object.cast_const().cast());
        assert_eq!(HOOKED.load(Ordering::Acquire), object.cast());
        let user = (*object).user.get().unwrap();

        // The mapper answers for each function that the runtime compiles: whether it
        // calls the hooks, and with what. An error and a panic leave it alone.
        let map = |function: usize| {
            let mut hook = -1;
            let value = mapper(function, data, &mut hook);
            (value, hook)
        };
        assert_eq!(map(5), (5, 1));
        assert_eq!(map(7), (7, 0));
        assert_eq!(map(8), (80, 1));
        assert_eq!(map(9), (9, 0));
        assert_eq!(mapper(8, data, ptr::null_mut()), 80);
        assert_eq!(*user.mapped.lock().unwrap(), [5, 7, 8, 9, 8]);

        // The compiled code calls the hooks with those values.
        enter(id(5), 0);
        enter(id(80), 0);
        tail_call(id(80), 0);
        function_leave::<Hooking>(id(5), 0);
        assert_eq!(*user.entered.lock().unwrap(), [5, 80]);
        assert_eq!(*user.tail_calls.lock().unwrap(), [80]);
        assert_eq!(user.left.load(Ordering::Relaxed), 1);

        // Another object of the library cannot take the hooks over, and an attached
        // profiler cannot set any.
        let other = Box::into_raw(Object::<Hooking>::new());
        let that: NonNull<NonNull<sys::ICorProfilerCallbackVTable>> =
            NonNull::new(other.cast()).unwrap();
        fake.masks.lock().unwrap().clear();
        assert_eq!(
            (first.Initialize)(that, fake.unknown()),
            Error::InvalidState("").hresult()
        );
        assert!((*other).user.get().is_none());
        assert!(matches!(
            *HOOKS_SET.lock().unwrap(),
            Some(Err(Error::InvalidState(_)))
        ));
        assert_eq!(object_release::<Hooking>(that.cast()), 0);
        assert_eq!(HOOKED.load(Ordering::Acquire), object.cast());
        let attached = Box::into_raw(Object::<Hooking>::new());
        let that: NonNull<NonNull<sys::ICorProfilerCallback3VTable>> =
            NonNull::new(attached.cast()).unwrap();
        let third = &Object::<Hooking>::ICORPROFILERCALLBACK3;
        assert_eq!(
            (third.InitializeForAttach)(that, fake.unknown(), ptr::null(), 0),
            0
        );
        assert_eq!(object_release::<Hooking>(that.cast()), 0);
        assert_eq!(HOOKED.load(Ordering::Acquire), object.cast());

        // A panic in the mapper leaves the function alone, and one in a hook is
        // contained. Either disables the profiler, whose hooks then do nothing.
        assert_eq!(map(10), (10, 0));
        assert_eq!(map(5), (5, 0));
        enter(id(5), 0);
        assert_eq!(*user.entered.lock().unwrap(), [5, 80]);
        (*object).disabled.store(false, Ordering::Release);
        enter(id(13), 0);
        enter(id(5), 0);
        assert_eq!(*user.entered.lock().unwrap(), [5, 80, 13]);
        (*object).disabled.store(false, Ordering::Release);

        // Compiled code goes on calling the hooks after shutdown, to no effect.
        assert_eq!((first.Shutdown)(this), 0);
        enter(id(5), 0);
        tail_call(id(5), 0);
        assert_eq!(map(5), (5, 0));
        assert_eq!(*user.entered.lock().unwrap(), [5, 80, 13]);
        assert_eq!(*user.tail_calls.lock().unwrap(), [80]);

        // The object is forgotten before it is freed, and a hook then finds nothing.
        assert_eq!(object_release::<Hooking>(this.cast()), 0);
        assert!(HOOKED.load(Ordering::Acquire).is_null());
        enter(id(5), 0);
        tail_call(id(5), 0);
    }
    assert_eq!(fake.object.references(), 0);
    assert_eq!(can_unload(), 0);
}

/// A profiler whose first request for hooks the runtime refuses.
struct Refused;
impl Profiler for Refused {
    fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
        context.set_event_mask(HOOK_MASK)?;
        let refused = context.set_enter_leave_hooks(EnterLeaveHooks::all());
        assert!(matches!(refused, Err(Error::HResult(_))), "{refused:?}");
        // Nothing was kept of the request, so it can be made again.
        assert!(HOOKED.load(Ordering::Acquire).is_null());
        context.set_enter_leave_hooks(EnterLeaveHooks::LEAVE)?;
        // Hooks can be set again by the object that has them. A refusal then leaves
        // the hooks that the runtime took before, which go on calling the object.
        let again = context.set_enter_leave_hooks(EnterLeaveHooks::ENTER);
        assert!(matches!(again, Err(Error::HResult(_))), "{again:?}");
        assert!(!HOOKED.load(Ordering::Acquire).is_null());
        context.set_enter_leave_hooks(EnterLeaveHooks::all())?;
        Ok(Self)
    }
}

#[test]
fn hooks_that_the_runtime_refuses_leave_nothing_behind() {
    let _serial = TEST_LOCK.lock().unwrap();
    let fake = Loading::new();
    // CORPROF_E_INCONSISTENT_WITH_FLAGS for the first and the third request.
    let refusal = 0x8013_136F_u32 as i32;
    *fake.refusals.lock().unwrap() = vec![refusal, 0, refusal];
    let object = Box::into_raw(Object::<Refused>::new());
    let this: NonNull<NonNull<sys::ICorProfilerCallbackVTable>> =
        NonNull::new(object.cast()).unwrap();
    // SAFETY: the object and the fake are live until the release at the end.
    unsafe {
        let first = &Object::<Refused>::ICORPROFILERCALLBACK;
        assert_eq!((first.Initialize)(this, fake.unknown()), 0);
        let (enter, leave, tail_call) = fake.hooks.lock().unwrap().unwrap();
        assert!(enter.is_some() && leave.is_some() && tail_call.is_some());
        assert_eq!(HOOKED.load(Ordering::Acquire), object.cast());
        // The default mapper hooks every function with its own identifier, and the
        // default hooks do nothing.
        let mapper = fake.mapper.lock().unwrap().unwrap();
        let data = fake.mapper_data.load(Ordering::Acquire).cast_const();
        let mut hook = 0;
        assert_eq!(mapper(21, data, &mut hook), 21);
        assert_eq!(hook, 1);
        enter.unwrap()(sys::FunctionIDOrClientID { clientID: 21 }, 0);
        assert_eq!(object_release::<Refused>(this.cast()), 0);
    }
    assert!(HOOKED.load(Ordering::Acquire).is_null());
    assert_eq!(fake.object.references(), 0);
    assert_eq!(can_unload(), 0);
}

/// A profiler whose hooks the compiled code calls itself.
#[derive(Default)]
struct Direct {
    entered: std::sync::Mutex<Vec<usize>>,
    left: std::sync::Mutex<Vec<usize>>,
    tail_calls: std::sync::Mutex<Vec<usize>>,
}
impl Profiler for Direct {
    fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
        // The flags of the event mask select one path, and the hooks of the other
        // are not given to the runtime.
        context.set_event_mask(HOOK_MASK)?;
        // SAFETY: the fake compiles no code.
        let slow_path = unsafe { context.set_fast_enter_leave_hooks(EnterLeaveHooks::all()) };
        assert!(
            matches!(slow_path, Err(Error::InvalidInput(_))),
            "{slow_path:?}"
        );
        context.set_event_mask(EventMask::ENTERLEAVE)?;
        // SAFETY: as above.
        let none = unsafe { context.set_fast_enter_leave_hooks(EnterLeaveHooks::empty()) };
        assert!(matches!(none, Err(Error::InvalidInput(_))), "{none:?}");
        // The runtime refuses, and nothing is kept of the request.
        // SAFETY: as above.
        let refused = unsafe { context.set_fast_enter_leave_hooks(EnterLeaveHooks::all()) };
        assert!(matches!(refused, Err(Error::HResult(_))), "{refused:?}");
        assert!(HOOKED.load(Ordering::Acquire).is_null());
        // SAFETY: as above.
        unsafe { context.set_fast_enter_leave_hooks(EnterLeaveHooks::all()) }?;
        Ok(Self::default())
    }
    fn initialize_for_attach(context: &ProfilerContext<'_>, _: &[u8]) -> Result<Self> {
        // SAFETY: the fake compiles no code.
        let attached = unsafe { context.set_fast_enter_leave_hooks(EnterLeaveHooks::all()) };
        assert!(
            matches!(attached, Err(Error::InvalidState(_))),
            "{attached:?}"
        );
        Ok(Self::default())
    }
    fn function_enter(&self, id: usize) {
        self.entered.lock().unwrap().push(id);
        assert_ne!(id, 13, "intentional test panic");
    }
    fn function_leave(&self, id: usize) {
        self.left.lock().unwrap().push(id);
    }
    fn function_tail_call(&self, id: usize) {
        self.tail_calls.lock().unwrap().push(id);
    }
}

/// Call a stub that the runtime was given as compiled code calls it, where the test
/// can run assembly, and otherwise the function of the dispatch that the stub calls.
///
/// # Safety
/// `stub` is a stub of the SDK, and `handler` is what it calls.
unsafe fn compiled_call(
    stub: unsafe extern "system" fn(sys::FunctionIDOrClientID),
    handler: unsafe extern "C" fn(usize),
    id: usize,
    entered: bool,
) {
    #[cfg(not(miri))]
    {
        let _ = handler;
        // SAFETY: the caller's.
        let kept = unsafe { crate::runtime::call_as_compiled_code(stub as *const (), id, entered) };
        assert!(kept, "the stub changed a register");
    }
    #[cfg(miri)]
    {
        let _ = (stub, entered);
        // SAFETY: the caller's.
        unsafe { handler(id) };
    }
}

#[test]
fn compiled_code_reaches_the_profiler_through_the_stubs_of_the_fast_path() {
    let _serial = TEST_LOCK.lock().unwrap();
    let fake = Loading::new();
    // CORPROF_E_INCONSISTENT_WITH_FLAGS for the first request that reaches the fake.
    fake.refusals.lock().unwrap().push(0x8013_136F_u32 as i32);
    let object = Box::into_raw(Object::<Direct>::new());
    let this: NonNull<NonNull<sys::ICorProfilerCallbackVTable>> =
        NonNull::new(object.cast()).unwrap();
    let first = &Object::<Direct>::ICORPROFILERCALLBACK;
    // SAFETY: the object and the fake are live until the releases at the end, and the
    // functions that the fake was given are the stubs of the SDK.
    unsafe {
        assert_eq!((first.Initialize)(this, fake.unknown()), 0);
        // The runtime was given the three stubs, the callback object with the
        // mapper, and no hook of the other path.
        let (enter, leave, tail_call) = fake.fast_hooks.lock().unwrap().unwrap();
        let (enter, leave, tail_call) = (enter.unwrap(), leave.unwrap(), tail_call.unwrap());
        assert!(fake.hooks.lock().unwrap().is_none());
        assert!(fake.mapper.lock().unwrap().is_some());
        let data = fake.mapper_data.load(Ordering::Acquire);
        assert_eq!(data, object.cast());
        assert_eq!(HOOKED.load(Ordering::Acquire), object.cast());
        let user = (*object).user.get().unwrap();
        let entered = |id| compiled_call(enter, direct_enter::<Direct>, id, true);
        let left = |id| compiled_call(leave, direct_leave::<Direct>, id, false);
        let tail_called = |id| compiled_call(tail_call, direct_tail_call::<Direct>, id, false);

        // Each stub hands the value of the function to its own hook.
        entered(5);
        entered(usize::MAX);
        left(6);
        tail_called(7);
        assert_eq!(*user.entered.lock().unwrap(), [5, usize::MAX]);
        assert_eq!(*user.left.lock().unwrap(), [6]);
        assert_eq!(*user.tail_calls.lock().unwrap(), [7]);

        // An attached profiler cannot set the hooks.
        let attached = Box::into_raw(Object::<Direct>::new());
        let that: NonNull<NonNull<sys::ICorProfilerCallback3VTable>> =
            NonNull::new(attached.cast()).unwrap();
        let third = &Object::<Direct>::ICORPROFILERCALLBACK3;
        assert_eq!(
            (third.InitializeForAttach)(that, fake.unknown(), ptr::null(), 0),
            0
        );
        assert_eq!(object_release::<Direct>(that.cast()), 0);
        assert_eq!(HOOKED.load(Ordering::Acquire), object.cast());

        // A panic in a hook is contained and disables the profiler, whose hooks
        // then do nothing.
        entered(13);
        entered(5);
        left(6);
        assert_eq!(*user.entered.lock().unwrap(), [5, usize::MAX, 13]);
        assert_eq!(*user.left.lock().unwrap(), [6]);
        (*object).disabled.store(false, Ordering::Release);

        // Compiled code goes on calling the stubs after shutdown, to no effect.
        assert_eq!((first.Shutdown)(this), 0);
        entered(5);
        tail_called(7);
        assert_eq!(*user.entered.lock().unwrap(), [5, usize::MAX, 13]);
        assert_eq!(*user.tail_calls.lock().unwrap(), [7]);

        // The object is forgotten before it is freed, and a stub then calls nothing.
        assert_eq!(object_release::<Direct>(this.cast()), 0);
        assert!(HOOKED.load(Ordering::Acquire).is_null());
        entered(5);
        left(6);
        tail_called(7);
    }
    assert_eq!(fake.object.references(), 0);
    assert_eq!(can_unload(), 0);
}
