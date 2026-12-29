# Callback and runtime contracts

`Profiler::initialize` is the only required method: it runs during the CLR `Initialize` callback and returns the profiler value that every later callback borrows.
Build configuration and other state there as ordinary fields; a profiler needs no `Default` implementation and no `OnceLock` or `Mutex<Option<T>>` for state that is known at startup.
Returning an error or panicking from it fails the CLR callback, so no profiler value exists and no other callback, including `shutdown`, is dispatched.
The other callbacks have default implementations; ordinary users implement only selected ones.
Dispatch is monomorphized for the profiler type.
CLR vtables remain the required native indirection.
Callback versions 1-11 are implemented, with 95 callback slots.
Less common callbacks currently use `unsafe raw_*` methods and the official native parameters.
A callback that has a safe method has no raw one.
Raw interface versions 1-15 are available.

Callbacks are synchronous, concurrent and potentially reentrant.
`Profiler` requires `Send + Sync`; use atomics for counters.
Never hold a Rust lock while calling into CLR or waiting for managed execution.
Do not log or resolve metadata on every allocation in a production allocation profiler.
Event masks themselves can incur substantial runtime overhead.
`EventMask` names the native flags that are not deprecated and converts from `sys::COR_PRF_MONITOR` and `sys::COR_PRF_HIGH_MONITOR` for the rest; the `raw_*` callbacks need the flag that the native documentation lists for them.

| Context | Permitted SDK operations | Lifetime |
| --- | --- | --- |
| ProfilerContext | Runtime description, capabilities, whether the profiler is attached, initial event mask, EventPipe provider and event definition, EventPipe session start | Initialize or InitializeForAttach only |
| JitContext | Current method metadata/IL, initial IL replacement | JITCompilationStarted, safe-to-block required |
| ModuleContext | Method metadata within the delivered loaded module | Successful ModuleLoadFinished |
| ObjectContext | Delivered object's size/class snapshot, stack snapshot, handle creation, the object of a handle | ObjectAllocated or ExceptionThrown only |
| RejitContext | Current method metadata and replacement IL | GetReJITParameters only |
| EventPipeContext | Name of the delivered or created provider, the function of a frame of the stack of the delivered event | EventPipeEventDelivered or EventPipeProviderCreated only |
| FunctionContext | Metadata of the function that is being compiled and of its module | `map_function` only |

Contexts cannot be sent to other threads or retained.
An object handle is what a profiler keeps when it needs an object again later, and an EventPipe event is what it keeps to write events with.
A copied numeric ID is not a root, lifetime lease or stable address.
Object IDs can move at GC; module, function and class IDs can be invalidated by unloading.
Metadata results copy native buffers before releasing the import interface.

## Object handles

`ObjectContext::create_handle` makes an `ObjectHandle` for the object of the callback: weak, strong or pinned.
The handle is the one value that leaves a callback.
It can be stored, sent to another thread and used there, and it is destroyed when it is dropped or by `destroy`, which reports a failure.
It needs `ICorProfilerInfo13`, which `Capabilities::object_handles` reports.

`is_alive` and `object_id` say whether the handle still refers to an object, and where that object is at the moment.
An address is an observation, so reading the object takes a callback: `ObjectContext::resolve` returns a context for the object of a handle, with the same operations as the context of the delivered object.

A profiler that monitors collections is told about every handle of the process through `raw_handle_created` and `raw_handle_destroyed`, except the handles that it makes here.
The runtime reports those from inside the call that makes or destroys them, and the SDK does not call the profiler from inside a call that the profiler made.
See [decision 0006](decisions/0006-owned-runtime-handles.md).

## EventPipe events

A profiler writes its own events to EventPipe, where tools such as `dotnet-trace` read them with the events of the runtime.
`ProfilerContext::create_event_pipe_provider` creates a provider, which is what a session asks for by name, and `EventPipeProvider::define_event` defines an event of it from an `EventDefinition`: a name, a number and a version, keywords, a level and typed fields.
Both happen in `initialize`, because the runtime takes the lock of its EventPipe configuration for them and may collect.
They need `ICorProfilerInfo12`, which `Capabilities::event_pipe` reports.

