// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Find where the threads of an application spend their time from the thread samples of
//! the runtime.
//!
//! The profiler starts an EventPipe session on the runtime's sample profiler. About once
//! a millisecond a thread of the runtime suspends the runtime, walks the stack of every
//! managed thread and delivers each stack here. The profiler names the function of
//! every frame while the runtime is still suspended, which is the only place where the
//! runtime keeps the code of a frame from being unloaded during the lookup, and counts.
//!
//! A sample is taken of a thread whether it runs or waits. A sample says which of the
//! two it found, and only the samples of threads that were running managed code are
//! counted as time on the processor.
//!
//! See docs/cpu-sampling.md and docs/decisions/0007-cpu-sampling.md.
use clr_profiler::{Result, ThreadId, ThreadSample, ThreadSampleKind, ThreadSampling, prelude::*};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
};

/// The type of the fixture whose functions are reported one by one.
const WORK: &str = "CpuSamplingWork.";

/// What the samples say of one function.
#[derive(Default, Clone, Copy)]
struct Tally {
    /// The samples that found a thread running here, in this function itself.
    own: u64,
    /// The samples that have the function anywhere in the stack, and how many of
    /// them found the thread outside managed code, which is where a thread waits.
    total: u64,
    waiting: u64,
}

/// What the delivery of samples keeps. Only the sampling thread of the runtime touches
/// it until shutdown, so the lock that guards it is never waited for.
#[derive(Default)]
struct Samples {
    /// The function of each address that was looked up, so that a frame that is seen
    /// again costs no call into the runtime while the runtime is suspended. An entry
    /// outlives the code that it is of, which is wrong only for code that is unloaded
    /// and whose memory is used again.
    addresses: HashMap<usize, Option<FunctionId>>,
    functions: HashMap<FunctionId, Tally>,
    /// The functions of the stack that is being counted.
    stack: Vec<FunctionId>,
    samples: u64,
    managed: u64,
    external: u64,
    frames: u64,
    /// The frames that the runtime has no function for.
    unresolved: u64,
    errors: u64,
    /// The threads that were sampled, and the threads that delivered a sample.
    threads: HashSet<ThreadId>,
    deliverers: HashSet<thread::ThreadId>,
    /// The samples that were delivered while the runtime said that it was suspended,
    /// and the ones that were not.
    suspended: u64,
    running: u64,
}

impl Samples {
    fn add(&mut self, context: &EventPipeContext<'_>, sample: &ThreadSample<'_>, suspended: bool) {
        self.samples += 1;
        self.frames += sample.stack.len() as u64;
        self.threads.insert(sample.thread);
        self.deliverers.insert(thread::current().id());
        if suspended {
            self.suspended += 1;
        } else {
            self.running += 1;
        }
        let managed = sample.kind == ThreadSampleKind::MANAGED;
        if managed {
            self.managed += 1;
        } else if sample.kind == ThreadSampleKind::EXTERNAL {
            self.external += 1;
        }

        self.stack.clear();
        for (depth, &address) in sample.stack.frames().iter().enumerate() {
            let function = match self.addresses.get(&address) {
                Some(function) => *function,
                None => match context.function_at(sample.stack, depth) {
                    Ok(function) => {
                        self.addresses.insert(address, function);
                        function
                    }
                    Err(_) => {
                        self.errors += 1;
                        None
                    }
                },
            };
            let Some(function) = function else {
                self.unresolved += 1;
                continue;
            };
            if depth == 0 && managed {
                self.functions.entry(function).or_default().own += 1;
            }
            // A function that calls itself is in the stack once for each call, and in
            // the sample once.
            if !self.stack.contains(&function) {
                self.stack.push(function);
            }
        }
        for function in &self.stack {
            let tally = self.functions.entry(*function).or_default();
            tally.total += 1;
            tally.waiting += u64::from(!managed);
        }
    }
}

