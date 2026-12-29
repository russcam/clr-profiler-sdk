// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

use super::*;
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

#[derive(Default)]
struct EventPipeReports {
    created: AtomicUsize,
    delivered: AtomicUsize,
}
impl Profiler for EventPipeReports {
    fn initialize(_: &ProfilerContext<'_>) -> Result<Self> {
        Ok(Self::default())
    }
    unsafe fn raw_event_pipe_provider_created(&self, _: usize) -> Result {
        self.created.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    unsafe fn raw_event_pipe_event_delivered(
        &self,
        _: usize,
        _: u32,
        _: u32,
        _: u32,
        _: *const u8,
        _: u32,
        _: *const u8,
        _: *const sys::GUID,
        _: *const sys::GUID,
        _: usize,
        _: u32,
        _: *mut usize,
    ) -> Result {
        self.delivered.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}
#[test]
fn a_profiler_is_not_told_about_the_providers_and_events_that_the_sdk_makes_for_it() {
    let _serial = TEST_LOCK.lock().unwrap();
    let object = Box::into_raw(initialized(EventPipeReports::default()));
    let this = NonNull::new(object.cast()).unwrap();
    let table = &Object::<EventPipeReports>::ICORPROFILERCALLBACK10;
    let counts = || {
        // SAFETY: the test owns the reference that keeps the object alive.
        let user = unsafe { (*object).user().unwrap() };
        (
            user.created.load(Ordering::Relaxed),
            user.delivered.load(Ordering::Relaxed),
        )
    };
    // SAFETY: the object is live, and the callbacks only count.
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
