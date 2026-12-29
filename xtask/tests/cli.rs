// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Maintainer CLI contracts, generation drift and independent-output checks.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "clr-opcode-xtask-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // Exclusive creation ensures cleanup owns only this test's directory.
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn run(input: &Path, output: &Path, check: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_xtask"));
    command
        .arg("generate-opcodes")
        .arg(input)
        .arg("--output")
        .arg(output);
    if check {
        command.arg("--check");
    }
    command.output().unwrap()
}

#[test]
fn generate_check_and_failure_paths_preserve_output() {
    let scratch = Scratch::new();
    let input = scratch.0.join("local opcode.def");
    let output = scratch.0.join("opcode.rs");
    std::fs::write(&input, include_bytes!("../vendor/opcode.def")).unwrap();
    assert!(!run(&input, &output, true).status.success());
    assert!(!output.exists(), "check must not create output");

    let generated = run(&input, &output, false);
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );
    let expected = std::fs::read(&output).unwrap();
    assert!(run(&input, &output, true).status.success());
    assert_eq!(expected, std::fs::read(&output).unwrap());
    assert!(run(&input, &output, false).status.success());
    assert_eq!(expected, std::fs::read(&output).unwrap());

    std::fs::write(&output, b"stale output\n").unwrap();
    let stale = run(&input, &output, true);
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("stale"));
    assert_eq!(std::fs::read(&output).unwrap(), b"stale output\n");

    std::fs::write(&input, b"OPDEF(broken)").unwrap();
    let malformed = run(&input, &output, false);
    assert!(!malformed.status.success());
    assert!(String::from_utf8_lossy(&malformed.stderr).contains("line 1"));
    assert_eq!(std::fs::read(&output).unwrap(), b"stale output\n");
    std::fs::remove_file(&input).unwrap();
    assert!(!run(&input, &output, false).status.success());
    assert_eq!(std::fs::read(&output).unwrap(), b"stale output\n");
}

#[test]
fn invalid_arguments_report_usage() {
    for args in [
        vec!["unknown-task"],
        vec!["generate-opcodes"],
        vec!["generate-opcodes", "--unknown"],
        vec!["generate-opcodes", "one", "two"],
        vec!["generate-opcodes", "--output"],
        vec!["test-clr", "--suite", "unknown"],
        vec!["test-clr", "--example", "absent"],
        vec!["test-clr", "--runtime"],
        vec!["test-examples", "--release", "--release"],
        vec!["generate-bindings", "--output", "elsewhere"],
        vec!["test-abi", "unexpected"],
        vec!["safety", "--install"],
        vec!["fuzz", "--seconds", "0"],
        vec!["new-profiler"],
    ] {
        assert!(
            !Command::new(env!("CARGO_BIN_EXE_xtask"))
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    assert!(
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .arg("--help")
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn each_task_has_specific_help_without_running_its_workflow() {
    for task in [
        "generate-opcodes",
        "generate-bindings",
        "audit-constants",
        "test-abi",
        "test-exports",
        "test-clr",
        "test-examples",
        "inspect-il",
        "verify-il",
        "verify-packages",
        "new-profiler",
        "bench",
        "fuzz",
        "safety",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args([task, "--help"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{task}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(
            help.contains(&format!("Usage: cargo xtask {task}")),
            "{help}"
        );
        assert!(
            !help.contains("Commands:"),
            "task help should describe its own options: {help}"
        );
        assert!(output.stderr.is_empty());
    }
    for options in [vec![], vec!["--help"], vec!["--version"]] {
        assert!(
            Command::new(env!("CARGO_BIN_EXE_xtask"))
                .args(options)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
}

#[test]
fn clap_reports_usage_errors_before_starting_external_tools() {
    for args in [
        vec!["unknown-task", "--help"],
        vec![
            "test-clr",
            "--runtime",
            "10.0",
            "--dotnet",
            "missing-dotnet",
        ],
        vec!["test-clr", "--suite", "unknown"],
        vec!["test-clr", "--runtime=10", "--runtime=11"],
        vec!["inspect-il", "--example=absent"],
        vec!["verify-il", "--runtime", "10.0"],
        vec!["verify-il", "--negative-control", "--negative-control"],
        vec!["verify-il", "--target-dir", "unused"],
        vec!["new-profiler", "--name=Invalid", "unused"],
        vec!["new-profiler", "--name", "--help"],
        vec!["fuzz", "--seconds=0"],
        vec!["fuzz", "--seconds=86401"],
        vec!["fuzz", "--seconds=not-a-number"],
        vec!["generate-bindings", "--check", "--check"],
        vec!["bench", "--repetitions", "1"],
        vec!["bench", "--repetitions=many"],
        vec!["bench", "--workload", "absent"],
        vec!["bench", "--native", "--native"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("error:"), "{error}");
        assert!(error.contains("--help"), "{error}");
        assert!(
            !error.contains("cannot start"),
            "parser must reject before execution: {error}"
        );
    }
}

#[test]
fn scaffold_inherits_policy_and_preserves_existing_destinations() {
    let scratch = Scratch::new();
    let destination = scratch.0.join("independent profiler λ");
    let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("new-profiler")
        .arg(&destination)
        .args(["--name", "independent-profiler"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let workspace: toml::Value =
        toml::from_str(&std::fs::read_to_string(root.join("Cargo.toml")).unwrap()).unwrap();
    let manifest: toml::Value =
        toml::from_str(&std::fs::read_to_string(destination.join("Cargo.toml")).unwrap()).unwrap();
    for key in ["rust-version", "edition"] {
        assert_eq!(
            manifest["package"][key],
            workspace["workspace"]["package"][key]
        );
    }
    assert_eq!(manifest["lints"], workspace["workspace"]["lints"]);
    assert_eq!(
        std::fs::read(destination.join("build.rs")).unwrap(),
        std::fs::read(root.join("examples/build.rs")).unwrap()
    );
    let source = std::fs::read_to_string(destination.join("src/lib.rs")).unwrap();
    assert!(!source.contains("B74E3B42-182D-4E43-89C0-37E954B81820"));
    assert!(
        regex::Regex::new(r"[0-9A-F]{8}-[0-9A-F]{4}-4[0-9A-F]{3}-[89AB][0-9A-F]{3}-[0-9A-F]{12}")
            .unwrap()
            .is_match(&source)
    );
    let repeated = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("new-profiler")
        .arg(&destination)
        .output()
        .unwrap();
    assert!(!repeated.status.success());
    assert_eq!(
        source,
        std::fs::read_to_string(destination.join("src/lib.rs")).unwrap()
    );
}
