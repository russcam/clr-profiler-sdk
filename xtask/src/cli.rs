// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Typed maintainer commands and their argument contracts.
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "cargo xtask",
    bin_name = "cargo xtask",
    version,
    about = "CLR profiler SDK maintainer workflows",
    after_help = "CLR tasks build prerequisites unless --skip-build is given. Reports stay in artifacts/.\nSafety and coverage tools and git-cliff must be installed separately. SDK consumers do not require xtask."
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) task: Option<Task>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Task {
    /// Generate IL opcodes from a local CoreCLR opcode.def (no downloads).
    GenerateOpcodes(OpcodeArgs),
    /// Stage and validate bindings, callback dispatch, ABI fixtures and native documentation.
    GenerateBindings {
        /// Report stale generated output without overwriting source files.
        #[arg(long)]
        check: bool,
    },
    /// Report missing/differing profiling constants; exits nonzero on differences.
    AuditConstants {
        /// Read another local IDL instead of tests/abi/vendor/corprof.idl.
        #[arg(long, value_name = "PATH")]
        idl: Option<PathBuf>,
    },
    /// Verify SPDX license headers and the per-crate license file copies.
    CheckHeaders {
        /// Add the standard header to source files that have none.
        #[arg(long)]
        fix: bool,
    },
    /// Check generated bindings and run independent MSVC probes (Windows x64 or ARM64).
    TestAbi,
    /// Verify named DLL exports and PRIVATE import-library entries (Windows x64 or ARM64).
    TestExports(ExportArgs),
    /// Build and run actual CLR integration suites, including negative controls.
    TestClr(ClrArgs),
    /// Exercise every public cargo run --example launcher and its error handling.
    TestExamples(ExampleArgs),
    /// Build, validate and display readable IL rewriting diagnostics.
    InspectIl(InspectArgs),
    /// Rewrite a compiled fixture's method bodies, then verify them with ILVerify and run them.
    VerifyIl(VerifyIlArgs),
    /// Build, test and load packaged SDK archives in an independent consumer workspace.
    VerifyPackages(LaunchArgs),
    /// Create an independent profiler project; preserves existing destinations.
    NewProfiler(ScaffoldArgs),
    /// Measure randomized, process-isolated CLR profiler overhead; do not run alongside builds.
    Bench(BenchArgs),
    /// Seed the managed corpus and run libFuzzer with the installed nightly toolchain.
    Fuzz(FuzzArgs),
    /// Run dependency auditing, Miri and fuzzing with explicitly installed tools.
    Safety(SafetyArgs),
    /// Report line and branch coverage of the IL crate tests and the SDK unit tests.
    Coverage,
    /// Set the SDK version, refresh Cargo.lock and regenerate CHANGELOG.md with git-cliff.
    PrepareRelease(ReleaseArgs),
}

