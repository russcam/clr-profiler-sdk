// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Object handles: references to managed objects that the profiler owns.
//!
//! A handle outlives the callback that made it, so it keeps what it needs to reach the
//! runtime later: a reference to the profiling interface, and a share of the operation
//! gate that shutdown closes. See decision 0006.
use super::{ObjectContext, gate::Gate};
use crate::{Error, ObjectId, Result, error::check, sys};
use std::{
    cell::Cell, ffi::c_void, fmt, marker::PhantomData, mem::ManuallyDrop, ptr, ptr::NonNull,
    sync::Arc,
};

thread_local! {
    /// Whether this thread is inside the `CreateHandle` or `DestroyHandle` of the SDK.
    ///
    /// The value has no destructor, so it can be read while a thread is going away.
    static IN_OPERATION: Cell<bool> = const { Cell::new(false) };
}

/// Marks the thread as inside a handle operation of the SDK until it is dropped.
struct OwnOperation(bool);

impl OwnOperation {
    fn begin() -> Self {
        Self(IN_OPERATION.replace(true))
    }
}

impl Drop for OwnOperation {
    fn drop(&mut self) {
        IN_OPERATION.set(self.0);
    }
}

/// Whether a `HandleCreated` or `HandleDestroyed` callback on this thread is about a
/// handle of the SDK.
///
/// A runtime that monitors collections reports every handle from inside the function
/// that makes or destroys it, on the thread that called the function. Neither function
/// makes or destroys another handle, so a callback that arrives on a thread that is
/// inside one of them is the report of that one. The profiler is not told: it would run
/// inside a call that it made, under the operation gate. See decision 0006.
pub(crate) fn own_notification() -> bool {
    IN_OPERATION.get()
}

/// How a handle holds its object, from `COR_PRF_HANDLE_TYPE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HandleKind {
    /// The handle does not keep the object alive.
    ///
    /// It refers to the object until the collector reclaims it, which is after its
    /// finalizer has run, and to nothing from then on.
    Weak,
    /// The handle keeps the object alive until the handle is destroyed.
    Strong,
    /// The handle keeps the object alive and at the address that it has.
    ///
    /// A pinned object is in the collector's way for as long as it is pinned.
    Pinned,
}

impl HandleKind {
    const fn native(self) -> sys::COR_PRF_HANDLE_TYPE {
        match self {
            Self::Weak => sys::COR_PRF_HANDLE_TYPE_WEAK,
            Self::Strong => sys::COR_PRF_HANDLE_TYPE_STRONG,
            Self::Pinned => sys::COR_PRF_HANDLE_TYPE_PINNED,
        }
    }
}

/// A handle to a managed object, made by [`ObjectContext::create_handle`].
///
/// The handle can be kept after the callback returns, sent to other threads and used
/// from any of them. It is destroyed when it is dropped, or by [`Self::destroy`], which
/// reports a failure.
///
/// Once shutdown has begun, every operation returns [`Error::Shutdown`] and the runtime
/// is not called, and dropping the handle does nothing: the runtime reclaims its
/// handles when it goes.
///
/// A profiler that monitors collections is told about every handle of the process
/// through [`crate::Profiler::raw_handle_created`] and
/// [`crate::Profiler::raw_handle_destroyed`], except the handles that it makes here: the
/// runtime reports those from inside the call that makes or destroys them, and the SDK
/// does not call the profiler from inside a call that the profiler made. [`Self::as_raw`]
/// is the number that those callbacks would have carried.
///
/// ```no_run
/// use clr_profiler::{HandleKind, ObjectHandle, Result, prelude::*};
/// use std::sync::Mutex;
///
/// #[derive(Default)]
/// struct Tracker {
///     tracked: Mutex<Vec<ObjectHandle>>,
/// }
/// impl Profiler for Tracker {
///     fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
///         context
///             .set_event_mask(EventMask::OBJECT_ALLOCATED | EventMask::ENABLE_OBJECT_ALLOCATED)?;
///         Ok(Self::default())
///     }
///     fn object_allocated(&self, context: &ObjectContext<'_>, _: ObjectAllocated) -> Result {
///         // The runtime is called before the lock is taken, never while it is held.
///         let handle = context.create_handle(HandleKind::Weak)?;
///         self.tracked.lock().unwrap().push(handle);
///         Ok(())
///     }
/// }
/// ```
pub struct ObjectHandle {
    info: sys::ICorProfilerInfo13,
    operations: Arc<Gate>,
    handle: NonNull<*mut c_void>,
    kind: HandleKind,
}

