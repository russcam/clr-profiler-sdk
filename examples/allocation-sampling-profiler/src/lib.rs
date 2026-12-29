// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Estimate what each type allocates from the allocation samples of the runtime.
//!
//! The profiler starts an EventPipe session on the runtime's own provider and reads
//! the samples that the runtime delivers on the allocating thread. By default it asks
//! for the randomized samples of .NET 10 and later. With
//! `CLR_ALLOCATION_SAMPLING_TICKS=1` it asks for the allocation ticks that every
//! runtime writes.
//!
//! An allocating profiler would use `ObjectAllocated` to see every object, at a cost
//! for every object. A sample costs nothing for the objects that are not sampled.
use clr_profiler::{
    AllocationKind, AllocationSample, AllocationSampleSource, AllocationSampling, EventStack,
};
use clr_profiler::{Result, prelude::*};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// The types that the fixture allocates a known volume of.
const SMALL: &str = "AllocationSamplingFixture.SmallMarker";
const LARGE: &str = "AllocationSamplingFixture.LargeMarker[]";

/// What the samples of one type add up to, kept without a lock: a sample is delivered
/// inside the allocation that it is of.
struct Tally {
    samples: AtomicU64,
    /// The bytes that the samples stand for, each rounded to a whole byte.
    estimated: AtomicU64,
    smallest: AtomicU64,
    largest: AtomicU64,
    /// One bit for each heap that a sample was on.
    kinds: AtomicU32,
    /// The samples that came with the stack of the allocation.
    stacks: AtomicU64,
    /// The first class that a sample named, and how many named another.
    class: AtomicUsize,
    other_classes: AtomicU64,
}

impl Tally {
    const fn new() -> Self {
        Self {
            samples: AtomicU64::new(0),
            estimated: AtomicU64::new(0),
            smallest: AtomicU64::new(u64::MAX),
            largest: AtomicU64::new(0),
            kinds: AtomicU32::new(0),
            stacks: AtomicU64::new(0),
            class: AtomicUsize::new(0),
            other_classes: AtomicU64::new(0),
        }
    }

    fn add(&self, sample: &AllocationSample<'_>, stack: EventStack<'_>) {
        self.samples.fetch_add(1, Ordering::Relaxed);
        self.estimated
            .fetch_add(sample.estimated_bytes().round() as u64, Ordering::Relaxed);
        self.smallest
            .fetch_min(sample.object_size, Ordering::Relaxed);
        self.largest
            .fetch_max(sample.object_size, Ordering::Relaxed);
        self.kinds
            .fetch_or(1 << sample.kind.as_raw().min(31), Ordering::Relaxed);
        if !stack.is_empty() {
            self.stacks.fetch_add(1, Ordering::Relaxed);
        }
        let class = sample.class_id.as_raw();
        if let Err(first) =
            self.class
                .compare_exchange(0, class, Ordering::Relaxed, Ordering::Relaxed)
            && first != class
        {
            self.other_classes.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn report(&self, name: &str) {
        let samples = self.samples.load(Ordering::Relaxed);
        let kinds = self.kinds.load(Ordering::Relaxed);
        let kinds: Vec<_> = (0..32)
            .filter(|kind| kinds & (1 << kind) != 0)
            .map(|kind| format!("{:?}", AllocationKind::from_raw(kind)))
            .collect();
        println!(
            "SDK_ALLOCATION_SAMPLES type={name} samples={samples} estimated={} smallest={} \
             largest={} kinds={} stacks={} other_classes={}",
            self.estimated.load(Ordering::Relaxed),
            if samples == 0 {
                0
            } else {
                self.smallest.load(Ordering::Relaxed)
            },
            self.largest.load(Ordering::Relaxed),
            if kinds.is_empty() {
                "none".into()
            } else {
                kinds.join(",")
            },
            self.stacks.load(Ordering::Relaxed),
            self.other_classes.load(Ordering::Relaxed),
        );
    }
}

struct Samples {
    sampling: AllocationSampling,
    small: Tally,
    large: Tally,
    other: Tally,
    randomized: AtomicU64,
    ticks: AtomicU64,
    /// The events that are not samples, and the ones that could not be read.
    passed_over: AtomicU64,
    errors: AtomicU64,
}

impl Profiler for Samples {
    fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
        let ticks = std::env::var_os("CLR_ALLOCATION_SAMPLING_TICKS").is_some_and(|on| on == "1");
        println!(
            "SDK_INITIALIZED runtime={} event_pipe={} sampling={}",
            context.runtime_info().version,
            context.capabilities().event_pipe,
            if ticks { "ticks" } else { "randomized" },
        );
        // The session is never stopped: it ends with the process.
        context.start_event_pipe_session(&[if ticks {
            AllocationSampling::TICKS
        } else {
            AllocationSampling::RANDOMIZED
        }])?;
        Ok(Self {
            sampling: AllocationSampling::new(),
            small: Tally::new(),
            large: Tally::new(),
            other: Tally::new(),
            randomized: AtomicU64::new(0),
            ticks: AtomicU64::new(0),
            passed_over: AtomicU64::new(0),
            errors: AtomicU64::new(0),
        })
    }

    fn event_pipe_event_delivered(
        &self,
        context: &EventPipeContext<'_>,
        event: EventPipeEventDelivered<'_>,
    ) -> Result {
        // This runs on the allocating thread, inside the allocation: it compares and
        // counts, and neither allocates a string nor takes a lock.
        let sample = match self.sampling.sample(context, &event) {
            Ok(Some(sample)) => sample,
            Ok(None) => {
                self.passed_over.fetch_add(1, Ordering::Relaxed);
                return Ok(());
            }
            Err(error) => {
                self.errors.fetch_add(1, Ordering::Relaxed);
                return Err(error);
            }
        };
        match sample.source {
            AllocationSampleSource::Randomized { .. } => &self.randomized,
            AllocationSampleSource::Tick { .. } => &self.ticks,
            _ => &self.errors,
        }
        .fetch_add(1, Ordering::Relaxed);
        if sample.is_type(SMALL) {
            &self.small
        } else if sample.is_type(LARGE) {
            &self.large
        } else {
            &self.other
        }
        .add(&sample, event.stack);
        Ok(())
    }

    fn shutdown(&self) -> Result {
        self.small.report("small");
        self.large.report("large");
        self.other.report("other");
        println!(
            "SDK_SHUTDOWN randomized={} ticks={} passed_over={} errors={}",
            self.randomized.load(Ordering::Relaxed),
            self.ticks.load(Ordering::Relaxed),
            self.passed_over.load(Ordering::Relaxed),
            self.errors.load(Ordering::Relaxed),
        );
        Ok(())
    }
}

export_profiler!(Samples, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
