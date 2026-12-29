# Development guide

This guide covers building, testing and maintaining the SDK.
Start with the [contributing guide](../CONTRIBUTING.md) for prerequisites and conventions.

## Everyday commands

```sh
cargo fmt --all
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy -p clr-profiler --no-default-features --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test -p clr-profiler --no-default-features --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
```

In PowerShell, set `$env:RUSTDOCFLAGS = '-D warnings'` before `cargo doc` and remove it afterwards.
Open `target/doc/clr_profiler/index.html` for the main API reference.

Normal builds never run code generation and do not need .NET, Git or network access beyond fetching crates.

## Toolchain and lint policy

`rust-toolchain.toml` pins Rust 1.100.1 with clippy, rustfmt and rust-src; rustup selects it automatically inside the repository.
It is also the minimum supported Rust version.
CI additionally tests the latest stable release by overriding `RUSTUP_TOOLCHAIN`.
When upgrading the compiler, keep the pin, the workspace and fuzz `rust-version`, and the CI matrix aligned, then reformat and rerun validation.

The root `Cargo.toml` defines shared rustc and Clippy lints, and every workspace member inherits them with `[lints] workspace = true`.
Unsafe operations require explicit blocks, unsafe APIs require `# Safety` documentation, unsafe blocks require `// SAFETY:` comments, and public items require documentation.
`linker_messages = "deny"` also fails builds on linker diagnostics.
The separate `fuzz` workspace repeats the same lint policy and uses the root `rustfmt.toml`.

`rustfmt.toml` uses only stable options: edition and style edition 2024, 100 columns, four spaces, LF line endings and field/try shorthand.

## Windows COM exports

Each example uses `examples/build.rs`, which passes `/EXPORT:DllGetClassObject,PRIVATE` and `/EXPORT:DllCanUnloadNow,PRIVATE` to the linker for Windows MSVC `cdylib` targets only.
The CLR still finds the entry points by name, but they are excluded from the import library, which resolves linker warning LNK4104 without suppressing it.
The build script inspects the target, not the host, so cross-compilation works.
Independent profilers copy it as their own `build.rs`; `cargo xtask new-profiler` does this automatically.

After a Windows release build, `cargo xtask test-exports` uses MSVC `dumpbin` to check that every example DLL exports both entry points by name and that its import library does not contain them.
Pass `--library path/to/profiler.dll` (repeatable) to check specific libraries, including debug builds.

## Maintainer tasks

All maintainer workflows are `cargo xtask` subcommands; see [decision 0005](decisions/0005-maintainer-workflows.md).
`cargo xtask --help` lists them and `cargo xtask <task> --help` describes each task's options.
Help and version exit with code 0, usage errors with code 2, and workflow failures with code 1.

| Task | Purpose |
| --- | --- |
| `generate-bindings [--check]` | Regenerate COM interfaces, raw callbacks, dispatch, ABI tests and native probes |
| `generate-opcodes <OPCODE_DEF> [--check]` | Regenerate IL opcode tables from a local `opcode.def` |
| `audit-constants` | Compare named profiling constants with the pinned `corprof.idl` |
| `check-headers` | Verify license headers and the per-crate license file copies |
| `test-abi` | Compile and run native ABI probes against the official headers (Windows x64 or ARM64, MSVC) |
| `test-exports` | Verify named COM exports and `PRIVATE` import-library entries (Windows, MSVC) |
| `test-clr` | Build and run the CLR integration suites |
| `test-examples` | Run every `cargo run --example` launcher and its error handling |
| `inspect-il` | Run an IL rewriting example with assertions and print its listings |
| `verify-il` | Rewrite a compiled fixture's method bodies, then verify them with ILVerify and run them |
| `verify-packages` | Package the SDK crates and test them from an independent consumer |
| `new-profiler <DIR>` | Create a standalone profiler project |
| `bench` | Run randomized process-level benchmarks |
| `fuzz` | Seed the corpus and run libFuzzer |
| `safety` | Run cargo-audit, Miri and fuzzing with explicitly installed tools |
| `coverage` | Report line and branch coverage of the IL crate tests and the SDK unit tests |
| `prepare-release <VERSION>` | Bump versions and regenerate the changelog for a release |

