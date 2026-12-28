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
- Native ABI probes on Linux, not only Windows x64.

## Platforms and runtimes

- Windows and Linux ARM64, Windows x86, macOS and musl.
- .NET Framework and older CoreCLR releases.
- Single-file applications, ReJIT of generic instantiations, and IL rewriting in collectible assemblies.

## Raw bindings

- Expose private native record fields through accessors, extend field-offset checks, and clarify raw COM output-pointer ownership.

## IL rewriting

- Cascading branch-widening, switch-edge and exception-boundary fixtures, with independent comparison of every relocated exception clause field.
- Checked block insertion, branch retargeting, switch and exception-region editing with explicit policies for incoming targets and region membership.
- A checked stack budget for inserted probes, before general signature-aware stack analysis.
- Byte offsets for the IL failures that still report none: split prefix groups, and exception clauses that are malformed or off an instruction boundary.
- Branch coverage and ILVerify-based differential testing.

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