#[derive(Debug, Args)]
pub(crate) struct OpcodeArgs {
    /// Local CoreCLR opcode definition file.
    #[arg(value_name = "OPCODE_DEF")]
    pub(crate) input: PathBuf,
    /// Report stale output without modifying it.
    #[arg(long)]
    pub(crate) check: bool,
    /// Write/check another file instead of crates/clr-profiler-il/src/cil/opcode.rs.
    #[arg(long, value_name = "PATH")]
    pub(crate) output: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct RuntimeArgs {
    /// Installed CoreCLR major or exact stable version (for example 10 or 11.0.1).
    #[arg(long, default_value = "10", value_parser = runtime, value_name = "VERSION")]
    pub(crate) runtime: String,
    /// Native target directory; otherwise use CARGO_TARGET_DIR or the workspace target.
    #[arg(long, value_name = "PATH")]
    pub(crate) target_dir: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct LaunchArgs {
    #[command(flatten)]
    pub(crate) runtime: RuntimeArgs,
    /// dotnet executable to use for managed builds and CLR processes.
    #[arg(long, default_value = "dotnet", value_name = "PATH")]
    pub(crate) dotnet: PathBuf,
    /// Reuse existing native/managed builds (packaging still builds its consumers).
    #[arg(long)]
    pub(crate) skip_build: bool,
}

#[derive(Debug, Args)]
pub(crate) struct ClrArgs {
    #[command(flatten)]
    pub(crate) launch: LaunchArgs,
    /// Select the SDK, fault-containment or shutdown suite.
    #[arg(long, value_enum, default_value = "all")]
    pub(crate) suite: Suite,
    /// Run only this SDK example and its controls; repeatable, hyphens/underscores accepted.
    #[arg(long = "example", value_name = "NAME")]
    pub(crate) examples: Vec<String>,
    /// Enable tiered compilation and ReadyToRun in the CLR fixtures.
    #[arg(long)]
    pub(crate) runtime_defaults: bool,
    /// Exercise concurrent method lookup and 64 collectible assembly contexts.
    #[arg(long)]
    pub(crate) stress: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum Suite {
    All,
    Sdk,
    Failure,
    Shutdown,
}
impl Suite {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Sdk => "sdk",
            Self::Failure => "failure",
            Self::Shutdown => "shutdown",
        }
    }
}

#[derive(Debug, Args)]
pub(crate) struct ExampleArgs {
    #[command(flatten)]
    pub(crate) runtime: RuntimeArgs,
    /// Build and exercise optimized examples instead of debug examples.
    #[arg(long)]
    pub(crate) release: bool,
    /// Reuse existing native and managed builds.
    #[arg(long)]
    pub(crate) skip_build: bool,
}

#[derive(Debug, Args)]
pub(crate) struct InspectArgs {
    #[command(flatten)]
    pub(crate) launch: LaunchArgs,
    /// Rewriting example whose behavior and IL should be checked.
    #[arg(long, value_enum, default_value = "entry-exit")]
    pub(crate) example: IlExample,
    /// Print the full trace instead of only the readable IL listings.
    #[arg(long)]
    pub(crate) full_output: bool,
}

#[derive(Debug, Args)]
pub(crate) struct VerifyIlArgs {
    /// Installed CoreCLR major or exact stable version (for example 10 or 11.0.1).
    #[arg(long, default_value = "10", value_parser = runtime, value_name = "VERSION")]
    pub(crate) runtime: String,
    /// dotnet executable that builds the fixture and the tool and runs them.
    #[arg(long, default_value = "dotnet", value_name = "PATH")]
    pub(crate) dotnet: PathBuf,
    /// Reuse the existing builds of the fixture and the tool.
    #[arg(long)]
    pub(crate) skip_build: bool,
    /// Hold the two deliberately broken transformations to the standard of the others,
    /// which must make the task fail and name what they broke.
    #[arg(long)]
    pub(crate) negative_control: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum IlExample {
    #[value(alias = "entry-exit-profiler")]
    EntryExit,
    #[value(alias = "assembly-loader-profiler")]
    AssemblyLoader,
}
impl IlExample {
    pub(crate) fn profiler(self) -> &'static str {
        match self {
            Self::EntryExit => "entry-exit-profiler",
            Self::AssemblyLoader => "assembly-loader-profiler",
        }
    }
}

#[derive(Debug, Args)]
pub(crate) struct BenchArgs {
    #[command(flatten)]
    pub(crate) runtime: RuntimeArgs,
    /// dotnet executable used to build the fixture and launch measured processes.
    #[arg(long, default_value = "dotnet", value_name = "PATH")]
    pub(crate) dotnet: PathBuf,
    /// Measured processes per case and workload (at least 2), after three discarded warmups.
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(2..), value_name = "N")]
    pub(crate) repetitions: u32,
    /// JSON report path; defaults to `artifacts/benchmarks/<os>-<arch>.json`.
    #[arg(long, value_name = "PATH")]
    pub(crate) output: Option<PathBuf>,
    /// Measure only this workload; repeatable. Defaults to all workloads.
    #[arg(long = "workload", value_enum, value_name = "NAME")]
    pub(crate) workloads: Vec<Workload>,
    /// Reuse the existing benchmark-profiler, fixture and comparator builds.
    #[arg(long)]
    pub(crate) skip_build: bool,
    /// Also build and measure the official-IDL C++ comparator (Windows x64 with MSVC).
    #[arg(long)]
    pub(crate) native: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub(crate) enum Workload {
    Startup,
    Methods,
    Allocations,
    Jit,
    Concurrent,
    Exceptions,
    Gc,
}
impl Workload {
    pub(crate) const ALL: [Self; 7] = [
        Self::Startup,
        Self::Methods,
        Self::Allocations,
        Self::Jit,
        Self::Concurrent,
        Self::Exceptions,
        Self::Gc,
    ];
    /// Argument understood by the managed BenchmarkFixture.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::Methods => "methods",
            Self::Allocations => "allocations",
            Self::Jit => "jit",
            Self::Concurrent => "concurrent",
            Self::Exceptions => "exceptions",
            Self::Gc => "gc",
        }
    }
}

