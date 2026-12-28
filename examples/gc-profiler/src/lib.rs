// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Observe garbage collection starts and completions with generation information.
use clr_profiler::{GarbageCollectionStarted, prelude::*};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};
#[derive(Default)]
struct Collections {
    count: AtomicUsize,
    started: Mutex<Option<Instant>>,
    nanos: AtomicUsize,
}
impl Profiler for Collections {
    fn initialize(ctx: &ProfilerContext<'_>) -> Result<Self> {
        println!("SDK_INITIALIZED runtime={}", ctx.runtime_info().version);
        ctx.set_event_mask(EventMask::GC)?;
        Ok(Self::default())
    }
    fn garbage_collection_started(&self, event: GarbageCollectionStarted<'_>) -> Result {
        self.count.fetch_add(1, Ordering::Relaxed);
        // This lock covers only GC lifecycle timestamps; never call CLR while holding it.
        *self.started.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
        println!(
            "SDK_GC generations={:?} reason={:?}",
            event.generations, event.reason
        );
        Ok(())
    }
    fn garbage_collection_finished(&self) -> Result {
        if let Some(start) = self
            .started
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            self.nanos.fetch_add(
                start.elapsed().as_nanos().min(usize::MAX as u128) as usize,
                Ordering::Relaxed,
            );
        }
        Ok(())
    }
    fn shutdown(&self) -> Result {
        println!(
            "SDK_SHUTDOWN collections={} duration_ns={}",
            self.count.load(Ordering::Relaxed),
            self.nanos.load(Ordering::Relaxed)
        );
        Ok(())
    }
}
export_profiler!(Collections, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
