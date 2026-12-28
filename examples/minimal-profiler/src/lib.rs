// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Minimal lifecycle and runtime-information profiler using the public SDK.
use clr_profiler::{Result, prelude::*};

struct MinimalProfiler;

impl Profiler for MinimalProfiler {
    fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
        println!("SDK_INITIALIZED runtime={}", context.runtime_info().version);
        Ok(Self)
    }
    fn shutdown(&self) -> Result {
        println!("SDK_SHUTDOWN");
        Ok(())
    }
}

export_profiler!(
    MinimalProfiler,
    clsid = "B74E3B42-182D-4E43-89C0-37E954B81820"
);