struct Sampler {
    sampling: ThreadSampling,
    samples: Mutex<Samples>,
    /// The name of every function that was compiled, which is known when it is
    /// compiled and cannot be asked for when a sample arrives. A thread holds the lock
    /// for one insertion and calls nothing while it does.
    names: Mutex<HashMap<FunctionId, String>>,
    /// Whether the runtime has said that it is suspended and not yet that it resumes.
    suspended: AtomicBool,
    passed_over: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Profiler for Sampler {
    fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
        println!(
            "SDK_INITIALIZED runtime={} event_pipe={}",
            context.runtime_info().version,
            context.capabilities().event_pipe,
        );
        // The suspensions are asked for only to show where the samples are delivered.
        context.set_event_mask(EventMask::JIT_COMPILATION | EventMask::SUSPENDS)?;
        // The session is never stopped: it ends with the process.
        context.start_event_pipe_session(&[ThreadSampling::SAMPLES])?;
        Ok(Self {
            sampling: ThreadSampling::new(),
            samples: Mutex::default(),
            names: Mutex::default(),
            suspended: AtomicBool::new(false),
            passed_over: AtomicU64::new(0),
        })
    }

    fn jit_compilation_started(
        &self,
        context: &JitContext<'_>,
        event: JitCompilationStarted,
    ) -> Result {
        if !event.safe_to_block {
            return Ok(());
        }
        let method = context.method()?;
        let name = format!("{}.{}", method.type_name, method.name);
        lock(&self.names).insert(event.function_id, name);
        Ok(())
    }

    unsafe fn raw_runtime_suspend_finished(&self) -> Result {
        self.suspended.store(true, Ordering::Release);
        Ok(())
    }

    unsafe fn raw_runtime_resume_started(&self) -> Result {
        self.suspended.store(false, Ordering::Release);
        Ok(())
    }

    fn event_pipe_event_delivered(
        &self,
        context: &EventPipeContext<'_>,
        event: EventPipeEventDelivered<'_>,
    ) -> Result {
        // A sample arrives on the sampling thread of the runtime, with every managed
        // thread stopped until this returns. Nothing here waits for a managed thread:
        // the lock is held by this thread or, once, by the thread that shuts down.
        let Some(sample) = self.sampling.sample(context, &event)? else {
            self.passed_over.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        };
        let suspended = self.suspended.load(Ordering::Acquire);
        lock(&self.samples).add(context, &sample, suspended);
        Ok(())
    }

    fn shutdown(&self) -> Result {
        let samples = std::mem::take(&mut *lock(&self.samples));
        let names = std::mem::take(&mut *lock(&self.names));
        let name = |function: &FunctionId| names.get(function).map_or("unnamed", String::as_str);

        // Where the processor went: the function that the most samples found a thread
        // running in.
        let top = samples
            .functions
            .iter()
            .max_by_key(|(function, tally)| (tally.own, name(function)));
        match top {
            Some((function, tally)) => {
                println!("SDK_CPU_TOP function={} own={}", name(function), tally.own);
            }
            None => println!("SDK_CPU_TOP function=none own=0"),
        }
        let mut work: Vec<_> = samples
            .functions
            .iter()
            .map(|(function, tally)| (name(function), tally))
            .filter(|(name, _)| name.starts_with(WORK))
            .collect();
        work.sort_unstable_by_key(|(name, _)| *name);
        for (name, tally) in work {
            println!(
                "SDK_CPU_SAMPLES function={name} own={} total={} waiting={}",
                tally.own, tally.total, tally.waiting
            );
        }
        println!(
            "SDK_SHUTDOWN samples={} managed={} external={} frames={} unresolved={} threads={} \
             deliverers={} suspended={} running={} functions={} passed_over={} errors={}",
            samples.samples,
            samples.managed,
            samples.external,
            samples.frames,
            samples.unresolved,
            samples.threads.len(),
            samples.deliverers.len(),
            samples.suspended,
            samples.running,
            samples.functions.len(),
            self.passed_over.load(Ordering::Relaxed),
            samples.errors,
        );
        Ok(())
    }
}

export_profiler!(Sampler, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
