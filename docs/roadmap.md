# Roadmap

This is the list of known gaps and planned work.
Nothing is listed as supported on the basis of compilation alone.
Discuss larger items in an issue before starting.

## Safety and validation

- An independent review of the unsafe code and native lifetime contracts.
- Sustained fuzzing, stress and sanitizer campaigns, including ThreadSanitizer or CLR sanitizer integration.
- Longer shutdown contention and hosting tests.
  Draining cannot cancel a native call that has already stalled.
- A broader native lock-order review for new wrappers.
- Validation on dedicated Linux hosts and containers in addition to CI runners.
- Native ABI probes on Linux, not only Windows.

## Platforms and runtimes

- Windows x86, macOS and musl.
- .NET Framework and older CoreCLR releases.
- Single-file applications, ReJIT of generic instantiations, and IL rewriting in collectible assemblies.

## Raw bindings

- Expose private native record fields through accessors, extend field-offset checks, and clarify raw COM output-pointer ownership.

## IL rewriting

- Wrapping a method body with a catch handler, which has to say what follows the handler: a rethrow, or a return of some value.
  `wrap_in_try_finally` and `wrap_in_try_fault` cover the handlers that end by themselves, and a catch around a body is built with `add_region`; see [wrapping a body](il.md#wrapping-a-body).
- Wrapping a body that has a `tail.` call or a `jmp`, which needs the prefix removed or the `jmp` turned into a call with the signature of the method.
  Such a body is rejected with `ErrorKind::Unwrappable`.
- A typed builder for the types of new locals.
  `LocalSignature::push` takes a `TypeSignature`, which is built by hand or parsed from a blob.
- A place in the exception table for a new handler other than last among the handlers of one protected block.
  `add_region` puts the new region after the regions that protect the same block, so the runtime asks it last; see [exception regions](il.md#exception-regions).
- An operation that puts a probe on one edge of a branch or a switch.
  It is built today from an inserted probe, an inserted branch and a new target; see [a probe on an edge](il.md#a-probe-on-an-edge).
- Policies for inserted branches and switches, which are always inserted detached.
- A control-flow check for edits.
  The editor does not check that control may flow between exception regions the way an edit leaves it; see [where inserted code is valid](il.md#where-inserted-code-is-valid).
- Small exception sections when every clause fits.
  The editor writes every clause in a fat section, which is valid and twelve bytes longer for each clause.
- Signature-aware stack analysis, so that the stack bound is exact and covers edits that change control flow.
  The editor's bound is checked for probes and conservative for other edits, and the caller states it after an edit that changes where control goes, such as an inserted or retargeted branch or a removed `ret`.

## Managed assembly loading

- Readiness coordination, so concurrent callers can wait for helper initialization rather than only suppressing duplicate attempts.
- Dependency isolation and loading embedded payloads.
- Collectible and attach scenarios.

## Higher-level APIs

- A call stack for an allocation sample.
  The runtime gives the session of a profiler no stack, so this needs a stack snapshot that is reviewed for the callback of a delivered event, which runs inside the allocation.
- EventPipe follow-ups for writing: whether a session has enabled an event, which the runtime reports through the callback of `EventPipeCreateProvider2`, so that a profiler can skip the work of an event that nobody reads; providers and events defined after initialization, which needs a callback where the runtime may collect; and decimal fields.
- EventPipe follow-ups for sessions: a typed reader of the fields in the description of an event, so that a profiler can read events that it does not know in advance; sessions started after initialization; rundown events, which the runtime writes inside the call that stops a session; and a safe way to stop a session, which needs the SDK to know that a thread is the profiler's own and outside every callback.
  Typed decoding of the events of the runtime itself is not planned beyond allocation sampling and thread samples.
- Handles to objects that other callbacks report, such as the roots and references of a collection.
  `ObjectContext::create_handle` covers allocated and thrown objects; see [decision 0006](decisions/0006-owned-runtime-handles.md).
- Detach follow-ups: a detach that waits for the threads of the profiler, which needs the SDK to own those threads; stopping the sessions of a profiler as part of the request, which needs the safe way to stop a session above; and why the library of a detached profiler stays mapped on Linux, where the attach example finds it still loaded after the runtime has closed it.
- Attach follow-ups: the enumerations with which an attached profiler catches up on the modules, the compiled methods and the threads that were there before it, which the SDK does not wrap; and ReJIT requested by an attached profiler, which the runtime allows and no suite has executed.
- Enter and leave hook follow-ups: the arguments, the return value and the frame information of a hooked function, which the runtime offers a hook on the path with information; and a run on ARM64, where the hooks of both paths and the stubs of the fast path are unexecuted.
- Thread sampling follow-ups; see [decision 0007](decisions/0007-cpu-sampling.md).
  A reviewed way to describe a function from its identifier outside the callback that compiles it, so that a sampled function that was never compiled in view of the profiler has a name, which is all precompiled framework code.
  The functions of dynamic methods, which `GetFunctionFromIP3` gives and `GetDynamicFunctionInfo` names.
  The cost of a round of samples for a process with many threads, which is unmeasured.
  Sampling at a rate and of threads that the profiler chooses, through `SuspendRuntime` and `DoStackSnapshot` of another thread, which stays a raw operation until it is reviewed.
- Two findings in the runtime to report upstream, with the source in the [safety model](safety.md#code-lookup-evidence).
  `EventPipeEventDelivered` is given the size of the stack in bytes as its number of frames.
  `GetFunctionFromIP` takes no lock on a thread that the runtime has no thread for, which leaves the lookup unprotected from the unloading of collectible code, and it ends the process for some addresses that are in no method.

## Performance

- Per-callback latency, native allocation and operation-gate contention measurements.
- Metadata, IL and ReJIT microbenchmarks, and regression thresholds on a dedicated host.
