# Stack snapshots and CPU profiling

The `stack-profiler` example captures stacks synchronously at exception events into fixed-size stack storage.
The SDK does not allocate or call user closures inside the native stack-walk callback.
This path has executed successfully on Windows and Linux, x64 and ARM64, with .NET 10/11.
Buffer exhaustion is reported as truncation.
Returned function IDs/IPs are observations, not lifetime leases.

This is event-triggered stack capture, not a statistical CPU profiler.
Uniform CPU sampling needs an independent timer/signal/OS sampling mechanism and a sound strategy for target-thread suspension, register contexts, native unwinding and symbol lifetime.
Forcing arbitrary thread suspension into a safe-looking Rust API would conceal significant deadlock and process-corruption risks.

The [official DoStackSnapshot contract](https://learn.microsoft.com/en-us/dotnet/framework/unmanaged-api/profiling/icorprofilerinfo2-dostacksnapshot-method) distinguishes synchronous current-thread walks from asynchronous walks requiring additional suspension/seed obligations.
The SDK exposes only the synchronous allocation/exception callback path safely.
Advanced asynchronous work remains available through raw interfaces with the full native contract.

EventPipe/ETW/perf integration is a useful separate layer to investigate.
It must not become an obligatory backend, thread pool or dependency of this SDK.