#[derive(Debug, Args)]
pub(crate) struct ExportArgs {
    /// Inspect one DLL; repeatable. Otherwise inspect every profiler in target/release.
    #[arg(long = "library", value_name = "PATH")]
    pub(crate) libraries: Vec<PathBuf>,
    /// Native target directory; otherwise use CARGO_TARGET_DIR or the workspace target.
    #[arg(long, value_name = "PATH")]
    pub(crate) target_dir: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct ScaffoldArgs {
    /// New project directory, relative to the invoking directory or absolute.
    pub(crate) destination: PathBuf,
    /// Lowercase Cargo package name for the new profiler.
    #[arg(long, default_value = "my-profiler", value_parser = package_name)]
    pub(crate) name: String,
}

#[derive(Debug, Args)]
pub(crate) struct FuzzArgs {
    /// Prepare managed method-body seeds without starting libFuzzer.
    #[arg(long)]
    pub(crate) seed_only: bool,
    /// Maximum fuzzing duration (excluding compilation).
    #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u64).range(1..=86400))]
    pub(crate) seconds: u64,
}
impl Default for FuzzArgs {
    fn default() -> Self {
        Self {
            seed_only: false,
            seconds: 120,
        }
    }
}

#[derive(Debug, Args)]
pub(crate) struct SafetyArgs {
    /// Run only SDK Miri tests, including the panic-payload quarantine policy.
    #[arg(long)]
    pub(crate) sdk_only: bool,
    /// Run auditing and Miri without the fuzz campaign.
    #[arg(long)]
    pub(crate) skip_fuzz: bool,
}

#[derive(Debug, Args)]
pub(crate) struct ReleaseArgs {
    /// New semantic version for the SDK crates, for example 0.2.0.
    #[arg(value_parser = crate::release::version)]
    pub(crate) version: String,
}

fn runtime(value: &str) -> Result<String, String> {
    if crate::support::valid_version(value) {
        Ok(value.into())
    } else {
        Err("expected a runtime major or three-part version, e.g. 10 or 11.0.1".into())
    }
}

fn package_name(value: &str) -> Result<String, String> {
    let mut bytes = value.bytes();
    if bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        Ok(value.into())
    } else {
        Err("use a lowercase Cargo package name".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use std::ffi::OsString;

    #[test]
    fn command_schema_and_repeated_values_preserve_workflow_options() {
        Cli::command().debug_assert();
        let cli = Cli::try_parse_from([
            "xtask",
            "test-clr",
            "--runtime=11.0.1",
            "--suite",
            "sdk",
            "--example",
            "entry-exit-profiler",
            "--example",
            "module_profiler",
            "--dotnet",
            "tools with spaces/dotnet",
            "--target-dir",
            "custom target",
            "--skip-build",
            "--runtime-defaults",
            "--stress",
        ])
        .unwrap();
        let Some(Task::TestClr(args)) = cli.task else {
            panic!("expected CLR task");
        };
        assert_eq!(args.suite, Suite::Sdk);
        assert_eq!(args.examples, ["entry-exit-profiler", "module_profiler"]);
        assert_eq!(args.launch.runtime.runtime, "11.0.1");
        assert_eq!(
            args.launch.runtime.target_dir,
            Some(PathBuf::from("custom target"))
        );
        assert_eq!(
            args.launch.dotnet,
            PathBuf::from("tools with spaces/dotnet")
        );
        assert!(args.launch.skip_build && args.runtime_defaults && args.stress);

        let cli =
            Cli::try_parse_from(["xtask", "inspect-il", "--example=assembly-loader-profiler"])
                .unwrap();
        let Some(Task::InspectIl(args)) = cli.task else {
            panic!("expected IL task");
        };
        assert_eq!(args.example, IlExample::AssemblyLoader);
        assert_eq!(args.launch.runtime.runtime, "10");

        let cli = Cli::try_parse_from(["xtask", "verify-il"]).unwrap();
        let Some(Task::VerifyIl(args)) = cli.task else {
            panic!("expected verification task");
        };
        assert_eq!(
            (args.runtime.as_str(), args.dotnet.to_str()),
            ("10", Some("dotnet"))
        );
        assert!(!args.skip_build && !args.negative_control);
        let cli = Cli::try_parse_from([
            "xtask",
            "verify-il",
            "--runtime=11",
            "--dotnet=tools with spaces/dotnet",
            "--skip-build",
            "--negative-control",
        ])
        .unwrap();
        let Some(Task::VerifyIl(args)) = cli.task else {
            panic!("expected verification task");
        };
        assert_eq!(args.runtime, "11");
        assert_eq!(args.dotnet, PathBuf::from("tools with spaces/dotnet"));
        assert!(args.skip_build && args.negative_control);

        let cli = Cli::try_parse_from([
            "xtask",
            "test-exports",
            "--library=a.dll",
            "--library",
            "b.dll",
        ])
        .unwrap();
        let Some(Task::TestExports(args)) = cli.task else {
            panic!("expected exports task");
        };
        assert_eq!(
            args.libraries,
            [PathBuf::from("a.dll"), PathBuf::from("b.dll")]
        );

        let cli = Cli::try_parse_from(["xtask", "bench"]).unwrap();
        let Some(Task::Bench(args)) = cli.task else {
            panic!("expected benchmark task");
        };
        assert_eq!(args.repetitions, 30);
        assert_eq!(args.runtime.runtime, "10");
        assert!(args.workloads.is_empty() && args.output.is_none());
        assert!(!args.skip_build && !args.native);

        let cli = Cli::try_parse_from([
            "xtask",
            "bench",
            "--repetitions=2",
            "--workload",
            "startup",
            "--workload=gc",
            "--runtime",
            "11",
            "--output",
            "report with spaces.json",
            "--skip-build",
            "--native",
        ])
        .unwrap();
        let Some(Task::Bench(args)) = cli.task else {
            panic!("expected benchmark task");
        };
        assert_eq!(args.repetitions, 2);
        assert_eq!(args.workloads, [Workload::Startup, Workload::Gc]);
        assert_eq!(args.runtime.runtime, "11");
        assert_eq!(args.output, Some(PathBuf::from("report with spaces.json")));
        assert!(args.skip_build && args.native);
        assert_eq!(
            Workload::ALL.map(Workload::name),
            Workload::value_variants()
                .iter()
                .map(|w| w.to_possible_value().unwrap().get_name().to_owned())
                .collect::<Vec<_>>()
                .as_slice()
        );

        let cli = Cli::try_parse_from(["xtask", "fuzz"]).unwrap();
        let Some(Task::Fuzz(args)) = cli.task else {
            panic!("expected fuzz task");
        };
        assert_eq!(args.seconds, FuzzArgs::default().seconds);
        assert!(!args.seed_only);
    }

    #[test]
    fn paths_keep_native_encoding_and_option_like_positional_names() {
        #[cfg(unix)]
        let native = {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(b"native-\xff.def".to_vec())
        };
        #[cfg(windows)]
        let native = {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&[b'n' as u16, 0xd800])
        };
        #[cfg(not(any(unix, windows)))]
        let native = OsString::from("native.def");
        let cli = Cli::try_parse_from([
            OsString::from("xtask"),
            OsString::from("generate-opcodes"),
            native.clone(),
            OsString::from("--output"),
            native.clone(),
        ])
        .unwrap();
        let Some(Task::GenerateOpcodes(args)) = cli.task else {
            panic!("expected opcode task");
        };
        assert_eq!(args.input.as_os_str(), native);
        assert_eq!(args.output.unwrap().as_os_str(), native);

        let cli = Cli::try_parse_from(["xtask", "new-profiler", "--", "--help"]).unwrap();
        let Some(Task::NewProfiler(args)) = cli.task else {
            panic!("expected scaffold task");
        };
        assert_eq!(args.destination, PathBuf::from("--help"));
    }
}
