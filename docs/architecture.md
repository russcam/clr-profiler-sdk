# Architecture

## Crates

The SDK is split into three crates with a strict dependency direction:

- `clr-profiler-sys` contains the raw ABI: COM interface declarations and vtables, native types and flags, and a small owning COM reference layer.
  It depends only on `bitflags`.
- `clr-profiler-il` parses, edits and encodes CIL method bodies and ECMA-335 signatures.
  It has no runtime state and only uses native type definitions from `clr-profiler-sys`.
- `clr-profiler` is the SDK: callback dispatch, lifecycle, capability negotiation, scoped runtime and metadata access, and instrumentation.
  IL support is behind the default `il` feature.

Metadata import and emission live in `clr-profiler` because the safe operations depend on live CLR callbacks.
A separate metadata crate or procedural-macro crate would add packaging and maintenance cost without an independently useful, stable boundary.

The SDK installs no logger, async executor, background worker, global callback lock or managed assembly.
Those policies belong to the profiler built on top of it.

## Loading and dispatch

The runtime loads the profiler library named by `CORECLR_PROFILER_PATH` and calls `DllGetClassObject` with the CLSID from `CORECLR_PROFILER`.
`export_profiler!` generates that entry point and `DllCanUnloadNow`.

1. `DllGetClassObject` checks the requested CLSID and returns a generic class factory.
2. `CreateInstance` rejects aggregation and creates one callback object, monomorphized for the profiler type.
   It runs no profiler code; the object starts without a profiler value.
   The object keeps a single `IUnknown` identity across all callback interface versions, and atomic `AddRef`/`Release` control its storage.
3. `Initialize` queries the available `ICorProfilerInfo` versions once, copies the runtime identity and calls `Profiler::initialize`, which returns the profiler value, before any other callback is dispatched.
   `InitializeForAttach` does the same for a profiler that the runtime loads into a running process, and calls `Profiler::initialize_for_attach` with the data of the request.
   `ProfilerDetachSucceeded` ends the dispatch as `Shutdown` does, for a profiler that asked the runtime to unload it, and calls `Profiler::detach_succeeded`.
   The object stores that value once and only then starts dispatching; a failed or panicking `Profiler::initialize` leaves it empty and inactive.
   Capability negotiation reflects `QueryInterface` results, not a guessed runtime version.
4. Generated native callbacks call the concrete `Profiler` implementation directly.
   Common events receive callback-scoped contexts; less common events are exposed as `unsafe` `raw_*` methods with the native parameters.
   The enter and leave hooks are not COM callbacks: the runtime is given functions of the dispatch, which find the callback object through a static and call `Profiler::function_enter`, `function_leave` and `function_tail_call`.
   On the fast path it is given assembly stubs of the SDK instead, which keep the registers of the compiled code and call the same functions.
5. A caught panic disables further user dispatch while COM and lifecycle bookkeeping continues.
6. `Shutdown` marks the object inactive, closes runtime-operation admission and drains admitted operations before calling `Profiler::shutdown`.
   The final `Release` owns destruction, including dropping the profiler value.

See [decision 0002](decisions/0002-callback-scopes.md) for the context design and [decision 0003](decisions/0003-shutdown-operations.md) for shutdown ordering.
An object handle, an EventPipe event and an EventPipe session are the values that outlive their callbacks: each owns a reference to the profiling interface and a share of the operation gate, so it is refused after shutdown like a context operation; see [decision 0006](decisions/0006-owned-runtime-handles.md).

## Bindings and generated code

`crates/clr-profiler-sys/bindings/*.rs.in` declare the COM interfaces in a compact form.
`cargo xtask generate-bindings` turns them into transparent owning wrappers and `repr(C)` vtables using the system calling convention, and generates the raw callback trait methods and static callback dispatch in `clr-profiler`.
The generator also refreshes the newest profiling interfaces from the pinned `corprof.idl`, imports native method and parameter documentation, and emits ABI tests and native probes.
Generated output is checked in, so normal builds never run code generation.

Interface versions live together by family: `icor_profiler_callback` contains callbacks 1-11 and `icor_profiler_info` contains info interfaces 1-15.
Shared native values live in `ffi.rs`.
Raw integer enumerations are open newtypes or `bitflags`, so new runtime values and flag combinations are representable.

The tests compare interface identities, vtable slots, argument classes and structure layouts with the official native headers; on Windows, `cargo xtask test-abi` also compiles native probes against those headers.
See [decision 0001](decisions/0001-com-ownership.md) for the ownership layer.

## Metadata and assemblies

`ModuleMetadata` is a callback-scoped view of one module's metadata.
It provides type and method lookup and enumeration, owned module, scope, type and assembly snapshots, and metadata emission.

Assembly identity belongs to `ModuleMetadata`, alongside the other scope queries.
`assembly()` returns an optional owned manifest snapshot and `assembly_references()` enumerates owned reference snapshots.
They are separate types because the native data differs: definitions have a full key and hash algorithm, while references can carry a full key or a token and an optional hash blob.
This avoids exposing caller-managed `ASSEMBLYMETADATA` buffers to ordinary consumers.
Reference enumeration does not resolve assemblies or apply matching policy.
The assembly-import interface is queried per operation, which keeps its lifetime inside the shutdown gate without a cache.

Runtime identifiers and metadata tokens cross the safe API as distinct types rather than bare integers.
`ModuleId`, `FunctionId`, `ClassId`, `ObjectId`, `AssemblyId` and `RejitId` wrap the address-sized native identifiers, and `Token` wraps a metadata token with its table and row accessors.
`Token` lives in `clr-profiler-sys` so that `clr-profiler-il` operands and the SDK share one type.
The types prevent mixing one kind of value with another; they do not validate the value or extend a lifetime, and the raw value stays available through `as_raw` for the native interfaces.

## IL

`clr-profiler-il` layers the label-based `MethodEditor` and the bounded signature parser over the instruction decoder and the generated opcode tables.
`clr-profiler` adds callback-scoped IL access, IL replacement at JIT time and through ReJIT, readable listings with metadata names, and the managed assembly loader described in [decision 0004](decisions/0004-managed-assembly-loading.md).
See [IL and metadata](il.md).

## Examples and tooling

Each example profiler package is a `cdylib` with a same-named Cargo example pointing at `examples/run.rs`.
That launcher uses only `std`: it builds the native library and the managed fixture, then runs the fixture in a child process with profiler settings applied to that child only.
None of the launcher or fixture machinery is part of the published crates.

Maintainer workflows live in `xtask`, a Rust program run with `cargo xtask`.
It shares runtime selection, fixture mapping and environment filtering with the example launcher.
See [decision 0005](decisions/0005-maintainer-workflows.md) and the [development guide](development.md).
