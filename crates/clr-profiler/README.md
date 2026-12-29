# clr-profiler

Write .NET CLR profilers in Rust.

`clr-profiler` implements the COM class factory, callback vtables, reference counting and lifecycle required by the CoreCLR profiling API.
A profiler implements the `Profiler` trait, overriding only the callbacks it needs, and exports it with `export_profiler!`.
Callbacks receive scoped contexts that expose the runtime, metadata and IL operations valid in that callback.

This crate is part of [clr-profiler-sdk](https://github.com/russcam/clr-profiler-sdk).
It is experimental and pre-1.0; it is tested on Windows and Linux, on x64 and ARM64, with CoreCLR .NET 10 and 11.

## Example

```rust
use clr_profiler::{Result, prelude::*};
use std::sync::atomic::{AtomicUsize, Ordering};

struct JitCounter {
    compiled: AtomicUsize,
}

impl Profiler for JitCounter {
    fn initialize(ctx: &ProfilerContext<'_>) -> Result<Self> {
        println!("CLR {}", ctx.runtime_info().version);
        ctx.set_event_mask(EventMask::JIT_COMPILATION)?;
        Ok(Self {
            compiled: AtomicUsize::new(0),
        })
    }

    fn jit_compilation_started(&self, ctx: &JitContext<'_>, _: JitCompilationStarted) -> Result {
        self.compiled.fetch_add(1, Ordering::Relaxed);
        if let Ok(method) = ctx.method() {
            println!("JIT {}.{}", method.type_name, method.name);
        }
        Ok(())
    }

    fn shutdown(&self) -> Result {
        println!("compiled {} methods", self.compiled.load(Ordering::Relaxed));
        Ok(())
    }
}

// Choose a unique CLSID for your profiler.
export_profiler!(JitCounter, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
```

`clr_profiler::prelude` holds what a `Profiler` implementation's signatures mention: the trait, `export_profiler!`, `EventMask` and the context and event types.
`Result` and `Error` are imported by name, so the glob import never replaces the standard `Result` in your module.

## Building a profiler

Build the crate as a `cdylib` with unwinding panics:

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
clr-profiler = "0.1"

[profile.release]
panic = "unwind"
```

With `panic = "abort"` a panic terminates the profiled process instead of being contained.

On Windows with MSVC, add this `build.rs` so the COM entry points stay exported by name but are excluded from the import library, which avoids linker warning LNK4104:

```rust,ignore
fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo::rustc-link-arg-cdylib=/EXPORT:DllGetClassObject,PRIVATE");
        println!("cargo::rustc-link-arg-cdylib=/EXPORT:DllCanUnloadNow,PRIVATE");
    }
}
```

The linker arguments only apply to Windows MSVC `cdylib` targets, so the same script works on every platform.

Load the profiler by starting the .NET application with `CORECLR_ENABLE_PROFILING=1`, `CORECLR_PROFILER` set to the braced CLSID and `CORECLR_PROFILER_PATH` set to the absolute path of the built library.
No COM registration is required.

## Callback contexts

Callbacks can run concurrently and reentrantly, so `Profiler` implementations must be `Send + Sync`.
Contexts borrow runtime state for the duration of one callback and cannot be stored or sent to other threads.
An `ObjectHandle`, made by `ObjectContext::create_handle`, is the value to keep when an object is needed again later: it can be stored, sent to other threads, and is refused once shutdown has begun.
An `EventPipeEvent`, defined during `initialize`, is kept in the same way and writes an event of the profiler's own EventPipe provider from any callback or thread.
An EventPipe session, started during `initialize`, delivers the events of the providers that it names to `event_pipe_event_delivered`.
`AllocationSampling` reads the allocation samples of the runtime from such a session, with an estimate of the bytes that each sample stands for.
`ThreadSampling` reads the stacks that the runtime's own sampler takes of every managed thread, and `EventPipeContext::function_at` gives the function of a frame.
A profiler that implements `initialize_for_attach` can also be loaded into a process that is already running, where it may ask for the events of `EventMask::ALLOWED_AFTER_ATTACH`.
A `DetachRequester`, taken during initialization, asks the runtime to unload the profiler while the process runs on, which ends with `detach_succeeded`.
`ProfilerContext::set_enter_leave_hooks` has compiled code call `function_enter`, `function_leave` and `function_tail_call`, for the functions that `map_function` selects.
The unsafe `set_fast_enter_leave_hooks` has the code call them itself, through register-preserving stubs, without the helper of the runtime in between.

| Context | Callback | Operations |
| --- | --- | --- |
| `ProfilerContext` | `initialize`, `initialize_for_attach` | Runtime identity, interface capabilities, whether the profiler was attached, event mask, ReJIT and detach requesters, enter and leave hooks, EventPipe providers, events and sessions |
| `JitContext` | `jit_compilation_started` | Method identity, module metadata, IL body and instructions, IL replacement |
| `ModuleContext` | `module_load_finished` | Module identity, metadata, assembly loader definition |
| `ObjectContext` | `object_allocated`, `exception_thrown` | Object size and class, synchronous stack snapshots, object handles |
| `RejitContext` | `get_rejit_parameters` | Method identity and replacement IL |
| `EventPipeContext` | `event_pipe_event_delivered`, `event_pipe_provider_created` | Name of the provider of the event |
| `FunctionContext` | `map_function` | Method identity and module metadata of the function that is being compiled |

`ModuleMetadata`, obtained from a JIT or module context, reads and emits metadata: type and method lookup, module, scope and type snapshots, assembly manifests and references, user strings, type and member references, local signatures and readable IL listings with `ModuleMetadata::il_listing`.
A lookup by name, such as `find_type`, `find_method` or `assembly`, returns `Ok(None)` when the module has no such record, so only a real failure is an error.
Snapshots such as `MethodInfo`, `ModuleInfo` and `AssemblyMetadata` own their data.
Runtime identifiers (`ModuleId`, `FunctionId`, `ClassId`, `ObjectId`, `AssemblyId` and `RejitId`) and metadata `Token`s are distinct types, so one kind cannot be passed where another is expected.
They are observations rather than leases: holding one does not keep a module, type or object alive.
Other native values are typed too: a status is an `HResult` with `is_ok` and `is_err`, and `RuntimeKind`, `GcReason` and `GcGeneration` name the values the runtime reports.
Those three are open types with associated constants rather than enums, so a value added by a newer runtime stays representable: match the constants and add a wildcard arm.

Less common callbacks are exposed as `unsafe` `raw_*` trait methods with the native parameters, and the complete native interfaces are available through `clr_profiler::sys`.

## Event masks

`ProfilerContext::set_event_mask` selects the notifications and startup capabilities the profiler needs with an `EventMask`.
It is a `bitflags` type covering both native words, so flags combine with `|` and the usual set operations such as `contains`, `insert` and `remove` apply.
Each constant is the native flag without its `COR_PRF_` prefix, for example `EventMask::JIT_COMPILATION` and `EventMask::DISABLE_TIERED_COMPILATION`.
Native flags without a constant, such as the deprecated ones, convert from `sys::COR_PRF_MONITOR` and `sys::COR_PRF_HIGH_MONITOR` and are passed to the runtime unchanged.
Enabling events has a runtime cost of its own, so select only what the profiler uses.

## Errors, panics and shutdown

Callbacks return `Result`, and errors are reported to the runtime as failing `HRESULT`s.
A failure reported by the runtime is kept verbatim in `Error::HResult`; `HResult::ok` turns a status from the raw interfaces into a `Result` for `?`.
With the `il` feature, `il::Error` converts into `Error::InvalidIl`, so `?` propagates parser and editor errors from a callback.
An `il::Error` has a `kind()` and, when the failure belongs to a position in the method body or signature, a byte `offset()`; its message says both.
`Error`, the callback event types and the snapshot types are `#[non_exhaustive]`, so later versions can add variants and fields: match `Error` with a wildcard arm.
The snapshot types implement `Default`, so a test in your own crate can build one and set the fields it needs, and the events, snapshots and errors implement `PartialEq`, `Eq` and `Hash`.
A panic in a callback is caught at the native boundary and disables further user callbacks, so the host process keeps running.
When the runtime shuts down, the SDK stops admitting new runtime operations and waits for in-flight ones before calling `Profiler::shutdown`.
Later queries return `Error::Shutdown`, which is the signal to stop work rather than a fault to report.
`Error::InvalidState` names an operation the current callback does not allow, such as reading metadata for a module that failed to load, and `Error::InvalidNativeData` reports a success from the runtime whose data breaks the native contract.

## Unsafe operations

Operations whose correctness the SDK cannot check are `unsafe` and document their obligations, including arbitrary IL replacement, metadata emission that depends on token validity, ReJIT requests from profiler threads and raw interface access.
`JitContext::replace_return_i32` is a checked alternative for the narrow case it supports.

## Features

- `il` (default): IL decoding, editing and diagnostics (`clr_profiler::il`, re-exporting [`clr-profiler-il`](https://docs.rs/clr-profiler-il)) and the managed assembly loader.

## More information

The repository contains [runnable examples](https://github.com/russcam/clr-profiler-sdk/tree/main/examples) and guides covering [callback contracts](https://github.com/russcam/clr-profiler-sdk/blob/main/docs/callbacks.md), the [safety model](https://github.com/russcam/clr-profiler-sdk/blob/main/docs/safety.md), [IL rewriting](https://github.com/russcam/clr-profiler-sdk/blob/main/docs/il.md) and [platform support](https://github.com/russcam/clr-profiler-sdk/blob/main/docs/compatibility.md).

## License

Licensed under the Apache License, Version 2.0.
Raw callback documentation generated from the .NET runtime headers is licensed under the MIT License.
See `LICENSE`, `LICENSE-DOTNET-MIT` and `NOTICE` in the package.
