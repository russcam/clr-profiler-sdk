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

`create_handle` and the destruction of a handle mark the thread for the length of the native call.
The dispatch of `HandleCreated` and `HandleDestroyed` returns success without calling the profiler on a marked thread.
The mark is exact: neither native function makes or destroys another handle, neither triggers a collection, and the callback arrives on the calling thread.
`ObjectHandle::as_raw` is the number that the callbacks would have carried, for a profiler that matches handles with the roots of a collection.

Two alternatives were rejected.
Delivering the callback under the gate keeps the native event stream whole and brings back both hazards above.
Delivering it after the native call returns needs the profiler value, which an owned handle does not have, and a callback frame to deliver from, which a destruction on a thread of the profiler does not have.

## Consequences and remaining limits

Entering the gate reads one more pointer.
A callback that calls nothing still causes no gate traffic.

The mark is a thread-local `Cell<bool>` with no destructor, read by two callbacks and written by two operations.
It is the first thread-local of the SDK.

A profiler that monitors collections sees every handle of the process except its own.
This is a deliberate difference from the native event stream, and the rustdoc of `ObjectHandle` states it.

A handle that is still held when shutdown begins is never destroyed natively.
That is correct at process exit, which is the only shutdown the SDK supports.
Detach is different: the process goes on, so handles must be destroyed before the runtime lets go of the profiler, and the detach work has to provide for that.

Handles are made only for allocated and thrown objects.
Objects that other callbacks report, such as the roots and references of a collection, are delivered in other thread states and need their own review.

This decision covers values whose native operations do not exist to call the profiler back.
An EventPipe session delivers an event to the profiler on the thread that writes it, and there the callback is the purpose of the call.
That case is decided with the EventPipe work.

Unit tests drive a handle through a fake `ICorProfilerInfo13`: creation of each kind, resolution, native failures, use from other threads, and refusal after shutdown without a native call.
A dispatch test checks that the two callbacks reach the profiler from an unmarked thread and not from a marked one.
The handle example checks the same on a real runtime against a managed fixture that refers to its own objects only weakly; see the [safety model](../safety.md#object-handle-evidence).
