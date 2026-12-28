// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Count JIT notifications and resolve method metadata through callback-scoped contexts.
use clr_profiler::{Result, prelude::*};
use std::sync::atomic::{AtomicUsize, Ordering};
#[derive(Default)]
struct JitProfiler {
    compilations: AtomicUsize,
}
impl Profiler for JitProfiler {
    fn initialize(ctx: &ProfilerContext<'_>) -> Result<Self> {
        println!("SDK_INITIALIZED runtime={}", ctx.runtime_info().version);
        ctx.set_event_mask(EventMask::JIT_COMPILATION)?;
        Ok(Self::default())
    }
    fn jit_compilation_started(&self, ctx: &JitContext<'_>, _: JitCompilationStarted) -> Result {
        self.compilations.fetch_add(1, Ordering::Relaxed);
        // Metadata may be unavailable for dynamic methods or unsafe-to-block callbacks.
        if let Ok(method) = ctx.method()
            && method.type_name.as_str() == "RuntimeFixture.Program"
        {
            println!("SDK_METHOD {}.{}", method.type_name, method.name);
        }
        Ok(())
    }
    fn shutdown(&self) -> Result {
        println!(
            "SDK_SHUTDOWN jit={}",
            self.compilations.load(Ordering::Relaxed)
        );
        Ok(())
    }
}
export_profiler!(JitProfiler, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