// SAFETY: the profiling interface is free-threaded, and `DestroyHandle` and
// `GetObjectIDFromHandle` may be called at any time from any thread. The handle is a
// slot of the runtime's handle table that only this value names, and every use of it
// goes through the operation gate, so none follows shutdown.
unsafe impl Send for ObjectHandle {}
// SAFETY: a shared reference only reads the slot, which the runtime allows from any
// thread; destruction needs the value itself.
unsafe impl Sync for ObjectHandle {}

impl fmt::Debug for ObjectHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObjectHandle")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl ObjectHandle {
    /// How the handle holds its object.
    #[must_use]
    pub fn kind(&self) -> HandleKind {
        self.kind
    }

    /// The number that the runtime knows the handle by.
    ///
    /// It is the `GCHandleID` of the handle, which a root notification of a collection
    /// carries as the identifier of the root. It is a number to compare, not a pointer
    /// to read.
    #[must_use]
    pub fn as_raw(&self) -> usize {
        self.handle.as_ptr() as usize
    }

    /// Whether the handle still refers to an object.
    ///
    /// A strong or pinned handle always does. A weak handle does until its object is
    /// reclaimed, so `false` says that the object is gone, and `true` says only that it
    /// was there a moment ago.
    ///
    /// # Errors
    /// [`Error::Shutdown`] once shutdown has begun, and [`Error::HResult`] if the
    /// runtime refuses the call.
    pub fn is_alive(&self) -> Result<bool> {
        Ok(self.object_id()?.is_some())
    }

    /// The identifier of the object that the handle refers to now, if it refers to one.
    ///
    /// The identifier is an observation, like every [`ObjectId`]: it is the address of
    /// the object at this moment, and a collection can move or reclaim the object at
    /// any time after, unless the handle is pinned. Use [`ObjectContext::resolve`] to
    /// read the object.
    ///
    /// # Errors
    /// [`Error::Shutdown`] once shutdown has begun, and [`Error::HResult`] if the
    /// runtime refuses the call.
    pub fn object_id(&self) -> Result<Option<ObjectId>> {
        let _operation = self.operations.enter()?;
        let mut object = 0;
        // SAFETY: the handle is a live slot that this value owns, the gate keeps
        // shutdown from completing during the call, and `object` is writable.
        check(unsafe {
            self.info
                .GetObjectIDFromHandle(self.handle.as_ptr(), &mut object)
        })?;
        Ok((object != 0).then(|| ObjectId::from_raw(object)))
    }

    /// Destroy the handle and report whether the runtime destroyed it.
    ///
    /// Dropping the handle does the same and reports nothing.
    ///
    /// # Errors
    /// [`Error::Shutdown`] once shutdown has begun, when the runtime is no longer called
    /// and reclaims the handle by itself, and [`Error::HResult`] if the runtime refuses
    /// the call. The handle is gone in either case.
    pub fn destroy(self) -> Result {
        // The value is not dropped, so the handle is destroyed here and nowhere else.
        let handle = ManuallyDrop::new(self);
        let result = handle.release();
        // SAFETY: the fields are read out of a value that is never used or dropped
        // again, so each is dropped exactly once, here.
        unsafe {
            drop(ptr::read(&handle.info));
            drop(ptr::read(&handle.operations));
        }
        result
    }

    /// Give the slot back to the runtime. The caller makes this the last use of it.
    fn release(&self) -> Result {
        let _operation = self.operations.enter()?;
        let _own = OwnOperation::begin();
        // SAFETY: the handle is a live slot that this value owns and never uses
        // again, and the gate keeps shutdown from completing during the call.
        check(unsafe { self.info.DestroyHandle(self.handle.as_ptr()) })
    }
}

impl Drop for ObjectHandle {
    fn drop(&mut self) {
        // Nothing can be reported from here. After shutdown the runtime is not called.
        let _ = self.release();
    }
}

