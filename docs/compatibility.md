# Compatibility

The SDK only claims support for platforms and runtimes on which its integration tests actually run.
Compiling for a target is not evidence that a profiler works there.

## Platforms and runtimes

| Platform | Runtime | Status |
| --- | --- | --- |
| Windows x64 | CoreCLR .NET 10, .NET 11 | Tested in CI |
| Windows ARM64 | CoreCLR .NET 10, .NET 11 | Tested in CI |
| Linux x64 (glibc) | CoreCLR .NET 10, .NET 11 | Tested in CI |
| Linux ARM64 (glibc) | CoreCLR .NET 10, .NET 11 | Tested in CI |
| Windows x86 | | Not yet tested |
| macOS (x64, ARM64), Linux musl | | Not yet tested |
| Older CoreCLR releases | | Not tested; initialization requires `ICorProfilerInfo3` or later |
| .NET Framework | | Not tested |
| Native AOT, Mono | | Unsupported: these runtimes do not implement the CoreCLR profiling API |

The CI integration tests run every example profiler, the failure-containment and shutdown suites, and stress runs with tiered compilation, ReadyToRun and 64 collectible load contexts, on each tested platform and runtime.
Native ABI probes against the official headers run on Windows x64 and ARM64.
The structure layouts were recorded on x64, and the ARM64 probes must measure the same ones.

## Capabilities

| Capability | Raw binding | Safe API |
| --- | --- | --- |
| Callbacks (`ICorProfilerCallback` 1-11) | All 95 callback slots | Typed contexts for initialization, JIT, module load, allocation, exception, GC and ReJIT callbacks; `unsafe` `raw_*` methods for the rest |
| `ICorProfilerInfo` 1-15 | All interfaces | Negotiated with `QueryInterface`; scoped operations exposed through contexts |
| Metadata import and emit | `IMetaDataImport(2)`, `IMetaDataEmit(2)`, assembly import/emit, dispenser | Type and method lookup and enumeration, module, scope, type and assembly snapshots, user strings, type, member and assembly references, local signatures |
| IL replacement | Available | At JIT time and through ReJIT |
| Managed assembly loading | Available | Loader definition and injection behind the `il` feature |
| Stack snapshots | Available | Synchronous snapshots of the current thread during allocation and exception callbacks |
| Object handles (`ICorProfilerInfo13`) | Available | Weak, strong and pinned handles made in allocation and exception callbacks, usable from any thread until shutdown |
| EventPipe providers and events (`ICorProfilerInfo12`) | Available | Providers and typed events defined during initialization, written from any thread until shutdown |
| EventPipe sessions and event delivery (`ICorProfilerInfo12`, `ICorProfilerCallback10`) | Available | Sessions started during initialization, events delivered with borrowed values and a checked reader, stop as an unsafe operation of a profiler thread |
| Allocation sampling (events of the runtime's EventPipe provider) | `AllocationSampled` from .NET 10, `GCAllocationTick` on every runtime | Both read as typed samples with the estimate of the bytes that each stands for; no stack |
| Thread sampling (events of the runtime's sample profiler) | Available | The stack of every managed thread about once a millisecond, read as typed samples that say whether the thread was running managed code; the function of a frame looked up inside the callback; no names for functions that were not compiled in view of the profiler, no native frames, fixed interval |
| Attach (`ICorProfilerCallback3`) | Available | `initialize_for_attach` with the data of the request, the events that the runtime allows after attach checked before the call, and `attach_complete`; a profiler without it refuses to attach; no catch-up enumerations |
| Detach (`ICorProfilerInfo3`, `ICorProfilerCallback3`) | Available | `DetachRequester::request_detach` as an unsafe operation of any thread, `detach_succeeded` as the last callback, and attaching again afterwards; refused by the runtime after IL replacement, ReJIT or startup-only event flags |
| Enter/leave/tail-call hooks (`ICorProfilerInfo3`) | Available on both paths | `set_enter_leave_hooks` during initialization for the path with information, and the unsafe `set_fast_enter_leave_hooks` for the fast path, with register-preserving stubs for x86-64 and ARM64; `map_function` to select functions and name them to the hooks, and `function_enter`, `function_leave` and `function_tail_call`; no arguments, return values or frame information; ARM64 unexecuted |

Default integration runs disable tiered compilation and ReadyToRun for deterministic coverage, and separate runs enable both.
The stress runs exercise scoped metadata lookup in collectible contexts; they do not establish support for arbitrary IL rewriting or ReJIT of collectible code.
Single-file applications and ReJIT of generic instantiations have not been validated.

See the [roadmap](roadmap.md) for planned work.
