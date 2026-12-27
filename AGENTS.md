# Agent instructions

Read [CONTRIBUTING.md](CONTRIBUTING.md) and the [development guide](docs/development.md) first; they are the source of truth for commands and conventions.
These notes add the rules that are easiest to get wrong.

## Engineering rules

- CLR ABI correctness and host stability take precedence over API convenience and speed.
  No panic may unwind through a native boundary.
  Do not infer pointer validity from an identifier or add unjustified `Send`/`Sync` implementations.
- Every unsafe abstraction documents its caller obligations, and every `unsafe` block has a local `// SAFETY:` comment.
  Expose operations as `unsafe` when runtime restrictions cannot be enforced.
- Every safe native runtime or metadata operation acquires the runtime operation gate.
  Never hold a gate guard across user callbacks, user closures or worker waits.
  Any new native wrapper needs a CLR lock and reentrancy review; see decision 0003.
- Use real CLR integration tests (`cargo xtask test-clr`) for loading, callbacks, IL and ReJIT; compilation is not proof of runtime support.
- Keep the SDK crates independent of logging backends, configuration formats, async executors and managed assemblies.
  They depend only on `bitflags`; maintainer dependencies belong in `xtask`.
- Normal SDK builds must not require .NET, Git metadata or code generation.
- Keep correctness fixes, dependency updates, refactoring and optimization in separate Conventional Commits.
- Never publish crates, create releases or post to external services without explicit authorization.

## Code style

- Rust 1.100.1 (pinned in `rust-toolchain.toml`), edition 2024.
  Workspace members inherit `edition`, `rust-version` and `[lints]` from the root manifest.
  Keep the isolated fuzz manifest and CI toolchain versions aligned when upgrading.
- Format with the root `rustfmt.toml`.
  Clippy runs with `-D warnings`; fix findings instead of allowing them.
  Intentional ABI exceptions need narrow, explained allowances.
- Document public items, including ownership, callback lifetimes, failure conditions and unsafe obligations.
  Run rustdoc with `RUSTDOCFLAGS="-D warnings"`.
- Every Rust, C# and C++ source file starts with `// SPDX-License-Identifier: ...` and `// Copyright Russ Cam and contributors.`; files derived from third-party code keep the original notices below.
  `cargo xtask check-headers` enforces this.
- Example DLL crates use the shared `examples/build.rs` for Windows MSVC `PRIVATE` COM exports.
  Keep `linker_messages` denied and run `cargo xtask test-exports` after Windows release builds.

## Generated code

- Never edit generated files by hand.
  Change `crates/clr-profiler-sys/bindings/*.rs.in`, the generators in `xtask/src/bindings`, `xtask/templates/opcode.rs.in` or the pinned vendor files, then run `cargo xtask generate-bindings` or `cargo xtask generate-opcodes xtask/vendor/opcode.def` and review the diff.
  Both support `--check`.
- COM parameter names must match `corprof.idl` exactly, including capitalization.
  Use raw identifiers for Rust keywords (`r#type`), never added prefixes.
- Preserve native integer enum openness; never transmute integers to Rust enums.
  Never introduce safe construction of owning COM references from raw pointers.
- COM parameter rustdoc comes from the pinned `corprof.idl` and `cor.h` annotations and comments.
  Preserve native direction, optionality and buffer-size annotations, and keep native NOTE/restriction paragraphs.
  Do not infer writable outputs from Rust pointer constness.
  New methods need a complete parameter contract.

## Examples and integration tests

- Every profiler package has a same-named `[[example]]` pointing at `examples/run.rs`; `cargo run --example <name>` builds and launches its managed fixture.
  Keep the fixture mapping in `examples/support.rs`, `xtask/clr-cases.json` and `xtask/example-markers.json` aligned.
- Never set process-global profiler environment variables.
  Launchers and harnesses may clear only the exact CLR profiling controls and SDK fixture options listed in `examples/profiler-settings.txt`.
- Never execute managed code from a native profiler callback.
  Managed helpers are loaded by managed startup code or by injected application IL.
- Run `cargo xtask test-clr --runtime 10` and `--runtime 11 --skip-build`, plus `cargo xtask test-examples`, after changing runtime behavior or launchers.
- Native ABI and export checks currently require Windows x64 with MSVC; do not claim support for other hosts without evidence.

## Housekeeping

- Keep `docs/roadmap.md` current, including limitations and follow-up work.
  Never label unexecuted tests as passing.
- Clean Rust build output after validation with `cargo clean` on an explicit, verified target directory.
  Keep reports under `artifacts/`, which is ignored by Git.
