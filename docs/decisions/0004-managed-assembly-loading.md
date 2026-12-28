# 0004: Execute managed loading from injected IL

Status: Accepted.
Implemented behind the `il` feature.

## Context

Profilers often need to introduce a managed instrumentation assembly without requiring the host to configure `DOTNET_STARTUP_HOOKS`.
Native profiler callbacks cannot call managed loading APIs directly.
Production .NET profilers solve this by generating managed loader methods and injecting a call to them into an early managed method.
They also separate a catching wrapper from the inner loader, so managed binding and JIT failures are contained.

## Decision

Expose `ModuleContext::define_assembly_loader` and `JitContext::inject_assembly_loader`.
Definition occurs only during a successful `ModuleLoadFinished`: the new type, static guard field, methods and allocated IL are installed before the type is published.
The returned handle owns module-local IDs, not a COM reference or a module lease.
Callers own method selection, module lifetime and helper trust, so both operations that establish execution behavior are `unsafe`.

The generated loader accepts an absolute DLL path and a public bootstrap type.
Its inner method calls `Assembly.LoadFrom(string)` and `Assembly.CreateInstance(string)`.
A separate non-inlineable wrapper claims one attempt with a compare-exchange before calling the inner method inside a `catch (System.Exception)`.
Putting the guard in the outer method also prevents retrying after an inner JIT failure.
Losing callers never wait: this is attempt suppression, not a readiness barrier, so callers must arrange their own bootstrap ordering.

No managed code runs while a native SDK gate is held.
Native metadata and body installation acquire the runtime operation gate and release all temporary COM references inside it.
The managed calls execute later, as ordinary application IL.
`ModuleMetadata::apply_changes` publishes metadata added in later JIT callbacks; it is not permission to change loaded type layouts.

## Alternatives

- Runtime startup hooks are useful, but require host configuration and a startup hook assembly, which this design avoids.
- Loading embedded bytes through a P/Invoke callback requires native exports, resource packaging, native buffer ownership and copying.
  A file path establishes the general API with fewer moving parts and no mandatory managed SDK dependency.
  Unlike byte-array loading, `LoadFrom` targets the default load context and does not isolate helper dependencies.
- A type initializer gives runtime-controlled once semantics, but adds waiting, initializer cycles and failure poisoning.
  An explicit atomic attempt guard is simpler and skips reentrant calls.
- Calling native hosting APIs inside profiling callbacks violates the callback execution boundary.

## Consequences

The assembly-loader example bootstraps at `Main` entry and instruments a separate non-inlined target after the helper loads.
Its tests cover normal execution, a missing DLL, a missing bootstrap type, a throwing constructor, concurrent first attempts and an unprofiled run.
The managed helper tracks readiness separately, so probes that loaded but did not initialize stay inactive.

Caught exceptions are discarded; bootstrap failures are not reported as Rust errors after injection has returned.
`CreateInstance` can return null.
Fatal native failures, invalid IL and a hanging initializer cannot be recovered by the wrapper.
No custom resolver, waits, thread pool, logging backend or managed dependency is imposed on SDK users.
Embedded payloads, readiness coordination, dependency isolation and collectible or attach scenarios remain future work.
