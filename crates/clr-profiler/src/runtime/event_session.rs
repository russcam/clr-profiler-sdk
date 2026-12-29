// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! EventPipe sessions of the profiler, and the context of what a session delivers.
//!
//! A session is started during initialization, for the reasons that a provider is
//! created there. The runtime then delivers each event of the providers that the
//! session names to the profiler, on the thread that writes the event and before the
//! write returns. Stopping a session runs code of the runtime and of the application
//! on the calling thread, so it is an operation of a thread that the profiler owns,
//! and unsafe. See decision 0006.
use super::{ProfilerContext, Runtime, event_pipe::native_name, gate::Gate, utf16};
use crate::{
    Error, EventLevel, EventPipeProviderId, EventStack, FunctionId, Result, error::check, sys,
};
use std::{fmt, marker::PhantomData, ptr, sync::Arc};

/// A provider that a session listens to, and which of its events.
///
/// A session gets an event of the provider if the level of the event is no more
/// verbose than `level`, and if the event has no keywords or has one of `keywords`.
/// An event of level [`EventLevel::LOG_ALWAYS`] passes any level.
///
/// The provider need not exist when the session starts: the runtime knows a provider
/// by its name, and gives the session its events from when it is created.
///
/// ```
/// use clr_profiler::{EventLevel, EventPipeProviderConfig};
///
/// // The garbage collection events of the runtime, without the verbose ones.
/// let collections =
///     EventPipeProviderConfig::new("Microsoft-Windows-DotNETRuntime", 0x1, EventLevel::INFORMATIONAL);
/// assert_eq!(collections.name(), "Microsoft-Windows-DotNETRuntime");
/// // Every event of an event source of the application.
/// let application =
///     EventPipeProviderConfig::new("My-Application", u64::MAX, EventLevel::VERBOSE);
/// assert_eq!(application.keywords(), u64::MAX);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EventPipeProviderConfig<'a> {
    name: &'a str,
    keywords: u64,
    level: EventLevel,
    filter: Option<&'a str>,
}

impl<'a> EventPipeProviderConfig<'a> {
    /// Listen to the events of the provider called `name` that have one of `keywords`
    /// or none, at `level` and at the levels that are less verbose.
    #[must_use]
    pub const fn new(name: &'a str, keywords: u64, level: EventLevel) -> Self {
        Self {
            name,
            keywords,
            level,
            filter: None,
        }
    }

    /// Pass `filter` to the provider when the session enables it.
    ///
    /// The text means what the provider says it means. An event source of .NET reads
    /// it as `key=value` pairs separated by semicolons, which reach its
    /// `OnEventCommand` as arguments.
    #[must_use]
    pub const fn filter_data(mut self, filter: &'a str) -> Self {
        self.filter = Some(filter);
        self
    }

    /// The name of the provider.
    #[must_use]
    pub const fn name(&self) -> &'a str {
        self.name
    }

    /// The keywords that the session listens for.
    #[must_use]
    pub const fn keywords(&self) -> u64 {
        self.keywords
    }

    /// The most verbose level that the session listens at.
    #[must_use]
    pub const fn level(&self) -> EventLevel {
        self.level
    }
}

