// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Observe managed exceptions and resolve their types during the exception callback.
use clr_profiler::{ExceptionThrown, ObjectContext, prelude::*};
use std::sync::atomic::{AtomicUsize, Ordering};
#[derive(Default)]
struct Exceptions {
    count: AtomicUsize,
    matched: AtomicUsize,
}
impl Profiler for Exceptions {
    fn initialize(ctx: &ProfilerContext<'_>) -> Result<Self> {
        println!("SDK_INITIALIZED runtime={}", ctx.runtime_info().version);
        ctx.set_event_mask(EventMask::EXCEPTIONS)?;
        Ok(Self::default())
    }
    fn exception_thrown(&self, ctx: &ObjectContext<'_>, _: ExceptionThrown) -> Result {
        self.count.fetch_add(1, Ordering::Relaxed);
        if ctx
            .class()
            .is_ok_and(|class| class.name.as_str() == "System.InvalidOperationException")
        {
            self.matched.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }
    fn shutdown(&self) -> Result {
        println!(
            "SDK_SHUTDOWN exceptions={} matched={}",
            self.count.load(Ordering::Relaxed),
            self.matched.load(Ordering::Relaxed)
        );
        Ok(())
    }
}
export_profiler!(Exceptions, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