`define_event` returns an `EventPipeEvent`, which the profiler keeps, usually in itself.
`write` takes one `EventValue` for each field, in order, and can be called from any callback and any thread.
A value that is not of the type of its field, a string that contains NUL, an array of more than 65535 elements and a time outside the years 1601 to 9999 are refused before the runtime is called.
Nothing is written while no session listens, and an event that a session has no room for is dropped without a report.

| `EventType` | Rust value | Bytes written |
| --- | --- | --- |
| `Bool` | `bool` | 4, zero or one |
| `Char` | `u16` | 2 |
| `I8` to `U64`, `F32`, `F64` | The number | Its size, little-endian |
| `Guid` | `sys::GUID` | 16, in the native field layout |
| `String` | `&str` | UTF-16 code units and a zero unit |
| `DateTime` | `SystemTime` | 8, a Windows file time |
| An array of any of them | A slice | A 16-bit count, then the elements |

A profiler that listens to its own provider is not told about the events that it writes here, and one that monitors EventPipe is not told about the provider that it creates here, for the reason given for handles above.

## EventPipe sessions

A profiler listens to EventPipe providers in its own process: those of the runtime, the event sources of the application, and the providers of other native code.
`ProfilerContext::start_event_pipe_session` starts a session from a list of `EventPipeProviderConfig`, each a provider name, the keywords to listen for and the most verbose level to listen at.
A provider need not exist yet; the session gets its events from when it is created.
The session is started in `initialize`, for the reason that a provider is created there, and runs until the process exits unless it is stopped.

