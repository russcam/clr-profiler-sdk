// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Listen to an event source of the application through an EventPipe session, write
//! events of the profiler's own for a tool to read, and stop the session from a thread
//! of the profiler.
use clr_profiler::{
    Error, EventDefinition, EventField, EventLevel, EventPipeEvent, EventPipeProviderConfig,
    EventPipeProviderId, EventPipeSession, EventType, EventValue, Result, prelude::*, sys::GUID,
};
use std::{
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, UNIX_EPOCH},
};

/// The event source of the fixture, and the keyword of the events that are listened for.
const FIXTURE: &str = "Clr-Profiler-Sdk-Fixture";
const WORK: u64 = 0x1;
/// The provider of this profiler, which the fixture reads as a tool would.
const OWN: &str = "Clr-Profiler-Sdk-Example";
/// The provider of the runtime's own EventPipe events, which every session gets.
const RUNTIME: &str = "Microsoft-DotNETCore-EventPipe";
/// The start of the year 2026, in seconds after the Unix epoch.
const YEAR_2026: u64 = 1_767_225_600;

/// What the callbacks and the thread of the profiler share.
struct Shared {
    /// The session, until the thread of the profiler stops it. The lock guards the
    /// field and nothing else: the session leaves it before the runtime is called.
    session: Mutex<Option<EventPipeSession>>,
    beat: EventPipeEvent,
    /// Set once the fixture has asked for the session to be stopped.
    stop_session: AtomicBool,
    stop: AtomicBool,
}

