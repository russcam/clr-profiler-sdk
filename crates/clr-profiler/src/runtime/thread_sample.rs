// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Samples of the stacks of the managed threads, read from the events of the runtime's
//! own sample profiler.
//!
//! While a session listens to it, a thread of the runtime suspends the runtime about
//! once a millisecond, walks the stack of every managed thread and writes one event
//! for each thread that has a managed frame. A thread is sampled whether it runs or
//! waits, so the samples measure where threads are and not what the processor does.
use super::{EventPipeContext, EventPipeProviderConfig};
use crate::{EventLevel, EventPipeEventDelivered, EventStack, Result, ThreadId};
use std::{
    fmt,
    sync::atomic::{AtomicUsize, Ordering},
};

/// The number of the `ThreadSample` event, which is the only event of the provider.
const SAMPLE: u32 = 0;

/// What a thread was doing when it was sampled, as the runtime reports it.
///
/// This is an open type with associated constants, like the other native values: a
/// kind that this SDK version has no name for stays representable.
///
/// ```
/// use clr_profiler::ThreadSampleKind;
///
/// assert_eq!(ThreadSampleKind::MANAGED.as_raw(), 2);
/// assert_eq!(format!("{:?}", ThreadSampleKind::EXTERNAL), "EXTERNAL");
/// assert_eq!(format!("{:?}", ThreadSampleKind::from_raw(9)), "ThreadSampleKind(9)");
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ThreadSampleKind(u32);

impl ThreadSampleKind {
    /// The runtime could not tell. The pinned runtime never writes it.
    pub const ERROR: Self = Self(0);
    /// The thread was outside managed code: in native code that managed code called,
    /// in the runtime, or waiting.
    pub const EXTERNAL: Self = Self(1);
    /// The thread was running managed code, and the suspension stopped it there.
    pub const MANAGED: Self = Self(2);

    /// Wrap a native value, including one this SDK version has no constant for.
    #[must_use]
    pub const fn from_raw(value: u32) -> Self {
        Self(value)
    }

    /// The native value.
    #[must_use]
    pub const fn as_raw(self) -> u32 {
        self.0
    }
}

impl fmt::Debug for ThreadSampleKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match *self {
            Self::ERROR => "ERROR",
            Self::EXTERNAL => "EXTERNAL",
            Self::MANAGED => "MANAGED",
            Self(value) => return write!(f, "ThreadSampleKind({value})"),
        })
    }
}

/// The stack of one managed thread at one moment, borrowed from the event that
/// carried it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ThreadSample<'a> {
    /// The thread that was sampled, which is not the thread that the callback runs on.
    pub thread: ThreadId,
    /// What the thread was doing.
    pub kind: ThreadSampleKind,
    /// The managed frames of the thread, innermost first, and never empty. The
    /// runtime keeps the innermost 100 frames of a deeper stack and leaves out
    /// native frames. [`EventPipeContext::function_at`] gives the function of a frame.
    pub stack: EventStack<'a>,
}

impl<'a> ThreadSample<'a> {
    /// Read a sample from an event of the runtime's sample profiler, whose name is
    /// [`ThreadSampling::PROVIDER`]. The result is `None` for an event that is not a
    /// sample.
    ///
    /// An event says which provider it is of by an identifier and not by name, and
    /// this function does not look: given an event of another provider that has the
    /// number of the sample event, it reads values that mean something else.
    /// [`ThreadSampling::sample`] checks the provider first.
    ///
    /// # Errors
    /// [`Error::InvalidNativeData`](crate::Error::InvalidNativeData) if the values of
    /// the event end before the kind of the sample does.
    pub fn parse(event: &EventPipeEventDelivered<'a>) -> Result<Option<Self>> {
        if event.event_id != SAMPLE || event.stack.is_empty() {
            return Ok(None);
        }
        Ok(Some(Self {
            thread: event.thread,
            kind: ThreadSampleKind(event.payload().u32()?),
            stack: event.stack,
        }))
    }
}

