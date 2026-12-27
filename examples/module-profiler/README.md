# Runtime and module metadata profiler

From the SDK root, build and run the complete demonstration with:

```sh
cargo run --example module-profiler
```

The launcher builds its managed fixture and enables type/method details for
`RuntimeFixture.dll`. See [launcher options](../README.md) for runtime/profile
selection. Manual commands for profiling a different application are below.

This example uses only the public `clr-profiler` API. At startup it prints the
runtime version, runtime family, negotiated profiler-info version and optional
capabilities. On each successful module load it prints:

- The module name, path, observed base address and available assembly ID.
- The metadata scope name, module version identifier (MVID), metadata image
  version string and module token.
- The assembly manifest's name, version, culture, full public key, hash algorithm
  and flags, followed by its assembly references and their key/token/hash bytes.
- Optionally, type names/attributes/base-type tokens and method names/tokens/raw
  signature bytes.

The metadata image version (often `v4.0.30319`) is distinct from the executing
runtime version. Assembly IDs can be unavailable until the CLR attaches the
module to its assembly. Dynamic modules may have an empty filename and no image
base address; modules without metadata are reported and skipped. IDs and addresses
are observations and do not keep modules loaded.

`metadata.assembly()?` returns an owned `AssemblyMetadata`, or `None` for a scope
without an Assembly row. `metadata.assembly_references()?` returns owned
`AssemblyReference` rows, with `AssemblyReferenceKey` distinguishing full keys,
tokens and absent data. Empty culture strings are represented as `None` (neutral).
These operations read metadata without resolving or loading referenced assemblies;
requested reference versions may differ from the versions eventually loaded.
The snapshots remain usable after the callback and after module unloading.

Type listings exclude the special `<Module>` pseudo-type. Nested type names are
reported as stored in metadata, without expanding enclosing type names.

## Run on Windows

From the repository root:

```powershell
cargo build -p module-profiler --release
dotnet build tests/managed/RuntimeFixture -c Release
$env:CORECLR_ENABLE_PROFILING = '1'
$env:CORECLR_PROFILER = '{B74E3B42-182D-4E43-89C0-37E954B81820}'
$env:CORECLR_PROFILER_PATH = (Resolve-Path target/release/module_profiler.dll).Path
dotnet tests/managed/RuntimeFixture/bin/Release/net10.0/RuntimeFixture.dll
Remove-Item Env:CORECLR_ENABLE_PROFILING, Env:CORECLR_PROFILER, Env:CORECLR_PROFILER_PATH
```

Replace the final managed DLL with your own application to inspect its modules.
To include type and method details, set `CLR_MODULE_PROFILER_DETAILS` before
launching the process:

```powershell
$env:CLR_MODULE_PROFILER_DETAILS = 'RuntimeFixture.dll' # Exact metadata scope name
# Or '*' for every module, including framework modules.
```

Remove that variable when finished. The option is read once during initialization.

## Run on Linux

```sh
cargo build -p module-profiler --release
dotnet build tests/managed/RuntimeFixture -c Release
CORECLR_ENABLE_PROFILING=1 \
CORECLR_PROFILER='{B74E3B42-182D-4E43-89C0-37E954B81820}' \
CORECLR_PROFILER_PATH="$PWD/target/release/libmodule_profiler.so" \
CLR_MODULE_PROFILER_DETAILS=RuntimeFixture.dll \
dotnet tests/managed/RuntimeFixture/bin/Release/net10.0/RuntimeFixture.dll
```

`SDK_MODULE` and `SDK_METADATA` lines are emitted without the detail option.
Details add `SDK_TYPE` and `SDK_METHOD` lines. Each line includes the module ID
so concurrent callbacks can be correlated. The module-load counter is atomic;
the example holds no user locks while querying the CLR. Output and enumeration
inside callbacks add overhead, especially when listing framework metadata;
this is an inspection example, not a production event transport.

See [the source](src/lib.rs) and the [development guide](../../docs/development.md).

## Validate against a real runtime

After building the profiler and managed fixture, run:

```text
cargo xtask test-clr --suite sdk --runtime 10 --example module-profiler
cargo xtask test-clr --suite sdk --runtime 11 --example module-profiler --runtime-defaults --stress
```

The harness checks both summary and detailed output against the fixture's managed
reflection results, including the MVID, scope name, metadata version, tokens,
type count/attributes and a method signature. Assembly manifests and every
reference row are compared against `System.Reflection.Metadata` PE decoding:
unsigned and signed manifests, neutral/non-neutral cultures, long Unicode names,
all three reference key forms, hash blobs, and empty/70-row reference lists.
The generated metadata assembly must also unload. Stress mode verifies that all
64 collectible load contexts unload. Captured logs are under `artifacts/sdk`.