/// What the thread of the profiler did.
#[derive(Default)]
struct Beats {
    written: u64,
    errors: usize,
    /// What stopping the session gave, once it was asked for.
    stopped: Option<Result>,
    /// What a write gave once shutdown had begun.
    refused: Option<Error>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Write a numbered event every millisecond, and stop the session when asked.
///
/// The thread is not a thread of the runtime. Writing an event needs none, and stopping
/// a session is done here because no callback is a place for it.
fn write_beats(shared: &Shared) -> Beats {
    let mut beats = Beats::default();
    loop {
        // Read before anything else, so that the last round sees everything that
        // happened before shutdown began.
        let stopping = shared.stop.load(Ordering::Acquire);
        if shared.stop_session.load(Ordering::Acquire) {
            let session = lock(&shared.session).take();
            if let Some(session) = session {
                // SAFETY: this is a thread of the profiler, outside every callback and
                // holding no lock. The fixture waits for the session to stop before it
                // goes on, so the process does not exit during the call.
                beats.stopped = Some(unsafe { session.stop() });
            }
        }
        match shared.beat.write(&[(beats.written + 1).into()]) {
            Ok(()) => beats.written += 1,
            // Shutdown has begun: the event can no longer reach the runtime.
            Err(Error::Shutdown) => {
                beats.refused = Some(Error::Shutdown);
                return beats;
            }
            Err(_) => beats.errors += 1,
        }
        if stopping {
            return beats;
        }
        thread::sleep(Duration::from_millis(1));
    }
}

struct Events {
    shared: Arc<Shared>,
    beater: Mutex<Option<JoinHandle<Beats>>>,
    echo: EventPipeEvent,
    parts: EventPipeEvent,
    own: EventPipeProviderId,
    /// The provider of the fixture, once the runtime has reported it, or zero.
    fixture: AtomicUsize,
    /// Providers that the runtime reported, and whether one of them was this profiler's.
    created: AtomicUsize,
    own_created: AtomicBool,
    /// The work events that arrived, the sum of their numbers, and how many said their
    /// name in their description.
    work: AtomicUsize,
    sum: AtomicI64,
    named: AtomicUsize,
    stops: AtomicUsize,
    /// Events of this profiler's own provider that arrived, events of the runtime's
    /// EventPipe provider, which no session has to ask for, and any other event.
    own_delivered: AtomicUsize,
    runtime: AtomicUsize,
    other: AtomicUsize,
    echoed: AtomicUsize,
    errors: AtomicUsize,
}

impl Events {
    /// Read a work event of the fixture and write two events of the profiler's own with
    /// what it carried: one of single values of several types, and one with arrays.
    fn work(&self, event: &EventPipeEventDelivered<'_>) -> Result {
        let mut payload = event.payload();
        let (sequence, text, value) = (payload.i32()?, payload.string()?, payload.i64()?);
        if !payload.is_empty() {
            return Err(Error::InvalidNativeData(
                "a work event has more than its fields",
            ));
        }
        // A description starts with the number of the event and its name.
        let mut description = event.description();
        if description.u32()? == event.event_id && description.string()? == "Work" {
            self.named.fetch_add(1, Ordering::Relaxed);
        }
        self.work.fetch_add(1, Ordering::Relaxed);
        self.sum.fetch_add(i64::from(sequence), Ordering::Relaxed);
        let number = u64::try_from(sequence).unwrap_or_default();
        // The runtime delivers this event to the session of the profiler too, from
        // inside the write. The SDK does not pass it on.
        self.echo.write(&[
            sequence.into(),
            text.as_str().into(),
            value.into(),
            (f64::from(sequence) / 2.0).into(),
            (sequence % 2 == 0).into(),
            GUID {
                data1: number as u32,
                data2: 0x1234,
                data3: 0x5678,
                data4: [1, 2, 3, 4, 5, 6, 7, 8],
            }
            .into(),
            (UNIX_EPOCH + Duration::from_secs(YEAR_2026 + number)).into(),
            EventValue::Char(u16::from(b'A') + (number % 26) as u16),
        ])?;
        // Up to three numbers that count on from the sequence number, then a value
        // that a reader finds only if it knows where the arrays end.
        let numbers: Vec<u16> = (0..number % 4).map(|more| (number + more) as u16).collect();
        self.parts.write(&[
            sequence.into(),
            EventValue::U16s(&numbers),
            EventValue::Strings(&["part", text.as_str()]),
            (-sequence).into(),
        ])?;
        self.echoed.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

impl Profiler for Events {
    fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
        println!(
            "SDK_INITIALIZED runtime={} event_pipe={}",
            context.runtime_info().version,
            context.capabilities().event_pipe
        );
        // A provider, its events and a session are all made here: the runtime may take
        // the lock of its EventPipe configuration and collect.
        let provider = context.create_event_pipe_provider(OWN)?;
        let echo = provider.define_event(&EventDefinition::new("Echo", 1).fields(&[
            EventField::new("Sequence", EventType::I32),
            EventField::new("Text", EventType::String),
            EventField::new("Value", EventType::I64),
            EventField::new("Half", EventType::F64),
            EventField::new("Even", EventType::Bool),
            EventField::new("Id", EventType::Guid),
            EventField::new("When", EventType::DateTime),
            EventField::new("Letter", EventType::Char),
        ]))?;
        let beat = provider.define_event(
            &EventDefinition::new("Beat", 2)
                .level(EventLevel::VERBOSE)
                .fields(&[EventField::new("Number", EventType::U64)]),
        )?;
        let parts = provider.define_event(&EventDefinition::new("Parts", 3).fields(&[
            EventField::new("Sequence", EventType::I32),
            EventField::array("Numbers", EventType::U16),
            EventField::array("Names", EventType::String),
            EventField::new("After", EventType::I32),
        ]))?;
        let own = provider.id();
        // The source of the fixture does not exist yet: a session names its providers.
        // The profiler also listens to its own provider, and hears nothing from it.
        let session = context.start_event_pipe_session(&[
            EventPipeProviderConfig::new(FIXTURE, WORK, EventLevel::INFORMATIONAL),
            EventPipeProviderConfig::new(OWN, u64::MAX, EventLevel::VERBOSE),
        ])?;
        // Reports each provider that is created from now on.
        context.set_event_mask(EventMask::EVENT_PIPE)?;
        let shared = Arc::new(Shared {
            session: Mutex::new(Some(session)),
            beat,
            stop_session: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });
        let beater = thread::spawn({
            let shared = Arc::clone(&shared);
            move || write_beats(&shared)
        });
        Ok(Self {
            shared,
            beater: Mutex::new(Some(beater)),
            echo,
            parts,
            own,
            fixture: AtomicUsize::new(0),
            created: AtomicUsize::new(0),
            own_created: AtomicBool::new(false),
            work: AtomicUsize::new(0),
            sum: AtomicI64::new(0),
            named: AtomicUsize::new(0),
            stops: AtomicUsize::new(0),
            own_delivered: AtomicUsize::new(0),
            runtime: AtomicUsize::new(0),
            other: AtomicUsize::new(0),
            echoed: AtomicUsize::new(0),
            errors: AtomicUsize::new(0),
        })
    }

    fn event_pipe_provider_created(
        &self,
        context: &EventPipeContext<'_>,
        event: EventPipeProviderCreated,
    ) -> Result {
        self.created.fetch_add(1, Ordering::Relaxed);
        if event.provider == self.own {
            self.own_created.store(true, Ordering::Relaxed);
        }
        // The name is asked for here, once, and the provider is known by its number
        // from then on: the source of the fixture lives as long as the process.
        if context.provider_name()? == FIXTURE {
            self.fixture
                .store(event.provider.as_raw(), Ordering::Release);
        }
        Ok(())
    }

    fn event_pipe_event_delivered(
        &self,
        context: &EventPipeContext<'_>,
        event: EventPipeEventDelivered<'_>,
    ) -> Result {
        // The callback runs inside the write of the event, on the thread that writes
        // it: it takes no lock and waits for nothing.
        if event.provider == self.own {
            self.own_delivered.fetch_add(1, Ordering::Relaxed);
        } else if event.provider.as_raw() != self.fixture.load(Ordering::Acquire) {
            // The runtime says what the process is whenever a session stops, to every
            // session. Its provider was there before the profiler, so it was never
            // reported, and is known by its name.
            let counter = match context.provider_name() {
                Ok(name) if name == RUNTIME => &self.runtime,
                _ => &self.other,
            };
            counter.fetch_add(1, Ordering::Relaxed);
        } else if event.event_id == 1 {
            if self.work(&event).is_err() {
                self.errors.fetch_add(1, Ordering::Relaxed);
            }
        } else if event.event_id == 4 {
            // The thread of the profiler stops the session: this callback cannot.
            self.stops.fetch_add(1, Ordering::Relaxed);
            self.shared.stop_session.store(true, Ordering::Release);
        } else {
            self.other.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    fn shutdown(&self) -> Result {
        // The runtime can no longer be called. The thread of the profiler finds that out
        // from its event, and is gone before this callback returns.
        self.shared.stop.store(true, Ordering::Release);
        let beats = lock(&self.beater)
            .take()
            .and_then(|beater| beater.join().ok())
            .unwrap_or_default();
        let count = |counter: &AtomicUsize| counter.load(Ordering::Relaxed);
        println!(
            "SDK_EVENTPIPE_PROVIDERS created={} fixture={} own={}",
            count(&self.created),
            count(&self.fixture) != 0,
            self.own_created.load(Ordering::Relaxed)
        );
        println!(
            "SDK_EVENTPIPE_DELIVERED work={} sum={} named={} stops={} own={} runtime={} other={} \
             errors={}",
            count(&self.work),
            self.sum.load(Ordering::Relaxed),
            count(&self.named),
            count(&self.stops),
            count(&self.own_delivered),
            count(&self.runtime),
            count(&self.other),
            count(&self.errors)
        );
        println!(
            "SDK_SHUTDOWN echo={} beats={} errors={} stopped={} after_shutdown={}",
            count(&self.echoed),
            beats.written,
            beats.errors,
            beats
                .stopped
                .map_or_else(|| "none".to_string(), |stopped| format!("{stopped:?}")),
            beats
                .refused
                .map_or_else(|| "none".to_string(), |error| format!("{error:?}"))
        );
        Ok(())
    }
}

export_profiler!(Events, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
