# Callback and runtime contracts

`Profiler::initialize` is the only required method: it runs during the CLR `Initialize` callback and returns the profiler value that every later callback borrows.
Build configuration and other state there as ordinary fields; a profiler needs no `Default` implementation and no `OnceLock` or `Mutex<Option<T>>` for state that is known at startup.
Returning an error or panicking from it fails the CLR callback, so no profiler value exists and no other callback, including `shutdown`, is dispatched.
The other callbacks have default implementations; ordinary users implement only selected ones.
Dispatch is monomorphized for the profiler type.
CLR vtables remain the required native indirection.
Callback versions 1-11 are implemented, with 95 callback slots.
Less common callbacks currently use `unsafe raw_*` methods and the official native parameters.
Raw interface versions 1-15 are available.

Callbacks are synchronous, concurrent and potentially reentrant.
`Profiler` requires `Send + Sync`; use atomics for counters.
Never hold a Rust lock while calling into CLR or waiting for managed execution.
Do not log or resolve metadata on every allocation in a production allocation profiler.
Event masks themselves can incur substantial runtime overhead.
`EventMask` names the native flags that are not deprecated and converts from `sys::COR_PRF_MONITOR` and `sys::COR_PRF_HIGH_MONITOR` for the rest; the `raw_*` callbacks need the flag that the native documentation lists for them.

| Context | Permitted SDK operations | Lifetime |
| --- | --- | --- |
| ProfilerContext | Runtime description, capabilities, initial event mask | Initialize only |
| JitContext | Current method metadata/IL, initial IL replacement | JITCompilationStarted, safe-to-block required |
| ModuleContext | Method metadata within the delivered loaded module | Successful ModuleLoadFinished |
| ObjectContext | Delivered object's size/class snapshot, stack snapshot, handle creation, the object of a handle | ObjectAllocated or ExceptionThrown only |
| RejitContext | Current method metadata and replacement IL | GetReJITParameters only |

Contexts cannot be sent to other threads or retained.
An object handle is what a profiler keeps when it needs an object again later.
A copied numeric ID is not a root, lifetime lease or stable address.
Object IDs can move at GC; module, function and class IDs can be invalidated by unloading.
Metadata results copy native buffers before releasing the import interface.

## Object handles

`ObjectContext::create_handle` makes an `ObjectHandle` for the object of the callback: weak, strong or pinned.
The handle is the one value that leaves a callback.
It can be stored, sent to another thread and used there, and it is destroyed when it is dropped or by `destroy`, which reports a failure.
It needs `ICorProfilerInfo13`, which `Capabilities::object_handles` reports.

`is_alive` and `object_id` say whether the handle still refers to an object, and where that object is at the moment.
An address is an observation, so reading the object takes a callback: `ObjectContext::resolve` returns a context for the object of a handle, with the same operations as the context of the delivered object.

A profiler that monitors collections is told about every handle of the process through `raw_handle_created` and `raw_handle_destroyed`, except the handles that it makes here.
The runtime reports those from inside the call that makes or destroys them, and the SDK does not call the profiler from inside a call that the profiler made.
See [decision 0006](decisions/0006-owned-runtime-handles.md).

## Shutdown

When shutdown begins, new runtime/metadata operations return `Error::Shutdown`.
An object handle returns it too, from any thread, and no longer calls the runtime.
Shutdown drains SDK operations already in progress before calling user shutdown.
It does not wait for whole user callbacks; those can still finish concurrently.
Raw interface access and unsafe worker requests bypass this operation gate and retain their explicit caller-owned lifetime obligations.

## IL replacement

Arbitrary IL replacement is unsafe: syntax, stack bounds, call signatures, metadata tokens, control flow and exception semantics are the caller's duties.
`replace_return_i32` checks the narrow supported signature and emits a known-valid body.
It deliberately changes program behavior.

## ReJIT and profiler-owned threads

[RequestReJIT](https://learn.microsoft.com/en-us/dotnet/framework/unmanaged-api/profiling/icorprofilerinfo4-requestrejit-method) may suspend the runtime and trigger GC.
Call it on a profiler-created thread, never wait for it from a managed callback, and enable ReJIT during initialization.
The SDK validates paired method/module arrays and initializes the native worker thread.
The requester constructor and request remain unsafe because the SDK cannot prove module liveness or external worker shutdown.
No general background executor is imposed.

The ReJIT example specifically targets RuntimeFixture's noncollectible main module.
The fixture waits for its worker to finish before exiting.
This handshake is part of that example's safety contract; do not transplant it unchanged into an arbitrary application.
A production implementation needs a module-lifetime and shutdown strategy, with separate handling of ReJITError callbacks.
A successful request does not prove every method was recompiled.

Dynamic attachment/detachment, asynchronous stack walking, enter/leave assembly stubs and allocation sampling are currently low-level research areas, not safe high-level capabilities.
InitializeForAttach returns an unsupported error.