/// Reads thread samples from the events that a session delivers.
///
/// A profiler starts a session with [`Self::SAMPLES`], keeps one of these and gives
/// it every delivered event:
///
/// ```no_run
/// use clr_profiler::{Result, ThreadSampleKind, ThreadSampling, prelude::*};
/// use std::sync::atomic::{AtomicU64, Ordering};
///
/// struct Sampler {
///     sampling: ThreadSampling,
///     /// The samples of threads that were running managed code.
///     running: AtomicU64,
/// }
///
/// impl Profiler for Sampler {
///     fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
///         // The session is never stopped: it ends with the process.
///         context.start_event_pipe_session(&[ThreadSampling::SAMPLES])?;
///         Ok(Self { sampling: ThreadSampling::new(), running: AtomicU64::new(0) })
///     }
///
///     fn event_pipe_event_delivered(
///         &self,
///         context: &EventPipeContext<'_>,
///         event: EventPipeEventDelivered<'_>,
///     ) -> Result {
///         if let Some(sample) = self.sampling.sample(context, &event)?
///             && sample.kind == ThreadSampleKind::MANAGED
///         {
///             self.running.fetch_add(1, Ordering::Relaxed);
///         }
///         Ok(())
///     }
/// }
/// ```
#[derive(Debug, Default)]
pub struct ThreadSampling {
    /// The identifier of the runtime's provider once an event has shown it, and zero
    /// until then. The runtime creates the provider when the first session starts and
    /// keeps it until the process ends, so the identifier does not come to mean another.
    provider: AtomicUsize,
}

impl ThreadSampling {
    /// The name of the provider of the runtime's sample profiler.
    pub const PROVIDER: &'static str = "Microsoft-DotNETCore-SampleProfiler";

    /// What a session asks for to get the samples.
    ///
    /// While any session in the process asks for this, a thread of the runtime
    /// suspends the runtime about once a millisecond to take them. A profiler cannot
    /// set the interval. On Windows the runtime also asks the system for a timer
    /// period of one millisecond, which is a setting of the whole machine.
    pub const SAMPLES: EventPipeProviderConfig<'static> =
        EventPipeProviderConfig::new(Self::PROVIDER, 0, EventLevel::INFORMATIONAL);

