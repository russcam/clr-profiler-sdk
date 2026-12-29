# Dynamic entry/exit probes

This example creates a real in-memory Reflection.Emit module with two public static methods, `Sdk.DynamicProbes.Hooks.Enter()` and `Exit()`.
A Rust profiler rewrites `EntryExitFixture.Program.Target(int)` to call Enter at entry and Exit before **every normal return**, preserving the integer result.
The fixture has an early return, a switch, a try/finally, and an exception path.

The target application has no build dependency on the hook or generated assembly.
Only the example uses a managed startup hook; the SDK itself gains no managed dependency.
All native code uses public `clr-profiler` APIs.

Build and run from the SDK root with Cargo:

```sh
cargo run --example entry-exit-profiler -- --dump-il
```

The launcher builds and configures the managed hook and fixture automatically.
See [launcher options](../README.md) for runtime/profile selection.

## How it works

1. The [managed startup hook](managed/StartupHook/StartupHook.cs) runs before Main.
   It uses `AssemblyBuilder`, `DefineDynamicModule`, `TypeBuilder` and `ILGenerator` to create the two `static void()` methods.
   Each writes its probe marker.
   `AssemblyBuilderAccess.Run` and the resolver retain the helper for the process lifetime.
2. The [Rust profiler](src/lib.rs) observes the helper's module-load callback and copies its assembly identity.
   No raw module ID is used as a lifetime lease.
3. In the target's JIT callback it emits an AssemblyRef, TypeRef and two MemberRefs using `define_assembly_ref`, `define_type_ref` and `define_member_ref`.
4. `MethodEditor` inserts the entry call before the original first label, as a `Probe` built from the probe's signature.
   For each `ret`, it replaces that instruction with an exit call and inserts a new `ret` after it.
   The old return label therefore points to Exit: incoming branches and `leave` instructions cannot bypass it.
   Existing branches to the first original instruction skip Enter on loop iterations.
5. The editor relocates branches, switch targets and exception boundaries.
   A `static void()` probe consumes/produces no stack values, so the original return value can stay on the stack.
   The editor keeps the stack bound in the header: the entry probe adds nothing to it, and each replaced `ret` adds two, because the editor cannot tell that the new `ret` takes the value that the old one took.