impl ObjectContext<'_> {
    /// Make a handle to the object of this callback.
    ///
    /// The handle is the way to refer to the object after the callback returns: an
    /// [`ObjectId`] is only the address that the object has now.
    ///
    /// # Errors
    /// [`Error::Unsupported`] on a runtime without `ICorProfilerInfo13`, which
    /// [`crate::Capabilities::object_handles`] reports, [`Error::Shutdown`] once
    /// shutdown has begun, and [`Error::HResult`] if the runtime refuses the call.
    pub fn create_handle(&self, kind: HandleKind) -> Result<ObjectHandle> {
        let info = self
            .runtime
            .info13
            .as_ref()
            .ok_or(Error::Unsupported("object handles"))?;
        let _operation = self.runtime.operations.enter()?;
        let mut handle = ptr::null_mut();
        let created = {
            let _own = OwnOperation::begin();
            // SAFETY: the callback is delivered in cooperative mode, so the object is
            // where its identifier says for the whole callback, and the call is made on
            // the thread of the callback, as a synchronous function requires. `handle`
            // is writable.
            unsafe { info.CreateHandle(self.object.as_raw(), kind.native(), &mut handle) }
        };
        check(created)?;
        let handle = NonNull::new(handle).ok_or(Error::InvalidNativeData(
            "CreateHandle succeeded without a handle",
        ))?;
        Ok(ObjectHandle {
            info: info.clone(),
            operations: Arc::clone(&self.runtime.operations),
            handle,
            kind,
        })
    }

    /// The object that a handle refers to, for the rest of this callback.
    ///
    /// `None` is a weak handle whose object has been reclaimed. The answer reads the
    /// object like the context of the callback's own object does, and under the same
    /// condition: an object callback runs with collections held off, so the object
    /// stays where it is until the callback returns.
    ///
    /// # Errors
    /// Those of [`ObjectHandle::object_id`].
    pub fn resolve(&self, handle: &ObjectHandle) -> Result<Option<ObjectContext<'_>>> {
        Ok(handle.object_id()?.map(|object| ObjectContext {
            runtime: self.runtime,
            object,
            _scope: PhantomData,
        }))
    }
}