impl ProfilerContext<'_> {
    /// Start an EventPipe session that delivers the events of `providers` to
    /// [`Profiler::event_pipe_event_delivered`](crate::Profiler::event_pipe_event_delivered).
    ///
    /// The session is started here, during initialization, because the runtime takes
    /// the lock of its EventPipe configuration to start it and tells each provider
    /// that it is listened to, which runs code that must not run inside most other
    /// callbacks. It then runs until the process exits or the session is stopped.
    ///
    /// Events reach the profiler from when this returns. The callback does not say
    /// which session an event is for, so a profiler with two sessions that name the
    /// same provider gets each of its events twice.
    ///
    /// The session does not ask for the rundown events that describe what is loaded
    /// when a session ends.
    ///
    /// # Errors
    /// [`Error::Unsupported`] on a runtime without EventPipe for profilers, which .NET 5
    /// brought; see [`Capabilities::event_pipe`](crate::Capabilities::event_pipe).
    /// [`Error::InvalidInput`] if there are no providers, or if a name is empty or a
    /// name or a filter contains NUL. [`Error::Shutdown`] once shutdown has begun,
    /// [`Error::HResult`] if the runtime refuses, which it does when it has no room
    /// for another session, and [`Error::InvalidNativeData`] if it reports success and
    /// gives no session.
    pub fn start_event_pipe_session(
        &self,
        providers: &[EventPipeProviderConfig<'_>],
    ) -> Result<EventPipeSession> {
        let info = self
            .runtime
            .info12
            .as_ref()
            .ok_or(Error::Unsupported("EventPipe"))?;
        if providers.is_empty() {
            return Err(Error::InvalidInput("an EventPipe session has no providers"));
        }
        let count = u32::try_from(providers.len())
            .map_err(|_| Error::InvalidInput("an EventPipe session has too many providers"))?;
        let text = providers
            .iter()
            .map(|provider| {
                let filter = provider.filter.map(native_filter).transpose()?;
                Ok((native_name(provider.name)?, filter))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut configurations: Vec<_> = providers
            .iter()
            .zip(&text)
            .map(
                |(provider, (name, filter))| sys::COR_PRF_EVENTPIPE_PROVIDER_CONFIG {
                    providerName: name.as_ptr(),
                    keywords: provider.keywords,
                    loggingLevel: provider.level.as_raw(),
                    filterData: filter
                        .as_ref()
                        .map_or(ptr::null(), |filter| filter.as_ptr()),
                },
            )
            .collect();
        // The runtime writes events of its own from inside the call, on this thread,
        // which the operation marks.
        let _operation = self.runtime.operations.enter()?;
        let mut session = 0;
        // SAFETY: the configurations are counted and live for the call, as are the
        // terminated names and filters that they point to; `session` is writable; the
        // gate keeps shutdown from completing during the call; and this is
        // initialization, where the runtime may take its configuration lock, call the
        // providers and collect.
        check(unsafe {
            info.EventPipeStartSession(count, configurations.as_mut_ptr(), 0, &mut session)
        })?;
        if session == 0 {
            return Err(Error::InvalidNativeData(
                "the runtime started an EventPipe session and gave none",
            ));
        }
        Ok(EventPipeSession {
            info: info.clone(),
            operations: Arc::clone(&self.runtime.operations),
            session,
        })
    }
}

/// The filter of a provider as the runtime takes it: UTF-16 with a terminating zero unit.
fn native_filter(filter: &str) -> Result<Vec<u16>> {
    if filter.contains('\0') {
        return Err(Error::InvalidInput(
            "the filter of an EventPipe provider contains NUL",
        ));
    }
    Ok(filter.encode_utf16().chain(Some(0)).collect())
}

/// An EventPipe session of the profiler, made with
/// [`ProfilerContext::start_event_pipe_session`].
///
/// The session runs whether or not this value is kept: dropping it stops nothing, and
/// the runtime ends the session when the process exits. The value is what a thread of
/// the profiler stops the session with.
pub struct EventPipeSession {
    info: sys::ICorProfilerInfo12,
    operations: Arc<Gate>,
    session: u64,
}

// SAFETY: the interface is free-threaded, and the session is a number that the runtime
// looks up under the lock of its EventPipe configuration.
unsafe impl Send for EventPipeSession {}
// SAFETY: as for `Send`; nothing here is changed through a shared reference.
unsafe impl Sync for EventPipeSession {}

impl fmt::Debug for EventPipeSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventPipeSession")
            .field("session", &format_args!("{:#x}", self.session))
            .finish_non_exhaustive()
    }
}

impl EventPipeSession {
    /// The native `EVENTPIPE_SESSION`, for the raw functions of
    /// [`sys::ICorProfilerInfo12`] that the SDK has no safe form of.
    #[must_use]
    pub fn as_raw(&self) -> u64 {
        self.session
    }

