# Troubleshooting

## The profiler does not load

- Use an absolute `CORECLR_PROFILER_PATH` to a library built for the same architecture as the managed process.
- Make sure `CORECLR_PROFILER` is the braced CLSID passed to `export_profiler!`, and `CORECLR_ENABLE_PROFILING=1`.
- Set the variables in the environment of the process being profiled before it starts.
  COM registration is not needed.
- A missing native dependency of the profiler library prevents loading.

To inspect a library on Windows, use `dumpbin /exports profiler.dll` and `dumpbin /dependents profiler.dll`.
On Linux, use `readelf -Ws libprofiler.so` and `ldd libprofiler.so` (only on trusted libraries).
`DllGetClassObject` and `DllCanUnloadNow` must be exported.

Use `dotnet --list-runtimes` to check which runtime actually runs the application, because runtime roll-forward can select a different version than expected.

`cargo xtask test-clr --suite sdk --runtime 10` exercises loading with deterministic assertions and writes output to `artifacts/sdk/<os>-<runtime>/`.

## Linker warning LNK4104 on Windows

Copy [`examples/build.rs`](../examples/build.rs) into your profiler crate as `build.rs`.
It marks `DllGetClassObject` and `DllCanUnloadNow` as `PRIVATE` for the import library while keeping the named DLL exports the CLR needs.
If you already have a build script, merge its `cargo::rustc-link-arg-cdylib` lines into yours.
`cargo xtask test-exports --library path/to/profiler.dll` verifies both the export table and the import library.
Do not add duplicate export directives in object files: rustc already supplies the exports, and MSVC may keep the first non-private declaration and emit LNK4197.

## Debugging native code

Attach Visual Studio, WinDbg, gdb or lldb to the `dotnet` process.
Release builds of the examples keep debug symbols.
Set breakpoints on `DllGetClassObject` and on your profiler's `initialize` callback.
Native crashes need a native dump or backtrace: a managed exception handler cannot recover from memory corruption in the profiler.

## Callback errors

Metadata may be unavailable for dynamic methods and in callbacks that are not safe to block; treat those `HRESULT`s as recoverable.
ReJIT requests can fail per method: observe `ReJITError` and compilation-finished events as well as the request result.
Never block a CLR callback waiting for a worker that can suspend the runtime.

## Panics

Build with `panic = "unwind"`.
A panic in a callback is caught, the error is returned to the runtime, and further user callbacks are disabled.
With `panic = "abort"`, or a panic hook that aborts, a panic terminates the profiled process.
