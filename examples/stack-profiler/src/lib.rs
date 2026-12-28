// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Event-triggered stack capture; this is not a wall-clock CPU sampler.
use clr_profiler::{ExceptionThrown, ObjectContext, StackFrame, prelude::*};
use std::sync::atomic::{AtomicUsize, Ordering};
#[derive(Default)]
struct Stacks {
    samples: AtomicUsize,
    frames: AtomicUsize,
    unsupported: AtomicUsize,
}
impl Profiler for Stacks {
    fn initialize(ctx: &ProfilerContext<'_>) -> Result<Self> {
        println!("SDK_INITIALIZED runtime={}", ctx.runtime_info().version);
        ctx.set_event_mask(EventMask::EXCEPTIONS | EventMask::ENABLE_STACK_SNAPSHOT)?;
        Ok(Self::default())
    }
    fn exception_thrown(&self, ctx: &ObjectContext<'_>, _: ExceptionThrown) -> Result {
        let mut frames = [StackFrame::default(); 64];
        match ctx.stack_snapshot(&mut frames) {
            Ok(sample) => {
                self.samples.fetch_add(1, Ordering::Relaxed);
                self.frames.fetch_add(sample.frames, Ordering::Relaxed);
            }
            Err(_) => {
                self.unsupported.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(())
    }
    fn shutdown(&self) -> Result {
        println!(
            "SDK_SHUTDOWN samples={} frames={} unavailable={}",
            self.samples.load(Ordering::Relaxed),
            self.frames.load(Ordering::Relaxed),
            self.unsupported.load(Ordering::Relaxed)
        );
        Ok(())
    }
}
export_profiler!(Stacks, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
