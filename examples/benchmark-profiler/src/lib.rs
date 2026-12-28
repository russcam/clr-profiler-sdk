// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Minimal event configuration used by the process benchmark harness.
use clr_profiler::{Result, prelude::*};
use std::sync::atomic::{AtomicU64, Ordering};
#[derive(Default)]
struct Benchmark {
    jit: AtomicU64,
}
impl Profiler for Benchmark {
    fn initialize(ctx: &ProfilerContext<'_>) -> Result<Self> {
        ctx.set_event_mask(if std::env::var("SDK_BENCH_JIT").as_deref() == Ok("1") {
            EventMask::JIT_COMPILATION
        } else {
            EventMask::empty()
        })?;
        println!("BENCH_INITIALIZED");
        Ok(Self::default())
    }
    fn jit_compilation_started(&self, _: &JitContext<'_>, _: JitCompilationStarted) -> Result {
        self.jit.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    fn shutdown(&self) -> Result {
        println!("BENCH_SHUTDOWN jit={}", self.jit.load(Ordering::Relaxed));
        Ok(())
    }
}
export_profiler!(Benchmark, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
