# 0003: Drain native operations, not user callbacks, at shutdown

Status: Accepted.

## Problem and evidence

The callback active flag prevented new dispatch after shutdown but could not stop
a callback already executing from using profiler-info later. The official
[Shutdown contract](https://learn.microsoft.com/en-us/dotnet/framework/unmanaged-api/profiling/icorprofilercallback-shutdown-method)
prohibits profiler-info calls after Shutdown returns. Pinned runtime
[EEShutDownHelper](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/vm/ceemain.cpp)
permits callbacks concurrently and afterward; profiler object retention does not
extend the profiler-info call contract.

## Considered approaches

- Another active check before native calls still has a check/use race.
- Waiting for all user callbacks can deadlock a callback waiting for shutdown and
  adds synchronization even to callbacks that do not call CLR.
- Making ordinary metadata/object operations unsafe pushes a pervasive lifecycle
  obligation onto users and defeats the scoped SDK boundary.
- Atomic admission around each SDK operation bounds shutdown coordination to code
  the SDK controls. This is the chosen approach.

## Ordering and scope

One atomic word combines a permanent closed bit and an operation count. Entry's
compare/exchange either precedes closure and contributes to the count, or observes
closure and returns InvalidState. Closure preserves the count and waits for zero.
Release on guard destruction and Acquire on draining establish completion before
Shutdown returns. Nested operations are counted independently. Panics and errors
release guards through RAII. The counter cannot wrap into the closed bit.

Guards cover native calls and copying their returned buffers, including native
enumeration cleanup. They never cover user callbacks or profiler-worker waits.
No-op callbacks incur no operation-counter traffic. Owned metadata references
retain normal IUnknown ownership; arbitrary raw calls and unsafe worker handles
continue to require caller-managed shutdown coordination.

The added regression pauses a managed background thread inside its JIT callback.
The main thread exits; user shutdown releases that callback and waits for its
attempted metadata query to be rejected. A whole-callback gate would prevent
progress. Separate unit tests hold active operations while closing the gate and
check late-entry rejection, draining and panic cleanup.

## Consequences and remaining limits

Runtime operations add atomic read/modify/write traffic, potentially contending
when many callbacks query CLR simultaneously. Dedicated operation/contention
benchmarks remain necessary. Existing counter-only benchmarks do not measure
that cost. No speculative cache or global callback mutex was introduced.

An operation stuck inside native code cannot be canceled safely. Shutdown must
wait rather than return into possible runtime teardown. The native runtime
changes some lock behavior before delivering Shutdown, so new wrappers require
review for shutdown lock dependencies and synchronous user reentrancy. Real
overlap tests establish the exercised paths, not every hosting/lock-order case.
Sustained stress testing and an independent native lifetime review remain open; see the roadmap.