The runtime calls `Profiler::event_pipe_event_delivered` for each event, on the thread that writes the event and before the write returns.
The `EventPipeEventDelivered` value borrows what the event carries: the provider, the number and version of the event, its description, its values, its activities, the thread that it is about and a stack, if the writer gave one.
The runtime does not walk the stack of the writing thread for the session of a profiler, as it does for a session that keeps a buffer: the stack is empty unless the writer supplies one, which only the runtime's sample profiler does.
The stack is an `EventStack`, which only the SDK makes, and `frames()` gives its instruction pointers; see [thread sampling](#thread-sampling).
`payload()` gives an `EventPayload`, a cursor that reads the values in the layout of the table above and checks every read against the bytes that are left; `description()` gives one over the description, which starts with the number and the name of the event.
The reader of an event has to know its fields: nothing in the values says what they are.

The callback runs wherever the event is written.
For an event of the runtime that can be inside a collection or with locks of the runtime held, so the callback does little, takes no lock that another callback holds while it calls the runtime, and never waits.
It can write an `EventPipeEvent`.
`EventPipeContext::provider_name` names the provider of the event.
A profiler asks once and keeps the answer by `EventPipeProviderId`, for a provider that it knows will live; the runtime can delete a provider that nothing listens to and give its identifier to another.

Three things about delivery are not obvious.

- The callback does not say which session an event is for.
  A profiler with two sessions that name one provider gets each of its events twice.
- Every session also gets the events of the runtime's own `Microsoft-DotNETCore-EventPipe` provider, which describes the process whenever any session stops.
- A profiler is not told about an event that the runtime writes on a thread that is inside an operation of the SDK.
  That is every event that the profiler writes through `EventPipeEvent`, and the few that the runtime writes of its own accord during such a call.

`Profiler::event_pipe_provider_created` reports each provider that is created after the profiler loads, if the event mask has `EventMask::EVENT_PIPE`.
The providers of the runtime exist before that and are not reported.

`EventPipeSession::stop` stops a session, and is unsafe.
The runtime waits for the events that are being delivered and then tells each provider that the session is gone, which for an event source of the application runs managed code on the calling thread.
Call it on a thread that the profiler owns and never in a callback: a profiler that stops a session while it handles one of its events waits for itself.
The SDK cannot hold shutdown off during the call, because callbacks of the profiler run inside it, so the profiler has to know that the process is not exiting.
A session that is never stopped ends with the process, which is what most profilers want.

The safe API leaves two functions of the runtime out.
A session does not ask for rundown events, and a provider cannot be added to a running session: the runtime's function for that has no effect on a provider that already exists.
`EventPipeSession::as_raw` gives the session number for the raw interface.

## Allocation sampling

The runtime reports a sample of the objects that a process allocates, at a cost that does not grow with the number of objects, which `ObjectAllocated` cannot do.
Since .NET 10 it samples one byte in 102400 at random and reports the object that holds it.
Every runtime also reports the object that takes the bytes allocated on a heap past each 100 KB, which favours big objects, unless a session listens for the randomized samples.

`AllocationSampling` holds what a session asks for and reads the samples.
A profiler starts a session with `AllocationSampling::RANDOMIZED` or `AllocationSampling::TICKS` in `initialize`, keeps an `AllocationSampling`, and gives every delivered event to `sample`, which returns an `AllocationSample` for a sample and `None` for anything else.

```rust,ignore
fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
    context.start_event_pipe_session(&[AllocationSampling::RANDOMIZED])?;
    Ok(Self { sampling: AllocationSampling::new(), bytes: AtomicU64::new(0) })
}

fn event_pipe_event_delivered(
    &self,
    context: &EventPipeContext<'_>,
    event: EventPipeEventDelivered<'_>,
) -> Result {
    if let Some(sample) = self.sampling.sample(context, &event)? {
        self.bytes.fetch_add(sample.estimated_bytes() as u64, Ordering::Relaxed);
    }
    Ok(())
}
```

A sample has the heap of the object, the `ClassID` and the name of its type, its size and its address.
`estimated_bytes` is the allocation that the sample stands for: the sum over the samples of a type estimates what objects of that type took.
The estimate is good to a few percent from a thousand samples and poor from ten.

The callback runs on the allocating thread, inside the allocation.
It compares and counts: it does not wait, does not take a lock that an allocating thread can hold, and leaves strings and maps to another thread.
`AllocationSample::is_type` compares the name of the type without making a string.
The address is a number to tell objects apart by: the object is not finished when a randomized sample is reported, and cannot be given a handle there.

A sample has no stack.
The runtime walks the stack for the sessions of tools such as `dotnet-trace` and not for the session of a profiler.

The runtime stops the session when the process exits, before it calls `shutdown`.

## Thread sampling

The runtime has a sampler of its own, which a session switches on.
About once a millisecond a thread of the runtime suspends the runtime, walks the stack of every managed thread, and reports each thread that has a managed frame.
`ThreadSampling` holds what a session asks for and reads the samples, in the way that `AllocationSampling` does.

```rust,ignore
fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
    context.start_event_pipe_session(&[ThreadSampling::SAMPLES])?;
    Ok(Self { sampling: ThreadSampling::new(), counts: Mutex::default() })
}

fn event_pipe_event_delivered(
    &self,
    context: &EventPipeContext<'_>,
    event: EventPipeEventDelivered<'_>,
) -> Result {
    let Some(sample) = self.sampling.sample(context, &event)? else {
        return Ok(());
    };
    if sample.kind == ThreadSampleKind::MANAGED
        && let Some(function) = context.function_at(sample.stack, 0)?
    {
        // Only this thread and the thread that shuts down take the lock.
        *self.counts.lock().unwrap().entry(function).or_default() += 1;
    }
    Ok(())
}
```

A `ThreadSample` has the sampled thread, its stack and what the thread was doing: `ThreadSampleKind::MANAGED` for a thread that was running managed code, and `EXTERNAL` for one that was in native code or waiting.
A thread is sampled whether it runs or waits, so the samples say where threads are.
The samples of the first kind are the ones to count when the question is where the processor went.

The stack is the instruction pointers of the managed frames, innermost first, up to 100 of them.
`EventPipeContext::function_at` gives the function of a frame as a `FunctionId`, or `None` for a frame of a dynamic method or of a stub of the runtime.
It takes a frame of the delivered stack and not an address, and it works only inside the callback and on a thread of the runtime.
The runtime protects the lookup from the unloading of code only there, and it does not check an address before it reads the code around it; see the [safety model](safety.md#code-lookup-evidence).
A lookup lengthens the suspension, so keep the answer for each address.

The callback of a sample runs on the sampling thread, inside the suspension, and every managed thread waits for it.
Count, and write to memory of the profiler's own.
Do not wait for a managed thread, do not take a lock that a thread can hold while it runs managed code or calls the runtime, do not read metadata, and do not ask the runtime for anything that suspends it or collects.

A function has no name there.
Record the names when functions are compiled, in `jit_compilation_started`, and join them to the samples by identifier, as the [cpu-sampling example](../examples/cpu-sampling-profiler/src/lib.rs) does.
A function that was never compiled in view of the profiler, such as precompiled framework code, has an identifier and no name.

The interval is the runtime's and cannot be set, and the runtime stops the session when the process exits, before it calls `shutdown`.
[Decision 0007](decisions/0007-cpu-sampling.md) compares this with sampling by `DoStackSnapshot` and with sampling outside the process.

## Dynamic attach

A runtime loads a profiler into a process that is already running when a diagnostics client asks it to.
`dotnet-trace`, `Microsoft.Diagnostics.NETCore.Client` and the launcher of the `attach-profiler` example are such clients.
The runtime then calls `Profiler::initialize_for_attach` in place of `Profiler::initialize`, with the bytes that the client sent with its request.

```rust,ignore
fn initialize_for_attach(context: &ProfilerContext<'_>, client_data: &[u8]) -> Result<Self> {
    let options = Options::parse(client_data)?;
    context.set_event_mask(EventMask::EXCEPTIONS | EventMask::GC)?;
    Ok(Self::new(options))
}

fn attach_complete(&self) -> Result {
    // Every callback that the profiler asked for is on from here.
    Ok(())
}
```

A profiler attaches only if it implements `initialize_for_attach`.
The default refuses with `CORPROF_E_PROFILER_NOT_ATTACHABLE`, so a profiler that was written for startup is not loaded into a running process by a request that names it, and an implementation that returns `Error::Unsupported` refuses in the same way.

An attached profiler is limited in three ways.

- It may ask only for the events of `EventMask::ALLOWED_AFTER_ATTACH`.
  The allocation callbacks, the enter and leave hooks and the flags that change how code is compiled for the whole process are not among them, because code has been compiled and objects have been allocated without them.
  `set_event_mask` refuses any other flag with `Error::InvalidInput` before it calls the runtime, and `ProfilerContext::is_attached` says which of the two ways the profiler was loaded.
- It was not there for what happened before.
  The modules that are loaded, the methods that are compiled and the threads that run were not reported to it, and the SDK does not yet wrap the enumerations with which the runtime lets a profiler catch up.
  A method that was compiled before the attach keeps its code unless the profiler asks for ReJIT.
- With `EventMask::GC` the runtime turns concurrent collection off for as long as the profiler is loaded, and first waits for a collection in progress for at most the time that the request allows.

Everything else that a `ProfilerContext` offers works as it does at startup, which includes EventPipe providers and sessions and so allocation sampling.

`initialize_for_attach` runs on the thread of the runtime that serves diagnostic requests, and the client waits for it.
The client data comes from another process of the same user: check it before use.
The runtime makes no other callback until `initialize_for_attach` has returned, then turns the callbacks on, calls `attach_complete` on the same thread and answers the client.
Callbacks on other threads can arrive before `attach_complete` and during it.

When `initialize_for_attach` returns an error or panics, the runtime reports the failure to the client, releases the callback object and unloads the library while the process runs on.
An implementation that fails must first stop whatever it started that runs code of the library, such as a thread.
The same holds for `initialize` at startup.

## Detach

A profiler can ask the runtime to unload it while the process runs on, whether it was attached or loaded at startup.
It takes a `DetachRequester` from `ProfilerContext::detach_requester` during initialization and keeps it.

```rust,ignore
fn initialize_for_attach(context: &ProfilerContext<'_>, _: &[u8]) -> Result<Self> {
    context.set_event_mask(EventMask::EXCEPTIONS)?;
    Ok(Self { detach: context.detach_requester(), seen: AtomicUsize::new(0) })
}

fn exception_thrown(&self, _: &ObjectContext<'_>, _: ExceptionThrown) -> Result {
    if self.seen.fetch_add(1, Ordering::Relaxed) + 1 == LIMIT {
        // SAFETY: this profiler starts no thread and gives no other code a way into
        // its library.
        unsafe { self.detach.request_detach(Duration::from_secs(1)) }?;
    }
    Ok(())
}

fn detach_succeeded(&self) -> Result {
    // The last callback. The runtime drops the profiler and unloads the library next.
    Ok(())
}
```

When the runtime accepts the request, it makes no new callback, and every operation of the SDK returns `Error::Shutdown` from then on, on every thread.
The request itself waits for nothing, so it can be made inside any callback and on any thread.
The runtime waits for the time that the request names, though no less than 300 milliseconds and no more than 5 seconds, and then for as long as a thread of the application is still inside a callback.
It then calls `Profiler::detach_succeeded` on a thread of its own, releases the callback object, which drops the profiler value, and unloads the library.
`Profiler::shutdown` is not called for a profiler that detaches, and a process that exits before the runtime gets that far makes neither callback.
A profiler can be attached again once the first one is gone, and is a new profiler value.
On Windows the library is loaded anew for it.
On Linux the loader can keep the library of the first profiler mapped, so the statics of a profiler keep what the first one left in them: initialize them explicitly.

`request_detach` is unsafe because the runtime knows only of the callbacks on the threads of the application.
The caller guarantees that nothing else runs code of the library once it is unloaded.

- A thread that the profiler started has ended, or has left the library for good, before the runtime looks.
  A thread that makes the request itself returns right after it.
- No other code holds a function or a value of the library.
- The EventPipe sessions of the profiler are stopped first, with `EventPipeSession::stop` on a thread of the profiler, because the runtime keeps a session that is not stopped for the rest of the process.

The runtime refuses to detach a profiler that has done what cannot be taken back, and the profiler then stays loaded and works as before.
It answers `CORPROF_E_IMMUTABLE_FLAGS_SET` when the event mask has a flag that is fixed at startup, such as the allocation callbacks.
It answers `CORPROF_E_IRREVERSIBLE_INSTRUMENTATION_PRESENT` when the profiler has replaced the IL of a method, asked for ReJIT or enabled it in the event mask, or set enter and leave hooks.
A profiler that rewrites IL therefore stays until the process exits.

## Enter and leave hooks

The code that the runtime compiles can call the profiler each time a function is entered and left.
A profiler asks for this during `initialize`, after it has set an event mask with `EventMask::ENTERLEAVE` and `EventMask::ENABLE_FRAME_INFO`.

```rust,ignore
fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
    context.set_event_mask(EventMask::ENTERLEAVE | EventMask::ENABLE_FRAME_INFO)?;
    context.set_enter_leave_hooks(EnterLeaveHooks::ENTER | EnterLeaveHooks::LEAVE)?;
    Ok(Self::default())
}

fn map_function(&self, context: &FunctionContext<'_>, _: FunctionId) -> Result<FunctionMapping> {
    let method = context.method()?;
    Ok(match self.place_of(&method) {
        Some(place) => FunctionMapping::HookAs(place),
        None => FunctionMapping::Skip,
    })
}

fn function_enter(&self, id: usize) {
    self.calls[id - 1].fetch_add(1, Ordering::Relaxed);
}
```

The runtime asks `map_function` about each function while it compiles it.
`FunctionMapping::Skip` compiles the function without the calls, `Hook` with calls that pass the identifier of the function, and `HookAs` with calls that pass a value of the profiler's choice, such as a place in a table, so that a hook has nothing to look up.
The default hooks every function.
The runtime can ask again when it compiles a function another time, and must get the same answer.
Code that was compiled before the profiler loaded has no calls, which for a profiler loaded at startup is the precompiled code of the framework.

`function_enter` runs before the body of the function, `function_leave` when it returns, and `function_tail_call` when it leaves by a tail call, after which the called function returns in its place.
A function that an exception leaves calls neither.
Inlined functions call no hooks, because they are not entered.

A hook is called from the middle of managed code, on the thread that runs it, where the runtime cannot suspend the thread.

- Return quickly: the cost is paid on every call of every hooked function.
- Never wait for a lock that another thread can hold while it calls the runtime.
  A collection waits for the thread of the hook, and the holder may be waiting for the collection.
  Atomics, and locks that are only ever held for a few instructions, are safe.
- A hook gets no context.
  Of the SDK it can use the values that outlive a callback: it can write an EventPipe event.
- A hook returns nothing, and a panic in one disables the profiler.
- Hooks can still be called after `shutdown`, by code that is still running; the SDK does not pass those calls on.

The runtime calls the hooks through a helper of its own that saves the registers of the function, which is why they can be ordinary methods.
A profiler with hooks cannot be attached and cannot be detached.

### The fast path

The helper of the runtime does more than a profiler needs that only counts or times calls: it collects what a hook could ask about the arguments and the frame of the function.
On the fast path the code of a function calls the profiler itself.

```rust,ignore
fn initialize(context: &ProfilerContext<'_>) -> Result<Self> {
    context.set_event_mask(EventMask::ENTERLEAVE)?;
    // SAFETY: this profiler is loaded only by .NET 10 and 11, whose compiler calls
    // the hooks as the SDK expects.
    unsafe { context.set_fast_enter_leave_hooks(EnterLeaveHooks::all()) }?;
    Ok(Self::default())
}
```

The event mask has `EventMask::ENTERLEAVE` and none of `ENABLE_FRAME_INFO`, `ENABLE_FUNCTION_ARGS` and `ENABLE_FUNCTION_RETVAL`, which select the other path.
`map_function` and the three hooks are the same methods, called under the same rules.

The code of a function calls a hook as it calls a helper of the runtime, with the value of the function in a register of the compiler's choice and with values that it still needs in registers that a function may overwrite.
The SDK gives the runtime stubs that take the value from that register, keep every such register, and call the hook as an ordinary method.
They exist for x86-64 and ARM64, on Windows and on Unix, and `set_fast_enter_leave_hooks` returns `Error::Unsupported` elsewhere, where a profiler can still take the other path.

The operation is `unsafe` because the SDK cannot check where the compiler of the runtime puts the value of the function.
It is what .NET 10 and .NET 11 do, and the [safety model](safety.md) lists the registers.

## Shutdown

When shutdown begins, new runtime/metadata operations return `Error::Shutdown`.
An object handle and an EventPipe event return it too, from any thread, and no longer call the runtime.
An accepted request to detach has the same effect.
Shutdown drains SDK operations already in progress before calling user shutdown.
It does not wait for whole user callbacks; those can still finish concurrently.
Raw interface access and unsafe worker requests bypass this operation gate and retain their explicit caller-owned lifetime obligations.

## IL replacement

Arbitrary IL replacement is unsafe: syntax, stack bounds, call signatures, metadata tokens, control flow and exception semantics are the caller's duties.
`replace_return_i32` checks the narrow supported signature and emits a known-valid body.
It deliberately changes program behavior.

## ReJIT and profiler-owned threads

[RequestReJIT](https://learn.microsoft.com/en-us/dotnet/framework/unmanaged-api/profiling/icorprofilerinfo4-requestrejit-method) may suspend the runtime and trigger GC.
Call it on a profiler-created thread, never wait for it from a managed callback, and enable ReJIT during initialization.
The SDK validates paired method/module arrays and initializes the native worker thread.
The requester constructor and request remain unsafe because the SDK cannot prove module liveness or external worker shutdown.
No general background executor is imposed.

The ReJIT example specifically targets RuntimeFixture's noncollectible main module.
The fixture waits for its worker to finish before exiting.
This handshake is part of that example's safety contract; do not transplant it unchanged into an arbitrary application.
A production implementation needs a module-lifetime and shutdown strategy, with separate handling of ReJITError callbacks.
A successful request does not prove every method was recompiled.

Walking the stack of another thread is not a safe capability of the SDK; see [stack snapshots and CPU profiling](cpu-sampling.md).
