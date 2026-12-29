# Stack snapshots and CPU profiling

The SDK gives a profiler stacks in two ways.
Neither starts a timer, suspends a thread or walks a stack on the profiler's behalf: the runtime does that work, at moments that it knows to be safe.

## The stack of the current thread

`ObjectContext::stack_snapshot` walks the stack of the thread that an allocation or exception callback runs on, into storage of a fixed size that the caller supplies.
The SDK does not allocate or call user closures inside the native stack-walk callback.
Buffer exhaustion is reported as truncation.
Returned function IDs and instruction pointers are observations, not lifetime leases.
This path has executed on Windows and Linux, x64 and ARM64, with .NET 10 and 11; the `stack-profiler` example uses it at exception events.

This is the stack of an event, and says nothing about where time goes.

## The stacks of every thread, about once a millisecond

The runtime has a sampler of its own, which an EventPipe session switches on.
A thread of the runtime suspends the runtime, walks the stack of every managed thread, delivers each stack to the profiler and resumes the runtime, about once a millisecond.
`ThreadSampling` reads those samples, and `EventPipeContext::function_at` gives the function of a frame; the [callback guide](callbacks.md#thread-sampling) shows how.

The `cpu-sampling-profiler` example counts the samples by function.
Its fixture spends the processor in `CpuSamplingWork.Spin` on one thread for 1.2 seconds while a second thread waits in `CpuSamplingWork.Idle`:

```text
SDK_CPU_TOP function=CpuSamplingWork.Spin own=783
SDK_CPU_SAMPLES function=CpuSamplingWork.Drive own=0 total=784 waiting=1
SDK_CPU_SAMPLES function=CpuSamplingWork.Idle own=0 total=784 waiting=783
SDK_CPU_SAMPLES function=CpuSamplingWork.Spin own=783 total=784 waiting=1
SDK_SHUTDOWN samples=1750 managed=822 external=928 frames=7073 unresolved=192 threads=2 deliverers=1 suspended=1750 running=0 functions=184 passed_over=1 errors=0
```

`own` counts the samples that found a thread running in the function itself, `total` the samples that have it anywhere in the stack, and `waiting` the ones of those that found the thread outside managed code.
The waiting thread was sampled as often as the spinning one, and none of its samples count as time on the processor.

What this sampler is, and is not:

- It samples every managed thread, running or not, on the wall clock.
  The kind of a sample says whether the thread was running managed code, which is enough to find where the processor went and not enough to tell native code from waiting.
- It reports managed frames only, the innermost 100, and no thread that has none.
- It finds a thread where the runtime could stop it, which is not always where the thread was.
  A thread that reaches a poll for a suspension before the runtime stops it is stopped inside the poll, and on .NET 10 the poll is a managed helper of the runtime, which is then the innermost frame.
  On .NET 10.0.15 on Linux x64, a loop that read the clock once in 65536 steps had `Thread.PollGCWorker` innermost in two samples of five, and its own function in the rest; reading the clock once in 1048576 steps made it about one sample in thirty.
  The function is the caller in those samples, so the count of the stacks that it is in does not change.
- It stops the whole runtime for each round, and the profiler's callback runs inside the stop.
  The cost grows with the number of threads and the depth of their stacks, and has not been measured.
- Its interval is fixed at one millisecond.
  The example was given about 650 rounds a second on Windows x64.
  On Windows the runtime sets the timer period of the machine to get them.
- A function is named only if the profiler saw it compiled.
  Precompiled framework code has an identifier and no name, and a dynamic method has neither.

The callback of a sample must not wait for a managed thread, take a lock that a thread can hold while it runs managed code or calls the runtime, read metadata, or ask the runtime for anything that suspends it or collects.
The SDK cannot enforce that.

## What the SDK does not do

It does not suspend threads, and it does not walk the stack of a thread other than the current one.
The [DoStackSnapshot contract](https://learn.microsoft.com/en-us/dotnet/framework/unmanaged-api/profiling/icorprofilerinfo2-dostacksnapshot-method) lets a profiler do both, with a seed context and a thread that it has suspended itself, and a profiler that gets it wrong deadlocks or corrupts the process.
That work stays available through the raw interfaces with the full native contract.

It does not sample outside the process.
ETW and `perf` see native frames and the kernel, measure the processor and cost the application almost nothing, and a product that wants them runs them beside the profiler.

[Decision 0007](decisions/0007-cpu-sampling.md) gives the reasons, and the safety model gives the evidence for [the samples](safety.md#thread-sample-evidence) and for [the lookup of a frame](safety.md#code-lookup-evidence).