    /// A reader that has not yet seen the provider of the runtime.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            provider: AtomicUsize::new(0),
        }
    }

    /// Read a thread sample from a delivered event, or `None` from any other event.
    ///
    /// The provider of the event is checked: by name the first time that an event
    /// with the number of a sample arrives, and by identifier from then on. An event
    /// that is not a sample costs two comparisons.
    ///
    /// The callback that this is called from runs on the sampling thread of the
    /// runtime, which has suspended the runtime and resumes it when the samples of
    /// every thread have been delivered. Every managed thread waits for the callback.
    /// It must not wait for a managed thread, take a lock that a thread can hold
    /// while it runs managed code or calls the runtime, or ask the runtime for
    /// anything that suspends it or collects.
    ///
    /// # Errors
    /// [`Error::InvalidNativeData`](crate::Error::InvalidNativeData) if the values of
    /// the event end before the kind of the sample does, and the errors of
    /// [`EventPipeContext::provider_name`] the first time.
    pub fn sample<'a>(
        &self,
        context: &EventPipeContext<'_>,
        event: &EventPipeEventDelivered<'a>,
    ) -> Result<Option<ThreadSample<'a>>> {
        if event.event_id != SAMPLE || event.stack.is_empty() {
            return Ok(None);
        }
        let provider = event.provider.as_raw();
        match self.provider.load(Ordering::Relaxed) {
            0 => {
                if context.provider_name()? != Self::PROVIDER {
                    return Ok(None);
                }
                self.provider.store(provider, Ordering::Relaxed);
            }
            known if known != provider => return Ok(None),
            _ => {}
        }
        ThreadSample::parse(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Error, EventPipeProviderId, FunctionId, HResult,
        runtime::{
            Runtime,
            fake::{self, fake},
        },
        sys,
    };
    use std::{marker::PhantomData, sync::atomic::AtomicI32};

    /// The object pointers of the functions of the two interfaces that the fake answers.
    type This = std::ptr::NonNull<std::ptr::NonNull<sys::ICorProfilerInfo12VTable>>;
    type First = std::ptr::NonNull<std::ptr::NonNull<sys::ICorProfilerInfoVTable>>;

    /// The provider of the runtime and another one, as the fake knows them.
    const RUNTIME: usize = 0x5000;
    const OTHER: usize = 0x6000;
    /// The thread that a sample is of.
    const THREAD: usize = 0x7100;
    /// Where the fake has compiled code, and the function that it is of.
    const CODE: std::ops::Range<usize> = 0x1_0000..0x1_0100;
    const FUNCTION: usize = 0x7ff8_0000_4000;
    /// An address for which the fake reports success and no function.
    const NOTHING: usize = 0x2_0000;
    const NOT_MANAGED_THREAD: i32 = 0x8013_1355_u32 as i32;
    const NOT_YET_AVAILABLE: i32 = 0x8013_135b_u32 as i32;

    #[repr(C)]
    struct Fake {
        object: fake::Object,
        /// How many times a provider was named.
        names: AtomicUsize,
        /// What asking for the current thread gives.
        thread: AtomicI32,
        /// What a lookup gives for an address outside the code, and how many there were.
        missing: AtomicI32,
        lookups: AtomicUsize,
    }

    /// Names the two providers, with the length that the runtime gives.
    unsafe extern "system" fn name(
        this: This,
        provider: usize,
        capacity: u32,
        length: *mut u32,
        name: *mut u16,
    ) -> i32 {
        let units: Vec<u16> = match provider {
            RUNTIME => ThreadSampling::PROVIDER.encode_utf16().collect(),
            OTHER => "Another-Provider".encode_utf16().collect(),
            _ => return 0x8007_0057_u32 as i32,
        };
        // SAFETY: the tests keep the fake alive while a reference to it exists, and the
        // wrapper passes a buffer of `capacity` units and writable storage for the
        // length.
        unsafe {
            let fake: &Fake = fake(this);
            fake.names.fetch_add(1, Ordering::Relaxed);
            assert!(units.len() + 1 < capacity as usize);
            *length = units.len() as u32 + 1;
            std::ptr::copy_nonoverlapping(units.as_ptr(), name, units.len());
            *name.add(units.len()) = 0;
        }
        0
    }

    unsafe extern "system" fn current_thread(this: First, thread: *mut usize) -> i32 {
        // SAFETY: as for `name`, and the wrapper passes writable storage.
        unsafe {
            let fake: &Fake = fake(this);
            let status = fake.thread.load(Ordering::Relaxed);
            if status >= 0 {
                *thread = THREAD;
            }
            status
        }
    }

    unsafe extern "system" fn function_from_ip(
        this: First,
        ip: *const u8,
        function: *mut usize,
    ) -> i32 {
        // SAFETY: as for `name`, and the wrapper passes writable storage. The address
        // is compared and never read.
        unsafe {
            let fake: &Fake = fake(this);
            fake.lookups.fetch_add(1, Ordering::Relaxed);
            if CODE.contains(&ip.addr()) {
                *function = FUNCTION;
                0
            } else if ip.addr() == NOTHING {
                0
            } else {
                fake.missing.load(Ordering::Relaxed)
            }
        }
    }

    fn table() -> &'static fake::Table {
        static TABLE: std::sync::OnceLock<Box<fake::Table>> = std::sync::OnceLock::new();
        TABLE.get_or_init(|| {
            // SAFETY: each function has the signature of the slot that it is written
            // to, and the table of a later interface starts with the tables of the
            // earlier ones.
            unsafe {
                fake::table(|table| {
                    let first = table.cast::<sys::ICorProfilerInfoVTable>();
                    (&raw mut (*first).GetCurrentThreadID).write(current_thread);
                    (&raw mut (*first).GetFunctionFromIP).write(function_from_ip);
                    let table = &raw mut (*table).parent;
                    (&raw mut (*table).EventPipeGetProviderInfo).write(name);
                })
            }
        })
    }

    impl Fake {
        fn new() -> Box<Self> {
            Box::new(Self {
                object: fake::Object::new(table()),
                names: AtomicUsize::new(0),
                thread: AtomicI32::new(0),
                missing: AtomicI32::new(sys::E_FAIL),
                lookups: AtomicUsize::new(0),
            })
        }

        fn runtime(&self) -> Runtime {
            // SAFETY: the object is the first field of the fake, which every test keeps
            // until its runtime is gone.
            unsafe { fake::Object::runtime(self, true) }
        }

        fn names(&self) -> usize {
            self.names.load(Ordering::Relaxed)
        }

        fn lookups(&self) -> usize {
            self.lookups.load(Ordering::Relaxed)
        }
    }

    fn context(runtime: &Runtime, provider: usize) -> EventPipeContext<'_> {
        EventPipeContext {
            runtime,
            provider: EventPipeProviderId::from_raw(provider),
            _scope: PhantomData,
        }
    }

    fn event<'a>(
        provider: usize,
        id: u32,
        data: &'a [u8],
        stack: &'a [usize],
    ) -> EventPipeEventDelivered<'a> {
        EventPipeEventDelivered {
            provider: EventPipeProviderId::from_raw(provider),
            event_id: id,
            event_version: 0,
            metadata: &[],
            data,
            activity_id: None,
            related_activity_id: None,
            thread: ThreadId::from_raw(THREAD),
            stack: EventStack::new(stack),
        }
    }

    /// Two frames in the code of the fake, one in no code, and one for which the
    /// fake reports success and no function.
    const STACK: [usize; 4] = [0x1_0010, 0x1_0080, 0x9_0000, NOTHING];

    #[test]
    fn a_sample_is_read_with_its_thread_its_kind_and_its_stack() {
        let managed = 2_u32.to_le_bytes();
        let sample = ThreadSample::parse(&event(RUNTIME, 0, &managed, &STACK))
            .unwrap()
            .unwrap();
        assert_eq!(sample.thread, ThreadId::from_raw(THREAD));
        assert_eq!(sample.kind, ThreadSampleKind::MANAGED);
        assert_eq!(sample.stack.frames(), STACK);
        assert_eq!(sample.stack.len(), 4);

        // A later version of the event can only add values after the kind, and a
        // kind that has no name is kept as it is.
        let longer = [1, 0, 0, 0, 7, 7];
        let sample = ThreadSample::parse(&event(RUNTIME, 0, &longer, &STACK[..1]))
            .unwrap()
            .unwrap();
        assert_eq!(sample.kind, ThreadSampleKind::EXTERNAL);
        assert_eq!(sample.stack.frames(), [0x1_0010]);
        assert_eq!(format!("{:?}", sample.stack), "[0x10010]");
        let unnamed = 9_u32.to_le_bytes();
        let sample = ThreadSample::parse(&event(RUNTIME, 0, &unnamed, &STACK))
            .unwrap()
            .unwrap();
        assert_eq!(sample.kind, ThreadSampleKind::from_raw(9));
    }

    #[test]
    fn an_event_that_is_not_a_sample_is_passed_over() {
        let managed = 2_u32.to_le_bytes();
        // Another event, and the event of a sample without the stack of one.
        assert_eq!(
            ThreadSample::parse(&event(RUNTIME, 1, &managed, &STACK)).unwrap(),
            None
        );
        assert_eq!(
            ThreadSample::parse(&event(RUNTIME, 0, &managed, &[])).unwrap(),
            None
        );
        // A sample whose values end early is an error and not a guess.
        assert!(matches!(
            ThreadSample::parse(&event(RUNTIME, 0, &managed[..3], &STACK)),
            Err(Error::InvalidNativeData(_))
        ));
    }

    #[test]
    fn the_provider_is_named_once_and_known_by_its_identifier_afterwards() {
        let fake = Fake::new();
        let runtime = fake.runtime();
        let sampling = ThreadSampling::new();
        let managed = 2_u32.to_le_bytes();

        // An event that cannot be a sample asks nothing of the runtime.
        let other = event(RUNTIME, 3, &managed, &STACK);
        assert_eq!(
            sampling
                .sample(&context(&runtime, RUNTIME), &other)
                .unwrap(),
            None
        );
        assert_eq!(fake.names(), 0);

        // An event of another provider with the number of a sample is passed over,
        // and does not settle which provider is the runtime's.
        let foreign = event(OTHER, 0, &managed, &STACK);
        assert_eq!(
            sampling
                .sample(&context(&runtime, OTHER), &foreign)
                .unwrap(),
            None
        );
        assert_eq!(fake.names(), 1);

        let sample = event(RUNTIME, 0, &managed, &STACK);
        let read = sampling
            .sample(&context(&runtime, RUNTIME), &sample)
            .unwrap()
            .unwrap();
        assert_eq!(read.kind, ThreadSampleKind::MANAGED);
        assert_eq!(fake.names(), 2);

        // From here on neither provider is named again.
        assert!(
            sampling
                .sample(&context(&runtime, RUNTIME), &sample)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            sampling
                .sample(&context(&runtime, OTHER), &foreign)
                .unwrap(),
            None
        );
        assert_eq!(fake.names(), 2);
    }

    #[test]
    fn an_address_is_looked_up_on_a_thread_of_the_runtime() {
        let fake = Fake::new();
        let runtime = fake.runtime();
        let context = context(&runtime, RUNTIME);

        let stack = EventStack::new(&STACK);

        assert_eq!(
            context.function_at(stack, 0).unwrap(),
            Some(FunctionId::from_raw(FUNCTION))
        );
        assert_eq!(
            context.function_at(stack, 1).unwrap(),
            Some(FunctionId::from_raw(FUNCTION))
        );
        // A frame that the runtime has no function for.
        assert_eq!(context.function_at(stack, 2).unwrap(), None);
        assert_eq!(fake.lookups(), 3);

        // Only a frame of the stack is looked up: the runtime is not asked about an
        // address that it did not report.
        assert!(matches!(
            context.function_at(stack, STACK.len()),
            Err(Error::InvalidInput(_))
        ));
        assert!(matches!(
            context.function_at(EventStack::new(&[]), 0),
            Err(Error::InvalidInput(_))
        ));
        assert_eq!(fake.lookups(), 3);

        // A failure that is not "no function here" is reported as it is.
        fake.missing.store(NOT_YET_AVAILABLE, Ordering::Relaxed);
        assert_eq!(
            context.function_at(stack, 2),
            Err(Error::HResult(HResult::from_raw(NOT_YET_AVAILABLE)))
        );
        // Success without a function is not taken for one.
        assert!(matches!(
            context.function_at(stack, 3),
            Err(Error::InvalidNativeData(_))
        ));
        assert_eq!(fake.lookups(), 5);
    }

    #[test]
    fn an_address_is_not_looked_up_on_another_thread_or_after_shutdown() {
        let fake = Fake::new();
        let runtime = fake.runtime();
        let context = context(&runtime, RUNTIME);
        let stack = EventStack::new(&STACK);

        // The runtime has no thread of its own for the caller: nothing would keep the
        // code that a lookup reads from being unloaded.
        fake.thread.store(NOT_MANAGED_THREAD, Ordering::Relaxed);
        assert!(matches!(
            context.function_at(stack, 0),
            Err(Error::InvalidState(_))
        ));
        // Any other failure to say which thread this is stops the lookup too.
        fake.thread.store(sys::E_FAIL, Ordering::Relaxed);
        assert_eq!(
            context.function_at(stack, 0),
            Err(Error::HResult(HResult::from_raw(sys::E_FAIL)))
        );
        assert_eq!(fake.lookups(), 0);

        fake.thread.store(0, Ordering::Relaxed);
        runtime.shutdown();
        assert_eq!(context.function_at(stack, 0), Err(Error::Shutdown));
        assert_eq!(fake.lookups(), 0);
    }
}
