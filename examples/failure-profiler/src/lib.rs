// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Deliberate failure injection for the real CLR containment tests.
use clr_profiler::prelude::*;
use std::sync::OnceLock;
#[derive(Default)]
struct Failure {
    mode: OnceLock<String>,
}
impl Profiler for Failure {
    fn initialize(&self, ctx: &ProfilerContext<'_>) -> Result {
        println!("FAULT_INITIALIZED");
        let mode = std::env::var("SDK_FAILURE_MODE").unwrap_or_else(|_| "callback-panic".into());
        if mode.as_str() == "initialize-panic" {
            panic!("intentional initialization panic");
        }
        if mode.as_str() == "initialize-error" {
            return Err(clr_profiler::Error::Unsupported(
                "injected initialization failure",
            ));
        }
        self.mode.set(mode).unwrap();
        ctx.set_event_mask(EventMask::JIT_COMPILATION)
    }
    fn jit_compilation_started(&self, ctx: &JitContext<'_>, _: JitCompilationStarted) -> Result {
        if ctx.method().is_ok_and(|m| {
            m.type_name.as_str() == "BasicFixture.Program" && m.name.as_str() == "Target"
        }) {
            println!("FAULT_TRIGGERED");
            if self
                .mode
                .get()
                .is_some_and(|m| m.as_str() == "callback-error")
            {
                return Err(clr_profiler::Error::InvalidState);
            }
            panic!("intentional profiler failure");
        }
        Ok(())
    }
    fn shutdown(&self) -> Result {
        println!("FAULT_USER_SHUTDOWN");
        Ok(())
    }
}
export_profiler!(Failure, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
