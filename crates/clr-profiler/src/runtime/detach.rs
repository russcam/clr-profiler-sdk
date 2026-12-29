// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Ask the runtime to unload the profiler from a process that runs on.
use super::{Result, check, gate::Gate};
use crate::{ProfilerContext, sys};
use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// Asks the runtime to detach the profiler: to stop calling it and unload its library
/// while the process runs on.
///
/// A profiler takes one from [`ProfilerContext::detach_requester`] when it is
/// initialized and keeps it, in the profiler value or on a thread of its own. It can
/// be used from any thread and inside any callback.
///
/// ```no_run
/// use clr_profiler::{DetachRequester, Result, prelude::*};
/// use std::time::Duration;
///
/// struct Session {
///     detach: DetachRequester,
/// }
///
/// impl Profiler for Session {
///     fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
///         context.set_event_mask(EventMask::GC)?;
///         Ok(Self { detach: context.detach_requester() })
///     }
///
///     fn garbage_collection_finished(&self) -> Result {
///         // SAFETY: this profiler starts no thread and gives no other code a way
///         // into its library, so when the runtime has waited for its callbacks
///         // nothing of the library runs.
///         unsafe { self.detach.request_detach(Duration::from_secs(1)) }
///     }
///
///     fn detach_succeeded(&self) -> Result {
///         // The last callback. The runtime drops the profiler next.
///         Ok(())
///     }
/// }
/// ```
pub struct DetachRequester {
    info: sys::ICorProfilerInfo3,
    operations: Arc<Gate>,
    /// Shared by every requester of the profiler: one request is made at a time.
    detaching: Arc<AtomicBool>,
}

// SAFETY: the profiling interface is free-threaded, `RequestProfilerDetach` may be
// called at any time from any thread, and the call goes through the operation gate,
// so none follows shutdown.
unsafe impl Send for DetachRequester {}
// SAFETY: as above; the gate and the flag are atomic and the value has no other state.
unsafe impl Sync for DetachRequester {}

impl fmt::Debug for DetachRequester {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DetachRequester").finish_non_exhaustive()
    }
}

impl ProfilerContext<'_> {
    /// What asks the runtime to detach the profiler later; see [`DetachRequester`].
    ///
    /// A profiler that the runtime loaded at startup can detach as one that was
    /// attached can.
    #[must_use]
    pub fn detach_requester(&self) -> DetachRequester {
        DetachRequester {
            info: self.runtime.info3.clone(),
            operations: Arc::clone(&self.runtime.operations),
            detaching: Arc::clone(&self.runtime.detaching),
        }
    }
}