Reports and child-process output are written under `artifacts/`, including when a step fails.
External processes have bounded timeouts, and verbose output cannot fill a pipe and deadlock the task.

## CLR integration tests

```sh
cargo xtask test-clr --runtime 10
cargo xtask test-clr --runtime 11 --skip-build
```

The task builds the example profilers in release mode and the managed fixtures, then runs each fixture with its profiler loaded and checks the output against expected markers and independent managed oracles.
It needs the .NET SDK to build fixtures and an installed CoreCLR runtime of the matching architecture.

- `--runtime` accepts a major version (`10`, `11`) or an exact installed version (`10.0.16`); the highest matching stable patch is selected numerically.
- `--suite sdk|failure|shutdown|all` selects a suite; `all` is the default.
  The failure suite checks initialization and callback errors and panics; the shutdown suite overlaps a background JIT callback with runtime shutdown and checks that late queries are rejected.
- `--example <name>` (repeatable) runs selected SDK cases, including their negative controls.
- `--runtime-defaults` enables tiered compilation and ReadyToRun; `--stress` adds concurrent method lookup and 64 collectible assembly load contexts.
- `--skip-build` reuses existing native and managed outputs; stale or missing outputs are the caller's responsibility.
- `--target-dir` (or `CARGO_TARGET_DIR`) selects the native target directory.
- `--dotnet` selects the `dotnet` executable.

Logs are written to `artifacts/sdk/<os>-<runtime>/`.
Managed build processes never receive profiler settings.
Only the exact names in `examples/profiler-settings.txt` are removed from child environments; unrelated runtime, application and vendor settings pass through unchanged.

`cargo xtask test-examples --runtime 10` runs every Cargo example launcher (debug by default, `--release` for optimized builds) and checks launcher error handling and environment isolation.
Reports go to `artifacts/cargo-examples`.

`cargo xtask inspect-il --example entry-exit` (or `assembly-loader`) builds and runs an IL rewriting example with its full assertions, then prints the before and after listings.
`--full-output` prints the whole trace; logs are saved under `artifacts/il-codes`.

## ILVerify differential testing

```sh
cargo xtask verify-il --runtime 10
cargo xtask verify-il --runtime 11 --skip-build
```

