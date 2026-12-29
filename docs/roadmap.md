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

- Wrapping a method body in a `try` block with a finally or fault handler, with its returns rewritten, and a helper for the local signature that needs.
  The pieces exist: insertion policies, branch and switch editing, and exception region editing; see the [IL guide](il.md#editing-method-bodies).
- A place in the exception table for a new handler other than last among the handlers of one protected block.
  `add_region` puts the new region after the regions that protect the same block, so the runtime asks it last; see [exception regions](il.md#exception-regions).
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

- Safe APIs for EventPipe, object handles and allocation sampling, which are currently raw only.
- Dynamic attach and detach.
- Enter, leave and tail-call hooks with validated register-preserving stubs.
- Statistical CPU sampling; see [stack snapshots and CPU profiling](cpu-sampling.md) for the constraints.

## Performance

- Per-callback latency, native allocation and operation-gate contention measurements.
- Metadata, IL and ReJIT microbenchmarks, and regression thresholds on a dedicated host.
