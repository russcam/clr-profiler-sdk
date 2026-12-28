// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Aggregate observed allocation counts and sizes using callback-scoped object access.
use clr_profiler::{ObjectAllocated, ObjectContext, prelude::*};
use std::sync::atomic::{AtomicUsize, Ordering};
#[derive(Default)]
struct Allocations {
    objects: AtomicUsize,
    bytes: AtomicUsize,
}
impl Profiler for Allocations {
    fn initialize(ctx: &ProfilerContext<'_>) -> Result<Self> {
        println!("SDK_INITIALIZED runtime={}", ctx.runtime_info().version);
        ctx.set_event_mask(EventMask::OBJECT_ALLOCATED | EventMask::ENABLE_OBJECT_ALLOCATED)?;
        Ok(Self::default())
    }
    fn object_allocated(&self, ctx: &ObjectContext<'_>, _: ObjectAllocated) -> Result {
        // Aggregate without per-object locks, heap allocation or logging.
        self.objects.fetch_add(1, Ordering::Relaxed);
        if let Ok(size) = ctx.size() {
            self.bytes.fetch_add(size, Ordering::Relaxed);
        }
        Ok(())
    }
    fn shutdown(&self) -> Result {
        println!(
            "SDK_SHUTDOWN allocations={} bytes={}",
            self.objects.load(Ordering::Relaxed),
            self.bytes.load(Ordering::Relaxed)
        );
        Ok(())
    }
}
export_profiler!(Allocations, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
