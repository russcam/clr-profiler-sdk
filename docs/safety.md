# Safety model

This document records the SDK's safety invariants and the evidence for them.
It does not establish production readiness: see the [roadmap](roadmap.md) for open review and testing work.

The SDK factory checks null pointers, initializes output slots, rejects aggregation, preserves IUnknown identity and uses atomic reference counts.
Overflow aborts rather than permitting use-after-free.
The factory runs no user code: `Profiler::initialize` constructs the profiler value during the CLR `Initialize` callback, and the callback object stores it once before dispatch is enabled.
All user callback, initialization and object-destruction paths contain Rust unwinding.
A caught callback panic disables future user callbacks; necessary COM/lifecycle bookkeeping continues.
Panic payloads are deliberately forgotten because an arbitrary payload destructor can panic again.
Each caught payload leaks; concurrently executing callbacks or separate initialization/destruction failures can produce more than one payload.
Process-aborting panics, allocation failures, undefined behavior and native exceptions cannot be recovered by catch_unwind.

Runtime information interfaces are privately shared because CLR documents their [free-threaded COM model](https://learn.microsoft.com/en-us/dotnet/framework/unmanaged-api/profiling/icorprofilerinfo-interface).
This does not make every API callable on every thread.
Initialization-only masks and callback-specific operation sets enforce some restrictions.
Raw access and arbitrary IL replacement remain unsafe.
No asynchronous executor or global callback lock is installed.

## Ownership and ABI

`clr-profiler-sys::Interface` requires transparent, live, owned COM references with an IUnknown vtable prefix.
Raw construction is unsafe and transfers exactly one reference.
Clone calls AddRef; Drop calls Release.
Successful QueryInterface accepts all nonnegative HRESULTs and rejects a null result.
Incoming callback COM pointers are borrowed through ManuallyDrop.
Runtime methods returning owned interfaces transfer those references to wrappers.
No interface is Send or Sync by default.
Integer enums preserve unknown native values and flag combinations without invalid Rust discriminants.

The SDK does not expose safe raw-to-owned COM conversions, borrowed runtime-owned IL slices or unchecked paired ReJIT arrays.
Tests check GUIDs, inheritance, slots, scalar/pointer argument classes, callback indirection and 25 structure layouts.
Argument-class checks do not prove every pointee annotation.
x86 ABI behavior has not been established.

## Callback lifetime and concurrency

JIT operations require a callback that is safe to block.
Module operations require successful ModuleLoadFinished.
Object operations use only the object delivered to ObjectAllocated or ExceptionThrown, or the object of a handle that the profiler made in one of them.
Metadata results and IL bodies are copied; native IDs are not roots or lifetime leases.
An owned COM reference does not keep an unloaded module or a shutting-down CLR alive.

`ModuleContext::info`, `ModuleMetadata::scope_info` and `ModuleMetadata::types` acquire the same operation gate before querying native module/metadata APIs.
They copy strings, GUIDs, tokens and numeric observations; they do not resolve managed types, invoke user callbacks or hold user locks.
Native enumeration handles close before the gate guard is released, including on failures.
UTF-16 queries check returned lengths and retry at most once with a larger buffer; a second size increase returns an error instead of yielding truncated names or retrying indefinitely.
Metadata enumeration may acquire native metadata read locks, so callers must continue to avoid holding their own locks across it.
The example prints only after each SDK operation returns.

`ModuleMetadata::assembly` and `assembly_references` follow the same discipline.
Each acquires the operation gate before querying `IMetaDataAssemblyImport` and keeps it through blob copying, `CloseEnum`, and release of the queried interface.
The module callback supplies liveness; no new `Send`/`Sync` assertion is made.
These operations query metadata only, with no managed resolution, callbacks to user code, user locks, or worker waits.
Native metadata read locks can still be acquired; callers must not hold their own locks across queries.

The zero/null `ASSEMBLYMETADATA::default()` is a non-owning native buffer descriptor.
The wrapper first probes lengths, then supplies initialized UTF-16 name/culture storage and resets its capacities before each call.
It permits one additional growth retry, checks both returned lengths even if HRESULT is S_OK, and rejects unresolved truncation.
Borrowed key/hash pointers are copied while the scope is live; null/zero means empty, null/nonzero is rejected.
Flags and hash-algorithm values preserve unknown bits.
Legacy processor/OS arrays are not exposed.
`CLDB_E_RECORD_NOTFOUND` from `GetAssemblyFromScope` alone maps to `None`; other native failures propagate.
See the native [assembly import contracts](https://learn.microsoft.com/en-us/dotnet/core/unmanaged-api/metadata/interfaces/imetadataassemblyimport-interface) and pinned `cor.h`.
This reads identity bytes; it does not validate signatures, strong names, reference binding or hash algorithms.

`define_assembly_ref` and `define_type_ref` acquire the same gate around emitter acquisition, native metadata writes and COM release.
Native emission copies terminated names/cultures and bounded key buffers; it does not run the managed assembly resolver.
The operations may take native metadata write locks.
They remain unsafe because scope tokens and referenced identities/types must be valid; emission cannot prove loader resolution or the semantics of subsequently installed IL.
The entry/exit example exercises actual resolution later, in ordinary managed execution, without user locks spanning CLR calls.
Its managed startup hook creates the helper outside callbacks and retains it for the process lifetime.
The native implementations of [DefineAssemblyRef](https://github.com/dotnet/runtime/blob/main/src/coreclr/md/compiler/assemblymd_emit.cpp) and [DefineTypeRefByName](https://github.com/dotnet/runtime/blob/main/src/coreclr/md/compiler/emit.cpp) take `LOCKWRITE` and update metadata rows/heaps; assembly binding occurs when the emitted reference is subsequently used, outside these metadata operations.

The native [module-info contract](https://learn.microsoft.com/en-us/dotnet/framework/unmanaged-api/profiling/icorprofilerinfo-getmoduleinfo-method) does not guarantee an assembly ID until `ModuleAttachedToAssembly` and permits empty names/base addresses for dynamic modules.
Snapshots preserve those cases.
Scope properties come from [GetScopeProps](https://learn.microsoft.com/en-us/dotnet/core/unmanaged-api/metadata/interfaces/imetadataimport-getscopeprops-method); the metadata image version is distinct from the executing runtime's identity.

The runtime-info holder is privately Send/Sync: native information interfaces are free-threaded, interface fields are immutable after Initialize, operation admission is atomic, and public operations require contexts.
This does not authorize every native method from every thread.
ReJIT's worker handle has explicit unsafe construction/request contracts: keep modules/runtime/library live and finish the worker before shutdown.
Its example enforces this with a managed completion handshake for the noncollectible main module only.

User callbacks require Send + Sync and can be concurrent or reentrant.
Shutdown deactivates new user dispatch; callbacks already in flight can finish.
User shutdown must coordinate its own state accordingly.
Do not hold user locks while calling CLR, waiting for managed code, or waiting for a worker that may suspend the runtime.

COM tests exercise concurrent and nested callbacks with balanced references.
Real CLR tests exercise eight workers and 64 collectible contexts, checking that all contexts unload.
These are bounded stress tests, not long-duration shutdown or unload race proofs.

The [native Shutdown contract](https://learn.microsoft.com/en-us/dotnet/framework/unmanaged-api/profiling/icorprofilercallback-shutdown-method) prohibits profiler-info calls after Shutdown returns and permits some immutable callbacks afterward.
The SDK suppresses subsequent user dispatch and closes an atomic operation gate before invoking user shutdown.
Entered SDK runtime/metadata operations drain first; later operations return `Error::Shutdown`.
The gate is held only across SDK operations, never whole user callbacks.
Hosted and abrupt termination can omit orderly shutdown; consumers must not depend on shutdown to make previously recorded data durable.
Current execution evidence covers orderly managed process startup and exit, not every hosting/termination path.

The pinned runtime's [EEShutDownHelper](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/ceemain.cpp) explicitly permits concurrent/later callbacks and retains the profiler object to avoid freeing it while it is in use.
That retention does not authorize late profiler-info calls.
The original active flag alone left a race; the operation gate linearizes entry against shutdown closure and waits for entered operations.
RAII releases the count on errors and unwinding.
Raw interface access and the unsafe ReJIT worker remain subject to their caller-owned shutdown obligations.
An object handle shares the gate, so it is refused after shutdown like any context operation.
See decision 0003 for the ordering argument and regression tests.

Shutdown cannot cancel a native call that has already entered.
A stalled native call can therefore delay shutdown; no timeout may safely return while it still uses runtime state.
The supported-operation set must remain narrow, and future wrappers must be reviewed for CLR lock dependencies and reentrant user callbacks.
Long-running contention and hosted-shutdown testing remain open.
A no-op callback does not acquire the operation counter; SDK metadata/object operations do.

## Metadata locking evidence

At pinned runtime revision `db819c2bdb5aa4c2efc4de8d935de245dd100e36`:

1. [GetModuleMetaData](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp) checks unloading and obtains the public interface through the module.
2. [PEAssembly::OpenEmitter](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/peassembly.cpp) converts to RW metadata and publishes the public emitter atomically.
3. [GetMDPublicInterfaceFromInternal](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/md/enc/mdinternalrw.cpp) enables MDThreadSafetyOn; public and internal metadata share a reader/writer lock.
4. [RegMeta::DefineUserString](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/md/compiler/emit.cpp) acquires LOCKWRITE.
   The SDK bounds UTF16 length to the user-string heap limit, avoiding the emitter's unchecked ULONG length multiplication.

This applies to CLR-owned scopes used here, not arbitrary dispensers with caller-selected thread-safety options.
Signature emission remains unsafe because syntax cannot prove token/type validity.
Enumeration closes its native handle with RAII even on errors.

## Object handle evidence

At pinned runtime revision `db819c2bdb5aa4c2efc4de8d935de245dd100e36`:

1. [CreateHandle](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7374) is a [synchronous entry point](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L233-L252): a thread of the runtime must be inside a callback, and a thread that the runtime does not know passes.
   It does not throw or trigger a collection, rejects a null object, and makes a long weak, strong or pinning handle in the [handle store of the application domain](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/appdomain.hpp#L763-L780).
2. [ObjectAllocated](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L5223) and [ExceptionThrown](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L4364) are delivered in cooperative mode.
   The object identifier that they carry names the object until the callback returns, and the thread is inside a callback.
3. [HndCreateHandle](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/gc/handletable.cpp#L262) takes a slot from a [per-type cache](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/gc/handletablecache.cpp#L714) with interlocked operations, and takes the [lock of the handle table](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/gc/handletable.cpp#L139) only when the cache [has to be refilled](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/gc/handletablecache.cpp#L626).
   That lock can be taken in any thread mode, [ranks below the locks that are held around allocations](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/inc/CrstTypes.def#L80-L83), and covers no managed code and no profiler code.
4. [DestroyHandle](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7437) is an [asynchronous entry point](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L212-L228), callable at any time from any thread.
   It [clears the slot and returns it to the cache](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/gc/handletablecache.cpp#L767), under the same lock only when the cache [is full](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/gc/handletablecache.cpp#L673).
5. [GetObjectIDFromHandle](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7467) is asynchronous too, needs no thread of the runtime, and reads the slot without a lock.
   What it returns is the address of the object at that moment.
6. A runtime that monitors collections reports each handle from inside the function that [makes](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/gchandleutilities.h#L77-L87) or [destroys](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/gchandleutilities.h#L344-L348) it, through [DiagHandleCreated and DiagHandleDestroyed](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/gchandleutilities.cpp#L22-L43), which deliver [HandleCreated](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L5642) and [HandleDestroyed](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L5689) on the calling thread.

`ObjectContext::create_handle` is the only way to make a handle, so `CreateHandle` runs on the thread of an allocation or exception callback with the object of that callback.
`ObjectHandle::is_alive`, `object_id` and `destroy`, and the drop of a handle, run on any thread.
Each of the four acquires the operation gate for the native call and nothing else, so a handle used after shutdown has begun gets `Error::Shutdown` and does not call the runtime.
`ObjectContext::resolve` reads the object of a handle through a context that cannot leave the object callback it was made in.

The two callbacks of item 6 would run profiler code inside the SDK's native call and under the gate.
The guard of the gate marks its thread for as long as it lives, and the dispatch of the two callbacks returns without calling the profiler on a marked thread.
A profiler that monitors collections is therefore told about every handle except the ones it made through the SDK.
`ObjectHandle` is `Send` and `Sync` on the grounds of items 4 and 5; see [decision 0006](decisions/0006-owned-runtime-handles.md).

The handle example runs this on a real runtime.
Its fixture refers to its objects only weakly and forces collections: the weakly held ones go, the strongly held and pinned ones stay until a thread of the profiler destroys their handles, the pinned ones do not move, and none stay without a profiler.
The example also counts the handle reports that reached it from inside its own `create_handle` calls, which must be none, and uses a handle on its own thread until that handle returns `Error::Shutdown`.
These are bounded runs of one process each, not a proof for every hosting or termination path.

## EventPipe provider and event evidence

At pinned runtime revision `db819c2bdb5aa4c2efc4de8d935de245dd100e36`:

1. [EventPipeCreateProvider](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7111) and [EventPipeDefineEvent](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7224) are asynchronous entry points that may trigger a collection.
   The [entry check](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L212-L228) of an asynchronous function refuses a detaching profiler and nothing else: it uses the flag that says a function triggers [in a checked-build assertion only](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L215), so a release runtime does not refuse either function inside a callback that must not trigger.
2. [ep_create_provider](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep.c#L1333-L1358) and [ep_provider_add_event](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-provider.c#L254-L298) take the lock of the EventPipe configuration, which is an [ordinary runtime lock](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eventing/eventpipe/ep-rt-coreclr.h#L285) that a thread waits for in preemptive mode.
   A thread that takes it where the runtime has suspended the others for a collection can wait for a thread that will not run again until the collection ends.
3. The runtime's own test of this interface [creates its provider and defines its events in `Initialize`](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/tests/profiler/native/eventpipeprofiler/eventpipewritingprofiler.cpp#L34-L175), which runs before the runtime starts managed threads and where a collection may be triggered.
4. `EventPipeDefineEvent` [rejects a null provider or name and a field of type object](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7253-L7272), and [stores what the event pipe gave](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7274-L7291) without checking it, so it can report success with no event.
5. [EventPipeWriteEvent](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7297) is an asynchronous entry point that does not throw or trigger a collection and needs no thread of the runtime.
   [write_event](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep.c#L761-L792) returns at once for an event that no session has enabled.
   For a session that keeps a buffer, [ep_buffer_manager_write_event](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-buffer-manager.c#L959-L1078) copies the payload into a buffer of the writing thread, takes a spin lock only to register the thread or to add a buffer, walks the managed stack of the writing thread if the event asks for one, and sets an event to wake the reader; it drops the event if it cannot get a buffer, and [reports nothing](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7325-L7327).
   It takes no lock of the runtime, does not wait and runs no managed code.
6. [ep_create_provider](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep.c#L1358) [reports the new provider to a profiler that monitors EventPipe](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eventing/eventpipe/ep-rt-coreclr.h#L622-L632) before it returns, on the calling thread.
7. A session that a profiler starts is synchronous: [ep_session_write_event](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-session.c#L938-L955) calls [the profiler's callback](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7333-L7370) with the event from inside the write, on the writing thread.
   [EventPipeEventDelivered](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L5869) must not trigger a collection.

`ProfilerContext::create_event_pipe_provider` is the only way to create a provider, and `EventPipeProvider::define_event` the only way to define an event.
The provider borrows the initialization context, which cannot leave `Initialize` or its thread, so both native functions run where item 3 runs them and nowhere that item 2 makes dangerous.
Each acquires the operation gate for the native call and nothing else.
A definition that succeeds without an event is reported as `Error::InvalidNativeData`.

`EventPipeEvent::write` runs on any thread and in any callback, on the grounds of item 5.
It checks the values against the fields of the event and lays them out in one buffer before it acquires the gate, so the gate covers only the native call, which copies the buffer.
An event written after shutdown has begun gets `Error::Shutdown` and does not call the runtime.
`EventPipeEvent` is `Send` and `Sync` on the same grounds.
The runtime keeps a provider and its events until the process exits; nothing in the profiling interface deletes them.

The callbacks of items 6 and 7 would run profiler code inside the SDK's native call and under the gate, as the handle callbacks would.
The dispatch of `EventPipeProviderCreated` and `EventPipeEventDelivered` returns without calling the profiler on a thread that is inside an operation of the SDK.
A profiler that listens to its own provider is therefore not told about the events that it writes through the SDK, and a profiler that monitors EventPipe is not told about the provider that it creates through it.
The first rule is wider than the write: an event that any other operation of the SDK makes the runtime write on the calling thread is not delivered either.
See [decision 0006](decisions/0006-owned-runtime-handles.md).

Unit tests check the layout of every field type and of arrays against the sizes that the runtime's test profiler writes, the definition that reaches the runtime, the refusal of values that do not match, native failures, use from many threads and refusal after shutdown.
A dispatch test checks that the two callbacks reach the profiler from a thread that is outside an operation and not from one that is inside.
The `eventpipe-profiler` example runs them on a real runtime; see the next section.

## EventPipe session evidence

At pinned runtime revision `db819c2bdb5aa4c2efc4de8d935de245dd100e36`:

1. [EventPipeStartSession](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L6972) and [EventPipeStopSession](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7080) are asynchronous entry points that may trigger a collection, and a release runtime does not refuse them inside a callback that must not, as for the provider functions above.
   A session of a profiler is [synchronous](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7004-L7012): it has no buffer and no thread, and the runtime calls the profiler from inside each write.
2. Starting a session [takes the lock of the EventPipe configuration](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep.c#L1030), enables each provider that the session names, and then, with the lock released, [calls the providers](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep.c#L1227-L1228) on the calling thread to tell them.
   The callback of an event source of the application is managed code.
   The runtime [starts its profilers](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/ceemain.cpp#L852) before any managed code runs, so no such provider exists during `Initialize`, and the runtime's own test [starts its session there](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/tests/profiler/native/eventpipeprofiler/eventpipereadingprofiler.cpp#L37-L44).
3. A session names its providers, and need not find them: a provider that is created later is [looked up by name in the sessions](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-config.c#L101-L149) and enabled for the ones that name it.
4. [EventPipeAddProviderToSession](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7032) only [adds a name to the list of the session](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-session.c#L586-L592).
   The provider is enabled for the session if it is created afterwards, by item 3, and never if it already exists.
5. Every session is given [the runtime's own EventPipe provider](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-event-source.c#L195-L208) whether or not it names it, and the runtime [writes an event that describes the process](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep.c#L649) through it whenever a session stops.
6. Stopping a session [makes the calling thread a thread of the runtime](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep.c#L714-L719), takes the configuration lock, [waits for every thread that is writing to the session](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-session.c#L496-L533) and then, with the lock released, [calls the providers](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep.c#L737-L738) on the calling thread as in item 2.
   A thread that is [inside a write](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep.c#L837-L866) to the session, which is where the profiler's callback runs, is one of the threads that are waited for.
   With rundown requested, the runtime also [writes the rundown events](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep.c#L656-L673) on the calling thread before it returns.
7. A write that is made from inside the profiler's callback [marks its thread as no longer writing](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep.c#L865) when it ends.
   The outer write is then not waited for by a session that stops, but it [uses nothing of the session](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-session.c#L938-L975) after the callback returns, and the provider, the description and the values of the event do not belong to the session.
8. [EventPipeGetProviderInfo](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7178) is an asynchronous entry point that does not trigger a collection.
   It [dereferences the provider that it is given](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7200-L7214) and [copies its name](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eventpipeadapter.h#L395-L419), with no lock.
   A provider [can be deleted](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep.c#L1373-L1412) when nothing listens to it, so the identifier of one is good only while the runtime says so.
9. [EventPipeEventDelivered](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L5869) must not trigger a collection and runs wherever the event is written, which for events of the runtime includes threads that hold locks of the runtime or are inside a collection.
   It is given [the stack that the writer supplied](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-session.c#L938-L953), if any: the runtime [walks the stack of the writing thread](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-buffer-manager.c#L1016-L1020) only for a session that keeps a buffer.
   The argument that the interface calls the number of frames of that stack is [its size in bytes](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-stack-contents.h#L131-L138), which the runtime [passes in its place](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-session.c#L951-L952).
   The callback [does not say which session](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7333-L7370) the event is for.

`ProfilerContext::start_event_pipe_session` is the only way to start a session, for the reasons of items 1 and 2, and holds the operation gate for the native call.
What the runtime writes on the calling thread during that call is not delivered to the profiler, by the rule of decision 0006.
The session never asks for rundown, whose events would arrive inside the call that stops it.

`EventPipeSession::stop` is unsafe.
Item 6 makes it an operation of a thread that the profiler owns: inside the delivery of an event it waits for itself, and inside most other callbacks it takes a lock and triggers where the runtime must not.
The types cannot tell such a thread from another.
It also runs managed code of the application on the calling thread, and the callbacks that this causes reach the profiler.
A gate guard held across the call would cover those callbacks, which [decision 0003](decisions/0003-shutdown-operations.md) forbids, so `stop` checks the gate, releases it and then calls the runtime: it returns `Error::Shutdown` once shutdown has begun, and a shutdown that begins during the call is the caller's to prevent, as for a ReJIT request.
The runtime checks the session number against its sessions under its lock, so a session that is already gone is not an invalid pointer.

The SDK does not offer `EventPipeAddProviderToSession`, because of item 4: a profiler names every provider when it starts the session, and `EventPipeSession::as_raw` gives the number for the raw function.

`EventPipeContext::provider_name` is the only safe use of a provider identifier that the runtime reported, and exists only inside the callback that reported it, because of item 8.
It holds the gate for the native call.

`Profiler::event_pipe_event_delivered` borrows the description, the values and the stack of the event for the length of the callback, and checks that a buffer with a count is not null before it makes a slice of it.
It divides the size of the stack by the size of a frame, by item 9, and refuses a size that is not a whole number of frames.
A count taken at its word is eight times too large on a 64-bit runtime, and a slice of it reads past the buffer of 100 frames that the runtime keeps on the stack of the writing thread.
An `EventPipeEvent` can be written from inside the callback, on the grounds of item 7.

The `eventpipe-profiler` example creates a provider with three events, starts a session on an event source of its fixture and on its own provider, reads the events of the fixture, writes two events of its own for each from inside the callback and a third from a thread of its own, and stops the session from that thread when the fixture asks.
The fixture reads the provider of the example through a session on the diagnostics port of the runtime with the reader that `dotnet-trace` uses, and compares every value with what it expects: integers, a floating-point number, a Boolean, a string with characters outside ASCII, a GUID, a date and time, a character, and arrays of numbers and of strings, of which some are empty.
An oracle compares what the fixture wrote, what the profiler was told and wrote, and what the fixture read, and requires that the profiler was told of no event of its own provider and of none that the fixture wrote after the session stopped, and that a write after shutdown was refused.
A control run without a profiler reads nothing.

## Allocation sampling evidence

At pinned runtime revision `db819c2bdb5aa4c2efc4de8d935de245dd100e36`:

1. The manifest of the runtime's provider, `Microsoft-Windows-DotNETRuntime`, defines [AllocationSampled](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/ClrEtwAll.man#L4330-L4333) as event 303 at the informational level under the [allocation sampling keyword](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/ClrEtwAll.man#L94-L95), `0x80000000000`, and [GCAllocationTick](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/ClrEtwAll.man#L3358-L3361) as event 10, of which version 4 is the newest, at the verbose level under the [collector keyword](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/ClrEtwAll.man#L16), `0x1`.
2. An [AllocationSampled](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/ClrEtwAll.man#L3210-L3217) event carries the kind of allocation in 32 bits, the runtime instance in 16, the type as a pointer, the name of the type as a string, the address as a pointer, the size of the object in 64 bits and the offset of the sampled byte in 64.
   A [GCAllocationTick](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/ClrEtwAll.man#L1179-L1188) of version 4 carries the amount in 32 bits, the kind in 32, the runtime instance in 16, the amount in 64, the type, the name of the type, the heap in 32 bits, the address and the size of the object in 64.
   The [kind](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/ClrEtwAll.man#L483-L487) is zero for the small object heap, one for the large and two for the pinned.
3. With the sampling keyword enabled, the allocator [decides for each object](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/gchelpers.cpp#L363-L439) that leaves the fast path whether it holds a sampled byte, from a distance to the next sampled byte that it [draws at random](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/gcheaputilities.h#L117-L123) with a [mean of 102400 bytes](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/gcheaputilities.h#L19).
   It [writes the event](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/gchelpers.cpp#L421-L428) on the allocating thread, in cooperative mode, after the collector has given the memory and before the type has been written into the object.
   The size is the size of the object rounded up to the pointer size.
4. The [type](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/gchelpers.cpp#L331-L361) of the event is the method table of the object that the thread is allocating, which is what the profiling interface gives as the `ClassID` of an object.
5. The collector counts what it hands out on each heap, and when the count [passes 100 KB](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/gc/gc.cpp#L19082-L19098) it fires a tick for the object that is being allocated, [after it has released](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/gc/gc.cpp#L17080-L17102) the lock of the allocation.
   The runtime [writes no tick](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/gctoclreventsink.cpp#L157-L173) while the sampling keyword is enabled for any session.
6. The runtime's design note gives the [estimate](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/docs/design/features/RandomizedAllocationSampling.md#estimation-approach-1-weighted-samples) that a sample of size `n` stands for: `n / (1 - q^n)`, where `q` is the chance that a byte is not sampled.
7. At exit the runtime [shuts EventPipe down](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/ceemain.cpp#L1185-L1189), which stops every session, before it [tells the profiler](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/ceemain.cpp#L1300-L1304) of the shutdown.

`AllocationSample::parse` reads the fields of item 2 with the checked reader, and takes any later version of either event to start with the same fields.
It gives the address as a number and not as an object: by item 3 the object is not yet one, and it can move as soon as the callback returns.
`AllocationSample::estimated_bytes` is the estimate of item 6 for a randomized sample, and the amount of item 5 for a tick.

`AllocationSampling::sample` reads only events of the runtime's provider.
It asks for the name of the provider the first time, and keeps the identifier: the runtime creates the provider when it starts and deletes it when the process ends, so the identifier does not come to mean another provider.
An identifier that is not the provider is not remembered, because that one can.

The callback of a sample runs inside the allocation.
By item 3 the thread holds no lock of the collector, but it is in cooperative mode and may not block, and the callback may not trigger a collection, which the runtime states for every delivered event.
The safe API offers nothing there that does: the name of the provider and the writing of an event neither block nor allocate a managed object.

A sample comes without a stack, by item 9 of the session evidence.

The `allocation-sampling-profiler` example starts a session with one kind of sample or the other and adds up what the samples of two types of its fixture stand for.
The fixture allocates two million objects of 80 bytes and 400 arrays of 160 KB, and reports the bytes that the runtime counted for its thread, which does not come from events.
The oracle requires each estimate to be within a fifth of that count, which is eight standard deviations for the randomized samples, and the sizes, the heaps and the classes of the samples to be those of the two types.
By item 7 the example is also told of the event that describes the process, when the runtime stops its session at exit.

## Thread sample evidence

At pinned runtime revision `db819c2bdb5aa4c2efc4de8d935de245dd100e36`:

1. The runtime's sample profiler is a provider named [Microsoft-DotNETCore-SampleProfiler](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-types.h#L361-L366), which the runtime [creates](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep.c#L585-L586) when the first session of the process starts and deletes when EventPipe shuts down.
   It has [one event](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-sample-profiler.c#L216-L243): number 0, version 0, at the informational level, with no keywords.
2. A session that [enables that event](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-sample-profiler.c#L260-L279) makes the runtime [start a sampling thread](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-sample-profiler.c#L185-L214), or start it [once the runtime has started](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-sample-profiler.c#L315-L323) for a session that begins during startup.
   On Windows the runtime also [asks the system for a timer period](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-sample-profiler.c#L114-L130) equal to its sampling interval, which is a setting of the whole machine.
3. The sampling thread [samples every thread and then sleeps](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-sample-profiler.c#L88-L111) for the interval, which is [one millisecond](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep.c#L1493-L1499).
   No function of the profiling interface sets it.
4. A [round of samples](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eventing/eventpipe/ep-rt-coreclr.cpp#L148-L170) is skipped while another suspension is in progress.
   Otherwise the thread suspends the runtime, walks the stacks and resumes the runtime.
   For [each thread of the thread store](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eventing/eventpipe/ep-rt-coreclr.cpp#L106-L146) it [walks the stack](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eventing/eventpipe/ep-rt-coreclr.cpp#L81-L102) and keeps the [instruction pointer of every frame that has one](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eventing/eventpipe/ep-rt-coreclr.cpp#L40-L79), up to [100 frames](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-stack-contents.h#L102-L120).
   It writes an event for a thread whose stack is not empty, so a thread with no managed frame is not reported.
5. The [value of the event](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eventing/eventpipe/ep-rt-coreclr.cpp#L130-L132) is 32 bits: [2 for a thread that the suspension trapped, and 1 otherwise](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-types-forward.h#L131-L135).
   A thread is trapped when it was running managed code, and is not when it was in native code or waiting.
6. The sampling thread [writes the event](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep.c#L1657-L1680) itself and names the sampled thread as the thread of the event.
   The session of a profiler is [called from inside the write](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-session.c#L938-L953), by item 1 of the session evidence.
   The delivery callback of a sample therefore runs on the sampling thread, between the suspension and the resumption of the runtime, while that thread holds the lock of the thread store.
7. A session that stops [waits for the sampling thread to end](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ep-sample-profiler.c#L281-L313) under the lock of the EventPipe configuration.

`ThreadSampling::SAMPLES` is the configuration of item 1, and `ThreadSample::parse` reads the value of item 5 with the checked reader and takes any later version of the event to start with it.
`ThreadSampling::sample` reads only events of the runtime's provider, by name the first time and by identifier afterwards, as `AllocationSampling::sample` does and for the same reason.

By item 6 every managed thread waits for the callback of a sample.
The callback must not wait for a managed thread, and must not take a lock that a thread holds while it runs managed code or calls the runtime: that thread can be stopped with the lock held, and the suspension does not end until the callback returns.
It must not ask the runtime to suspend or to collect, which waits for the suspension that it is inside.
`EventPipeSession::stop` is already unsafe and already documented as an operation of a thread of the profiler; by item 7 it waits for itself here.

These rules are not enforced.
The callback is the same one that delivers every other event, the SDK cannot tell what a profiler's lock guards, and the operations of the SDK that suspend or collect are unsafe already.
The rustdoc of `ThreadSampling::sample` states them.

The `cpu-sampling-profiler` example starts a session on the provider, counts the samples by the function that each thread was in, and asks the runtime to report its suspensions.
Its fixture spends the processor in one function on one thread for 1.2 seconds while a second thread waits.
On .NET 10 and 11, the example was given about 1750 samples in each run on Windows x64, of two threads, each with a stack of 2 to 7 frames.
Every sample was delivered by one thread, after the runtime had reported that a suspension finished and before it reported that the resumption started.
The function that spends the processor was where the most samples found a thread running in every run, its caller was in every one of those stacks, and the samples of the waiting thread had the kind of item 5 that means not running.
On .NET 10.0.15 on Linux x64 some samples of the spinning thread, between one in forty and one in fifteen, had the runtime's managed poll for a suspension innermost, called from the function; the fixture reads the clock rarely to keep them few.
An oracle requires all of that.

## Code lookup evidence

At pinned runtime revision `db819c2bdb5aa4c2efc4de8d935de245dd100e36`:

1. [GetFunctionFromIP](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L1980-L2040) is an asynchronous entry point that does not collect, so any thread may call it at any time.
   It [fails with `E_FAIL`](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L1916-L1978) for an address that the code manager knows no method for and for a method without metadata, and with `CORPROF_E_NOT_YET_AVAILABLE` before the collector is initialized.
   `GetFunctionFromIP2` and [GetFunctionFromIP3](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L6199-L6241) also give the ReJIT identifier, and the third gives methods without metadata; both are synchronous entry points.
2. The lookup [finds the range of code that holds the address and asks the code manager of that range](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/jitinterface.cpp#L15216-L15250).
   What protects it from the removal of that range [depends on the calling thread](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/codeman.cpp#L906-L943).
   A thread in cooperative mode and the thread that has suspended the runtime take no lock.
   Any other thread of the runtime takes the reader lock of the code manager.
   A thread that the runtime has no thread of its own for takes no lock either, and the lookup then [proceeds as if the reader lock were held](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/codeman.cpp#L5133-L5150).
3. The code of a collectible assembly is [removed while the runtime is suspended](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/loaderallocator.cpp#L632-L656), [under the writer lock](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/codeman.cpp#L5590-L5622), which [waits until there is no reader](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/codeman.cpp#L674-L707).
   A thread in cooperative mode is stopped before the removal, a thread with the reader lock is waited for, and the thread that suspended the runtime is the only one that can remove anything.
   A thread that the runtime has no thread for is neither stopped nor waited for.
4. The address is not checked against the code that is there.
   For compiled code, the code manager [finds the method header that precedes the address](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/codeman.cpp#L4417-L4470) in the map of the heap and reads it.
   For a precompiled image, it finds the runtime function that precedes the address and [steps back through the table](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/codeman.cpp#L6683-L6771) until it finds one that starts a method, with no lower bound on the step.
5. [GetCurrentThreadID](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L1857-L1898) fails with `CORPROF_E_NOT_MANAGED_THREAD` on a thread that the runtime has [no thread of its own for](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.inl#L119-L123), and on a thread of the collector.

Item 4 was observed.
Before the SDK read the size of a stack in bytes, the stacks of the samples were eight times too long, and the words after the frames were whatever the sampling thread had left on its stack.
The example looked each of them up.
The process ended without a word in 6 of 21 runs on .NET 10.0.16 and 11.0.1 on Windows x64, and in none of the runs that looked up frames only.

`EventPipeContext::function_at` is therefore the only lookup that the SDK offers, and it is narrow in three ways.

- It takes a frame of the stack of the delivered event, by index, and not an address.
  Only the SDK makes an `EventStack`, from what the runtime delivered, and the stack cannot outlive its callback, so the runtime is asked only about an address that it found on a stack that it had just walked.
- It checks that the calling thread is a thread of the runtime with the function of item 5, and returns `Error::InvalidState` if not, because of items 2 and 3.
  The check refuses a thread of the collector that would have been safe.
- It exists on the context of a delivered event and nowhere else.
  A lookup from a thread of the profiler would be the case that item 3 leaves unprotected, and an address that was kept from an earlier callback is no longer known to be in code.

It holds the operation gate for both native calls, which take no lock on the sampling thread and call nothing of the profiler.
It uses the first function of item 1, so it gives no function for a dynamic method.

A lookup lengthens the suspension by the time that it takes, so the example keeps the answer for each address.
An answer that is kept outlives the code that it is of.
That is wrong only for code that is unloaded and whose memory is used again, and then it names the wrong function and reads nothing.

The names of the functions cannot be asked for from the callback of a sample: reading metadata takes locks that a stopped thread can hold.
The example records the name of each function when it is compiled, in `jit_compilation_started`, and joins the two by identifier at shutdown.
A function that was never compiled in view of the profiler, such as precompiled framework code, has an identifier and no name.

## Dynamic attach evidence

At pinned runtime revision `db819c2bdb5aa4c2efc4de8d935de245dd100e36`:

1. A diagnostics client asks for a profiler with the `AttachProfiler` command, whose [payload](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ds-profiler-protocol.c#L55-L80) is a timeout in milliseconds, the class of the profiler, the path of its library and counted client data.
   The server [answers](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ds-profiler-protocol.c#L127-L135) with the status of the attach after the attach has finished.
   It listens on a [named pipe](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ds-ipc-pal-namedpipe.c#L143-L149) or a [Unix domain socket](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/native/eventpipe/ds-ipc-pal-socket.c#L713-L740) named after the process.
2. The thread of the diagnostics server [marks itself](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eventing/eventpipe/ds-rt-coreclr.h#L248-L274) as the attach thread and loads the profiler on itself.
3. The runtime [turns away](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/profilinghelper.cpp#L1004-L1012) a profiler without `ICorProfilerCallback3`, and a request while [a profiler is loaded](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/profilinghelper.cpp#L1192-L1198).
4. It calls [InitializeForAttach](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/profilinghelper.cpp#L1228-L1236) with the client data, which is part of the request and lives until the command has been answered.
   While the status of the profiler is that of an attach in progress the runtime [makes no callback](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L141-L166) apart from the ones of initialization.
5. When `InitializeForAttach` fails, the runtime reports `E_NOTIMPL` and `CORPROF_E_PROFILER_NOT_ATTACHABLE` as [a profiler that does not attach](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/profilinghelper.cpp#L1255-L1268), and [terminates](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/profilinghelper.cpp#L1282-L1285) the profiler, which releases the callback interfaces and [frees the library](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L970-L979) unless the runtime is shutting down.
   A failed `Initialize` at startup takes the same path.
6. When it succeeds, the runtime [makes the profiler active](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/profilinghelper.cpp#L1298-L1301), which turns the callbacks on for every thread, and then calls [ProfilerAttachComplete](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/profilinghelper.cpp#L1389-L1397) on the attach thread, before it answers the client.
7. `SetEventMask` and `SetEventMask2` [refuse](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L2241-L2252) a flag outside `COR_PRF_ALLOWABLE_AFTER_ATTACH` and `COR_PRF_HIGH_ALLOWABLE_AFTER_ATTACH` from an attached profiler with `CORPROF_E_UNSUPPORTED_FOR_ATTACHING_PROFILER`.
   With `COR_PRF_MONITOR_GC` they [turn concurrent collection off](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L2346-L2365), which the runtime allows only on the attach thread inside `InitializeForAttach`.
8. Every function of the profiling interface states whether an attached profiler may call it, and one that may not [fails](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L175-L186) with the same status.

The SDK answers `InitializeForAttach` as it answers `Initialize`: it queries the interfaces, creates the profiler with `Profiler::initialize_for_attach` and only then dispatches callbacks, so by item 4 and item 6 no callback reaches a profiler that is not there.
It lends the client data to that call and keeps nothing of it, by item 4.
A profiler that does not implement the method, and one that returns `Error::Unsupported`, answers `CORPROF_E_PROFILER_NOT_ATTACHABLE`, which is the answer that item 5 gives a name to.

`ProfilerContext::set_event_mask` refuses the flags of item 7 itself, so an attached profiler learns from an error of the SDK which rule it broke.
`EventMask::ALLOWED_AFTER_ATTACH` is the two native masks, which come from the pinned `corprof.idl`.

By item 8, every native function that a safe operation of the SDK calls is one that an attached profiler may call: the runtime description, both event mask functions, the metadata and IL functions, the allocator of method bodies, ReJIT requests, function, class, module and object information, stack snapshots, handles, and the EventPipe functions.
No safe operation is therefore refused only because the profiler was attached.
The enter and leave hooks, which the SDK does not wrap, are for startup only.

The operation gate is used as at startup.
`initialize_for_attach` runs on the diagnostics server thread, outside every lock that the callbacks of the profiler take, and the SDK holds no gate guard while it runs.
The thread is the one on which the runtime starts and stops the EventPipe sessions of tools, so a session that a profiler starts there takes the locks of EventPipe in the order that the runtime itself does.

By item 5, a failed attach unloads the library from a process that runs on.
The SDK has nothing left in the process at that point: the runtime has released the callback object, which drops the interfaces that the SDK held, and the SDK starts no thread.
What a profiler started in `initialize_for_attach` before it failed is its own to stop.

The `attach-profiler` example and its fixture show this on .NET 10 and 11.
The fixture throws three exceptions, and then in each of two rounds says that it is ready, waits to be let go, allocates 20 MB and throws five more.
The harness asks the runtime of the waiting fixture for the profiler with a client of its own, which speaks the protocol of item 1 with the standard library alone, and lets the fixture go when the runtime has answered.
The oracle requires that the profiler was created for attach with the data of the request, that it was refused the allocation callbacks, that it was told of the completed attach once and before the fixture went on, that it saw exactly the five later exceptions, and that the allocation sampling session that it started during the attach delivered samples.
One control run asks for nothing and requires that no profiler ran and no profiler library is loaded.
Another asks the runtime to attach the `minimal-profiler` example, which does not implement `initialize_for_attach`, and requires the answer `CORPROF_E_PROFILER_NOT_ATTACHABLE`, no output of that profiler, a fixture that runs to its end, and on Windows that the library is no longer loaded.

## Detach evidence

At pinned runtime revision `db819c2bdb5aa4c2efc4de8d935de245dd100e36`:

1. [RequestProfilerDetach](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L9661-L9695) may be called on any thread, in any mode and by an attached profiler, and may trigger a collection, because it takes a lock.
2. The [request](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/profdetach.cpp#L147-L267) is refused before the runtime has started, while the profiler is being initialized, and when the profiler is not active because a detach or shutdown is under way.
   It is made under the lock that guards the status of the profiler.
   A wait of zero becomes 2.5 seconds.
3. A profiler [cannot be detached](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L1945-L1997) once it has done what the runtime cannot take back.
   `CORPROF_E_IMMUTABLE_FLAGS_SET` is the answer when the event mask has a flag of `COR_PRF_MONITOR_IMMUTABLE` or `COR_PRF_HIGH_MONITOR_IMMUTABLE`.
   `CORPROF_E_IRREVERSIBLE_INSTRUMENTATION_PRESENT` is the answer when enter, leave or tail-call hooks are set, when [SetILFunctionBody](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L4446), [RequestReJIT](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L9320), [RequestReJITWithInliners](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L6667) or [RequestRevert](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L9382) has been called, and when the event mask [enabled ReJIT](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L2380-L2388).
4. An accepted request sets the status of the profiler to detaching and wakes the detach thread of the runtime.
   From then on the [entry check](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L141-L166) of every callback but the last one returns without calling the profiler, and the entry check of every function of the profiling interface fails with `CORPROF_E_PROFILER_DETACHING`.
5. The detach thread [loops](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/profdetach.cpp#L277-L340) with the status lock held: it [sleeps](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/profdetach.cpp#L349-L453) until the wait of the request has passed, though no less than 300 milliseconds and no more than 5 seconds, and then asks whether the profiler [has been evacuated](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/profilinghelper.cpp#L1415-L1509).
   That check takes the thread store lock and reads a counter of each thread that the runtime tracks, which a thread raises while it is inside a callback.
   The lock also keeps the check apart from a collection, whose callbacks run on threads without a counter.
   A thread that the profiler created has no counter and is not waited for.
6. When no counter is raised, the thread [unloads](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/profdetach.cpp#L470-L517) the profiler under the status lock: it calls [ProfilerDetachSucceeded](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L5800-L5835), the one callback that a detaching profiler gets, releases the callback interfaces, frees the library and resets the status so that a profiler can be attached again.
7. [Shutdown](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/profilinghelper.cpp#L1520-L1566) of the runtime leaves a detaching profiler to the detach thread and does not call its `Shutdown`, and at process exit the runtime unloads nothing.
8. The runtime [does not stop](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7334-L7358) the EventPipe sessions of a profiler that detaches: the callback of a session finds no profiler and returns, and the session and its providers stay enabled.

`DetachRequester::request_detach` is unsafe, because items 5 and 6 leave to the profiler what the runtime cannot see: its own threads, a callback on an untracked thread, and whatever else holds a pointer into the library.
The request is an operation of the SDK and so is not made after shutdown.
When the runtime accepts, the SDK closes the operation gate, so every later operation returns `Error::Shutdown` without reaching the entry check of item 4.

The request does not wait for the operations that are under way, as shutdown does.
It may be made inside any callback, and an operation of another thread can be waiting for that callback to return: an operation that waits for a collection does while a collection callback runs.
The SDK waits in `ProfilerDetachSucceeded` instead, which by item 6 runs on the detach thread after every tracked thread has left the profiler.
The only lock held there is the status lock, and the one function that the SDK calls which takes it is `RequestProfilerDetach`, by item 2.
The SDK therefore makes one request at a time and none after an accepted one, so no operation can be waiting for that lock when the last callback waits for the operations.

`Profiler::detach_succeeded` is dispatched as `shutdown` is: once, to an initialized profiler, with the gate closed.
By item 7 the SDK calls one of the two and never both.
The runtime releases the callback object after it, which drops the profiler value and the interfaces that the SDK held.
A `DetachRequester`, an object handle, an event or a session that a thread of the profiler still owns keeps its interface reference until that thread drops it, which the safety contract requires before the library is gone.

By item 3 a profiler that rewrote IL, asked for ReJIT, or asked for allocation callbacks cannot be detached, and learns so from the error of the request while it stays loaded.
By item 8 a profiler stops its sessions before it asks, with `EventPipeSession::stop` on a thread of its own.

The `attach-profiler` example and its fixture show the whole sequence on .NET 10 and 11.
The fixture is ready for a profiler twice.
The first profiler is asked to detach after the five exceptions of a round: its exception callback tells a thread of the profiler, which stops the allocation sampling session, asks for the detach with a wait of 300 milliseconds and returns.
The oracle requires that the session was stopped and the request accepted, that `detach_succeeded` came after them with exactly the five exceptions and with samples, that the profiler value was dropped after it, and that `shutdown` was not called for it.
The fixture then counts its loaded profiler libraries until there is none, for at most a second, and on Windows the oracle requires that there is none.
On Linux the library was still mapped after that second in every run, on both runtimes: the runtime closes its handle, and the loader keeps the image.
The second profiler then runs in the image of the first, so its statics are the ones that the first left behind.
The SDK keeps nothing in statics but the balanced counts of its live objects, and a profiler must not assume that its own statics are fresh.
The second profiler is attached to the same process only after that, sees exactly the five exceptions of the second round, and stays until the fixture exits.
The harness runs this with a profiler that asks for nothing and one that the runtime turns away as controls.

## Enter and leave hook evidence

At pinned runtime revision `db819c2bdb5aa4c2efc4de8d935de245dd100e36`:

1. [SetEnterLeaveFunctionHooks3WithInfo](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L5768-L5810) can be called [only during initialization](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L254-L264), and the runtime [refuses it](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L2658-L2703) with `CORPROF_E_INCONSISTENT_WITH_FLAGS` unless the event mask has `COR_PRF_ENABLE_FUNCTION_ARGS`, `COR_PRF_ENABLE_FUNCTION_RETVAL` or `COR_PRF_ENABLE_FRAME_INFO`.
   The compiler emits the calls into a function [when the event mask has](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/jitinterface.cpp#L10755-L10756) `COR_PRF_MONITOR_ENTERLEAVE` and the function has metadata.
2. For a hook that was set this way the runtime gives the compiler [its own helper](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L2015-L2139), not the function of the profiler.
   A hook set with `SetEnterLeaveFunctionHooks3` is given to the compiler as it is, and compiled code then calls it directly.
3. The helper is written in assembly and saves what the calling convention lets a function overwrite and the compiled code still needs.
   On [Windows x64](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/amd64/AsmHelpers.asm#L216-L285) it keeps `rax` and `xmm0`, and the compiler expects the other volatile registers to be lost.
   On [Unix x64](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/amd64/asmhelpers.S#L30-L132) it keeps `rax`, the six integer argument registers and `xmm0` to `xmm7`.
   On [ARM64](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/arm64/asmhelpers.S#L528-L564) it keeps `x0` to `x8`, `q0` to `q7` and the frame pointer.
4. The helper calls [ProfileEnter](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L10667-L10841), [ProfileLeave](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L10843-L10968) or [ProfileTailcall](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L10970-L11089), which makes sure that the thread has a thread object, switches it to cooperative mode, marks it as inside a callback, and calls the hook of the profiler as an ordinary function with the value of the function.
   The call is made where the runtime cannot suspend the thread or collect.
   It is made without the check that the other callbacks have for an active profiler, so compiled code calls a hook for as long as the code runs, which includes the time after `Shutdown`.
5. The runtime [asks the function mapper](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/jitinterface.cpp#L11097-L11140) once in each compilation of a function, and [calls it](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L1066-L1163) in preemptive mode, where it may take locks and collect, with the client data that was registered with it.
   A returned zero stands for the function itself.
6. A function of the profiling interface that may trigger a collection [is refused](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L233-L250) with `CORPROF_E_UNSUPPORTED_CALL_SEQUENCE` on a thread that is inside a callback which cannot trigger one, as a thread inside a hook is.
   [EventPipeWriteEvent](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7313) and [DestroyHandle](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7449) may be called at any time and trigger nothing.

`ProfilerContext::set_enter_leave_hooks` sets hooks with `SetEnterLeaveFunctionHooks3WithInfo`, so by items 2 and 3 a hook of the SDK is an `extern "system"` function that the runtime calls like any other, and needs no stub that saves registers.
The hooks that compiled code calls itself are the subject of the fast-path hook evidence below.
`ProfilerContext::set_enter_leave_hooks` exists only during initialization, refuses an attached profiler, and checks the event mask for the flags of item 1 before it asks, so the answers of the runtime are those that a profiler cannot foresee.

A hook gets the value of a function and nothing that leads to the profiler, so the SDK keeps the address of the callback object in a static.
It is set when the hooks are given to the runtime and cleared in the final `Release` before the object is freed.
The runtime frees the object of a profiler that failed to initialize, before any code was compiled with hooks, and by item 3 of the detach evidence it refuses to detach a profiler that has hooks.
At process exit it frees nothing.
A second callback object of the same library that asks for hooks is refused, because the hooks would call the first.

By item 4 a hook can run after `Shutdown`, so the hook functions check that the profiler is active and return otherwise, and a panic in a hook is caught and disables the profiler as in any callback.
The hook functions take no operation gate: they call no function of the runtime.

`Profiler::function_enter`, `function_leave` and `function_tail_call` are safe and get no context.
What a hook can reach of the SDK is therefore the values that outlive a callback.
An EventPipe event can be written and an object handle destroyed, which item 6 allows.
The requests for ReJIT, for a detach and for the stop of a session are unsafe already.
What the SDK cannot check is waiting: a hook that waits for a lock whose holder is waiting for a collection stops the process, because the collection waits for the thread of the hook.
That is a deadlock and not a memory error, and the documentation of the hooks says so.

The function mapper is given the callback object as its client data, which item 5 hands back, and is dispatched like a callback: an inactive or disabled profiler, an error and a panic leave the function without hooks.
`FunctionContext` allows what the JIT callback of the same compilation allows for reading, the metadata of the function and of its module, and not the replacement of IL, which the compiler has read by then.

The `enter-leave-profiler` example and its fixture show this on .NET 10 and 11, on Windows and Linux, on x64 and ARM64.
The ARM64 runs are those of CI.
The fixture calls nine functions of one type a known number of times, among them one that an exception leaves every fourth time and one with arguments in integer and floating-point registers and on the stack and a result returned through a hidden argument, and checks every result.
It emits a function that leaves by a tail call, and calls a function of another type.
The profiler maps the functions of the first type and of the emitted type to places in a table and counts in its hooks.
The oracle requires that each function called the enter hook once for each call and the leave hook once for each return, that the function that throws called no leave hook when it threw, that the tail-calling function called the tail-call hook and never the leave hook, that no other function called a hook, and that the results of the fixture are right.
A control run without a profiler requires the same results.

## Fast-path hook evidence

At pinned runtime revision `db819c2bdb5aa4c2efc4de8d935de245dd100e36`:

1. [SetEnterLeaveFunctionHooks3](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L2598-L2643) takes hooks without information, and refuses them with `CORPROF_E_INCONSISTENT_WITH_FLAGS` when the event mask has one of the three flags that the hooks with information need.
   The runtime then [gives the compiler](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/eetoprofinterfaceimpl.cpp#L2066-L2075) the function of the profiler itself as [the helper](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/jithelpers.cpp#L1024-L1052) that the code of a function calls, and a function of its own that only returns for a hook that was not set.
2. On x86-64 Windows the code of a function [enters](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/codegenxarch.cpp#L9609-L9781) and [leaves](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/codegenxarch.cpp#L9793-L9901) with the value of the function in `rcx`, the register of a first argument.
   The compiler stores the arguments of the function before the enter hook and loads them after it, and [expects back](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/targetamd64.h#L535-L537) only `rax` and `xmm0` from the leave and the tail-call hook, of the registers that a function may overwrite.
3. On x86-64 Unix the value of the function is in [`r14`](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/targetamd64.h#L139-L144) when the function is entered, because the registers of the first arguments hold the arguments of the function, and in `rdi` when it is left.
   The compiler [expects back](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/targetamd64.h#L527-L529) the six integer and the eight floating-point argument registers from the enter hook, and `rax`, `rdx`, `xmm0` and `xmm1` from the leave and the tail-call hook.
4. On ARM64 the value of the function is in [`x10`](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/targetarm64.h#L234-L246), [entered](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/codegenarm64.cpp#L5544-L5578) or [left](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/codegenarm64.cpp#L5590-L5621), and the compiler expects back `x0` to `x8`, `v0` to `v7` and the frame pointer.
5. The helpers through which the runtime itself calls the hooks with information, which are what the compiler's expectations were written for, keep [64 bits](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/amd64/asmhelpers.S#L55-L132) of each floating-point argument register on x86-64 Unix and [the whole 128](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/arm64/asmhelpers.S#L528-L564) on ARM64.
6. The code of a function calls the hook in cooperative mode, as it calls any helper, and nothing marks the thread as inside a callback.
   A function of the profiling interface that is not safe to call at any time is therefore [refused](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L233-L250) in the hook with `CORPROF_E_UNSUPPORTED_CALL_SEQUENCE`, as it is in a hook with information.
   The runtime cannot suspend the thread while it is in the hook, because the thread is in cooperative mode and outside managed code.

Items 2 to 4 are why the function that the runtime is given cannot be an ordinary function: it gets the value in a register where no function looks for an argument, and it has to give back registers that a function may overwrite.
The SDK gives the runtime three stubs, written in assembly in `runtime/hook_stubs.rs`.
A stub takes the value of the function from the register of items 2 to 4, saves every register that the calling convention of the platform lets a function overwrite, calls a function of the SDK the ordinary way, and restores them.

| Target | Value of the function | Saved by the stub |
| --- | --- | --- |
| x86-64 Windows | `rcx` | `rax`, `rcx`, `rdx`, `r8` to `r11`, `xmm0` to `xmm5` |
| x86-64 Unix | `r14` when entered, `rdi` when left | `rax`, `rcx`, `rdx`, `rsi`, `rdi`, `r8` to `r11`, `xmm0` to `xmm15` |
| ARM64 | `x10` | `x0` to `x17`, `q0` to `q7`, `q16` to `q31` |

The registers that a stub does not save are the ones that the called function must keep, by the same calling convention.
So the code of the function finds every integer register, and the low 128 bits of every vector register, as it left them, whichever of them the compiler relies on: the stubs do not depend on the sets of items 2 to 4, and save at least what the helpers of item 5 save.
What a stub does not keep is the state above that: the upper halves of wider vector registers and the mask registers, which a function may change and which the helpers of the runtime do not keep either.
On x86-64 a stub aligns the stack before the call.
Each stub leaves a frame with a frame pointer and unwind information: unwind codes on Windows, and call frame information elsewhere.

A stub is not generic, so that it is assembled with the SDK and not with each profiler.
It calls a function of the SDK that finds the function of the profiler type in a static, which is set when the hooks are given to the runtime and cleared together with the callback object of the enter and leave hook evidence.
From there the dispatch is that of the hooks with information: the same check for an active profiler, the same containment of a panic, and no operation gate.

What the SDK cannot check is where the value of the function arrives.
The profiling interface documents the hook as a function with one argument, which is where the value arrives on x86-64 Windows only.
On the other targets it is what the compiler of the runtime does, and a runtime that did otherwise would call the hooks with a wrong value, or lose a register that the stub did not expect to carry it.
`ProfilerContext::set_fast_enter_leave_hooks` is therefore `unsafe`, with the registers above as the obligation of the caller, who decides which runtimes load the profiler.
It checks the rest: it exists only during initialization, refuses an attached profiler and a target without stubs, and checks the event mask for the flags of item 1 before it asks.

The unit tests of the SDK call the stubs as compiled code does.
They set every register of the table to a value of its own, put the value of the function where the compiler puts it, and call a stub whose handler overwrites every register that a function may overwrite.
Every register must come back unchanged, the handler must have been given the value, and its stack must be aligned, also when the stub was called with a stack that was not.
A second test calls the handler without a stub, and requires that the same harness then sees every register lost.
A third walks the stack from a handler, as a panic in a hook does when backtraces are on, and requires the walk to pass the stub and reach the test, which it does only if the unwind information of the stub describes its frame.
These tests run on x86-64 and ARM64, on Windows and Linux.
The ARM64 runs are those of CI.

The `enter-leave-profiler` example sets its hooks on the fast path with `CLR_ENTER_LEAVE_FAST=1`, and the oracle requires the counts and the results of the other path.
The fixture has functions with more floating-point arguments than registers, and with results in two integer registers, in an integer and a floating-point register, and in two floating-point registers, where the platform returns small structures that way.
This runs on .NET 10 and 11, on Windows and Linux, on x64 and ARM64.
The ARM64 runs are those of CI.

## Failure policy

### Application-executed assembly loader

`ModuleContext::define_assembly_loader` defines a fresh type, static field and two method bodies during a successful `ModuleLoadFinished`.
All metadata calls, CLR allocations, body copies and temporary COM releases occur under the existing runtime operation gate.
No managed code executes while that gate is held.
`ModuleMetadata::apply_changes` queries/releases `ICorProfilerInfo7` and publishes later metadata additions under the same gate.
The pinned runtime declares `ApplyMetaData` synchronous and GC-triggering (`kP2EETriggers`).
These operations can take CLR metadata/loader locks; callers must not hold locks needed by another callback.
Publication does not authorize mutation of existing type layouts.

`JitContext::inject_assembly_loader` copies and installs IL using existing gated operations.
Editing the owned copy happens outside the gate.
Its unsafe contract requires the original module generation to remain live, serialized IL writers, a compatible helper and an appropriate bootstrap boundary.
A numeric module ID and method token do not provide a module lease.
Metadata emission is not transactional; an error can leave unused records.

The application later executes `Assembly.LoadFrom` and `CreateInstance`, outside any profiler callback.
Both generated methods prohibit inlining.
An outer `System.Exception` handler covers loading, constructor execution and compiling the inner method; it cannot contain failure compiling the wrapper, native corruption, termination or a hung helper.
The atomic guard permits one attempt, with no retry or waiting.
Losing concurrent/reentrant calls are not proof of readiness.
Initialization ordering and helper/probe failure policy remain the profiler author's responsibility.
Direct helper calls must be across a separate non-inlineable JIT boundary so binding does not precede the loader execution.

The example uses a noncollectible application module and default-context helper, with no custom resolver.
A missing constructor type can return null; a helper module-load event is not proof of initialization.
Failure tests keep probes inactive in that case.
See [decision 0004](decisions/0004-managed-assembly-loading.md) for the native contracts and the deliberately limited supported scope.

### Native callback failures

| Failure | SDK behavior |
| --- | --- |
| Initialization returns Err | Failing HRESULT; no profiler value is created and callbacks, including user shutdown, remain inactive |
| Initialization panics | Contains unwinding and returns a failing HRESULT; no profiler value is created and callbacks remain inactive |
| Callback returns Err | Returns HRESULT; later callbacks remain enabled; CLR may ignore the status |
| Callback panics | Contains unwinding; disables subsequent user dispatch, including user shutdown |
| Shutdown panics | Contains unwinding; object stays inactive |
| User destruction panics | Contains unwinding during final Release |
| Reference-count overflow | Aborts to avoid premature destruction |
| Native exception, UB, aborting panic, OOM | Cannot promise recovery |

The SDK does not replace the process panic hook; a hook that aborts defeats unwinding containment.
Quarantine cannot cancel callbacks already executing concurrently.
Actual CLR tests cover initialization error/panic and callback error/panic without changing the managed result or terminating the host.
Use `panic = "unwind"` for this containment behavior.

## IL and remaining work

`JitContext::il_instructions` reuses the existing gated IL body copy.
Decoding starts after that native operation has released its gate; no new native API, lock or runtime lifetime assumption is introduced.
Snapshots own instructions and offsets, not runtime pointers.
Their metadata tokens remain module-scoped observations.
The standalone decoder uses the existing bounded method parser; offsets exclude headers and EH sections.
It reports branch operands without proving target validity or resolving tokens, and it does not verify stack types.

`ModuleMetadata::il_listing` validates token existence/table before read-only metadata queries.
It copies names, user strings and signature blobs under the existing operation gate and callback lifetime; it never loads a managed type or invokes managed code.
The private resolver has bounded depth/work and bounded text/blob reads; no user closure runs under the guard.
Final instruction/EH text is assembled after releasing the guard.
Native metadata reads can acquire the CLR metadata read lock, so callers must not hold locks that another callback needs.
The API does not add a module lease or a COM Send/Sync implementation.
Diagnostic limits/failures preserve token numbers with annotations.
Method addresses are ignored; branches and EH ranges use numeric code offsets only.

`ModuleMetadata::standalone_signature` reads the blob of a StandAloneSig token, such as the local signature that a method body names.
It checks the table and the row of the token before the call, enters the operation gate, and calls `IMetaDataImport::GetSigFromToken`, which [takes the metadata read lock](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/md/compiler/import.cpp#L1818-L1838), reads one row and returns a pointer into the blob heap.
The blob is copied while the guard is held, and the copy is what the caller gets, so nothing that is returned points into the module.
The call loads no type, runs no managed code and calls nothing of the profiler's, and no user closure runs under the guard.
Like the other metadata reads, it must not be made while holding a lock that another callback needs.

Parsers check lengths, switch counts, section sizes and signature recursion.
The label editor relocates branches, switches and EH boundaries and rejects split prefix groups.
Syntactic validity is distinct from executable/verifiable IL: arbitrary installation is unsafe, with signature, token and exception semantics owned by the caller.
The editor keeps the stack bound of the header.
The bound is proved for a `Probe`, which is checked to leave the stack as it found it against the signatures of what it calls; those signatures are trusted.
For other edits the bound is conservative and holds while the edit keeps the paths of the original body.
After an edit that changes control flow the bound is the caller's to state with `set_max_stack`.
A bound that is too small is not memory unsafe: the JIT compiler's importer [checks the depth at every push](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/importer.cpp#L27-L35) and rejects the method as bad code, which the runtime reports as `InvalidProgramException`.
The importer [sizes its model of the evaluation stack](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/importer.cpp#L12515-L12527) from the bound, so a bound that is larger than needed costs memory during compilation only.
A probe rejects `localloc` because the importer [requires an otherwise empty stack and a position outside handlers](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/importer.cpp#L9921-L9934) for it, which a probe cannot promise.
Use MethodEditor for all transformations; `Method` is a structural view.
Resource exhaustion and worst-case editor complexity remain possible for adversarially large input.

Independent unsafe review, full native parameter semantics, longer fuzz and stress campaigns, ThreadSanitizer or CLR sanitizer integration, and broader platform coverage remain open; see the [roadmap](roadmap.md).
