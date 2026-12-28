// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Exercise shutdown overlapping callbacks and native metadata operations.
//! Regression fixture: a managed background JIT callback outlives shutdown entry.
use clr_profiler::{Error, Result, prelude::*};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

static STATE: AtomicU32 = AtomicU32::new(0);

#[unsafe(no_mangle)]
/// Read the fixture's atomic progress bits for the managed shutdown-overlap assertions.
pub extern "C" fn shutdown_race_state() -> u32 {
    STATE.load(Ordering::Acquire)
}

struct ShutdownRace;
impl Profiler for ShutdownRace {
    fn initialize(ctx: &ProfilerContext<'_>) -> Result<Self> {
        ctx.set_event_mask(EventMask::JIT_COMPILATION)?;
        Ok(Self)
    }

    fn jit_compilation_started(&self, ctx: &JitContext<'_>, _: JitCompilationStarted) -> Result {
        let Ok(method) = ctx.method() else {
            return Ok(());
        };
        if method.type_name.as_str() != "ShutdownFixture.Program"
            || method.name.as_str() != "RaceTarget"
        {
            return Ok(());
        }
        STATE.store(1, Ordering::Release);
        wait_for(2)?;
        // The gate must already be closed although this callback started earlier.
        if !matches!(ctx.method(), Err(Error::Shutdown)) {
            STATE.store(4, Ordering::Release);
            return Err(Error::InvalidState(
                "a runtime query was admitted after shutdown began",
            ));
        }
        println!("SHUTDOWN_QUERY_REJECTED");
        STATE.store(3, Ordering::Release);
        Ok(())
    }

    fn shutdown(&self) -> Result {
        STATE.store(2, Ordering::Release);
        // Deliberately wait for user code, not an active runtime operation.
        // A gate held around whole callbacks would deadlock this regression.
        wait_for(3)?;
        println!("SHUTDOWN_RACE_PASSED");
        Ok(())
    }
}

fn wait_for(expected: u32) -> Result {
    let deadline = Instant::now() + Duration::from_secs(10);
    while STATE.load(Ordering::Acquire) != expected {
        if Instant::now() >= deadline {
            return Err(Error::InvalidState(
                "timed out waiting for the other callback",
            ));
        }
        std::thread::yield_now();
    }
    Ok(())
}

export_profiler!(ShutdownRace, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
