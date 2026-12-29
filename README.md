# clr-profiler-sdk

[![CI](https://github.com/russcam/clr-profiler-sdk/actions/workflows/ci.yml/badge.svg)](https://github.com/russcam/clr-profiler-sdk/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/clr-profiler.svg)](https://crates.io/crates/clr-profiler)
[![docs.rs](https://img.shields.io/docsrs/clr-profiler)](https://docs.rs/clr-profiler)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![MSRV](https://img.shields.io/badge/rustc-1.100.1+-orange.svg)](rust-toolchain.toml)

Write .NET CLR profilers in Rust.

The SDK implements the COM class factory, callback vtables, reference counting and lifecycle that the CoreCLR profiling API requires, so a profiler only implements the callbacks it needs.
Callbacks receive scoped contexts for runtime, metadata and IL access, and every native operation that cannot be made safe stays `unsafe` with its contract documented.

> [!IMPORTANT]
> This project is experimental and pre-1.0: APIs can change between minor versions.
> It is tested on Windows and Linux (glibc), on x64 and ARM64, with CoreCLR .NET 10 and 11.
> See [compatibility](docs/compatibility.md) for what is and is not supported.

## Features

- **No COM boilerplate.** Implement the `Profiler` trait and export it with `export_profiler!`.
  Unused callbacks have default implementations, and dispatch is static.
- **Scoped runtime access.** Contexts for initialization, JIT compilation, module loads, objects and ReJIT expose only operations valid in that callback, and cannot escape it.
- **Metadata.** Look up types and methods, read module, assembly and reference identities, define user strings, type references, member references and local signatures.
- **IL rewriting.** Decode, edit and encode method bodies with automatic branch, switch and exception-region relocation, replace IL at JIT time or through ReJIT, and print readable IL listings.
- **Managed helper loading.** Load a managed assembly from injected IL without requiring a startup hook.
- **Host stability.** Rust panics are contained at the native boundary, and shutdown drains in-flight runtime operations before the runtime goes away.
- **Complete raw bindings.** All `ICorProfilerCallback` (1-11) and `ICorProfilerInfo` (1-15) interfaces and the metadata import/emit interfaces are available through `clr_profiler::sys`, with layouts checked against the official native headers.

## Crates

| Crate | Description |
| --- | --- |
| [`clr-profiler`](crates/clr-profiler) | The SDK: callback dispatch, scoped contexts, metadata and IL instrumentation. Start here. |
| [`clr-profiler-il`](crates/clr-profiler-il) | CIL method body decoding, label-based editing, encoding and signature parsing. No runtime dependency. |
| [`clr-profiler-sys`](crates/clr-profiler-sys) | Raw profiling and metadata COM interfaces, native types and owning COM references. |

## Quick start

Create a library crate:

```sh
cargo new --lib my-profiler
```

Configure it as a native library in `Cargo.toml`:

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
clr-profiler = "0.1"

[profile.release]
# Required for the SDK to contain panics instead of aborting the host process.
panic = "unwind"
```

On Windows, add a `build.rs` that keeps the COM entry points out of the import library (this avoids MSVC warning LNK4104):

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

Implement the profiler in `src/lib.rs`:

```rust
use clr_profiler::{Result, prelude::*};

struct MyProfiler;

impl Profiler for MyProfiler {
    fn initialize(ctx: &ProfilerContext<'_>) -> Result<Self> {
        println!("CLR {}", ctx.runtime_info().version);
        ctx.set_event_mask(EventMask::JIT_COMPILATION)?;
        Ok(Self)
    }

    fn jit_compilation_started(&self, ctx: &JitContext<'_>, _: JitCompilationStarted) -> Result {
        if let Ok(method) = ctx.method() {
            println!("JIT {}.{}", method.type_name, method.name);
        }
        Ok(())
    }
}

// Use your own unique CLSID.
export_profiler!(MyProfiler, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
```

Build it with `cargo build --release`, then start a .NET application with these environment variables set.
Avoid setting them machine-wide: every .NET process that sees them loads the profiler.

```sh
CORECLR_ENABLE_PROFILING=1 \
CORECLR_PROFILER='{B74E3B42-182D-4E43-89C0-37E954B81820}' \
CORECLR_PROFILER_PATH="$PWD/target/release/libmy_profiler.so" \
dotnet YourApplication.dll
```

On Windows the library is `target\release\my_profiler.dll`, for example in PowerShell:

```powershell
$env:CORECLR_ENABLE_PROFILING = '1'
$env:CORECLR_PROFILER = '{B74E3B42-182D-4E43-89C0-37E954B81820}'
$env:CORECLR_PROFILER_PATH = (Resolve-Path target\release\my_profiler.dll).Path
dotnet YourApplication.dll
```

No COM registration is required.
The [crate documentation](https://docs.rs/clr-profiler) describes the callback contexts, metadata and IL APIs in detail.

## Examples

The [`examples`](examples) directory contains runnable profilers.
Each one builds its native library and a small managed application, then runs the application with the profiler loaded:

```sh
cargo run --example minimal-profiler
cargo run --example module-profiler
cargo run --example entry-exit-profiler -- --dump-il
cargo run --example rejit-profiler --release -- --runtime 11
```

Running the examples requires a .NET SDK that can build `net10.0` projects.

| Example | Demonstrates |
| --- | --- |
| [minimal](examples/minimal-profiler/src/lib.rs) | Registration, runtime identity and shutdown |
| [JIT](examples/jit-profiler/src/lib.rs) | Method and type resolution during JIT compilation |
| [modules](examples/module-profiler/README.md) | Module, metadata scope, assembly and reference snapshots |
| [allocation](examples/allocation-profiler/src/lib.rs) | Lock-free allocation counts and sizes |
| [handles](examples/handle-profiler/src/lib.rs) | Weak, strong and pinned object handles, read again in a later callback and destroyed from a profiler thread |
| [allocation sampling](examples/allocation-sampling-profiler/src/lib.rs) | The bytes that each type allocates, estimated from the allocation samples of the runtime at a cost that does not grow with the number of objects |
| [CPU sampling](examples/cpu-sampling-profiler/src/lib.rs) | Where the threads spend their time, from the stacks that the runtime's own sampler takes about once a millisecond, with the function of each frame looked up while the runtime is suspended |
| [enter-leave](examples/enter-leave-profiler/src/lib.rs) | Enter, leave and tail-call hooks for the functions that a function mapper selects, counted without a lookup, through the runtime's helper or on its fast path |
| [attach](examples/attach-profiler/src/lib.rs) | Loading into a process that is already running, with the data of the request, the events that the runtime allows after attach and an allocation sampling session; then detaching, and attaching again |
| [EventPipe](examples/eventpipe-profiler/src/lib.rs) | An EventPipe session on an event source of the application, and events of the profiler's own provider for `dotnet-trace` and other readers |
| [GC](examples/gc-profiler/src/lib.rs) | Collection generations, counts and durations |
| [exception](examples/exception-profiler/src/lib.rs) | Exception type resolution |
| [stack](examples/stack-profiler/src/lib.rs) | Bounded synchronous stack snapshots |
| [instrumentation](examples/instrumentation-profiler/src/lib.rs) | Replacing a method body at JIT time |
| [coverage](examples/coverage-profiler/src/lib.rs) | Metadata emission, method-entry probes and a probe on every edge of every conditional branch and switch |
| [entry/exit](examples/entry-exit-profiler/README.md) | Calling managed probes on method entry and on every way out, by wrapping the body in try/finally |
| [assembly loader](examples/assembly-loader-profiler/README.md) | Loading a managed helper from injected IL without a startup hook |
| [ReJIT](examples/rejit-profiler/src/lib.rs) | Requesting recompilation from a native worker thread and supplying new IL |

See the [examples guide](examples/README.md) for all launcher options.

## Documentation

- [API documentation](https://docs.rs/clr-profiler)
- [Architecture](docs/architecture.md)
- [Callback and runtime contracts](docs/callbacks.md)
- [Safety model](docs/safety.md)
- [IL and metadata](docs/il.md) and [inspecting IL](docs/il-inspection.md)
- [Stack snapshots and CPU profiling](docs/cpu-sampling.md)
- [Compatibility](docs/compatibility.md)
- [Troubleshooting](docs/troubleshooting.md)
- [Benchmarks](benchmarks/README.md)
- [Roadmap](docs/roadmap.md)

## Contributing

Contributions are welcome.
Please read the [contributing guide](CONTRIBUTING.md) and the [code of conduct](CODE_OF_CONDUCT.md).
Report security vulnerabilities privately as described in the [security policy](SECURITY.md).

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
Portions derived from the .NET runtime and from [clr-profiler](https://github.com/camdenreslink/clr-profiler) are licensed under the MIT License, as identified in [NOTICE](NOTICE) and in source file headers.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project by you shall be licensed as above, without any additional terms or conditions.

## Acknowledgements

This project began as an extraction of the Rust profiler in the [Elastic APM .NET agent](https://github.com/elastic/apm-agent-dotnet), which itself built on [clr-profiler](https://github.com/camdenreslink/clr-profiler) by Camden Reslink and on techniques from [Datadog's .NET tracer](https://github.com/DataDog/dd-trace-dotnet).
Native declarations and documentation are derived from the [.NET runtime](https://github.com/dotnet/runtime) profiling headers.
Thank you to the authors of those projects.
