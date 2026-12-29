# Run the profiler examples

From the SDK repository root, each profiler has an executable Cargo example:

```sh
cargo run --example minimal-profiler
cargo run --example module-profiler
cargo run --example assembly-loader-profiler -- --dump-il
cargo run --example entry-exit-profiler --release -- --runtime 11 --dump-il
```

The launcher builds that package's native shared library, builds the appropriate C# fixture and any managed helper, and runs the fixture with the profiler loaded.
It streams build and profiler/application output and returns the managed process's exit code.
No manual environment-variable setup is needed.
For `attach-profiler` the launcher starts the fixture without a profiler, waits until it says that it is ready, and asks its runtime over the diagnostics port to load the library, as `dotnet-trace` would.
It does so twice: the first profiler detaches when it has seen the exceptions of a round, and the second is attached once the first has been unloaded.
Building a profiler on its own with `cargo build -p <name> --release` also works.

Requirements: the pinned Rust toolchain, the platform's native linker, a .NET SDK able to build `net10.0`, and a CoreCLR runtime of matching architecture on `PATH`.
The default runtime is the latest installed stable .NET 10 patch; use `--runtime 11` or an exact version such as `--runtime 10.0.16` to select another.
See [compatibility](../docs/compatibility.md) for tested platforms.

| Cargo example name | Managed demonstration |
| --- | --- |
| `minimal-profiler` | Runtime version, initialization and shutdown |
| `module-profiler` | Runtime/module/assembly metadata plus fixture type/method details |
| `jit-profiler` | Method discovery and compilation counts |
| `allocation-profiler` | Allocation count and byte aggregation |
| `handle-profiler` | Objects held by weak, strong and pinned handles across collections, then released from a profiler thread |
| `allocation-sampling-profiler` | Bytes allocated by two marker types, estimated from the runtime's randomized allocation samples or, with `CLR_ALLOCATION_SAMPLING_TICKS=1`, from its allocation ticks |
| `cpu-sampling-profiler` | The function that spends the processor and the thread that waits, found from the thread samples of the runtime's sample profiler |
| `enter-leave-profiler` | How often the functions of two types are entered, left and left by a tail call, counted by hooks in their compiled code; with `CLR_ENTER_LEAVE_FAST=1` the code calls the hooks itself, on the fast path of the runtime |
| `attach-profiler` | A profiler loaded into a fixture that is already running: the exceptions thrown and the allocations sampled after the attach, and none of what came before; a detach on request, and a second attach to the same process |
| `eventpipe-profiler` | Events of an application event source read through an EventPipe session, and events of the profiler's own provider read back by the fixture as a tool would |
| `gc-profiler` | GC generations, collection counts and timing |
| `exception-profiler` | Exception callbacks and type resolution |
| `stack-profiler` | Synchronous stack snapshots |
| `instrumentation-profiler` | Change a managed return value using IL |
| `coverage-profiler` | IL probes at method entry and on every edge of every conditional branch and switch, with hit counts |
| `rejit-profiler` | Recompile a method and wait for the native worker before shutdown |
| `entry-exit-profiler` | Dynamic probe assembly created by a managed startup hook, called on entry and on every way out of a method |
| `assembly-loader-profiler` | Load a helper DLL through injected IL without a startup hook |
| `benchmark-profiler` | Run one benchmark workload; startup is the default |
| `failure-profiler` | Intentional callback panic containment; a panic message is expected |
| `shutdown-race-profiler` | A background callback overlaps shutdown; late queries are rejected |

## Options

Cargo options precede the first `--`; launcher options follow it:

```sh
cargo run --example minimal-profiler -- --help
cargo run --example gc-profiler --release -- --runtime 11
cargo run --example assembly-loader-profiler -- --skip-build --dump-il
cargo run --example minimal-profiler --target-dir "artifacts/custom target"
```

`--skip-build` skips the launcher's native and managed builds.
Cargo still builds the launcher itself.
It requires the corresponding native DLL in the current Cargo profile and the managed Release outputs; omit it after source changes or `cargo clean`.
Managed fixtures always build in Release.
The native library uses the launcher's profile and target directory, including an explicit target triple.

`--dump-il` enables readable IL in the entry/exit and assembly-loader examples.
It prints the execution trace as well as the listings.
`cargo xtask inspect-il` additionally performs the full success/failure/control assertions and saves logs; see [inspecting IL](../docs/il-inspection.md).

A second `--` forwards arguments to the managed fixture.
For example:

```sh
cargo run --example benchmark-profiler -- -- methods
cargo run --example jit-profiler -- --runtime 11 -- --stress
```

The launcher supplies required fixture arguments itself (`--profiled`, `--rejit`, `--coverage` or `--module-metadata` as appropriate).
The benchmark run is a single demonstration, not a statistically meaningful performance result; use [the benchmark harness](../benchmarks/README.md) for measurements.
The failure profiler reads `SDK_FAILURE_MODE` and the benchmark profiler reads `SDK_BENCH_JIT`; the launcher passes both through from your environment.

Profiler configuration is local to child processes.
Inherited profiler paths (including architecture-specific overrides), startup hooks and helper test settings are removed from managed builds and replaced for the fixture only.
Only exact CLR profiling controls and SDK fixture option names are filtered; unrelated runtime/application settings and other vendors' configuration pass through unchanged.
CLR loading controls follow the [runtime's profiling configuration](https://learn.microsoft.com/en-us/dotnet/core/runtime-config/debugging-profiling#enable-profiling).
The entry/exit example sets its hook; the assembly-loader example sets its helper DLL path.
No launcher changes the caller's environment.
Tiered compilation and ReadyToRun are disabled to make the demonstrations deterministic.

## Maintainer checks

```sh
cargo xtask test-examples --runtime 10
cargo xtask test-examples --runtime 11 --skip-build
cargo xtask test-examples --runtime 10 --release
```

These execute every launcher, validate native callback/probe output, and check failure propagation and inherited environment isolation.
Reports go under `artifacts/cargo-examples`.
The shared launcher has unit tests enabled on the minimal-profiler example target and included in `cargo test --workspace`.
Native source remains in each package's `src/lib.rs`; `[[example]]` targets share `examples/run.rs`.
This tooling is excluded from published SDK crates.