    /// Stop the session, after which none of its events are delivered.
    ///
    /// The runtime waits for the events that other threads are delivering to finish.
    /// It tells each provider that the session no longer listens, on the calling
    /// thread, and for an event source of the application that runs managed code.
    /// What happens on the calling thread during the call reaches the profiler as
    /// usual: the SDK does not hold shutdown off for the length of it, because code of
    /// the profiler runs inside it.
    ///
    /// # Errors
    /// [`Error::Shutdown`] if shutdown has begun, without calling the runtime, and
    /// [`Error::HResult`] if the runtime refuses the call.
    ///
    /// # Safety
    /// Call this on a thread that the profiler owns, never from inside a callback of
    /// the runtime: the runtime waits for an event that is being delivered, so a
    /// profiler that stops a session while it handles one of its events waits for
    /// itself, and the runtime takes its configuration lock and may collect, which it
    /// must not do inside most callbacks. Hold no lock that a callback of the profiler
    /// takes. Shutdown must not begin during the call; the profiler has to know, by
    /// means of its own, that the process is not exiting.
    pub unsafe fn stop(self) -> Result {
        // A shutdown that has begun is seen here. One that begins later is the
        // caller's to prevent, because the guard cannot be kept across the call.
        drop(self.operations.enter()?);
        // SAFETY: the caller says that this is a thread of the profiler outside any
        // callback, and that the runtime outlives the call. The runtime checks the
        // session against the ones that it has before it uses it.
        check(unsafe { self.info.EventPipeStopSession(self.session) })
    }
}

/// The context of [`Profiler::event_pipe_event_delivered`](crate::Profiler::event_pipe_event_delivered)
/// and [`Profiler::event_pipe_provider_created`](crate::Profiler::event_pipe_provider_created).
///
/// The runtime can delete a provider once the callback has returned, so the name of
/// the provider is asked for here and not from an identifier that was kept.
pub struct EventPipeContext<'a> {
    pub(crate) runtime: &'a Runtime,
    pub(crate) provider: EventPipeProviderId,
    pub(crate) _scope: PhantomData<*mut ()>,
}

impl fmt::Debug for EventPipeContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventPipeContext")
            .field("provider", &self.provider)
            .finish_non_exhaustive()
    }
}

/// `HRESULT_FROM_WIN32(ERROR_INSUFFICIENT_BUFFER)`, which the runtime gives for a name
/// that does not fit.
const INSUFFICIENT_BUFFER: i32 = 0x8007_007a_u32 as i32;
/// `CORPROF_E_NOT_MANAGED_THREAD`, which the runtime gives on a thread that it has no
/// thread of its own for.
const NOT_MANAGED_THREAD: i32 = 0x8013_1355_u32 as i32;

