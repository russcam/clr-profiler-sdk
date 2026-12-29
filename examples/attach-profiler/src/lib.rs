// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Attach to a process that is already running, count the exceptions that it throws
//! and the allocations that its runtime samples from then on, and detach again when
//! the request says so.
//!
//! The runtime loads the profiler when a diagnostics client asks it to, as
//! `dotnet-trace` and the launcher of this example do, and calls
//! [`Profiler::initialize_for_attach`] in place of [`Profiler::initialize`]. The
//! profiler was not there for what happened before, and may ask only for the events
//! that the runtime can turn on in a running process.
//!
//! A request whose data is `detach-after-markers=N` makes the profiler ask to be
//! detached when it has seen `N` marker exceptions. The runtime then unloads the
//! library while the process runs on, and the profiler can be attached again.
use clr_profiler::{
    AllocationSampling, DetachRequester, Error, EventPipeSession, Result, prelude::*,
};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

struct Attached {
    exceptions: AtomicUsize,
    markers: AtomicUsize,
    completions: AtomicUsize,
    sampling: AllocationSampling,
    samples: AtomicUsize,
    /// How many marker exceptions to see before detaching, and how to tell the thread
    /// that detaches. A callback only sends: it cannot stop a session.
    detach: Option<(usize, mpsc::Sender<()>)>,
}

impl Attached {
    /// The profiler, and the allocation sampling session that it starts where the
    /// runtime has EventPipe for profilers, which .NET 5 and later do.
    fn new(context: &ProfilerContext<'_>) -> Result<(Self, Option<EventPipeSession>)> {
        context.set_event_mask(EventMask::EXCEPTIONS)?;
        // A session can be started in a running process as it can at startup.
        let session = if context.capabilities().event_pipe {
            Some(context.start_event_pipe_session(&[AllocationSampling::RANDOMIZED])?)
        } else {
            None
        };
        let profiler = Self {
            exceptions: AtomicUsize::new(0),
            markers: AtomicUsize::new(0),
            completions: AtomicUsize::new(0),
            sampling: AllocationSampling::new(),
            samples: AtomicUsize::new(0),
            detach: None,
        };
        Ok((profiler, session))
    }

    fn counts(&self) -> String {
        format!(
            "exceptions={} markers={} attach_completions={} samples={}",
            self.exceptions.load(Ordering::Relaxed),
            self.markers.load(Ordering::Relaxed),
            self.completions.load(Ordering::Relaxed),
            self.samples.load(Ordering::Relaxed)
        )
    }
}

/// What the request asks for: nothing, or a detach after some marker exceptions. The
/// data comes from another process, so anything else is refused.
fn detach_after(client_data: &[u8]) -> Result<Option<usize>> {
    const UNKNOWN: Error = Error::InvalidInput("the request is not one that this profiler knows");
    if client_data.is_empty() {
        return Ok(None);
    }
    std::str::from_utf8(client_data)
        .ok()
        .and_then(|text| text.strip_prefix("detach-after-markers="))
        .and_then(|count| count.parse().ok())
        .filter(|count| (1..=1_000_000).contains(count))
        .map(Some)
        .ok_or(UNKNOWN)
}

/// The thread that detaches the profiler. It stops the session first, which a
/// callback may not do, and then asks the runtime to unload the library.
fn detach_when_told(
    told: mpsc::Receiver<()>,
    session: Option<EventPipeSession>,
    detach: DetachRequester,
) {
    if told.recv().is_err() {
        // The profiler went away without asking.
        return;
    }
    // SAFETY: this thread is the profiler's own and outside every callback, it holds
    // no lock, and the process does not exit meanwhile: the fixture waits for the
    // profiler to be gone before it goes on.
    let stopped = session.map(|session| unsafe { session.stop() });
    // SAFETY: this is the only thread that the profiler starts, and it returns out of
    // the library right after the request, long before the runtime looks. Nothing
    // else calls into the library, and every value of the SDK lives in the profiler,
    // which the runtime drops, or on this thread.
    let requested = unsafe { detach.request_detach(Duration::from_millis(300)) };
    println!("SDK_DETACH_REQUESTED stopped={stopped:?} requested={requested:?}");
}

impl Profiler for Attached {
    /// The same profiler can be loaded when the process starts.
    fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
        let (profiler, session) = Self::new(context)?;
        println!(
            "SDK_INITIALIZED runtime={} attached={} session={}",
            context.runtime_info().version,
            context.is_attached(),
            session.is_some()
        );
        Ok(profiler)
    }

    fn initialize_for_attach(context: &ProfilerContext<'_>, client_data: &[u8]) -> Result<Self> {
        let detach_after = detach_after(client_data)?;
        // Allocation callbacks cannot be turned on in a running process, and the SDK
        // says so before the runtime is asked.
        let startup_only = context
            .set_event_mask(EventMask::EXCEPTIONS | EventMask::OBJECT_ALLOCATED)
            .is_err();
        let (mut profiler, session) = Self::new(context)?;
        println!(
            "SDK_INITIALIZED runtime={} attached={} detach_after={detach_after:?} \
             startup_only_refused={startup_only} session={}",
            context.runtime_info().version,
            context.is_attached(),
            session.is_some()
        );
        if let Some(markers) = detach_after {
            let (tell, told) = mpsc::channel();
            let detach = context.detach_requester();
            // Nothing after this can fail: a profiler that fails to attach is unloaded
            // at once, and may leave no thread behind.
            thread::Builder::new()
                .name("attach-profiler detach".into())
                .spawn(move || detach_when_told(told, session, detach))
                .map_err(|_| Error::InvalidState("the detach thread could not be started"))?;
            profiler.detach = Some((markers, tell));
        }
        Ok(profiler)
    }

    fn attach_complete(&self) -> Result {
        self.completions.fetch_add(1, Ordering::Relaxed);
        println!("SDK_ATTACH_COMPLETE");
        Ok(())
    }

    fn exception_thrown(&self, context: &ObjectContext<'_>, _: ExceptionThrown) -> Result {
        self.exceptions.fetch_add(1, Ordering::Relaxed);
        if context
            .class()
            .is_ok_and(|class| class.name.as_str() == "MarkerException")
        {
            let seen = self.markers.fetch_add(1, Ordering::Relaxed) + 1;
            if let Some((markers, tell)) = &self.detach
                && seen == *markers
            {
                // The thread is waiting, unless it has already been told.
                let _ = tell.send(());
            }
        }
        Ok(())
    }

    fn event_pipe_event_delivered(
        &self,
        context: &EventPipeContext<'_>,
        event: EventPipeEventDelivered<'_>,
    ) -> Result {
        if self.sampling.sample(context, &event)?.is_some() {
            self.samples.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    /// The last callback of a profiler that asked to be detached.
    fn detach_succeeded(&self) -> Result {
        println!("SDK_DETACHED {}", self.counts());
        Ok(())
    }

    /// The last callback of a profiler that stays until the process exits.
    fn shutdown(&self) -> Result {
        println!("SDK_SHUTDOWN {}", self.counts());
        Ok(())
    }
}

impl Drop for Attached {
    /// The runtime releases a detached profiler, and unloads the library next. A
    /// process that exits does not release its profiler.
    fn drop(&mut self) {
        println!("SDK_RELEASED");
    }
}

export_profiler!(Attached, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
