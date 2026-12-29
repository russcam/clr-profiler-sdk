# Contributing to clr-profiler-sdk

Thank you for your interest in contributing!
Bug reports, documentation improvements, tests and code changes are all welcome.

Please follow the [code of conduct](CODE_OF_CONDUCT.md) in all project spaces.
Report security vulnerabilities privately as described in the [security policy](SECURITY.md), not in public issues.

## Before you start

- **Bugs:** open an issue with the SDK version, operating system and architecture, .NET runtime version, and a minimal reproduction.
- **Features and API changes:** open an issue to discuss the design before investing in a large pull request.
  Changes to unsafe contracts, callback behavior or native bindings benefit from early review.
- **Small fixes** such as typos and documentation can go straight to a pull request.

## Development setup

You need:

- [rustup](https://rustup.rs/).
  The pinned toolchain (Rust 1.100.1 with clippy, rustfmt and rust-src) is installed automatically from `rust-toolchain.toml`.
- A native linker: Visual Studio Build Tools with the C++ workload on Windows, or `gcc`/`clang` on Linux.
- The [.NET SDK](https://dotnet.microsoft.com/download) 10 and 11 to run the examples and the CLR integration tests.
  Building and unit testing the Rust crates does not need .NET.

Optional tools for specific checks:

- Windows x64 or ARM64 with MSVC for the native ABI probes (`cargo xtask test-abi`) and export checks (`cargo xtask test-exports`).
- A nightly toolchain with Miri, [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) and [cargo-audit](https://github.com/rustsec/rustsec/tree/main/cargo-audit) for `cargo xtask safety` and `cargo xtask fuzz`.
- A nightly toolchain with the `llvm-tools` component and [cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) for `cargo xtask coverage`.
- Access to nuget.org for `cargo xtask verify-il`, whose managed tool restores [ILVerify](https://www.nuget.org/packages/Microsoft.ILVerification) when it is first built.

All maintainer workflows are Rust programs run through `cargo xtask`; no Python, PowerShell or shell scripts are required.
Run `cargo xtask --help` to list them, and see the [development guide](docs/development.md) for details.

## Repository layout

| Path | Contents |
| --- | --- |
| `crates/clr-profiler` | The SDK crate: callback dispatch, scoped contexts, metadata and IL instrumentation |
| `crates/clr-profiler-il` | CIL method body decoding, editing and signature parsing |
| `crates/clr-profiler-sys` | Raw COM interfaces and native types; `bindings/` holds generator inputs |
| `examples` | Runnable example profilers and the shared `cargo run --example` launcher |
| `tests/managed` | Managed applications used by the examples and CLR integration tests |
| `tests/abi` | Native ABI probes and pinned .NET runtime headers |
| `xtask` | Maintainer tooling: code generation, integration tests, packaging and releases |
| `fuzz` | cargo-fuzz targets for the binary parsers |
| `docs` | Design and user documentation, including [architecture decisions](docs/decisions) |

## Making changes

Run these before opening a pull request:

```sh
cargo fmt --all
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy -p clr-profiler --no-default-features --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo xtask check-headers
```

If you change runtime behavior, also run the CLR integration tests on at least one runtime:

```sh
cargo xtask test-clr --runtime 10
cargo xtask test-examples --runtime 10
```

Continuous integration runs the full matrix on Windows and Linux, x64 and ARM64, with .NET 10 and 11, so you do not need every platform locally.

### Generated code

Some sources are generated and checked in.
Never edit them by hand; change the inputs and regenerate:

| Output | Inputs | Command |
| --- | --- | --- |
| `crates/clr-profiler-sys/src/interfaces/*.rs`, raw callbacks, callback dispatch, ABI tests and probes | `crates/clr-profiler-sys/bindings/*.rs.in`, `tests/abi/vendor/*`, `xtask/src/bindings` | `cargo xtask generate-bindings` |
| `crates/clr-profiler-il/src/cil/opcode.rs` | `xtask/vendor/opcode.def`, `xtask/templates/opcode.rs.in` | `cargo xtask generate-opcodes xtask/vendor/opcode.def` |

Review the generated diff and commit it with the input change.
CI fails if generated output is stale.

### Coding guidelines

- **Correctness and host stability come first.**
  A profiler runs inside someone else's process.
  No panic may unwind across a native boundary, and runtime restrictions that the SDK cannot enforce must be expressed as `unsafe` APIs.
- **Unsafe code** needs an explicit `unsafe` block with a `// SAFETY:` comment explaining why it is sound, and every public `unsafe fn` needs a `# Safety` section describing the caller's obligations.
  Do not add `Send` or `Sync` implementations, or infer pointer validity from an identifier, without a documented justification.
- **Runtime operations** must go through the runtime operation gate, and must not hold it across user callbacks, user closures or waits.
  See [decision 0003](docs/decisions/0003-shutdown-operations.md).
- **Documentation:** every public item needs rustdoc, including ownership, callback lifetimes, failure conditions and units where relevant.
  Check with `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`.
- **Tests:** add a regression test for every bug fix.
  Use the real CLR integration tests for loading, callbacks, IL rewriting and ReJIT; compiling is not proof of runtime behavior.
- **Lints:** the workspace enforces shared Clippy and rustc lints.
  Fix findings rather than allowing them; any exception must be narrow and explained.
- **Dependencies:** the SDK crates deliberately depend only on `bitflags`.
  Discuss new SDK dependencies in an issue first.
  Maintainer-only dependencies belong in `xtask`.

### License headers

Every Rust, C# and C++ source file starts with an SPDX license identifier and the project copyright line:

```rust
// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.
```

Files containing code derived from MIT-licensed sources use `Apache-2.0 AND MIT` and keep the original notices below these lines.
Generated files get their headers from the generators.
`cargo xtask check-headers` verifies all of this and runs in CI.

## Commit messages and pull requests

This project uses [Conventional Commits](https://www.conventionalcommits.org/).
The changelog is generated from commit messages, so please use a type such as `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`, `ci` or `chore`, with an optional scope, for example:

```text
fix(il): relocate leave.s targets that cross an inserted block
feat!: rename ModuleMetadata::find_type to type_by_name
```

Mark breaking changes with `!` after the type or a `BREAKING CHANGE:` footer.
Keep each commit focused: separate bug fixes, refactoring, dependency updates and performance changes.

Pull requests are squash-merged, so the pull request title must also follow Conventional Commits.
Describe what changed and why, how you tested it, and any platforms you could not test.

## Releases

Maintainers release by tagging; see the [release guide](docs/releasing.md).

## License

By contributing, you agree that your contributions are licensed under the [Apache License, Version 2.0](LICENSE), as described in section 5 of the license.
