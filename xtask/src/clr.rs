// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Actual CLR integration, negative controls and Cargo launcher validation.
use crate::{
    Result, attach,
    cli::{ClrArgs, ExampleArgs, InspectArgs, RuntimeArgs, Suite},
    oracle, process as p, support,
};
use regex::Regex;
use serde_json::json;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

pub(crate) const CLSID: &str = "{B74E3B42-182D-4E43-89C0-37E954B81820}";
pub(crate) const EXAMPLES: &str = include_str!("../example-markers.json");
/// The example that the runtime loads into a fixture that is already running.
const ATTACHED: &str = "attach-profiler";
/// An example without `initialize_for_attach`, which the attach case asks a runtime
/// to attach to show that it is refused.
const STARTUP_ONLY: &str = "minimal-profiler";
pub(crate) struct Config {
    pub(crate) root: PathBuf,
    pub(crate) target: PathBuf,
    pub(crate) dotnet: PathBuf,
    pub(crate) version: String,
    pub(crate) defaults: bool,
    pub(crate) stress: bool,
    pub(crate) out: PathBuf,
}
impl Config {
    pub(crate) fn new(
        root: &Path,
        args: &RuntimeArgs,
        dotnet: &Path,
        defaults: bool,
        stress: bool,
    ) -> Result<Self> {
        let requested = &args.runtime;
        let installed = p::checked(
            p::command(dotnet, root).arg("--list-runtimes"),
            &root.join("artifacts/xtask/runtimes.log"),
            30,
        )?;
        let version = support::select_runtime(&installed, requested)?;
        let suffix = format!(
            "{}{}",
            if defaults { "-defaults" } else { "" },
            if stress { "-stress" } else { "" }
        );
        let out = root.join(format!(
            "artifacts/sdk/{}-{version}{suffix}",
            std::env::consts::OS
        ));
        fs::create_dir_all(&out)?;
        Ok(Self {
            root: root.into(),
            target: p::target(root, args.target_dir.as_deref())?,
            dotnet: dotnet.into(),
            version,
            defaults,
            stress,
            out,
        })
    }
    pub(crate) fn build(&self, names: &[String]) -> Result<()> {
        let mut cargo = p::command("cargo", &self.root);
        cargo
            .args(["build", "--release", "--locked", "--target-dir"])
            .arg(&self.target);
        let mut projects = BTreeSet::new();
        for name in names {
            cargo.args(["-p", name]);
            let spec = support::fixture(name)?;
            projects.insert(format!("tests/managed/{}", spec.name));
            if let Some(helper) = spec.helper {
                projects.insert(helper.into());
            }
        }
        p::checked(
            &mut cargo,
            &self.root.join("artifacts/xtask/build-native.log"),
            600,
        )?;
        self.build_managed(&projects.into_iter().collect::<Vec<_>>())
    }
    pub(crate) fn build_managed(&self, projects: &[String]) -> Result<()> {
        for project in projects {
            p::checked(
                p::command(&self.dotnet, &self.root)
                    .args(["build", project, "-c", "Release", "--nologo"]),
                &self.root.join(format!(
                    "artifacts/xtask/build-{}.log",
                    project.replace('/', "-")
                )),
                600,
            )?;
        }
        Ok(())
    }
    pub(crate) fn child(&self, name: &str, library: &Path) -> Result<Command> {
        let spec = support::fixture(name)?;
        let fixture = self.root.join(format!(
            "tests/managed/{}/bin/Release/net10.0/{}.dll",
            spec.name, spec.name
        ));
        for path in [library, fixture.as_path()] {
            if !path.is_file() {
                return Err(format!("missing {}; run without --skip-build", path.display()).into());
            }
        }
        let mut cmd = p::command(&self.dotnet, &self.root);
        cmd.args(["--fx-version", &self.version])
            .arg(fixture)
            .args(spec.arguments);
        // The attach example is not loaded at startup: the harness asks the runtime
        // of the running fixture for it.
        if name != ATTACHED {
            cmd.env("CORECLR_ENABLE_PROFILING", "1")
                .env("CORECLR_PROFILER", CLSID)
                .env("CORECLR_PROFILER_PATH", library);
        }
        cmd.env(
            "DOTNET_TieredCompilation",
            if self.defaults { "1" } else { "0" },
        )
        .env("DOTNET_ReadyToRun", if self.defaults { "1" } else { "0" });
        if self.stress && spec.name == "RuntimeFixture" {
            cmd.arg("--stress");
        }
        if name == "module-profiler" {
            cmd.env("CLR_MODULE_PROFILER_DETAILS", "RuntimeFixture.dll");
        }
        if name == "entry-exit-profiler" {
            cmd.env("DOTNET_STARTUP_HOOKS", self.root.join("examples/entry-exit-profiler/managed/StartupHook/bin/Release/net10.0/EntryExit.StartupHook.dll"));
            cmd.env("CLR_ENTRY_EXIT_DUMP_IL", "1");
        }
        if name == "assembly-loader-profiler" {
            let helper = self.out.join("managed helper λ/Sdk.LoadedProbes.dll");
            fs::create_dir_all(helper.parent().ok_or("helper has no parent")?)?;
            fs::copy(self.root.join("examples/assembly-loader-profiler/managed/Helper/bin/Release/net10.0/Sdk.LoadedProbes.dll"), &helper)?;
            if self
                .root
                .join(
                    "tests/managed/AssemblyLoaderFixture/bin/Release/net10.0/Sdk.LoadedProbes.dll",
                )
                .exists()
            {
                return Err("helper must remain outside application probing paths".into());
            }
            cmd.env("CLR_LOADER_ASSEMBLY", helper)
                .env("CLR_LOADER_DUMP_IL", "1");
        }
        Ok(cmd)
    }
    /// Run one case to its end. The fixture of the attach example waits for a
    /// profiler: `mode` selects what the runtime is asked to attach to it.
    fn run(
        &self,
        name: &str,
        library: &Path,
        mode: &str,
        cmd: &mut Command,
        log: &Path,
    ) -> Result<String> {
        let seconds = if self.stress { 90 } else { 40 };
        if name != ATTACHED {
            return p::checked(cmd, log, seconds);
        }
        let request = |library: &Path, data: &[u8]| attach::Request {
            clsid: CLSID.into(),
            library: library.to_owned(),
            data: data.to_vec(),
            timeout: Duration::from_secs(10),
        };
        // The fixture is ready for a profiler twice.
        let requests = match mode {
            "unattached" => Vec::new(),
            // A profiler that was written only for startup, both times.
            "refused" => {
                let startup_only = self::library(&self.target, STARTUP_ONLY);
                vec![request(&startup_only, attach::STAY_DATA); 2]
            }
            // The first profiler detaches and the second stays.
            _ => vec![
                request(library, attach::DETACH_DATA),
                request(library, attach::STAY_DATA),
            ],
        };
        let (status, output, answers) = p::run_attached(cmd, log, seconds, requests)?;
        if let Some(answer) = answers
            .iter()
            .find(|answer| **answer != 0 && mode == "success")
        {
            return Err(format!(
                "the runtime did not attach {name}: {answer:#010x}, {}; see {}",
                attach::describe(*answer),
                log.display()
            )
            .into());
        }
        if !status.success() {
            return Err(format!(
                "{:?} failed ({status}); see {}\n{output}",
                cmd.get_program(),
                log.display()
            )
            .into());
        }
        Ok(output)
    }
    pub(crate) fn oracle(&self, name: &str, log: &Path, mode: &str) -> Result<()> {
        if !oracle::covers(name) {
            return Ok(());
        }
        oracle::verify(name, mode, &oracle::read_log(log)?).map_err(|error| {
            format!(
                "{name} {mode} oracle failed: {error}; see {}",
                log.display()
            )
            .into()
        })
    }
    pub(crate) fn validate(
        &self,
        name: &str,
        library: &Path,
        markers: &[String],
        controls: bool,
    ) -> Result<String> {
        let label = name.replace('-', "_");
        let log = self.out.join(format!("{label}.log"));
        let output = self.run(
            name,
            library,
            "success",
            &mut self.child(name, library)?,
            &log,
        )?;
        require(&output, markers)?;
        self.oracle(name, &log, "success")?;
        if controls {
            let modes: &[&str] = match name {
                "module-profiler" => &["summary"],
                "entry-exit-profiler" => &["hook-only", "no-hook"],
                "handle-profiler" | "eventpipe-profiler" => &["unprofiled"],
                "enter-leave-profiler" => &["fast", "unprofiled"],
                "cpu-sampling-profiler" => &["unprofiled"],
                "allocation-sampling-profiler" => &["ticks"],
                ATTACHED => &["unattached", "refused"],
                "assembly-loader-profiler" => {
                    &["missing", "missing-type", "throw", "race", "unprofiled"]
                }
                _ => &[],
            };
            for mode in modes {
                let mut cmd = self.child(name, library)?;
                match *mode {
                    "summary" => {
                        cmd.env_remove("CLR_MODULE_PROFILER_DETAILS");
                    }
                    "hook-only" | "unprofiled" => {
                        cmd.env_remove("CORECLR_ENABLE_PROFILING");
                    }
                    // What is attached differs, not how the fixture is started.
                    "unattached" | "refused" => {}
                    "no-hook" => {
                        cmd.env_remove("DOTNET_STARTUP_HOOKS");
                    }
                    "missing" => {
                        let missing = self.out.join("missing-helper.dll");
                        if missing.exists() {
                            return Err(
                                "missing-helper.dll control path unexpectedly exists".into()
                            );
                        }
                        cmd.env("CLR_LOADER_ASSEMBLY", missing);
                    }
                    "missing-type" => {
                        cmd.env("CLR_LOADER_BOOTSTRAP", "Sdk.LoadedProbes.Absent");
                    }
                    "throw" => {
                        cmd.env("CLR_LOADER_TEST_THROW", "1");
                    }
                    "ticks" => {
                        cmd.env("CLR_ALLOCATION_SAMPLING_TICKS", "1");
                    }
                    "fast" => {
                        cmd.env("CLR_ENTER_LEAVE_FAST", "1");
                    }
                    "race" => {
                        cmd.env("CLR_LOADER_TEST_RACE", "1").arg("--race-loader");
                    }
                    _ => return Err("unknown CLR control".into()),
                }
                let log = self.out.join(format!("{label}-{mode}.log"));
                let output = self.run(name, library, mode, &mut cmd, &log)?;
                if *mode == "summary" {
                    require(&output, markers)?;
                }
                self.oracle(name, &log, mode)?;
            }
        }
        println!("PASS .NET {} {name}", self.version);
        Ok(output)
    }
}