The task checks that rewriting a method body with `MethodEditor` leaves the method as verifiable as it was and leaves the program doing what it did.
It builds two managed projects.
`tests/managed/IlVerifyFixture` is a program whose methods cover the control flow and exception handling that the C# compiler produces, and which prints a deterministic result for each.
`tests/managed/IlVerifyTool` exports the method bodies of an assembly with their local signatures, writes replacement bodies and new local signatures into a copy of it, and verifies an assembly with [ILVerify](https://www.nuget.org/packages/Microsoft.ILVerification) against the selected runtime's libraries.

Each transformation in the catalogue in `xtask/src/verify_il.rs` rewrites every method body of the fixture.
The rewritten copy must give no method a verification error that it did not have before, and must print what the original printed.
Only the count of probe calls may differ: it is zero in the original and must be above zero after a transformation that inserts probes.
The two checks find different defects, because ILVerify does not report every body that the runtime rejects; see [where inserted code is valid](il.md#where-inserted-code-is-valid).
Detached insertions go only where that section says they are valid, and attached ones go before every instruction that is not the later part of a prefix group or of a delegate construction.
Edits of branches and switches are built to keep where control ends up: an inverted condition has its two ways out exchanged, a retargeted branch goes to a `nop` in front of its old target, every `ret` becomes a branch to one `ret` at the end, and a new switch case goes where the switch falls through to.
The inverted conditions are `brtrue`, `brfalse`, `beq` and `bne.un` only, because `.un` means unsigned for integers and unordered for floating-point numbers, so the other comparisons have no inverse that is right for both.
New exception regions protect a `nop`, so their handlers never run: a finally and a declining filter in front of the first instruction, and a fault at the start of every `try` block and of every finally and fault handler, where control arrives with nothing on the stack.
Every way out of every conditional branch and switch gets a call of the probe, in code that is inserted after the branch and that the branch or the case is sent to.
Every body is wrapped in a `try` block twice, with a finally handler and with a fault handler, each of which calls the probe.
A method that returns a value needs a local for it, so the rewrite states a local signature with one more local, and the tool adds that signature to the copy: it moves the metadata to the section that it appends, with the new rows at the end of the StandAloneSig table and their blobs at the end of the blob heap, and reads the copy back to check that nothing else changed.

The last two transformations are negative controls, one for each check.
A `pop` at entry must give every method a verification error, and a changed constant must verify and change the output.
`--negative-control` holds the controls to the standard of the others, so the task then exits with code 1 and names what they broke.

- `--runtime`, `--dotnet` and `--skip-build` mean what they mean for `test-clr`.
- The tool is the only project in the repository with a NuGet dependency.
  It is pinned to an exact version with a lock file, and the first build restores it from nuget.org.
  The SDK crates and their consumers never build the tool.
- `artifacts/il-verify/<os>-<runtime>/report.json` lists, for each method, its verification errors and what each transformation did to them, and for each transformation the methods it broke and how the output changed.
  The logs, the exported and rewritten bodies and the patched copies of the fixture are beside it.

A new editor operation adds a transformation that uses it to the catalogue.

## Package validation

`cargo xtask verify-packages` packages the three SDK crates, checks their file lists and license files, extracts them into a temporary directory and builds, tests and loads an unrelated consumer that uses only the archive contents.
It does not rely on `cargo package --no-verify` alone.

## Code generation

### Bindings

`cargo xtask generate-bindings` regenerates, from the binding inputs in `crates/clr-profiler-sys/bindings` and the pinned headers in `tests/abi/vendor`:

- The newest profiling interface declarations, refreshed in the marked sections of the binding inputs from `corprof.idl`.
- The COM wrappers and vtables in `crates/clr-profiler-sys/src/interfaces`.
- The raw callback trait methods (`crates/clr-profiler/src/raw_callbacks.rs`) and static callback dispatch (`crates/clr-profiler/src/dispatch/generated.rs`).
- ABI tests in `crates/clr-profiler-sys/tests` and the native probes in `tests/abi`.

Generation runs in an isolated staging directory, formats Rust output with the pinned rustfmt, validates it and only then copies changed files.
`--check` reports every stale output and never writes source files.

The generator enforces that:

- Interface identities, inheritance and method order match `corprof.idl`, and all COM parameter names match the IDL spelling exactly, with raw identifiers such as `r#type` for Rust keywords.
- Scalar width and pointer-passing classes match the native declarations in `corprof.idl` and `cor.h`.
- Every generated COM method documents every parameter, using the native names, directions, size expressions, SAL annotations and comments from the pinned headers, with source links to the native declaration.
- Native method comments, including NOTE and restriction paragraphs, are attached to the matching COM method and raw callback.
  Native examples are rendered as `text` blocks so rustdoc does not compile them.

These annotations describe native caller obligations; they are not validation performed by Rust.
Stream interfaces that are not declared in the CLR headers use explicit parameter contracts in the generator.

On Windows x64 or ARM64 with MSVC, `cargo xtask test-abi` checks the bindings and then compiles and runs the generated probes against the official headers, including vtable slots, inherited metadata vtables and 25 structure layouts compared with `tests/abi/windows-x64-layout.json`.

`cargo xtask audit-constants` compares every named constant in `ffi.rs` with the enumerations in `corprof.idl` (or `--idl <path>`), writes `artifacts/abi/constants.json` and fails on missing or differing values.

### Opcodes

```sh
cargo xtask generate-opcodes xtask/vendor/opcode.def
cargo xtask generate-opcodes xtask/vendor/opcode.def --check
```

The task reads a local CoreCLR `opcode.def` and writes `crates/clr-profiler-il/src/cil/opcode.rs`; it never downloads anything.
`--output <path>` writes elsewhere for inspection.
Constants and byte lookup tables come from the `OPDEF` records; types and helpers come from `xtask/templates/opcode.rs.in`.
The parser handles comments, multi-line records, CRLF and LF, and combined stack effects.
It keeps reserved encoding slots and omits zero-length pseudo-opcodes and `OPALIAS` synonyms.
It is not a C preprocessor: conditional directives do not select alternative definitions.
Unknown field values, duplicate names or encodings and malformed records fail before output is written.

The [vendored `opcode.def`](../xtask/vendor/README.md) and [native headers](../tests/abi/vendor/README.md) record the runtime revision they were taken from.
When updating either, regenerate, review the diff, and run the CLR integration tests.

## License headers

`cargo xtask check-headers` verifies that every Rust, C# and C++ source file starts with an SPDX identifier and the project copyright line, that files carrying MIT-licensed notices declare `Apache-2.0 AND MIT`, and that each SDK crate's `LICENSE`, `LICENSE-DOTNET-MIT` and `NOTICE` match the repository root.
Vendored third-party files under `vendor` directories are excluded.

## Benchmarks

See [benchmarks](../benchmarks/README.md) for `cargo xtask bench` and the measurement methodology.
Do not run builds or other heavy workloads while benchmarking.

## Fuzzing and Miri

Install the optional tools explicitly; the tasks never install software:

```sh
rustup toolchain install nightly --profile minimal --component miri,rust-src
cargo install cargo-fuzz --locked
cargo install cargo-audit --locked
```

- `cargo xtask fuzz --seconds 120` seeds the corpus from the managed method-body fixtures and runs the `binary_parsers` target with libFuzzer and AddressSanitizer on nightly.
  `--seed-only` prepares the corpus without nightly.
  See the [fuzzing guide](../fuzz/README.md).
- `cargo xtask safety` runs cargo-audit, Miri on the IL and COM ownership tests, Miri on the SDK unit tests, and a fuzz campaign.
  `--skip-fuzz` leaves out the campaign, which is how CI runs the task.
  The IL tests read the checked-in method-body fixtures, so that Miri run disables host isolation.
  The IL crate has no unsafe code, and Miri takes seconds to interpret each emitted body, so the relocation sweeps and the largest stack bounds are sampled or ignored under Miri and run in full by `cargo test`.
  The SDK's panic-containment tests intentionally leak quarantined panic payloads, so that Miri run ignores leaks while keeping strict provenance checks.
  The Miri runs take a few minutes in total.

Fuzz and Miri builds use `artifacts/safety-target`.

## Coverage

`cargo xtask coverage` measures which lines and branches of the SDK crates the IL crate tests and the SDK unit tests run.
It needs [cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) and the nightly toolchain with the `llvm-tools` component, because branch coverage is not available on stable Rust.
Install them explicitly; the task never installs software, and says what is missing when it cannot run:

```sh
rustup toolchain install nightly --profile minimal --component llvm-tools
cargo install cargo-llvm-cov --locked
```

The task prints one row per source file and a total, and writes its reports to `artifacts/coverage`:

- `summary.json` is the `llvm-cov` summary, with line and branch counts and percentages for every file.
- `summary.md` is the printed table as Markdown, which CI adds to the job summary.
- `lcov.info` has the line and branch data for editors and other tools.

Generated source files, which carry an `@generated` marker in their header, are left out of the reports.
The CLR integration tests are not measured: they run the SDK inside a CLR process, which the task does not instrument.
Coverage is reported and never gated on a percentage.
A threshold on shared CI runners adds noise, and the number does not say which missed branches matter; read the report for the file you are changing.
Coverage builds use `artifacts/coverage-target`.

## Managed test fixtures

The projects under `tests/managed` are small .NET applications used by the examples and integration tests.
`IlReferenceFixture` regenerates the IL test fixtures in `crates/clr-profiler-il/tests/fixtures/managed`; see the [fixture guide](../crates/clr-profiler-il/tests/fixtures/managed/README.md).

## Standalone profiler projects

`cargo xtask new-profiler path/to/my-profiler --name my-profiler` creates an independent Cargo project with a fresh CLSID, the SDK dependency, the Windows export build script and the repository's toolchain, formatting and lint policy.
It refuses to overwrite an existing directory.

## Testing Linux from Windows

The integration tests run natively on Linux.
From Windows, WSL works well; use a separate target directory so Windows and Linux build outputs do not collide:

```sh
cargo xtask test-clr --runtime 10 --target-dir /tmp/clr-profiler-target
```

Managed fixtures are portable, so assemblies built on either platform can run on the other.

## Cleaning up

Release builds keep debug symbols, so target directories grow quickly.
Clean them with `cargo clean` (or `cargo clean --target-dir <dir>` for an explicit directory) once validation is complete, keeping any reports you need under `artifacts/`.