impl DetachRequester {
    /// Ask the runtime to detach the profiler.
    ///
    /// When the runtime accepts, it makes no new callback and refuses every call of
    /// the profiler, and the SDK refuses every operation with
    /// [`Error::Shutdown`](crate::Error::Shutdown) as it does after shutdown: on every
    /// thread, for every context and for every value that outlives a callback. The
    /// callbacks and the operations that are under way finish; an operation that
    /// reaches the runtime in the moment of the request can report the refusal of the
    /// runtime, `CORPROF_E_PROFILER_DETACHING`, in place of that error. The runtime then
    /// waits for `expected_completion`, though no less than 300 milliseconds and no
    /// more than 5 seconds, checks that no thread of the application is inside a
    /// callback, and checks again later until none is. It then calls
    /// [`Profiler::detach_succeeded`](crate::Profiler::detach_succeeded), drops the
    /// profiler and unloads its library. Zero, and anything below a millisecond,
    /// leaves the wait to the runtime, which takes 2.5 seconds.
    ///
    /// The call does not wait for anything, so it can be made inside any callback.
    ///
    /// [`Profiler::shutdown`](crate::Profiler::shutdown) is not called for a profiler
    /// that detaches. If the process exits first, neither callback is made.
    ///
    /// # Errors
    /// [`Error::Shutdown`](crate::Error::Shutdown) once shutdown has begun or a detach
    /// has been accepted, and [`Error::InvalidState`](crate::Error::InvalidState)
    /// while another thread is asking, both without calling the runtime.
    /// [`Error::HResult`](crate::Error::HResult) if the runtime refuses, and the
    /// profiler then stays loaded and works as before. The runtime refuses a profiler
    /// that cannot be taken out again:
    ///
    /// - `CORPROF_E_IMMUTABLE_FLAGS_SET` if the event mask has a flag that is fixed
    ///   at startup, such as
    ///   [`EventMask::ENABLE_OBJECT_ALLOCATED`](crate::EventMask::ENABLE_OBJECT_ALLOCATED).
    /// - `CORPROF_E_IRREVERSIBLE_INSTRUMENTATION_PRESENT` if the profiler has replaced
    ///   the IL of a method, asked for ReJIT or its revert, enabled ReJIT in the event
    ///   mask, or set enter and leave hooks.
    /// - `CORPROF_E_PROFILER_NOT_YET_INITIALIZED` before initialization has returned.
    ///
    /// # Safety
    /// Once the runtime has unloaded the library, no code of it exists. The caller
    /// guarantees that none runs or is called from then on:
    ///
    /// - Every thread that the profiler started has ended by then, or never again
    ///   runs code of the library. This includes the calling thread when it is one of
    ///   the profiler's own: it returns out of the library soon after this call, well
    ///   within the wait above. The runtime does not know of these threads and does
    ///   not wait for them.
    /// - Nothing else calls into the library: no function of it is registered with
    ///   other code, and no value of the SDK or of the profiler is used by code that
    ///   stays.
    /// - A callback on a thread that the runtime does not track, such as a delivered
    ///   EventPipe event that a native thread wrote, returns within the wait above.
    ///
    /// The runtime itself waits for the callbacks on the threads of the application,
    /// such as an exception or JIT callback, and for a collection, so a request from
    /// inside one of them is waited for too.
    ///
    /// Stop the EventPipe sessions of the profiler first: the runtime keeps a session
    /// that is not stopped, and its providers enabled, for the rest of the process.
    pub unsafe fn request_detach(&self, expected_completion: Duration) -> Result {
        let milliseconds = u32::try_from(expected_completion.as_millis()).unwrap_or(u32::MAX);
        let _operation = self.operations.enter()?;
        // The runtime takes a lock for a request, and its detach thread keeps that
        // lock from an accepted request until it has unloaded the profiler. A second
        // request that reached the lock late would be an operation that the last
        // callback waits for while it holds the lock, so only one is ever made at a
        // time, and none after one that the runtime accepted.
        if self.detaching.swap(true, Ordering::AcqRel) {
            return Err(crate::Error::InvalidState(
                "another thread is asking the runtime to detach the profiler",
            ));
        }
        // SAFETY: the interface is live until the runtime unloads the profiler,
        // which the gate keeps shutdown from completing before, and the caller
        // answers for what the runtime does once it accepts.
        let answer = check(unsafe { self.info.RequestProfilerDetach(milliseconds) });
        match answer {
            // The runtime now refuses every call of the profiler: refuse them here
            // too. Nothing is waited for; see the gate.
            Ok(()) => self.operations.close(),
            Err(_) => self.detaching.store(false, Ordering::Release),
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Error, HResult,
        runtime::{Runtime, fake, gate},
    };
    use std::{
        marker::PhantomData,
        ptr::NonNull,
        sync::atomic::{AtomicI32, AtomicU32, Ordering},
    };

    /// A profiling interface that answers a detach request as it is told to.
    #[repr(C)]
    struct Fake {
        object: fake::Object,
        answer: AtomicI32,
        requests: AtomicU32,
        milliseconds: AtomicU32,
        /// A requester that asks from inside the next request, and how many did.
        other: std::sync::Mutex<Option<DetachRequester>>,
        refused: AtomicU32,
    }

    unsafe extern "system" fn request(
        this: NonNull<NonNull<sys::ICorProfilerInfo3VTable>>,
        milliseconds: u32,
    ) -> i32 {
        // SAFETY: the tests keep the fake alive while a reference to it exists.
        let fake: &Fake = unsafe { fake::fake(this) };
        fake.requests.fetch_add(1, Ordering::Relaxed);
        fake.milliseconds.store(milliseconds, Ordering::Relaxed);
        assert!(gate::inside_operation());
        // What another thread is told that asks while the runtime is being asked.
        if let Some(other) = fake.other.lock().unwrap().take() {
            // SAFETY: nothing is unloaded in a test.
            let meanwhile = unsafe { other.request_detach(Duration::from_secs(1)) };
            assert!(matches!(meanwhile, Err(Error::InvalidState(_))));
            fake.refused.fetch_add(1, Ordering::Relaxed);
        }
        fake.answer.load(Ordering::Relaxed)
    }

    impl Fake {
        fn new(answer: i32) -> Box<Self> {
            static TABLE: std::sync::OnceLock<Box<fake::Table>> = std::sync::OnceLock::new();
            // SAFETY: the function has the signature of the slot that it is written
            // to, and the table of a newer interface starts with that of an older one.
            let table = TABLE.get_or_init(|| unsafe {
                fake::table(|table| {
                    let third = table.cast::<sys::ICorProfilerInfo3VTable>();
                    (&raw mut (*third).RequestProfilerDetach).write(request);
                })
            });
            Box::new(Self {
                object: fake::Object::new(table),
                answer: AtomicI32::new(answer),
                requests: AtomicU32::new(0),
                milliseconds: AtomicU32::new(0),
                other: std::sync::Mutex::default(),
                refused: AtomicU32::new(0),
            })
        }

        fn runtime(&self) -> Runtime {
            // SAFETY: the object is the first field of the fake, which every test
            // keeps until its runtime and its requesters are gone.
            unsafe { fake::Object::runtime(self, false) }
        }

        fn seen(&self) -> (u32, u32) {
            (
                self.requests.load(Ordering::Relaxed),
                self.milliseconds.load(Ordering::Relaxed),
            )
        }
    }

    fn requester(runtime: &Runtime) -> DetachRequester {
        ProfilerContext {
            runtime,
            _scope: PhantomData,
        }
        .detach_requester()
    }

    #[test]
    fn an_accepted_detach_ends_every_operation_of_the_sdk() {
        let fake = Fake::new(0);
        let runtime = fake.runtime();
        let before = fake.object.references();
        let detach = requester(&runtime);
        // The requester has a reference of its own to the interface.
        assert_eq!(fake.object.references(), before + 1);
        assert_eq!(format!("{detach:?}"), "DetachRequester { .. }");

        // SAFETY: nothing is unloaded in a test.
        unsafe { detach.request_detach(Duration::from_millis(750)) }.unwrap();
        assert_eq!(fake.seen(), (1, 750));
        assert!(!gate::inside_operation());
        // From here the SDK refuses as it does after shutdown, and does not ask the
        // runtime again.
        assert!(matches!(runtime.operations.enter(), Err(Error::Shutdown)));
        // SAFETY: as above.
        let again = unsafe { detach.request_detach(Duration::from_millis(750)) };
        assert_eq!(again, Err(Error::Shutdown));
        assert_eq!(fake.seen(), (1, 750));

        drop(detach);
        assert_eq!(fake.object.references(), before);
        drop(runtime);
        assert_eq!(fake.object.references(), 0);
    }

    #[test]
    fn a_refused_detach_leaves_the_profiler_as_it_was() {
        // CORPROF_E_IMMUTABLE_FLAGS_SET.
        const IMMUTABLE: i32 = 0x8013_1372_u32 as i32;
        let fake = Fake::new(IMMUTABLE);
        let runtime = fake.runtime();
        let detach = requester(&runtime);
        // SAFETY: nothing is unloaded in a test.
        let refused = unsafe { detach.request_detach(Duration::from_secs(1)) };
        assert_eq!(refused, Err(Error::HResult(HResult::from_raw(IMMUTABLE))));
        assert_eq!(fake.seen(), (1, 1000));
        // The operations of the SDK go on, and so does a later request.
        drop(runtime.operations.enter().unwrap());
        fake.answer.store(0, Ordering::Relaxed);
        // SAFETY: as above.
        unsafe { detach.request_detach(Duration::ZERO) }.unwrap();
        assert_eq!(fake.seen(), (2, 0));
        assert!(matches!(runtime.operations.enter(), Err(Error::Shutdown)));
    }

    #[test]
    fn the_wait_is_given_in_whole_milliseconds_and_never_wraps() {
        for (wait, milliseconds) in [
            (Duration::ZERO, 0),
            (Duration::from_micros(999), 0),
            (Duration::from_micros(1500), 1),
            (Duration::from_millis(u64::from(u32::MAX)), u32::MAX),
            (Duration::from_secs(u64::MAX), u32::MAX),
        ] {
            // The runtime refuses, so that the next wait can be asked for.
            let fake = Fake::new(0x8000_4005_u32 as i32);
            let runtime = fake.runtime();
            // SAFETY: nothing is unloaded in a test.
            let refused = unsafe { requester(&runtime).request_detach(wait) };
            assert!(matches!(refused, Err(Error::HResult(_))));
            assert_eq!(fake.seen(), (1, milliseconds), "{wait:?}");
        }
    }

    #[test]
    fn a_detach_is_not_requested_after_shutdown() {
        let fake = Fake::new(0);
        let runtime = fake.runtime();
        let detach = requester(&runtime);
        runtime.shutdown();
        // SAFETY: nothing is unloaded in a test.
        let late = unsafe { detach.request_detach(Duration::from_secs(1)) };
        assert_eq!(late, Err(Error::Shutdown));
        assert_eq!(fake.seen(), (0, 0));
    }

    #[test]
    fn one_request_is_made_at_a_time_and_none_waits() {
        // The runtime refuses the first request, during which another is made.
        let fake = Fake::new(0x8000_4005_u32 as i32);
        let runtime = fake.runtime();
        let detach = requester(&runtime);
        *fake.other.lock().unwrap() = Some(requester(&runtime));
        // SAFETY: nothing is unloaded in a test.
        let refused = unsafe { detach.request_detach(Duration::from_secs(1)) };
        assert!(matches!(refused, Err(Error::HResult(_))));
        // The request in between was refused by the SDK and never reached the runtime.
        assert_eq!(fake.refused.load(Ordering::Relaxed), 1);
        assert_eq!(fake.seen(), (1, 1000));

        // The same holds for a request that the runtime accepts, and an operation
        // of this thread that is under way does not hold the request up.
        fake.answer.store(0, Ordering::Relaxed);
        *fake.other.lock().unwrap() = Some(requester(&runtime));
        let under_way = runtime.operations.enter().unwrap();
        // SAFETY: as above.
        unsafe { detach.request_detach(Duration::from_secs(2)) }.unwrap();
        assert_eq!(fake.refused.load(Ordering::Relaxed), 2);
        assert_eq!(fake.seen(), (2, 2000));
        assert!(gate::inside_operation());
        drop(under_way);
        assert!(matches!(runtime.operations.enter(), Err(Error::Shutdown)));
        // SAFETY: as above.
        let late = unsafe { requester(&runtime).request_detach(Duration::from_secs(1)) };
        assert_eq!(late, Err(Error::Shutdown));
        assert_eq!(fake.seen(), (2, 2000));
    }
}