The CLR has no profiler API that creates a loaded Reflection.Emit module.
Calling managed code directly from native profiler callbacks is unsupported; the startup hook creates the module in ordinary managed execution, and injected calls run after the JIT callback returns.
See the [profiling contract](https://learn.microsoft.com/en-us/dotnet/framework/unmanaged-api/profiling/profiling-overview) and [startup-hook design](https://github.com/dotnet/runtime/blob/main/docs/design/features/host-startup-hook.md).

Dynamic assemblies have no file to resolve.
CoreCLR rejects them as results from `AssemblyLoadContext.Resolving`; the hook instead returns the baked runtime assembly from `AppDomain.AssemblyResolve`.
It matches the complete helper identity, returns null for everything else, and never recursively calls `Assembly.Load`.
This is a documented [assembly-resolution use case](https://learn.microsoft.com/en-us/dotnet/standard/assembly/resolve-loads).

## Build and run

From the SDK repository root:

```text
cargo build -p entry-exit-profiler --release --locked
dotnet build examples/entry-exit-profiler/managed/StartupHook -c Release
dotnet build tests/managed/EntryExitFixture -c Release
cargo xtask test-clr --suite sdk --runtime 10 --example entry-exit-profiler
cargo xtask test-clr --suite sdk --runtime 11 --example entry-exit-profiler --runtime-defaults
```

The harness selects an installed runtime and checks the complete managed trace.
It also runs controls with just the hook and with just the profiler.
Logs are in `artifacts/sdk/<platform>-<runtime>/entry_exit_profiler*.log`.

For a manual Windows run in a fresh PowerShell session:

```powershell
$env:CORECLR_ENABLE_PROFILING = '1'
$env:CORECLR_PROFILER = '{B74E3B42-182D-4E43-89C0-37E954B81820}'
$env:CORECLR_PROFILER_PATH = (Resolve-Path target/release/entry_exit_profiler.dll).Path
$env:DOTNET_STARTUP_HOOKS = (Resolve-Path examples/entry-exit-profiler/managed/StartupHook/bin/Release/net10.0/EntryExit.StartupHook.dll).Path
$env:DOTNET_ReadyToRun = '0'
$env:DOTNET_TieredCompilation = '0'
dotnet tests/managed/EntryExitFixture/bin/Release/net10.0/EntryExitFixture.dll
```

On Linux use the same environment variables with absolute paths and `target/release/libentry_exit_profiler.so`.

A normal protected return produces:

```text
CALL value=0
PROBE_ENTER
BODY value=0
FINALLY value=0
PROBE_EXIT
RETURN value=0 result=11
```

## Read IL before and after rewriting

From the SDK repository root, run:

```sh
cargo xtask inspect-il --example entry-exit
# Select .NET 11 and reuse existing Release builds:
cargo xtask inspect-il --example entry-exit --runtime 11 --skip-build
# Include structured rows and the managed/probe trace:
cargo xtask inspect-il --example entry-exit --full-output
```

The task requires a .NET SDK that builds net10.0 and the selected .NET runtime.
It builds the profiler, fixture and startup hook, runs the integration assertions, displays the readable listings, and saves full output to `artifacts/il-codes/entry-exit-profiler-<version>.log`.
Profiler settings are confined to child processes; your shell is unchanged.

If Cargo reports access denied replacing `entry_exit_profiler.dll`, stop any application still using it.
If an earlier build inherited profiler settings, run `dotnet build-server shutdown` in the account that started those builds; MSBuild/compiler servers can otherwise retain the DLL.
Then run the task again.

Set `CLR_ENTRY_EXIT_DUMP_IL=1` to print metadata-aware disassemblies using `ModuleMetadata::il_listing`:

```rust,ignore
let caller = ctx.method()?;
let metadata = ctx.metadata()?;
let original = clr_profiler::il::Method::parse(&ctx.il_body()?)?;
println!("{}", metadata.il_listing("Before", &original, &caller)?);
// Parse the emitted replacement bytes and pass them with the same caller/scope
// to il_listing("After", &rewritten, &caller) before installing the body.
```

The listing includes readable `Hooks::Enter`/`Hooks::Exit` calls, metadata names, escaped strings, max stack, locals, branch/switch targets and indented try/finally blocks with braces.
Nested EH regions add two spaces per level, and range comments keep their precise code offsets.
Offsets start at `IL_0000`; numeric tokens remain visible.
See [IL inspection](../../docs/il-inspection.md) for output and limitations.

## Read decoded instructions and offsets

Inside a JIT callback, use the default `il` feature's public API:

```rust,ignore
for decoded in ctx.il_instructions()? {
    println!("IL_{:04x}: {} {:?}", decoded.offset,
        decoded.instruction.opcode.name, decoded.instruction.operand);
}
```

The result is owned and can outlive the callback.
Offsets start at the first IL opcode, excluding the tiny/fat header.
Operands include numeric metadata tokens and signed relative branch/switch displacements; they are not resolved to names or absolute targets.
Prefixes have their own offsets.
This reads the current CLR body, which may already have been replaced, and does not verify stack/type safety.

The same diagnostic flag also prints structured instruction rows with offsets, mnemonics, operands and encoded bytes before/after rewriting.
This work adds an extra native body copy; it is disabled by default.
The harness enables it and compares offsets/opcodes/bytes with managed reflection, then verifies resolved names and rewritten branch/EH boundaries.
A complete body already held as bytes can be decoded without another runtime call using `clr_profiler::il::decode_instructions(&body)`.
That function expects the method header as well as its instructions/sections; managed `GetILAsByteArray()` alone does not include the required header.

## Scope and limitations

- Exit means normal return, not exceptional unwinding.
  A thrown exception still executes the original finally, but has no `PROBE_EXIT`.
  The test checks this explicitly.
  An always-exit probe would require an additional outer finally and a different rewrite of returns/locals and protected regions.
- Selection deliberately accepts only this assembly/type and nongeneric static `int Target(int)` signature.
  Tail calls and `jmp` are rejected.
  This is not a general-purpose wrapper for async methods, iterators, constructors or arbitrary signatures.
- The helper lives in the default context and remains loaded.
  Collectible helpers, dynamic attachment/detachment, ReadyToRun target bodies, Desktop CLR and Native AOT are outside this example.
  The defaults test enables tiered compilation and runtime ReadyToRun, but the fixture itself is built as ordinary IL.
- Repeated callbacks recognize an already-instrumented entry.
  A missing hook leaves the target untouched and reports `SDK_PROBES_UNAVAILABLE`.
- Console output is intentionally visible and expensive; it can also throw.
  These methods demonstrate IL rewriting, not production telemetry collection or fault isolation.
  Real probes need a deliberate nonthrowing, low-overhead policy.
