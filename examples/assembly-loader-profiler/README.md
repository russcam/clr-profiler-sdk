# Assembly loading through injected IL

This profiler loads a supplied managed DLL without `DOTNET_STARTUP_HOOKS`,
without adding a helper reference to the application's project, and without
executing managed code from a native callback. It then rewrites a target method
to call the loaded helper's entry/exit probes.

Build and run from the SDK root with Cargo:

```sh
cargo run --example assembly-loader-profiler -- --dump-il
```

This builds the native profiler, ordinary helper DLL and managed fixture, then
launches the fixture without a startup hook. See [launcher options](../README.md)
for runtime/profile selection.

To also check the failure controls and save the complete output, run:

```sh
cargo xtask inspect-il --example assembly-loader
# Select .NET 11 and include the complete execution trace:
cargo xtask inspect-il --example assembly-loader --runtime 11 --full-output
```

The task builds the Rust profiler, helper DLL and independent managed fixture.
It verifies loading, probe behavior and failure controls, then prints the generated
loader and before/after application IL. Complete logs go to
`artifacts/il-codes/assembly-loader-profiler-<version>.log`. It requires a .NET SDK
that can build net10.0 and the selected runtime. `--skip-build` reuses existing
Release builds.

## What executes where

1. The native profiler captures the runtime's actual core-library identity from
   its module-load callback.
2. During the fixture's `ModuleLoadFinished`, the SDK defines a private loader
   type, one static integer guard and two non-inlineable methods. It installs
   their IL using the CLR allocator before returning.
3. During `Main`'s initial JIT callback, it prepends a call to `TryLoad`.
4. The application executes that call. `TryLoad` atomically claims the first
   attempt, then catches `System.Exception` around the separate `Load` method.
   `Load` calls `Assembly.LoadFrom(absolutePath)` and constructs the named public
   bootstrap type with `Assembly.CreateInstance`.
5. The helper constructor initializes its probes before the original Main body
   starts. Later, the separate non-inlineable `Target` method reaches JIT;
   the profiler emits helper references, calls `apply_changes()`, and injects
   entry/normal-exit calls using the public IL editor.

Only step 4 executes managed loading code. The helper resides outside the
fixture's probing directory; the harness additionally exercises spaces and
Unicode in its path. The fixture itself contains no helper-loading code and no
helper project reference. No custom resolver or SDK-managed dependency is needed.

Ignoring diagnostic IL and JIT messages, a successful run includes:

```text
HELPER_BOOTSTRAP_ATTEMPT=1
HELPER_INITIALIZED
APPLICATION_BEGIN no_startup_hook=True
...
TARGET_CALL value=1
LOADED_PROBE_ENTER
TARGET_BODY value=1
LOADED_PROBE_EXIT
TARGET_RETURN value=1 result=42
...
ASSEMBLY_LOADER_RESULT sum=129 helper_loaded=True
```

## Public SDK APIs

Prepare the loader in a successful module-load callback, with a unique type name:

```rust,ignore
let loader = unsafe {
    ctx.define_assembly_loader(&core_library, &clr_profiler::AssemblyLoaderOptions {
        assembly_path: std::path::Path::new("/absolute/path/My.Probes.dll"),
        bootstrap_type: "My.Probes.Bootstrap",
        loader_type: "MyProfiler.GeneratedLoader",
    })?
};
```

Retain the returned `AssemblyLoader` only while its original module generation
is live. In the selected initial-JIT callback for that same module:

```rust,ignore
unsafe { ctx.inject_assembly_loader(&loader)?; }
```

This is unsafe because the SDK cannot choose a correct application initialization
boundary or establish that arbitrary helper code is safe there. The SDK handles
the metadata definitions, signatures, CLR-owned body allocation, once guard,
exception wrapper, entry insertion and original branch/EH relocation. Advanced
rewriters can use `loader.method_token()` directly under the same restrictions.
`ModuleMetadata::apply_changes()` exposes publication of later metadata additions
through `ICorProfilerInfo7::ApplyMetaData`.

The loader entry is static `void()` and preserves the caller's evaluation stack.
The prelude sits outside existing try regions. A repeated JIT call does not add
the same leading loader call twice. Definition/injection success means metadata
and IL installation; it does not mean the helper has loaded or initialized.

## Manual build and run

```powershell
cargo build --release -p assembly-loader-profiler --locked
dotnet build tests/managed/AssemblyLoaderFixture -c Release
dotnet build examples/assembly-loader-profiler/managed/Helper -c Release

$env:CORECLR_ENABLE_PROFILING = '1'
$env:CORECLR_PROFILER = '{B74E3B42-182D-4E43-89C0-37E954B81820}'
$env:CORECLR_PROFILER_PATH = (Resolve-Path target/release/assembly_loader_profiler.dll).Path
$env:CLR_LOADER_ASSEMBLY = (Resolve-Path examples/assembly-loader-profiler/managed/Helper/bin/Release/net10.0/Sdk.LoadedProbes.dll).Path
$env:CLR_LOADER_DUMP_IL = '1'
Remove-Item Env:DOTNET_STARTUP_HOOKS -ErrorAction SilentlyContinue
dotnet tests/managed/AssemblyLoaderFixture/bin/Release/net10.0/AssemblyLoaderFixture.dll
```

The Cargo launcher and `cargo xtask inspect-il` confine these variables to child
processes and are the preferred way to avoid accidentally profiling subsequent
builds. On Linux the equivalent native filename is `libassembly_loader_profiler.so`.

## Failure, ordering and scope

- The atomic flag permits one attempt per injected type. Losing concurrent or
  reentrant callers return immediately; they do not wait for readiness. The
  normal fixture establishes ordering in Main before launching workers. The
  race test delays loading until a separately prepared barrier method, races
  32 executions, then joins all workers before using helper-dependent methods.
- The outer catch protects managed load/constructor failures and failures
  compiling the inner loader. It cannot recover from malformed IL, failure to
  compile the wrapper, native corruption, process termination, OOM aborts, or
  arbitrary hangs in a helper. A caught failure is not retried or logged by the
  SDK. An absent bootstrap type can return null from CreateInstance.
- Module loading is not initialization success. If the helper DLL loads but its
  constructor fails or is absent, its probes remain no-ops. The harness checks
  missing DLL, missing type, throwing constructor, concurrent first attempts and
  an unprofiled control while preserving the original result.
- A loader call before a direct helper call in the **same method** is insufficient:
  JIT binding can precede execution of the loader. Keep a separate non-inlineable
  method boundary, or implement another explicitly coordinated bootstrap policy.
  The example does not globally disable inlining; the required boundaries carry
  `NoInlining` flags, checked through managed reflection.
- `LoadFrom` uses the default load context on modern .NET. Existing identities
  can win over the supplied path. It provides no dependency isolation, signature
  verification or arbitrary version-resolution policy. Supply trusted files and
  a compatible, self-contained helper. The SDK has no managed build dependency.
- The example selects only its own noncollectible application module and simple
  target signature. Dynamic attach, collectible helper unloading, ReadyToRun-only
  targets, trimming, Native AOT and .NET Framework are outside this example.
- Probe console output demonstrates the calls; it is expensive and can itself
  throw after successful initialization. Production probes need their own
  collection and failure policy.

See [decision 0004](../../docs/decisions/0004-managed-assembly-loading.md) for the
design and its alternatives. Embedded byte-array loading and custom dependency
isolation remain possible extensions.