/// Run `f` as if the thread were inside a handle operation of the SDK.
#[cfg(test)]
pub(crate) fn as_own_operation<T>(f: impl FnOnce() -> T) -> T {
    let _own = OwnOperation::begin();
    f()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        HResult,
        runtime::{Capabilities, Runtime, RuntimeInfo},
    };
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

    type Table = sys::ICorProfilerInfo13VTable;
    type This = NonNull<NonNull<Table>>;

    /// A profiling interface that implements the three handle functions and counts its
    /// references. Its one handle slot holds the object that the handle refers to.
    #[repr(C)]
    struct Fake {
        table: NonNull<Table>,
        references: AtomicU32,
        created: AtomicUsize,
        destroyed: AtomicUsize,
        /// The kind that the last handle was created with.
        kind: AtomicU32,
        /// How many of the calls that make or destroy a handle found the thread marked
        /// as inside a handle operation of the SDK.
        marked: AtomicUsize,
        /// The status that `CreateHandle` returns, and whether it then gives a handle.
        create: (i32, bool),
        slot: std::cell::UnsafeCell<*mut c_void>,
    }

    /// The fake behind an interface pointer.
    ///
    /// # Safety
    /// `this` is the pointer of a live [`Fake`].
    unsafe fn fake<'a, T>(this: NonNull<NonNull<T>>) -> &'a Fake {
        // SAFETY: the table pointer is the first field of the repr(C) fake.
        unsafe { this.cast::<Fake>().as_ref() }
    }

    unsafe extern "system" fn add(this: NonNull<NonNull<sys::IUnknownVTable>>) -> u32 {
        // SAFETY: the tests keep the fake alive while a reference to it exists.
        unsafe { fake(this) }
            .references
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }
    unsafe extern "system" fn release(this: NonNull<NonNull<sys::IUnknownVTable>>) -> u32 {
        // SAFETY: as for `add`.
        unsafe { fake(this) }
            .references
            .fetch_sub(1, Ordering::Relaxed)
            - 1
    }
    unsafe extern "system" fn create(
        this: This,
        object: usize,
        kind: u32,
        handle: *mut sys::ObjectHandleID,
    ) -> i32 {
        // SAFETY: as for `add`; the wrapper passes writable storage for the handle.
        unsafe {
            let fake = fake(this);
            fake.created.fetch_add(1, Ordering::Relaxed);
            fake.marked
                .fetch_add(usize::from(own_notification()), Ordering::Relaxed);
            fake.kind.store(kind, Ordering::Relaxed);
            let (status, given) = fake.create;
            *handle = if given {
                // The slot holds the address of the object as the runtime does, and
                // nothing reads through it.
                *fake.slot.get() = ptr::without_provenance_mut(object);
                fake.slot.get()
            } else {
                ptr::null_mut()
            };
            status
        }
    }
    unsafe extern "system" fn destroy(this: This, handle: sys::ObjectHandleID) -> i32 {
        // SAFETY: as for `add`.
        let fake = unsafe { fake(this) };
        assert_eq!(handle, fake.slot.get());
        fake.destroyed.fetch_add(1, Ordering::Relaxed);
        fake.marked
            .fetch_add(usize::from(own_notification()), Ordering::Relaxed);
        0
    }
    unsafe extern "system" fn object(
        this: This,
        handle: sys::ObjectHandleID,
        object: *mut usize,
    ) -> i32 {
        // SAFETY: as for `add`; the wrapper passes writable storage for the object.
        unsafe {
            assert_eq!(handle, fake(this).slot.get());
            assert!(!own_notification());
            *object = (*handle).addr();
        }
        0
    }
    /// Stands in every slot that these tests never call.
    unsafe extern "system" fn uncalled() {
        unreachable!("a function of the fake that no test calls");
    }

    /// The table of the fake: every slot is a function pointer, and the slots that
    /// the handle operations and reference counting call are the functions above.
    fn table() -> &'static Table {
        static TABLE: std::sync::OnceLock<Box<Table>> = std::sync::OnceLock::new();
        TABLE.get_or_init(|| {
            let mut table = Box::<Table>::new_uninit();
            let slots = size_of::<Table>() / size_of::<unsafe extern "system" fn()>();
            // SAFETY: the table is repr(C) and made of function pointers only, so it is
            // as many pointer-sized slots as its size says, and a function pointer of
            // any signature is a valid value of each as long as it is not called. The
            // slots that are called get functions of their own signatures.
            unsafe {
                let first = table.as_mut_ptr().cast::<unsafe extern "system" fn()>();
                for slot in 0..slots {
                    first.add(slot).write(uncalled);
                }
                let table_pointer = table.as_mut_ptr();
                (&raw mut (*table_pointer).CreateHandle).write(create);
                (&raw mut (*table_pointer).DestroyHandle).write(destroy);
                (&raw mut (*table_pointer).GetObjectIDFromHandle).write(object);
                let unknown = table_pointer.cast::<sys::IUnknownVTable>();
                (&raw mut (*unknown).AddRef).write(add);
                (&raw mut (*unknown).Release).write(release);
                table.assume_init()
            }
        })
    }

    impl Fake {
        fn new(create: (i32, bool)) -> Box<Self> {
            Box::new(Self {
                table: NonNull::from(table()),
                references: AtomicU32::new(0),
                created: AtomicUsize::new(0),
                destroyed: AtomicUsize::new(0),
                kind: AtomicU32::new(0),
                marked: AtomicUsize::new(0),
                create,
                slot: std::cell::UnsafeCell::new(ptr::null_mut()),
            })
        }

        /// One more reference to the fake, as an interface of type `I`.
        fn interface<I: sys::Interface>(&self) -> I {
            self.references.fetch_add(1, Ordering::Relaxed);
            let pointer = NonNull::from(self).cast::<c_void>();
            // SAFETY: every interface wrapper is a transparent pointer to an object
            // that starts with a table pointer, the fake's table has the layout of the
            // newest interface that the tests use, and the reference is counted above.
            unsafe { std::mem::transmute_copy(&pointer) }
        }

        fn runtime(&self, handles: bool) -> Runtime {
            Runtime {
                operations: Arc::default(),
                info: self.interface(),
                info2: self.interface(),
                info4: None,
                info5: None,
                info13: handles.then(|| self.interface()),
                description: RuntimeInfo::default(),
                capabilities: Capabilities::default(),
            }
        }

        fn counts(&self) -> (usize, usize) {
            (
                self.created.load(Ordering::Relaxed),
                self.destroyed.load(Ordering::Relaxed),
            )
        }
    }

    fn context(runtime: &Runtime, object: usize) -> ObjectContext<'_> {
        ObjectContext {
            runtime,
            object: ObjectId::from_raw(object),
            _scope: PhantomData,
        }
    }

    #[test]
    fn a_handle_is_created_of_the_kind_asked_for_and_destroyed_once() {
        for (kind, native) in [
            (HandleKind::Weak, 1),
            (HandleKind::Strong, 2),
            (HandleKind::Pinned, 3),
        ] {
            let fake = Fake::new((0, true));
            let runtime = fake.runtime(true);
            let before = fake.references.load(Ordering::Relaxed);
            let handle = context(&runtime, 0x1000).create_handle(kind).unwrap();
            assert_eq!(handle.kind(), kind);
            assert_eq!(handle.as_raw(), fake.slot.get() as usize);
            assert_eq!(fake.kind.load(Ordering::Relaxed), native);
            assert_eq!(
                format!("{handle:?}"),
                format!("ObjectHandle {{ kind: {kind:?}, .. }}")
            );
            // The handle has a reference of its own to the interface.
            assert_eq!(fake.references.load(Ordering::Relaxed), before + 1);
            assert_eq!(fake.counts(), (1, 0));
            if kind == HandleKind::Weak {
                drop(handle);
            } else {
                handle.destroy().unwrap();
            }
            assert_eq!(fake.counts(), (1, 1));
            // The thread is marked for the two calls that the runtime reports, and
            // for no longer.
            assert_eq!(fake.marked.load(Ordering::Relaxed), 2);
            assert!(!own_notification());
            assert_eq!(fake.references.load(Ordering::Relaxed), before);
            drop(runtime);
            assert_eq!(fake.references.load(Ordering::Relaxed), 0);
        }
    }

    #[test]
    fn a_handle_says_which_object_it_refers_to_and_when_it_refers_to_none() {
        let fake = Fake::new((0, true));
        let runtime = fake.runtime(true);
        let callback = context(&runtime, 0x1000);
        let handle = callback.create_handle(HandleKind::Weak).unwrap();
        assert_eq!(handle.object_id(), Ok(Some(ObjectId::from_raw(0x1000))));
        assert_eq!(handle.is_alive(), Ok(true));
        let resolved = callback.resolve(&handle).unwrap().unwrap();
        assert_eq!(resolved.object, ObjectId::from_raw(0x1000));
        // The collector clears the slot of a weak handle when the object is reclaimed.
        // SAFETY: nothing else reads or writes the slot of the fake in this test.
        unsafe { *fake.slot.get() = ptr::null_mut() };
        assert_eq!(handle.object_id(), Ok(None));
        assert_eq!(handle.is_alive(), Ok(false));
        assert!(callback.resolve(&handle).unwrap().is_none());
    }

    #[test]
    fn a_runtime_that_refuses_or_lacks_handles_gives_none() {
        // Without the interface, the runtime is not asked.
        let fake = Fake::new((0, true));
        let runtime = fake.runtime(false);
        let refused = context(&runtime, 0x1000).create_handle(HandleKind::Strong);
        assert_eq!(refused.unwrap_err(), Error::Unsupported("object handles"));
        assert_eq!(fake.counts(), (0, 0));

        // A failure of the runtime is reported as it is, and nothing is destroyed.
        let invalid = 0x8007_0057_u32 as i32;
        let fake = Fake::new((invalid, false));
        let runtime = fake.runtime(true);
        let refused = context(&runtime, 0).create_handle(HandleKind::Strong);
        assert_eq!(
            refused.unwrap_err(),
            Error::HResult(HResult::from_raw(invalid))
        );
        assert_eq!(fake.counts(), (1, 0));

        // Success without a handle breaks the contract of the runtime.
        let fake = Fake::new((0, false));
        let runtime = fake.runtime(true);
        let refused = context(&runtime, 0x1000).create_handle(HandleKind::Strong);
        assert!(matches!(refused, Err(Error::InvalidNativeData(_))));
        assert_eq!(fake.counts(), (1, 0));
    }

    #[test]
    fn after_shutdown_a_handle_does_not_reach_the_runtime() {
        let fake = Fake::new((0, true));
        let runtime = fake.runtime(true);
        let callback = context(&runtime, 0x1000);
        let kept = callback.create_handle(HandleKind::Strong).unwrap();
        let destroyed = callback.create_handle(HandleKind::Weak).unwrap();
        assert_eq!(fake.counts(), (2, 0));
        runtime.shutdown();
        assert_eq!(kept.object_id(), Err(Error::Shutdown));
        assert_eq!(kept.is_alive(), Err(Error::Shutdown));
        assert_eq!(
            callback.create_handle(HandleKind::Weak).unwrap_err(),
            Error::Shutdown
        );
        assert_eq!(callback.resolve(&kept).err(), Some(Error::Shutdown));
        assert_eq!(destroyed.destroy(), Err(Error::Shutdown));
        // The handle outlives the runtime's state and still releases its interface.
        drop(runtime);
        assert_eq!(fake.references.load(Ordering::Relaxed), 1);
        drop(kept);
        assert_eq!(fake.references.load(Ordering::Relaxed), 0);
        assert_eq!(fake.counts(), (2, 0));
    }

    #[test]
    fn a_handle_is_used_and_dropped_on_other_threads() {
        fn shared<T: Send + Sync>() {}
        shared::<ObjectHandle>();
        let fake = Fake::new((0, true));
        let runtime = fake.runtime(true);
        let handle = context(&runtime, 0x1000)
            .create_handle(HandleKind::Pinned)
            .unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| assert_eq!(handle.is_alive(), Ok(true)));
            scope.spawn(|| assert_eq!(handle.is_alive(), Ok(true)));
        });
        std::thread::scope(|scope| {
            scope.spawn(move || drop(handle));
        });
        assert_eq!(fake.counts(), (1, 1));
    }
}
