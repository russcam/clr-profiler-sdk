// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Demonstrate requesting recompilation and supplying replacement IL through ReJIT callbacks.
//! Fixture-specific ReJIT example. RuntimeFixture keeps its module loaded and
//! waits for the worker's completion before shutdown; see docs/callbacks.md.
use clr_profiler::{ModuleId, RejitCompilationFinished, RejitContext, Token, prelude::*};
use std::sync::{
    Mutex,
    mpsc::{SyncSender, sync_channel},
};
use std::thread::JoinHandle;
static WORKER: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
#[derive(Default)]
struct Rejit {
    sender: Mutex<Option<SyncSender<(ModuleId, Token)>>>,
}
impl Profiler for Rejit {
    fn initialize(&self, ctx: &ProfilerContext<'_>) -> Result {
        ctx.set_event_mask(
            EventMask::ENABLE_REJIT | EventMask::JIT_COMPILATION | EventMask::DISABLE_INLINING,
        )?;
        // SAFETY: this example's fixture uses a noncollectible main module and waits
        // for sdk_rejit_worker_finished before exiting. No worker survives shutdown.
        let requester = unsafe { ctx.rejit_requester() }?;
        let (sender, receiver) = sync_channel(1);
        *self.sender.lock().unwrap() = Some(sender);
        *WORKER.lock().unwrap() = Some(std::thread::spawn(move || {
            if let Ok(method) = receiver.recv() {
                // SAFETY: profiler-created thread, no CLR locks, stable fixture module.
                match unsafe { requester.request(&[method]) } {
                    Ok(()) => println!("SDK_REJIT_REQUESTED"),
                    Err(e) => eprintln!("SDK_REJIT_ERROR {e}"),
                }
            }
        }));
        println!("SDK_INITIALIZED runtime={}", ctx.runtime_info().version);
        Ok(())
    }
    fn jit_compilation_started(&self, ctx: &JitContext<'_>, _: JitCompilationStarted) -> Result {
        if let Ok(method) = ctx.method()
            && method.type_name.as_str() == "RuntimeFixture.Program"
            && method.name.as_str() == "Target"
            && let Some(sender) = self.sender.lock().unwrap().take()
        {
            let _ = sender.try_send((method.module_id, method.token));
        }
        Ok(())
    }
    fn get_rejit_parameters(&self, ctx: &RejitContext<'_>) -> Result {
        let method = ctx.method()?;
        if method.type_name.as_str() == "RuntimeFixture.Program" && method.name.as_str() == "Target"
        {
            ctx.replace_return_i32(42)?;
            println!("SDK_REJIT_PARAMETERS");
        }
        Ok(())
    }
    fn rejit_compilation_finished(&self, event: RejitCompilationFinished) -> Result {
        println!("SDK_REJIT_FINISHED status={}", event.status);
        Ok(())
    }
    fn shutdown(&self) -> Result {
        if let Some(worker) = WORKER.lock().unwrap().take() {
            // The test fixture established that the thread finished before exiting.
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
        println!("SDK_SHUTDOWN");
        Ok(())
    }
}
#[unsafe(no_mangle)]
/// Report whether the tracked ReJIT worker has finished (one), or is absent/running (zero).
pub extern "C" fn sdk_rejit_worker_finished() -> i32 {
    WORKER
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .is_some_and(|w| w.is_finished()) as i32
}
export_profiler!(Rejit, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