pub(crate) fn library(target: &Path, name: &str) -> PathBuf {
    let stem = name.replace('-', "_");
    target.join("release").join(format!(
        "{}{stem}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ))
}
pub(crate) fn require(output: &str, markers: &[String]) -> Result<()> {
    for marker in markers {
        if !Regex::new(marker)?.is_match(output) {
            return Err(format!("missing {marker:?}\n{output}").into());
        }
    }
    Ok(())
}

pub(crate) fn test(root: &Path, args: &ClrArgs) -> Result<()> {
    let suite = args.suite;
    if !args.examples.is_empty() && !matches!(suite, Suite::All | Suite::Sdk) {
        return Err("--example only applies to the SDK suite".into());
    }
    let cases: Vec<(String, String, Vec<String>, Vec<String>)> =
        serde_json::from_str(include_str!("../clr-cases.json"))?;
    let selected: BTreeSet<_> = args.examples.iter().map(|s| s.replace('_', "-")).collect();
    for name in &selected {
        if !cases.iter().any(|c| c.0.replace('_', "-") == *name) {
            return Err(format!("unknown example {name}").into());
        }
    }
    let cases: Vec<_> = cases
        .into_iter()
        .filter(|c| {
            matches!(suite, Suite::All | Suite::Sdk)
                && (selected.is_empty() || selected.contains(&c.0.replace('_', "-")))
        })
        .collect();
    let failure = matches!(suite, Suite::All | Suite::Failure) && selected.is_empty();
    let shutdown = matches!(suite, Suite::All | Suite::Shutdown) && selected.is_empty();
    let mut names: Vec<_> = cases.iter().map(|c| c.0.replace('_', "-")).collect();
    if failure {
        names.push("failure-profiler".into());
    }
    if shutdown {
        names.push("shutdown-race-profiler".into());
    }
    if names.iter().any(|name| name == ATTACHED) && !names.iter().any(|name| name == STARTUP_ONLY) {
        names.push(STARTUP_ONLY.into());
    }
    let config = Config::new(
        root,
        &args.launch.runtime,
        &args.launch.dotnet,
        args.runtime_defaults,
        args.stress,
    )?;
    if !args.launch.skip_build {
        config.build(&names)?;
    }
    let mut results = Vec::new();
    for (name, fixture, _, mut markers) in cases {
        markers.extend(["SDK_INITIALIZED".into(), "SDK_SHUTDOWN".into()]);
        if config.stress && fixture == "RuntimeFixture" {
            markers.push("COLLECTIBLE_UNLOADED=64/64".into());
        }
        let output = config.validate(
            &name.replace('_', "-"),
            &library(&config.target, &name),
            &markers,
            true,
        )?;
        results.push(json!({"example": name, "exit": 0, "output": output}));
    }
    if failure {
        for mode in [
            "callback-panic",
            "callback-error",
            "initialize-panic",
            "initialize-error",
        ] {
            let output = p::checked(
                config
                    .child(
                        "failure-profiler",
                        &library(&config.target, "failure-profiler"),
                    )?
                    .env("SDK_FAILURE_MODE", mode),
                &config.out.join(format!("failure-{mode}.log")),
                30,
            )?;
            require(
                &output,
                &["BASIC_RESULT=41".into(), "FAULT_INITIALIZED".into()],
            )?;
            if output.matches("FAULT_TRIGGERED").count()
                != usize::from(mode.starts_with("callback"))
                || output.contains("FAULT_USER_SHUTDOWN") != (mode == "callback-error")
            {
                return Err(format!("fault containment failed for {mode}\n{output}").into());
            }
            results.push(json!({"suite": "failure", "mode": mode, "exit": 0}));
            println!("PASS real CLR fault containment {} {mode}", config.version);
        }
    }
    if shutdown {
        let output = p::checked(
            &mut config.child(
                "shutdown-race-profiler",
                &library(&config.target, "shutdown-race-profiler"),
            )?,
            &config.out.join("shutdown.log"),
            30,
        )?;
        require(
            &output,
            &[
                "SHUTDOWN_FIXTURE_READY".into(),
                "SHUTDOWN_QUERY_REJECTED".into(),
                "SHUTDOWN_RACE_PASSED".into(),
            ],
        )?;
        results.push(json!({"suite": "shutdown", "exit": 0}));
        println!("PASS real CLR shutdown overlap {}", config.version);
    }
    fs::write(
        config.out.join(if selected.is_empty() {
            format!("results-{}.json", suite.name())
        } else {
            "results-selected.json".into()
        }),
        serde_json::to_vec_pretty(&results)?,
    )?;
    Ok(())
}

pub(crate) fn examples(root: &Path, args: &ExampleArgs) -> Result<()> {
    let config = Config::new(root, &args.runtime, Path::new("dotnet"), false, false)?;
    let profile = if args.release { "release" } else { "debug" };
    let out = root.join(format!(
        "artifacts/cargo-examples/{}-{}-{profile}",
        std::env::consts::OS,
        config.version
    ));
    let markers: std::collections::BTreeMap<String, Vec<String>> = serde_json::from_str(EXAMPLES)?;
    let mut observed = BTreeSet::new();
    for entry in fs::read_dir(root.join("examples"))? {
        let manifest = entry?.path().join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        let manifest: toml::Value = toml::from_str(&fs::read_to_string(manifest)?)?;
        let name = manifest["package"]["name"]
            .as_str()
            .ok_or("invalid example package")?;
        if !manifest["example"].as_array().is_some_and(|a| {
            a.iter().any(|e| {
                e["name"].as_str() == Some(name) && e["path"].as_str() == Some("../run.rs")
            })
        }) {
            return Err(format!("missing Cargo launcher for {name}").into());
        }
        observed.insert(name.to_owned());
    }
    if observed != markers.keys().cloned().collect() {
        return Err("example manifest/validation inventory differs".into());
    }
    let cargo = |name: &str, cwd: &Path| {
        let mut cmd = p::command("cargo", cwd);
        cmd.args(["run", "--locked", "--example", name, "--target-dir"])
            .arg(&config.target);
        if args.release {
            cmd.arg("--release");
        }
        cmd.arg("--");
        // Deliberately invalid controls exercise the public launcher's isolation.
        cmd.env("CORECLR_ENABLE_PROFILING", "1")
            .env("CORECLR_PROFILER_PATH_64", "missing-profiler")
            .env("DOTNET_STARTUP_HOOKS", out.join("missing-hook.dll"))
            .env("CLR_LOADER_TEST_THROW", "1")
            .env("CLR_LOADER_TEST_RACE", "1")
            .env("CLR_LOADER_BOOTSTRAP", "Absent.Type")
            .env("SDK_FAILURE_MODE", "callback-panic");
        cmd
    };
    for (name, markers) in markers {
        let mut cmd = cargo(&name, root);
        cmd.args(["--runtime", &config.version]);
        if args.skip_build {
            cmd.arg("--skip-build");
        }
        if ["entry-exit-profiler", "assembly-loader-profiler"].contains(&name.as_str()) {
            cmd.arg("--dump-il");
        }
        let log = out.join(format!("{name}.log"));
        let output = p::checked(&mut cmd, &log, 600)?;
        require(&output, &markers)?;
        config.oracle(&name, &log, "success")?;
        if name == "failure-profiler"
            && (output.matches("FAULT_TRIGGERED").count() != 1
                || output.contains("FAULT_USER_SHUTDOWN"))
        {
            return Err("launcher fault containment failed".into());
        }
        println!(
            "PASS cargo run --example {name} ({profile}, {})",
            config.version
        );
    }
    for (label, name, options, exit, marker) in [
        (
            "help",
            "minimal-profiler",
            vec!["--help"],
            0,
            "Run minimal-profiler with its managed fixture.",
        ),
        (
            "missing-runtime",
            "minimal-profiler",
            vec!["--runtime", "999", "--skip-build"],
            1,
            "no installed CoreCLR runtime matches 999",
        ),
        (
            "bad-option",
            "minimal-profiler",
            vec!["--unknown"],
            1,
            "unknown option",
        ),
        (
            "managed-exit",
            "jit-profiler",
            vec![
                "--runtime",
                &config.version,
                "--skip-build",
                "--",
                "--coverage",
            ],
            3,
            "COVERAGE_HITS=0 FINALLY_COUNT=8 SUM=180",
        ),
        (
            "from-package",
            "minimal-profiler",
            vec!["--runtime", &config.version, "--skip-build"],
            0,
            "SDK_SHUTDOWN",
        ),
    ] {
        let cwd = if label == "from-package" {
            root.join("examples/minimal-profiler")
        } else {
            root.to_owned()
        };
        let (status, output) = p::run(
            cargo(name, &cwd).args(options),
            &out.join(format!("{label}.log")),
            60,
        )?;
        if status.code() != Some(exit) || !output.contains(marker) {
            return Err(format!("launcher {label} failed ({status})\n{output}").into());
        }
        println!("PASS launcher {label}");
    }
    Ok(())
}

pub(crate) fn inspect(root: &Path, args: &InspectArgs) -> Result<()> {
    let name = args.example.profiler().to_owned();
    let config = Config::new(
        root,
        &args.launch.runtime,
        &args.launch.dotnet,
        false,
        false,
    )?;
    if !args.launch.skip_build {
        config.build(std::slice::from_ref(&name))?;
    }
    let output = config.validate(
        &name,
        &library(&config.target, &name),
        &["SDK_INITIALIZED".into(), "SDK_SHUTDOWN".into()],
        true,
    )?;
    let destination = root.join(format!("artifacts/il-codes/{name}-{}.log", config.version));
    fs::create_dir_all(destination.parent().ok_or("missing log parent")?)?;
    fs::write(&destination, &output)?;
    if args.full_output {
        print!("{output}");
    } else {
        let pattern = Regex::new(r"(?ms)^(Before|After|Loader) [^\r\n]+ \(0x[0-9a-f]+\)\n.*?\n\n")?;
        let listings: Vec<_> = pattern.find_iter(&output).collect();
        if listings.len() < 2 {
            return Err(format!("missing IL listings; see {}", destination.display()).into());
        }
        for listing in listings {
            println!("{}", listing.as_str().trim_end());
        }
    }
    println!("Checks passed. Full output: {}", destination.display());
    Ok(())
}