impl EventPipeContext<'_> {
    /// The provider that the callback is about.
    #[must_use]
    pub fn provider(&self) -> EventPipeProviderId {
        self.provider
    }

    /// The name of the provider, which is what a session asks for it by.
    ///
    /// The name is copied into a new string. A profiler that handles many events
    /// asks once for each provider and keeps the answer by the identifier of the
    /// provider, for as long as it knows that the provider lives: the runtime gives
    /// the identifier of a provider that it has deleted to a later one.
    ///
    /// # Errors
    /// [`Error::Shutdown`] once shutdown has begun, [`Error::HResult`] if the runtime
    /// refuses, and [`Error::InvalidNativeData`] if the name changes length between
    /// two reads.
    pub fn provider_name(&self) -> Result<String> {
        let info = self
            .runtime
            .info12
            .as_ref()
            .ok_or(Error::Unsupported("EventPipe"))?;
        let _operation = self.runtime.operations.enter()?;
        let mut name = vec![0_u16; 128];
        for _ in 0..2 {
            let capacity = u32::try_from(name.len())
                .map_err(|_| Error::InvalidNativeData("an EventPipe provider name is too long"))?;
            let mut length = 0;
            // SAFETY: the provider is the one of this callback, which the runtime keeps
            // for the length of it; the buffer has `capacity` writable units and
            // `length` is writable; the function takes no lock and does not collect;
            // and the gate keeps shutdown from completing during the call.
            let status = unsafe {
                info.EventPipeGetProviderInfo(
                    self.provider.as_raw(),
                    capacity,
                    &mut length,
                    name.as_mut_ptr(),
                )
            };
            // The runtime counts the terminator, and wants room for one unit more.
            if status == INSUFFICIENT_BUFFER && length >= capacity {
                name.resize(length as usize + 1, 0);
                continue;
            }
            check(status)?;
            return Ok(utf16(&name[..name.len().min(length as usize)]));
        }
        Err(Error::InvalidNativeData(
            "an EventPipe provider name changed length between reads",
        ))
    }

    /// The function that frame `frame` of the stack of the delivered event is in, or
    /// `None` if the runtime has no function for it that a profiler can name.
    ///
    /// The answer is `None` for a method that has no metadata, such as a dynamic
    /// method or a stub that the runtime wrote. Every frame of a stack but the first
    /// is the address that a call returns to, which is past the end of its function
    /// when a function ends with a call that does not return: the answer is then
    /// whatever follows that function in memory.
    ///
    /// The function is given as an identifier, which names it for as long as it is
    /// loaded and keeps nothing loaded.
    ///
    /// The lookup is made here, in the callback, and only of a frame that the runtime
    /// delivered, for two reasons that the
    /// [safety model](https://github.com/russcam/clr-profiler-sdk/blob/main/docs/safety.md#code-lookup-evidence)
    /// gives the evidence of. The runtime keeps the code that it looks at from being
    /// unloaded only on its own threads, and it does not check an address before it
    /// reads what it takes to be the code around it. A frame of a stack that it has
    /// just walked is an address in code that exists.
    ///
    /// The lookup takes no lock on a thread that has suspended the runtime, which is
    /// where the samples of [`ThreadSampling`](crate::ThreadSampling) are delivered,
    /// and it lengthens that suspension by the time that it takes. A profiler keeps
    /// the answers by address, so that a frame that it sees again costs no call.
    ///
    /// # Errors
    /// [`Error::InvalidInput`] if the stack has no frame `frame`.
    /// [`Error::InvalidState`] if the event is delivered on a thread that the runtime
    /// has no thread of its own for, which a native writer of events can be.
    /// [`Error::Shutdown`] once shutdown has begun, and [`Error::HResult`] if the
    /// runtime refuses.
    pub fn function_at(&self, stack: EventStack<'_>, frame: usize) -> Result<Option<FunctionId>> {
        let address = *stack.frames().get(frame).ok_or(Error::InvalidInput(
            "the stack of the event has no such frame",
        ))?;
        let info = &self.runtime.info;
        let _operation = self.runtime.operations.enter()?;
        let mut thread = 0;
        // SAFETY: `thread` is writable, the function reads the thread of the caller
        // and takes no lock, and the gate keeps shutdown from completing during it.
        let status = unsafe { info.GetCurrentThreadID(&mut thread) };
        if status == NOT_MANAGED_THREAD {
            return Err(Error::InvalidState(
                "a code address is looked up on a thread of the runtime",
            ));
        }
        check(status)?;
        let mut function = 0;
        // SAFETY: the address is a frame that the runtime found on a stack and
        // delivered to this callback, so it is in code that existed when the stack
        // was walked; only the runtime makes an `EventStack`, and one cannot outlive
        // its callback. The calling thread is one of the runtime's, as checked above,
        // so the runtime keeps that code from being unloaded during the lookup: by
        // the suspension that this thread holds or that waits for it, or by the
        // reader lock of the code manager. `function` is writable. The function may
        // be called at any time and does not collect, and the gate is held as above.
        let status =
            unsafe { info.GetFunctionFromIP(ptr::without_provenance(address), &mut function) };
        if status == sys::E_FAIL {
            return Ok(None);
        }
        check(status)?;
        if function == 0 {
            return Err(Error::InvalidNativeData(
                "the runtime found a function and gave no identifier",
            ));
        }
        Ok(Some(FunctionId::from_raw(function)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        HResult,
        runtime::{
            fake::{self, fake},
            inside_operation,
        },
    };
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    /// The object pointer of the functions of the interface that has EventPipe.
    type This = std::ptr::NonNull<std::ptr::NonNull<sys::ICorProfilerInfo12VTable>>;

    const SESSION: u64 = 0x7000;
    const PROVIDER: usize = 0x5000;

    /// A provider configuration as the fake received it.
    #[derive(Debug, PartialEq)]
    struct Configured {
        name: String,
        keywords: u64,
        level: u32,
        filter: Option<String>,
    }

    #[repr(C)]
    struct Fake {
        object: fake::Object,
        /// The status and the session that a start gives.
        start: (i32, u64),
        stop: i32,
        /// The name of the provider, or the status that a lookup fails with.
        name: std::result::Result<Option<Vec<u16>>, i32>,
        started: Mutex<Vec<(Vec<Configured>, i32)>>,
        stopped: Mutex<Vec<u64>>,
        /// The capacity of each lookup of the name.
        lookups: Mutex<Vec<u32>>,
        calls: AtomicUsize,
    }

    /// The text of a terminated UTF-16 string.
    ///
    /// # Safety
    /// `text` points to code units that end with a zero unit.
    unsafe fn text(text: *const u16) -> String {
        // SAFETY: the caller says so.
        unsafe {
            let length = (0..).find(|&at| *text.add(at) == 0).unwrap();
            String::from_utf16(std::slice::from_raw_parts(text, length)).unwrap()
        }
    }

    unsafe extern "system" fn start(
        this: This,
        count: u32,
        configurations: *mut sys::COR_PRF_EVENTPIPE_PROVIDER_CONFIG,
        rundown: i32,
        session: *mut u64,
    ) -> i32 {
        // SAFETY: the tests keep the fake alive while a reference to it exists, and the
        // wrapper passes as many configurations as the count says, with terminated
        // text, and writable storage for the session.
        unsafe {
            let fake: &Fake = fake(this);
            // The runtime writes events from here, which must not reach the profiler.
            assert!(inside_operation());
            fake.calls.fetch_add(1, Ordering::Relaxed);
            let configured = (0..count as usize)
                .map(|at| {
                    let configuration = *configurations.add(at);
                    Configured {
                        name: text(configuration.providerName),
                        keywords: configuration.keywords,
                        level: configuration.loggingLevel,
                        filter: (!configuration.filterData.is_null())
                            .then(|| text(configuration.filterData)),
                    }
                })
                .collect();
            fake.started.lock().unwrap().push((configured, rundown));
            *session = fake.start.1;
            fake.start.0
        }
    }

    unsafe extern "system" fn stop(this: This, session: u64) -> i32 {
        // SAFETY: as for `start`.
        let fake: &Fake = unsafe { fake(this) };
        // The runtime runs code of the application from here, and what that causes
        // has to reach the profiler.
        assert!(!inside_operation());
        fake.calls.fetch_add(1, Ordering::Relaxed);
        fake.stopped.lock().unwrap().push(session);
        fake.stop
    }

    /// Gives the name as the runtime does: the length counts the terminator, and the
    /// name is copied only into a buffer with room for one unit more than that.
    unsafe extern "system" fn name(
        this: This,
        provider: usize,
        capacity: u32,
        length: *mut u32,
        name: *mut u16,
    ) -> i32 {
        // SAFETY: as for `start`, with a buffer of `capacity` units.
        unsafe {
            let fake: &Fake = fake(this);
            assert!(inside_operation());
            assert_eq!(provider, PROVIDER);
            fake.calls.fetch_add(1, Ordering::Relaxed);
            fake.lookups.lock().unwrap().push(capacity);
            match &fake.name {
                Err(status) => *status,
                Ok(None) => 0,
                Ok(Some(units)) => {
                    let needed = units.len() as u32 + 1;
                    *length = needed;
                    if needed >= capacity {
                        return INSUFFICIENT_BUFFER;
                    }
                    ptr::copy_nonoverlapping(units.as_ptr(), name, units.len());
                    *name.add(units.len()) = 0;
                    0
                }
            }
        }
    }

    fn table() -> &'static fake::Table {
        static TABLE: std::sync::OnceLock<Box<fake::Table>> = std::sync::OnceLock::new();
        TABLE.get_or_init(|| {
            // SAFETY: each function has the signature of the slot that it is written to.
            unsafe {
                fake::table(|table| {
                    let table = &raw mut (*table).parent;
                    (&raw mut (*table).EventPipeStartSession).write(start);
                    (&raw mut (*table).EventPipeStopSession).write(stop);
                    (&raw mut (*table).EventPipeGetProviderInfo).write(name);
                })
            }
        })
    }

    impl Fake {
        fn new() -> Box<Self> {
            Box::new(Self {
                object: fake::Object::new(table()),
                start: (0, SESSION),
                stop: 0,
                name: Ok(None),
                started: Mutex::default(),
                stopped: Mutex::default(),
                lookups: Mutex::default(),
                calls: AtomicUsize::new(0),
            })
        }

        fn named(name: &str) -> Box<Self> {
            let mut fake = Self::new();
            fake.name = Ok(Some(name.encode_utf16().collect()));
            fake
        }

        fn runtime(&self, event_pipe: bool) -> Runtime {
            // SAFETY: the object is the first field of the fake, which every test keeps
            // until its runtime and its sessions are gone.
            unsafe { fake::Object::runtime(self, event_pipe) }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::Relaxed)
        }
    }

    fn context(runtime: &Runtime) -> ProfilerContext<'_> {
        ProfilerContext {
            runtime,
            _scope: PhantomData,
        }
    }

    fn delivery(runtime: &Runtime) -> EventPipeContext<'_> {
        EventPipeContext {
            runtime,
            provider: EventPipeProviderId::from_raw(PROVIDER),
            _scope: PhantomData,
        }
    }

    const ONE: [EventPipeProviderConfig<'static>; 1] = [EventPipeProviderConfig::new(
        "Provider",
        0,
        EventLevel::VERBOSE,
    )];

    #[test]
    fn a_session_is_started_with_its_providers_as_they_are_described() {
        let fake = Fake::new();
        let runtime = fake.runtime(true);
        let session = context(&runtime)
            .start_event_pipe_session(&[
                EventPipeProviderConfig::new(
                    "Microsoft-Windows-DotNETRuntime",
                    0x1,
                    EventLevel::INFORMATIONAL,
                ),
                EventPipeProviderConfig::new("caf\u{e9}", u64::MAX, EventLevel::VERBOSE)
                    .filter_data("key=value;other=\u{1f980}"),
                EventPipeProviderConfig::new("Quiet", 0, EventLevel::LOG_ALWAYS).filter_data(""),
            ])
            .unwrap();
        assert_eq!(session.as_raw(), SESSION);
        assert!(!inside_operation());
        assert_eq!(
            *fake.started.lock().unwrap(),
            [(
                vec![
                    Configured {
                        name: "Microsoft-Windows-DotNETRuntime".into(),
                        keywords: 0x1,
                        level: 4,
                        filter: None,
                    },
                    Configured {
                        name: "caf\u{e9}".into(),
                        keywords: u64::MAX,
                        level: 5,
                        filter: Some("key=value;other=\u{1f980}".into()),
                    },
                    Configured {
                        name: "Quiet".into(),
                        keywords: 0,
                        level: 0,
                        filter: Some(String::new()),
                    },
                ],
                // No rundown: its events would arrive inside the call that stops the
                // session, and nothing here reads them.
                0
            )]
        );
        assert_eq!(
            format!("{session:?}"),
            "EventPipeSession { session: 0x7000, .. }"
        );
    }

    #[test]
    fn a_session_that_cannot_be_described_does_not_reach_the_runtime() {
        let fake = Fake::new();
        let runtime = fake.runtime(true);
        let context = context(&runtime);
        let verbose = EventLevel::VERBOSE;
        for (providers, expected) in [
            (&[][..], "an EventPipe session has no providers"),
            (
                &[EventPipeProviderConfig::new("", 0, verbose)][..],
                "an EventPipe name is empty",
            ),
            (
                &[
                    EventPipeProviderConfig::new("Good", 0, verbose),
                    EventPipeProviderConfig::new("Ba\0d", 0, verbose),
                ][..],
                "an EventPipe name contains NUL",
            ),
            (
                &[EventPipeProviderConfig::new("Good", 0, verbose).filter_data("a\0b")][..],
                "the filter of an EventPipe provider contains NUL",
            ),
        ] {
            assert_eq!(
                context.start_event_pipe_session(providers).unwrap_err(),
                Error::InvalidInput(expected)
            );
        }
        assert_eq!(fake.calls(), 0);
    }

    #[test]
    fn a_runtime_that_refuses_or_lacks_event_pipe_gives_no_session() {
        let refusal = HResult::from_raw(0x8000_4005_u32 as i32);
        let fake = Fake::new();
        let runtime = fake.runtime(false);
        assert_eq!(
            context(&runtime)
                .start_event_pipe_session(&ONE)
                .unwrap_err(),
            Error::Unsupported("EventPipe")
        );
        assert_eq!(
            delivery(&runtime).provider_name(),
            Err(Error::Unsupported("EventPipe"))
        );
        assert_eq!(fake.calls(), 0);
        drop(runtime);

        for (start, expected) in [
            ((refusal.as_raw(), SESSION), Error::HResult(refusal)),
            (
                (0, 0),
                Error::InvalidNativeData("the runtime started an EventPipe session and gave none"),
            ),
        ] {
            let mut fake = Fake::new();
            fake.start = start;
            let runtime = fake.runtime(true);
            let before = fake.object.references();
            assert_eq!(
                context(&runtime)
                    .start_event_pipe_session(&ONE)
                    .unwrap_err(),
                expected
            );
            assert_eq!(fake.object.references(), before);
            assert!(!inside_operation());
        }
    }

    #[test]
    fn a_session_is_stopped_by_its_number_and_outside_an_operation() {
        let fake = Fake::new();
        let runtime = fake.runtime(true);
        let session = context(&runtime).start_event_pipe_session(&ONE).unwrap();
        drop(runtime);
        let stopped = std::thread::scope(|scope| {
            scope
                .spawn(move || {
                    // SAFETY: the fake stands for the runtime, and does none of what
                    // the real function may not do in a callback.
                    unsafe { session.stop() }
                })
                .join()
                .unwrap()
        });
        assert_eq!(stopped, Ok(()));
        assert_eq!(*fake.stopped.lock().unwrap(), [SESSION]);

        let refusal = HResult::from_raw(0x8000_4005_u32 as i32);
        let mut fake = Fake::new();
        fake.stop = refusal.as_raw();
        let runtime = fake.runtime(true);
        let session = context(&runtime).start_event_pipe_session(&ONE).unwrap();
        let before = fake.object.references();
        // SAFETY: as above.
        assert_eq!(unsafe { session.stop() }, Err(Error::HResult(refusal)));
        assert!(fake.object.references() < before);
    }

    #[test]
    fn after_shutdown_no_session_is_started_or_stopped_and_no_provider_named() {
        let fake = Fake::named("Provider");
        let runtime = fake.runtime(true);
        let context = context(&runtime);
        let session = context.start_event_pipe_session(&ONE).unwrap();
        runtime.operations.close_and_wait();
        assert_eq!(
            context.start_event_pipe_session(&ONE).unwrap_err(),
            Error::Shutdown
        );
        assert_eq!(delivery(&runtime).provider_name(), Err(Error::Shutdown));
        // SAFETY: the call does not reach the fake.
        assert_eq!(unsafe { session.stop() }, Err(Error::Shutdown));
        assert_eq!(fake.calls(), 1);
        assert_eq!(*fake.stopped.lock().unwrap(), []);
    }

    #[test]
    fn a_provider_is_named_whatever_the_length_of_its_name() {
        // The first buffer has 128 units, and the runtime wants one more than the
        // name and its terminator take.
        for (length, lookups) in [
            (1, vec![128]),
            (126, vec![128]),
            (127, vec![128, 129]),
            (128, vec![128, 130]),
            (4000, vec![128, 4002]),
        ] {
            let expected = "\u{e9}".repeat(length);
            let fake = Fake::named(&expected);
            let runtime = fake.runtime(true);
            let context = delivery(&runtime);
            assert_eq!(context.provider(), EventPipeProviderId::from_raw(PROVIDER));
            assert_eq!(context.provider_name().as_deref(), Ok(&expected[..]));
            assert_eq!(*fake.lookups.lock().unwrap(), lookups);
            assert!(!inside_operation());
        }

        // A pair of code units is one character, and a name without a pair is kept.
        let fake = Fake::named("crab-\u{1f980}");
        let runtime = fake.runtime(true);
        assert_eq!(
            delivery(&runtime).provider_name().as_deref(),
            Ok("crab-\u{1f980}")
        );
    }

    #[test]
    fn a_provider_without_a_name_or_that_the_runtime_refuses_is_reported_as_such() {
        let fake = Fake::new();
        let runtime = fake.runtime(true);
        assert_eq!(delivery(&runtime).provider_name().as_deref(), Ok(""));
        assert_eq!(
            format!("{:?}", delivery(&runtime)),
            "EventPipeContext { provider: EventPipeProviderId(0x5000), .. }"
        );

        let refusal = HResult::from_raw(0x8007_0057_u32 as i32);
        let mut fake = Fake::new();
        fake.name = Err(refusal.as_raw());
        let runtime = fake.runtime(true);
        assert_eq!(
            delivery(&runtime).provider_name(),
            Err(Error::HResult(refusal))
        );

        // A runtime that says that the name does not fit and does not say how long it
        // is gets the error that it gave, and is asked once.
        let mut fake = Fake::new();
        fake.name = Err(INSUFFICIENT_BUFFER);
        let runtime = fake.runtime(true);
        assert_eq!(
            delivery(&runtime).provider_name(),
            Err(Error::HResult(HResult::from_raw(INSUFFICIENT_BUFFER)))
        );
        assert_eq!(fake.lookups.lock().unwrap().len(), 1);
    }
}
