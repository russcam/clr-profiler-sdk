// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Optional maintainer tooling. Consumers compile checked-in generated Rust.

#[path = "../../examples/attach.rs"]
mod attach;
mod bench;
mod bindings;
mod cli;
mod clr;
mod comparator;
mod coverage;
mod generate;
mod headers;
mod native;
mod opcodes;
mod oracle;
mod packages;
mod process;
mod release;
mod safety;
mod scaffold;
#[path = "../../examples/support.rs"]
mod support;
mod verify_il;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

use clap::{CommandFactory, Parser};
use cli::{Cli, Task};
use std::io::Write;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};

fn main() -> ExitCode {
    match dispatch(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("xtask: {error}");
            ExitCode::FAILURE
        }
    }
}

fn dispatch(cli: Cli) -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask must reside in workspace")?;
    let Some(task) = cli.task else {
        Cli::command().print_help()?;
        println!();
        return Ok(());
    };
    match task {
        Task::GenerateOpcodes(args) => run_opcodes(root, args),
        Task::GenerateBindings { check } => generate::bindings(root, check),
        Task::AuditConstants { idl } => generate::constants(root, idl.as_deref()),
        Task::CheckHeaders { fix } => headers::check(root, fix),
        Task::TestAbi => native::abi(root),
        Task::TestExports(args) => native::exports(root, &args),
        Task::TestClr(args) => clr::test(root, &args),
        Task::TestExamples(args) => clr::examples(root, &args),
        Task::InspectIl(args) => clr::inspect(root, &args),
        Task::VerifyIl(args) => verify_il::run(root, &args),
        Task::VerifyPackages(args) => packages::verify(root, &args),
        Task::NewProfiler(args) => scaffold::create(root, &args),
        Task::Bench(args) => bench::run(root, &args),
        Task::Fuzz(args) => safety::fuzz(root, &args),
        Task::Safety(args) => safety::check(root, &args),
        Task::Coverage => coverage::run(root),
        Task::PrepareRelease(args) => release::prepare(root, &args),
    }
}

fn run_opcodes(root: &Path, args: cli::OpcodeArgs) -> Result<()> {
    let input = args.input;
    let output = args
        .output
        .unwrap_or_else(|| root.join("crates/clr-profiler-il/src/cil/opcode.rs"));
    let source = std::fs::read_to_string(&input)
        .map_err(|error| format!("cannot read {}: {error}", input.display()))?;
    let generated =
        opcodes::generate(&source).map_err(|error| format!("{}: {error}", input.display()))?;
    // Format and validate the complete result before touching the destination.
    let generated = format_source(root, generated)?;
    if std::fs::read(&output).is_ok_and(|current| current == generated) {
        println!("up to date: {}", output.display());
    } else if args.check {
        return Err(format!(
            "{} is missing or stale; regenerate without --check",
            output.display()
        )
        .into());
    } else {
        std::fs::write(&output, generated)
            .map_err(|error| format!("cannot write {}: {error}", output.display()))?;
        println!("generated: {}", output.display());
    }
    Ok(())
}

fn format_source(root: &Path, source: String) -> std::result::Result<Vec<u8>, String> {
    let mut child = Command::new("rustfmt")
        .args(["--emit", "stdout", "--config-path"])
        .arg(root.join("rustfmt.toml"))
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run rustfmt: {error}"))?;
    let mut stdin = child.stdin.take().ok_or("rustfmt stdin unavailable")?;
    // Drain stdout concurrently with input writes, including for large tables.
    let writer = std::thread::spawn(move || stdin.write_all(source.as_bytes()));
    let result = child.wait_with_output();
    let written = writer.join().map_err(|_| "rustfmt input writer panicked")?;
    let result = result.map_err(|error| format!("cannot wait for rustfmt: {error}"))?;
    if !result.status.success() {
        return Err(format!(
            "rustfmt failed: {}",
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    written.map_err(|error| format!("cannot send generated source to rustfmt: {error}"))?;
    Ok(result.stdout)
}
