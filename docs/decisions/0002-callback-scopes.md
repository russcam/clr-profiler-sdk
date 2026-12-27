# 0002: Callback-scoped runtime access

Status: Accepted.

## Context

A numeric CLR ID or an `AddRef`'d profiler-info interface does not keep the runtime, a module or an object alive.
Many native methods are legal only in specific callbacks or thread states.
A general safe "runtime" object would conceal these restrictions.

## Options

- A global, reference-counted runtime handle.
  It does not establish actual CLR liveness.
- Unsafe APIs everywhere.
  This preserves too much of the boilerplate the SDK exists to remove.
- Callback-specific contexts, plus raw escape hatches.

## Decision

The SDK passes borrowed, non-`Send`, non-`Sync` contexts to the initialization, JIT, module, object and ReJIT callbacks.
Safe methods only touch objects protected by those callbacks, copy native buffers before returning, and validate token kinds where user-supplied tokens enter.
Initial event masks are configured during initialization.
Metadata snapshots own their data, while numeric IDs explicitly remain observations.

## Consequences

Raw access and asynchronous ReJIT keep `unsafe` contracts.
This limits the safe API surface, but avoids claiming ownership guarantees the CLR does not offer.
The examples exercise metadata, object sizes, initial IL, ReJIT and stack snapshots without implementing any COM.
