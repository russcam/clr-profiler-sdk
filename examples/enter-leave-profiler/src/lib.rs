// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Count how often the functions of two types are entered and left, with the hooks
//! that their compiled code calls.
//!
//! The runtime asks [`Profiler::map_function`] about each function that it compiles.
//! The profiler answers for the functions of the types that it knows with a place in
//! a table, and the runtime compiles calls of the hooks with that place into the
//! function. A hook then has nothing to look up: it counts in the place that it is
//! given. Every other function is compiled without the calls.
//!
//! The runtime calls the hooks through a helper of its own. With
//! `CLR_ENTER_LEAVE_FAST=1` the code of a function calls them itself, through the
//! stubs of the SDK, which is the fast path of the runtime.
use clr_profiler::{EnterLeaveHooks, Error, Result, prelude::*};
use std::{
    num::NonZeroUsize,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

/// The types whose functions call the hooks: one of the fixture, and one that the
/// fixture emits while it runs.
const TYPES: [&str; 2] = ["EnterLeaveWork", "EnterLeaveEmitted"];
/// The functions that the table has room for.
const PLACES: usize = 16;

#[derive(Default)]
struct Counts {
    enter: AtomicU64,
    leave: AtomicU64,
    tail_call: AtomicU64,
}

#[derive(Default)]
struct Hooked {
    /// The functions that call the hooks, in the order in which they were first
    /// compiled. A function is known to the hooks by its place here plus one.
    functions: Mutex<Vec<(FunctionId, String)>>,
    counts: [Counts; PLACES],
    /// The functions that were compiled without hooks.
    skipped: AtomicU64,
    /// The times that the runtime asked again about a function that calls the hooks.
    again: AtomicU64,
    /// The calls of a hook with a value that is no place of the table.
    stray: AtomicU64,
}

impl Hooked {
    /// The counts of the function that calls a hook with `id`.
    fn counts(&self, id: usize) -> Option<&Counts> {
        let counts = id.checked_sub(1).and_then(|place| self.counts.get(place));
        if counts.is_none() {
            self.stray.fetch_add(1, Ordering::Relaxed);
        }
        counts
    }
}

impl Profiler for Hooked {
    fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
        let fast = std::env::var_os("CLR_ENTER_LEAVE_FAST").is_some_and(|on| on == "1");
        if fast {
            // Without a flag for the information of a function, the runtime takes
            // hooks that the code of a function calls itself.
            context.set_event_mask(EventMask::ENTERLEAVE)?;
            // SAFETY: the example is loaded by .NET 10 and 11, whose compiler passes
            // the value of a function where the stubs of the SDK look for it.
            unsafe { context.set_fast_enter_leave_hooks(EnterLeaveHooks::all()) }?;
        } else {
            // The first flag has the compiler emit the calls, and the second has the
            // runtime make them through a helper that keeps the registers of the
            // function.
            context.set_event_mask(EventMask::ENTERLEAVE | EventMask::ENABLE_FRAME_INFO)?;
            context.set_enter_leave_hooks(EnterLeaveHooks::all())?;
        }
        println!(
            "SDK_INITIALIZED runtime={} hooks=enter,leave,tail_call path={}",
            context.runtime_info().version,
            if fast { "fast" } else { "with-info" }
        );
        Ok(Self::default())
    }

    fn map_function(
        &self,
        context: &FunctionContext<'_>,
        function: FunctionId,
    ) -> Result<FunctionMapping> {
        let method = context.method()?;
        if !TYPES.contains(&method.type_name.as_str()) {
            self.skipped.fetch_add(1, Ordering::Relaxed);
            return Ok(FunctionMapping::Skip);
        }
        // This lock is never taken in a hook, which must not wait.
        let mut functions = self
            .functions
            .lock()
            .map_err(|_| Error::InvalidState("the table of functions is poisoned"))?;
        // The runtime asks again when it compiles a function another time, and has
        // to be given the same answer.
        let place = match functions.iter().position(|(known, _)| *known == function) {
            Some(place) => {
                self.again.fetch_add(1, Ordering::Relaxed);
                place
            }
            None if functions.len() < PLACES => {
                functions.push((function, format!("{}.{}", method.type_name, method.name)));
                functions.len() - 1
            }
            None => return Ok(FunctionMapping::Skip),
        };
        Ok(NonZeroUsize::new(place + 1).map_or(FunctionMapping::Skip, FunctionMapping::HookAs))
    }

    fn function_enter(&self, id: usize) {
        if let Some(counts) = self.counts(id) {
            counts.enter.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn function_leave(&self, id: usize) {
        if let Some(counts) = self.counts(id) {
            counts.leave.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn function_tail_call(&self, id: usize) {
        if let Some(counts) = self.counts(id) {
            counts.tail_call.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn shutdown(&self) -> Result {
        let functions = self
            .functions
            .lock()
            .map_err(|_| Error::InvalidState("the table of functions is poisoned"))?;
        let mut lines: Vec<String> = functions
            .iter()
            .zip(&self.counts)
            .map(|((_, name), counts)| {
                format!(
                    "SDK_HOOKS function={name} enter={} leave={} tail_call={}",
                    counts.enter.load(Ordering::Relaxed),
                    counts.leave.load(Ordering::Relaxed),
                    counts.tail_call.load(Ordering::Relaxed)
                )
            })
            .collect();
        lines.sort();
        for line in lines {
            println!("{line}");
        }
        println!(
            "SDK_SHUTDOWN hooked={} skipped={} compiled_again={} stray={}",
            functions.len(),
            self.skipped.load(Ordering::Relaxed),
            self.again.load(Ordering::Relaxed),
            self.stray.load(Ordering::Relaxed)
        );
        Ok(())
    }
}

export_profiler!(Hooked, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
