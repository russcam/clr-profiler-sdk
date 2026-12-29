# 0007: CPU sampling through the thread samples of the runtime

Status: Accepted.

## Problem and evidence

A statistical profiler looks at the stacks of the threads at intervals and counts where it finds them.
The profiling interface gives a profiler one function for that, `DoStackSnapshot`, and leaves the timer, the suspension of the thread and the choice of a safe moment to the profiler.
The SDK offers `DoStackSnapshot` only for the current thread inside an allocation or exception callback, where none of that is needed.
The question is what the SDK offers a profiler that wants samples of every thread.

The runtime has a sampler of its own, which EventPipe sessions switch on.
The [safety model](../safety.md#thread-sample-evidence) follows it through the pinned runtime, and the `cpu-sampling-profiler` example ran it on .NET 10 and 11.
What they establish:

- A session of a profiler that names the provider `Microsoft-DotNETCore-SampleProfiler` is given the samples, and each sample comes with the stack of its thread.
  It is the only event that reaches the session of a profiler with a stack.
- A thread of the runtime takes a round of samples about once a millisecond.
  It suspends the runtime, walks the stack of every managed thread, delivers each stack to the profiler from inside that suspension, and resumes the runtime.
  The example measured about 650 rounds a second on Windows x64.
- A sample is taken of a thread whether it runs or waits, and says which: a thread that the suspension stopped in managed code, or a thread that was outside it.
  Threads with no managed frame are not reported, and native frames are left out.
- The interval is fixed, and a profiler cannot choose which threads are sampled.

Two things were found on the way that decide what is safe.

- The runtime passes the size of the stack in bytes where the interface asks for the number of frames.
  The SDK had taken it for a count since it first delivered events, and lent the profiler a stack eight times too long.
  That is fixed, and the `stack` of an event is now a type of its own.
- The function that turns an address into a function, `GetFunctionFromIP`, is safe to call in fewer places than its contract says.
  It keeps the code that it reads from being unloaded only on a thread of the runtime, and it does not check the address before it reads the code around it.
  Given the words that followed the frames in those over-long stacks, it ended the process in 6 of 21 runs.
  The [evidence](../safety.md#code-lookup-evidence) has the source for both.

## Considered approaches

- `DoStackSnapshot` of another thread, from a thread of the profiler.
  The profiler suspends the target with the operating system, gives the runtime a register context to start from, and resumes it.
  This is what the function was designed for, and it samples exactly the threads and at exactly the rate that the profiler wants.
  It is also where profilers deadlock and corrupt processes: the target can be stopped while it holds the lock of the heap, of the loader or of the code manager, and anything the profiler then does that needs that lock waits forever.
  On Linux there is no way to suspend a thread from outside, so the profiler sends a signal and walks the stack inside the handler, where almost nothing is safe to call.
  A safe Rust function cannot make any of that true, so this would be an unsafe operation with a long contract, a timer, a thread and platform code behind it.
- `ICorProfilerInfo10::SuspendRuntime`, then `DoStackSnapshot` of each thread, then `ResumeRuntime`.
  The runtime does the suspension, so no thread is stopped in the middle of a lock of the runtime.
  It is the same pause as the runtime's own sampler, at a rate that the profiler chooses, and it needs a thread of the profiler, the enumeration of threads and a reviewed way to call `DoStackSnapshot` of another thread.
  It is the natural next step if the fixed interval of the runtime's sampler turns out to be the limit; nothing here closes it off.
- Sampling outside the runtime: ETW or `perf` with the runtime's map of compiled code.
  It sees native frames and the kernel, costs the application almost nothing, and measures the processor and not the wall clock.
  It is not something a profiler in the process does through the profiling interface, so it is not something this SDK can offer; a product that wants it runs it beside the profiler.
- The thread samples of the runtime, through an EventPipe session.
  This is the chosen approach.

## Decision

The SDK reads the runtime's thread samples and adds no sampler of its own.

`ThreadSampling` holds what a session asks for and reads the samples, in the way that `AllocationSampling` does for allocations.
A `ThreadSample` is the sampled thread, what it was doing, and its stack.
Nothing is started, suspended or walked by the SDK: the timer, the suspension and the stack walk are the runtime's, and the runtime is the one that knows when they are safe.

`EventPipeContext::function_at` gives the function of a frame, and is the only lookup of an address.
It takes a frame of the stack of the delivered event and not an address, it is refused on a thread that the runtime has no thread of its own for, and it exists only inside the delivery callback.
Each of the three follows from what `GetFunctionFromIP` was found to need.
The plan for this work was to record addresses in the callback and to look them up afterwards on a thread of the profiler; that is the one place where the runtime does not protect the lookup, so the lookup is made in the callback and the profiler keeps the answers.

What the delivery callback of a sample may do is stated in the rustdoc of `ThreadSampling::sample` and not enforced.
Every managed thread waits for it.
It may read the sample, look up the frames, count, and write to memory of its own.
It must not wait for a managed thread, take a lock that a thread can hold while it runs managed code or calls the runtime, read metadata, or ask the runtime for anything that suspends it or collects.

The name of a function cannot be asked for there, and the SDK has no safe way to ask for it from an identifier afterwards, because an identifier does not show that the function is still loaded.
A profiler records names when functions are compiled and joins them to the samples by identifier.

## Consequences and remaining limits

The samples measure where threads are, not what the processor does.
A thread that waits is sampled as often as a thread that runs.
The kind of a sample separates the two well enough to find the function that spends the processor, which is what the example does, and no better: a thread in native code and a thread that is blocked look the same.

A sample finds a thread where the runtime could stop it.
A thread that reaches a poll for a suspension first is stopped inside the poll, and on .NET 10 the innermost frame is then a managed helper of the runtime and not the function that was running.
On .NET 10.0.15 on Linux x64 that was two samples in five of a loop that read the clock once in 65536 steps, and about one in thirty once the loop read it sixteen times less often.
A profiler that counts by the innermost frame alone gives such a helper the time of its callers.

Every round stops the whole runtime, and the callback of the profiler is inside the stop.
The cost grows with the number of managed threads and with the depth of their stacks, and it is paid whether or not the profiler wants every thread.
The cost was not measured here.

The interval is the runtime's, one millisecond, and on Windows the runtime changes the timer period of the machine to get it.

A function that was never compiled in view of the profiler has no name, which is all precompiled framework code under the default settings of the runtime.
A dynamic method has no function at all.
Both need a reviewed way to describe a function from its identifier, which is on the [roadmap](../roadmap.md).

The stack of an event became `EventStack` and is no longer a slice.
A profiler reads the addresses with `frames()`.

`DoStackSnapshot` of another thread stays a raw operation.

## Evidence

Unit tests read a sample with each kind, pass over events that are not samples, check the provider by name once and by identifier afterwards, and drive the lookup through a fake profiling interface: a frame in code, a frame in none, a frame that the stack does not have, a thread that is not the runtime's, a native failure, and refusal after shutdown without a native call.
A dispatch test delivers a stack with its size in bytes, as the runtime does, and a size that is not a whole number of frames.

The `cpu-sampling-profiler` example and its oracle run on real runtimes; the [safety model](../safety.md#thread-sample-evidence) says what they check.
