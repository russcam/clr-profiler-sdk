# 0005: Maintainer workflows in a Rust xtask

Status: Accepted.

## Context

Maintaining the SDK involves code generation from native headers, ABI audits, real CLR integration tests, package validation, benchmarks and release preparation.
Scripts in several languages would need their own interpreters and would duplicate process setup, runtime selection and environment filtering.
Contributors on Windows and Linux should be able to run every workflow with only the tools needed to build the SDK itself, plus .NET for CLR tests.

## Decision

All maintainer workflows are subcommands of the `xtask` crate, run with `cargo xtask <task>`.

- The command-line schema lives in `xtask/src/cli.rs` using clap's derive API; workflow modules receive typed options.
- The example launcher and xtask share one implementation of runtime selection, fixture mapping and child-process environment filtering (`examples/support.rs`).
- Generators stage output in an isolated directory, validate and format it, and only then copy changed files.
  `--check` compares staged output without writing source files, so CI can detect drift.
- CLR integration assertions are Rust code that compares profiler output with independent managed oracles (reflection and `System.Reflection.Metadata`).
- External processes run with bounded timeouts and their output is saved under `artifacts/`, even on failure.
- Optional tools such as Miri, cargo-fuzz, cargo-audit and cargo-llvm-cov are installed explicitly by the maintainer; tasks never install software.

`xtask` is not published, and its dependencies never enter the SDK crates' dependency graphs.
Normal SDK consumers do not build it.

## Consequences

Rust and Cargo are the only prerequisites for code generation and audits, and .NET is additionally needed for CLR workflows.
Generators and assertions share the compiler, lints and tests of the rest of the workspace.
Native ABI probes and the C++ benchmark comparator still need MSVC on Windows x64, because they compile against the official C headers.
