# 0006: Owned runtime values that outlive a callback

Status: Accepted.

## Problem and evidence

[Decision 0002](0002-callback-scopes.md) gives every safe operation a borrowed context that cannot leave its callback.
An object handle is the opposite by design.
`ICorProfilerInfo13::CreateHandle` exists so that a profiler can refer to an object after the callback that delivered it has returned, from a later callback or from a thread of its own.
EventPipe providers and sessions have the same shape.
A value like that reaches the runtime without a context, and it still must not reach it after `Shutdown` returns ([decision 0003](0003-shutdown-operations.md)).

At the pinned runtime revision:

- [CreateHandle](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7374) is a synchronous entry point.
  A thread of the runtime may call it only from inside a callback, and it takes an object identifier that must be valid at the time of the call.
- [DestroyHandle](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7437) and [GetObjectIDFromHandle](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/proftoeeinterfaceimpl.cpp#L7467) are asynchronous entry points, which any thread may call at any time.
- A runtime that monitors collections for the profiler (`COR_PRF_MONITOR_GC`) reports every handle from inside the function that makes or destroys it.
  [CreateHandleCommon](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/gchandleutilities.h#L77-L87) and [DestroyTypedHandle](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/gchandleutilities.h#L344-L348) call [DiagHandleCreated and DiagHandleDestroyed](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/gchandleutilities.cpp#L22-L43), which deliver the `HandleCreated` and `HandleDestroyed` callbacks on the calling thread.
  With the filter described below switched off, the handle example received 13 such callbacks for its 13 handles, each inside its own `create_handle` call.

## Considered approaches

- Keep handles inside the contexts.
  A handle that cannot leave its callback does nothing that an `ObjectId` does not.
- An `unsafe` owned value, like `RejitRequester`.
  It makes every user responsible for a lifetime that the SDK is able to check.
- A process-wide runtime that an owned value looks up.
  Decision 0002 rejected it: it hides state and does not establish that the runtime is there.
- An owned value that carries a reference to the profiling interface and a share of the operation gate.
  This is the chosen approach.

## Ownership and shutdown

`Runtime` holds the operation gate in an `Arc`.
A value that outlives a callback holds a clone of that `Arc` and a counted reference to the profiling interface that it calls.
Every operation of the value enters the gate first, exactly as a context operation does, and holds it for the native call only.
Once shutdown has closed the gate, the operation returns `Error::Shutdown` and the runtime is not called.
Dropping the value then releases the interface reference and does nothing else, because the runtime reclaims what it owns when it goes.

The counted reference does not keep the runtime alive, and it is not what makes the value safe.
The gate is: an operation that entered before closure finishes before `Shutdown` returns, and one that comes later is refused.

`ObjectHandle` is `Send` and `Sync`.
The profiling interface is free-threaded, the two functions that a handle calls after its creation may be called from any thread, the handle is a slot of the runtime's handle table that only this value names, and destruction consumes the value.

## Creation and resolution

A handle is made by `ObjectContext::create_handle`, and nowhere else.
The context exists only during `ObjectAllocated` and `ExceptionThrown`, which the runtime delivers in cooperative mode on the thread that owns the object.
That gives `CreateHandle` both of the things it needs: a thread inside a callback, and an identifier that names the object for as long as the call takes.

`ObjectHandle::object_id` returns what the handle refers to as an `ObjectId`, which is an observation like every other identifier: the address of the object at that moment.
`ObjectContext::resolve` returns a context for the object, and it exists for the same reason that the delivered object's context does.
An object callback runs with collections held off, so the object stays where it is until the callback returns.
No safe operation reads an object from a thread of the profiler.

## Reentrancy

The SDK does not tell the profiler about the handles that it makes for the profiler.
The runtime delivers those two callbacks inside the SDK's native call, so user code would run:

- under the operation gate, which decision 0003 forbids, because a callback that waits for the shutdown callback would then keep shutdown from ever reaching it;
- inside a safe function that the profiler called, possibly with a lock of the profiler held, which a `raw_handle_created` that takes the same lock would wait for forever.

The guard of the operation gate marks its thread for as long as it lives, which is the length of a native call and of the copying of what it returned.
The dispatch of `HandleCreated` and `HandleDestroyed` returns success without calling the profiler on a marked thread.
The mark is exact for a handle: neither native function makes or destroys another handle, neither triggers a collection, and the callback arrives on the calling thread.
`ObjectHandle::as_raw` is the number that the callbacks would have carried, for a profiler that matches handles with the roots of a collection.

The mark belongs to the gate and not to the handle operations, because the rule is about the gate.
A callback of this kind on a marked thread is a report from inside an operation of the SDK whichever operation that is, so it is kept from the profiler without each operation having to know what the runtime reports from it.
The first version of this decision marked the thread around the two handle functions only.
That left the profiler to be called under the gate if any other operation made the runtime report a handle.

Two alternatives were rejected.
Delivering the callback under the gate keeps the native event stream whole and brings back both hazards above.
Delivering it after the native call returns needs the profiler value, which an owned handle does not have, and a callback frame to deliver from, which a destruction on a thread of the profiler does not have.

## Consequences and remaining limits

Entering the gate reads one more pointer.
A callback that calls nothing still causes no gate traffic.

The mark is a thread-local count with no destructor, raised and lowered by the guard of every operation and read by the callbacks that the runtime makes from inside calls.
It is the first thread-local of the SDK, and it adds a thread-local increment and decrement to every native operation.
A guard no longer moves between threads, which none did.

A profiler that monitors collections sees every handle of the process except its own.
This is a deliberate difference from the native event stream, and the rustdoc of `ObjectHandle` states it.

A handle that is still held when shutdown begins is never destroyed natively.
That is correct at process exit, which is the only shutdown the SDK supports.
Detach is different: the process goes on, so handles must be destroyed before the runtime lets go of the profiler, and the detach work has to provide for that.

Handles are made only for allocated and thrown objects.
Objects that other callbacks report, such as the roots and references of a collection, are delivered in other thread states and need their own review.

## EventPipe providers and events

An event that the profiler writes has the same shape as a handle: `EventPipeEvent` holds the profiling interface and a share of the gate, is `Send` and `Sync`, and returns `Error::Shutdown` once shutdown has begun.
A provider does not: creating one and defining its events take the lock of the EventPipe configuration and may trigger a collection, and a release runtime does not refuse them inside a callback that must not.
`EventPipeProvider` is therefore a scope of `Initialize`, like the context that makes it, and only the events leave.

The runtime makes two callbacks from inside these calls.
It reports a new provider from inside `EventPipeCreateProvider`, and it delivers a written event to the sessions of the profiler from inside `EventPipeWriteEvent`, on the calling thread in both cases.
Both are kept from the profiler by the rule above, for the reasons above.
A profiler is not told about the provider that it creates through the SDK, which it has just been given.
A profiler that listens to its own provider is not told about the events that it writes through the SDK, which it has just written.

Delivery of the profiler's own events to itself was considered, because a session exists to deliver events.
It was rejected: the delivery callback would run under the gate and inside `EventPipeEvent::write`, a profiler that writes events with a lock held and takes that lock when an event arrives would wait for itself, and the profiler gains nothing that it did not have when it called `write`.
The events of every other writer reach the profiler on the threads that write them, outside any operation of the SDK.

The rule also covers an event that some other operation of the SDK makes the runtime write on the calling thread, such as the event that the runtime writes for a new handle.
A profiler that listens for those is not told about the ones that its own calls cause.

## EventPipe sessions

A session is started during `Initialize`, for the reasons that a provider is created there, and holds the gate for the native call.
The session that results is owned, like a handle, but there is little to do with it: the runtime gives a session no operation that is safe from every thread.

Stopping a session is the first operation of an owned value that the gate cannot cover.
The runtime tells each provider that the session is gone from inside the call, on the calling thread, and for an event source of the application that is managed code, which the profiler has callbacks for.
Three ways to treat those callbacks were considered.

- Hold the gate and keep the callbacks from the profiler, as for a handle.
  A profiler that is not told of a method that is compiled, or of a module that is loaded, on that thread has lost something that it cannot get back.
- Hold the gate and deliver the callbacks.
  Decision 0003 forbids it: shutdown would wait for code of the profiler, which can be waiting for shutdown.
- Do not hold the gate, and make the call unsafe.
  This is what decision 0003 already says of a request from a thread of the profiler, and it is the one that was chosen.

`EventPipeSession::stop` therefore checks the gate and releases it before it calls the runtime.
It is refused once shutdown has begun, and the caller answers for a shutdown that begins during the call.
It is also the caller that keeps it out of callbacks, where the runtime would wait for itself or take a lock that it must not; the types cannot tell a thread of the profiler from a thread of the runtime.

A session does not ask for the rundown events of the runtime.
They are written inside the call that stops the session, or inside the shutdown of the runtime, after the profiler's own.

The runtime's function that adds a provider to a session has no effect on a provider that exists, so the SDK does not offer it.

## Evidence

Unit tests drive a handle through a fake `ICorProfilerInfo13`: creation of each kind, resolution, native failures, use from other threads, and refusal after shutdown without a native call.
Unit tests drive a provider, its events and a session through the same fake; see the [safety model](../safety.md#eventpipe-provider-and-event-evidence).
Dispatch tests check that each of the four callbacks reaches the profiler from an unmarked thread and not from a marked one.
The `handle-profiler` and `eventpipe-profiler` examples check the same on real runtimes: neither is told of a handle, a provider or an event that it made through the SDK.
The handle example checks the same on a real runtime against a managed fixture that refers to its own objects only weakly; see the [safety model](../safety.md#object-handle-evidence).
