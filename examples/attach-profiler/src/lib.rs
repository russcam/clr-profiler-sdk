// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Attach to a process that is already running, and count the exceptions that it
//! throws and the allocations that its runtime samples from then on.
//!
//! The runtime loads the profiler when a diagnostics client asks it to, as
//! `dotnet-trace` and the launcher of this example do, and calls
//! [`Profiler::initialize_for_attach`] in place of [`Profiler::initialize`]. The
//! profiler was not there for what happened before, and may ask only for the events
//! that the runtime can turn on in a running process.
use clr_profiler::{AllocationSampling, Error, Result, prelude::*};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Attached {
    exceptions: AtomicUsize,
    markers: AtomicUsize,
    completions: AtomicUsize,
    sampling: AllocationSampling,
    samples: AtomicUsize,
    /// Whether the runtime has EventPipe for profilers, which .NET 5 and later do.
    session: bool,
}

impl Attached {
    fn new(context: &ProfilerContext<'_>) -> Result<Self> {
        context.set_event_mask(EventMask::EXCEPTIONS)?;
        // A session can be started in a running process as it can at startup. It
        // lasts until the runtime stops it when the process exits.
        let session = context.capabilities().event_pipe;
        if session {
            context.start_event_pipe_session(&[AllocationSampling::RANDOMIZED])?;
        }
        Ok(Self {
            exceptions: AtomicUsize::new(0),
            markers: AtomicUsize::new(0),
            completions: AtomicUsize::new(0),
            sampling: AllocationSampling::new(),
            samples: AtomicUsize::new(0),
            session,
        })
    }
}

impl Profiler for Attached {
    /// The same profiler can be loaded when the process starts.
    fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
        let profiler = Self::new(context)?;
        println!(
            "SDK_INITIALIZED runtime={} attached={}",
            context.runtime_info().version,
            context.is_attached()
        );
        Ok(profiler)
    }

    fn initialize_for_attach(context: &ProfilerContext<'_>, client_data: &[u8]) -> Result<Self> {
        // The data comes from another process: take only what is expected.
        let data = std::str::from_utf8(client_data)
            .ok()
            .filter(|text| {
                text.len() <= 64
                    && text
                        .bytes()
                        .all(|byte| byte == b' ' || byte.is_ascii_graphic())
            })
            .ok_or(Error::InvalidInput(
                "the request does not carry a short ASCII text",
            ))?;
        // Allocation callbacks cannot be turned on in a running process, and the SDK
        // says so before the runtime is asked.
        let startup_only = context
            .set_event_mask(EventMask::EXCEPTIONS | EventMask::OBJECT_ALLOCATED)
            .is_err();
        let profiler = Self::new(context)?;
        println!(
            "SDK_INITIALIZED runtime={} attached={} data={data:?} \
             startup_only_refused={startup_only} session={}",
            context.runtime_info().version,
            context.is_attached(),
            profiler.session
        );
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
            self.markers.fetch_add(1, Ordering::Relaxed);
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

    fn shutdown(&self) -> Result {
        println!(
            "SDK_SHUTDOWN exceptions={} markers={} attach_completions={} samples={}",
            self.exceptions.load(Ordering::Relaxed),
            self.markers.load(Ordering::Relaxed),
            self.completions.load(Ordering::Relaxed),
            self.samples.load(Ordering::Relaxed)
        );
        Ok(())
    }
}

export_profiler!(Attached, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
