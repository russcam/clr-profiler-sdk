// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Demonstrate method selection and IL replacement through the public SDK.
use clr_profiler::{Result, prelude::*};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
struct InstrumentationProfiler {
    instrumented: AtomicBool,
}
impl Profiler for InstrumentationProfiler {
    fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
        println!("SDK_INITIALIZED runtime={}", context.runtime_info().version);
        context.set_event_mask(EventMask::JIT_COMPILATION | EventMask::DISABLE_INLINING)?;
        Ok(Self::default())
    }
    fn jit_compilation_started(
        &self,
        context: &JitContext<'_>,
        event: JitCompilationStarted,
    ) -> Result {
        if !event.safe_to_block {
            return Ok(());
        }
        let method = match context.method() {
            Ok(method) => method,
            Err(_) => return Ok(()),
        };
        if method.type_name.as_str() == "BasicFixture.Program" && method.name.as_str() == "Target" {
            context.replace_return_i32(42)?;
            self.instrumented.store(true, Ordering::Relaxed);
            println!("SDK_INSTRUMENTED {}.{}", method.type_name, method.name);
        }
        Ok(())
    }
    fn shutdown(&self) -> Result {
        println!(
            "SDK_SHUTDOWN instrumented={}",
            self.instrumented.load(Ordering::Relaxed)
        );
        Ok(())
    }
}
export_profiler!(
    InstrumentationProfiler,
    clsid = "B74E3B42-182D-4E43-89C0-37E954B81820"
);
