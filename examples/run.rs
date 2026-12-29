// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Build and run a native profiler with its managed demonstration fixture.
//!
//! This is an executable Cargo example target shared by the cdylib packages.
//! It is repository tooling, not part of the public SDK or its dependencies.
use std::{
    env,
    error::Error,
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    process::{self, Command, Stdio},
    time::Duration,
};

mod attach;
mod support;
#[cfg(test)]
use support::profiler_setting;
use support::{clean_command, fixture, select_runtime, valid_version};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const NAME: &str = env!("CARGO_PKG_NAME");
const TARGET: &str = env!("CLR_EXAMPLE_TARGET");
const CLSID: &str = "{B74E3B42-182D-4E43-89C0-37E954B81820}";

#[derive(Default)]
struct Options {
    runtime: Option<String>,
    dump_il: bool,
    skip_build: bool,
    arguments: Vec<OsString>,
}

impl Options {
    fn parse(arguments: impl Iterator<Item = OsString>) -> Result<Option<Self>> {
        let mut options = Self::default();
        let mut arguments = arguments;
        while let Some(argument) = arguments.next() {
            match argument.to_str() {
                Some("--help" | "-h") => return Ok(None),
                Some("--runtime") => {
                    let version = arguments
                        .next()
                        .ok_or("--runtime needs a major or exact version")?;
                    let version = version
                        .into_string()
                        .map_err(|_| "runtime must be Unicode")?;
                    if !valid_version(&version) {
                        return Err(
                            "runtime must be a major or three-part version, e.g. 10 or 11.0.1"
                                .into(),
                        );
                    }
                    options.runtime = Some(version);
                }
                Some("--dump-il") => options.dump_il = true,
                Some("--skip-build") => options.skip_build = true,
                Some("--") => {
                    options.arguments.extend(arguments);
                    break;
                }
                _ => {
                    return Err(format!(
                        "unknown option {argument:?}; use --help or put fixture arguments after --"
                    )
                    .into());
                }
            }
        }
        Ok(Some(options))
    }
}

fn checked(command: &mut Command) -> Result<()> {
    let program = command.get_program().to_owned();
    let status = command
        .status()
        .map_err(|e| format!("cannot start {program:?}: {e}"))?;
    if !status.success() {
        return Err(
            format!("{program:?} failed ({status}); managed application was not launched").into(),
        );
    }
    Ok(())
}

// Cargo puts executable examples in <profile>/examples. Use their actual location
// so --release, --profile, --target-dir and explicit target triples remain aligned.
fn build_location(executable: &Path) -> Result<(PathBuf, OsString, bool)> {
    let profile = executable
        .parent()
        .and_then(Path::parent)
        .ok_or("cannot find Cargo profile directory")?;
    let directory = profile
        .parent()
        .ok_or("cannot find Cargo target directory")?;
    let explicit_target = directory.file_name() == Some(OsStr::new(TARGET));
    let target_dir = if explicit_target {
        directory.parent().ok_or("cannot find target root")?
    } else {
        directory
    };
    let profile_name = profile.file_name().ok_or("cannot find profile name")?;
    let profile_name = if profile_name == "debug" {
        OsStr::new("dev")
    } else {
        profile_name
    };
    Ok((
        target_dir.to_owned(),
        profile_name.to_owned(),
        explicit_target,
    ))
}

fn run() -> Result<i32> {
    let Some(options) = Options::parse(env::args_os().skip(1))? else {
        println!(
            "Run {NAME} with its managed fixture.\n\n\
            cargo run --example {NAME} [--release] -- [options] [-- fixture-args...]\n\n\
            --runtime MAJOR|VERSION  Installed CoreCLR runtime (default: 10)\n\
            --dump-il                Before/after IL for entry-exit or assembly-loader\n\
            --skip-build             Reuse the current profile's DLL and managed Release outputs\n\
            --help                   Show this help\n\n\
            Builds the native DLL and required managed projects, then streams their output.\n\
            Profiler settings apply only to the managed child. Requires a .NET SDK and runtime.\n\
            attach-profiler starts its fixture without a profiler and asks the runtime to\n\
            load the DLL once the fixture is running, twice: the first profiler detaches."
        );
        return Ok(0);
    };
    if options.dump_il && !matches!(NAME, "entry-exit-profiler" | "assembly-loader-profiler") {
        return Err(
            "--dump-il is available for entry-exit-profiler and assembly-loader-profiler".into(),
        );
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .ok_or("cannot find SDK checkout")?;
    let spec = fixture(NAME)?;
    let executable = env::current_exe()?;
    let (target, profile, explicit_target) = build_location(&executable)?;
    let library = executable
        .parent()
        .and_then(Path::parent)
        .ok_or("cannot find profile directory")?
        .join(format!(
            "{}{}{}",
            env::consts::DLL_PREFIX,
            NAME.replace('-', "_"),
            env::consts::DLL_SUFFIX
        ));
    let installed = clean_command("dotnet", root)
        .arg("--list-runtimes")
        .output()
        .map_err(|e| format!("cannot run dotnet --list-runtimes; install a .NET SDK: {e}"))?;
    if !installed.status.success() {
        return Err(format!(
            "dotnet --list-runtimes failed: {}",
            String::from_utf8_lossy(&installed.stderr)
        )
        .into());
    }
    let runtime = select_runtime(
        &String::from_utf8_lossy(&installed.stdout),
        options.runtime.as_deref().unwrap_or("10"),
    )?;
    let project = root.join("tests/managed").join(spec.name);
    if !options.skip_build {
        let mut cargo = clean_command(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()), root);
        cargo
            .args(["build", "--locked", "--lib", "--package", NAME, "--profile"])
            .arg(profile)
            .arg("--target-dir")
            .arg(target);
        if explicit_target {
            cargo.arg("--target").arg(TARGET);
        }
        // Cargo builds the launcher before this process starts; no recursive
        // example execution or Cargo build lock is held by this executable.
        checked(&mut cargo)?;
        for managed in std::iter::once(project.clone()).chain(spec.helper.map(|p| root.join(p))) {
            checked(
                clean_command("dotnet", root)
                    .arg("build")
                    .arg(managed)
                    .args(["-c", "Release", "--nologo"]),
            )?;
        }
    }
    let application = project
        .join("bin/Release/net10.0")
        .join(format!("{}.dll", spec.name));
    for path in [&library, &application] {
        if !path.is_file() {
            return Err(format!("missing {}; run without --skip-build", path.display()).into());
        }
    }
    // The attach example starts its fixture without a profiler and asks the runtime
    // of the running process for one.
    let attaching = NAME == "attach-profiler";
    let mut child = clean_command("dotnet", root);
    child
        .args(["--fx-version", &runtime])
        .arg(application)
        .args(spec.arguments)
        .args(options.arguments)
        .env("DOTNET_TieredCompilation", "0")
        .env("DOTNET_ReadyToRun", "0");
    if !attaching {
        child
            .env("CORECLR_ENABLE_PROFILING", "1")
            .env("CORECLR_PROFILER", CLSID)
            .env("CORECLR_PROFILER_PATH", &library);
    }
    if let Some(helper) = spec.helper {
        let (variable, file) = if NAME == "entry-exit-profiler" {
            ("DOTNET_STARTUP_HOOKS", "EntryExit.StartupHook.dll")
        } else {
            ("CLR_LOADER_ASSEMBLY", "Sdk.LoadedProbes.dll")
        };
        let helper = root.join(helper).join("bin/Release/net10.0").join(file);
        if !helper.is_file() {
            return Err(format!("missing {}; run without --skip-build", helper.display()).into());
        }
        child.env(variable, helper);
    }
    if NAME == "module-profiler" {
        child.env("CLR_MODULE_PROFILER_DETAILS", "RuntimeFixture.dll");
    }
    if options.dump_il {
        child.env(
            if NAME == "entry-exit-profiler" {
                "CLR_ENTRY_EXIT_DUMP_IL"
            } else {
                "CLR_LOADER_DUMP_IL"
            },
            "1",
        );
    }
    eprintln!(
        "Running {NAME} on CoreCLR {runtime} ({})",
        library.display()
    );
    if attaching {
        let mut child = child.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        // The fixture is ready twice. The first profiler detaches when it has seen
        // the exceptions of a round, and the second stays until the fixture exits.
        let requests = [attach::DETACH_DATA, attach::STAY_DATA].map(|data| attach::Request {
            clsid: CLSID.into(),
            library: library.clone(),
            data: data.to_vec(),
            timeout: Duration::from_secs(10),
        });
        let driver = attach::drive(&mut child, requests.into(), io::stdout(), attach::attach)?;
        let status = child.wait()?;
        let answers = driver.join().map_err(|_| "the attach driver panicked")??;
        if let Some(answer) = answers.iter().find(|answer| **answer != 0) {
            return Err(format!(
                "the runtime did not attach the profiler: {answer:#010x}, {}",
                attach::describe(*answer)
            )
            .into());
        }
        if answers.len() != 2 {
            return Err("the fixture ended before it was ready for each profiler".into());
        }
        return Ok(status.code().unwrap_or(1));
    }
    // Preserve the application's exit code, including deliberately failing fixtures.
    Ok(child.status()?.code().unwrap_or(1))
}

fn main() {
    match run() {
        Ok(code) => process::exit(code),
        Err(error) => {
            eprintln!("{NAME}: {error}");
            process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_selection_is_numeric_exact_and_coreclr_only() {
        let installed = "Microsoft.AspNetCore.App 10.0.30 [path]\n\
            Microsoft.NETCore.App 10.0.9 [path with spaces]\n\
            Microsoft.NETCore.App 10.0.16 [path]\n\
            Microsoft.NETCore.App 11.0.1 [path]\n\
            Microsoft.NETCore.App 11.0.2-preview.1 [path]";
        assert_eq!(select_runtime(installed, "10").unwrap(), "10.0.16");
        assert_eq!(select_runtime(installed, "10.0.9").unwrap(), "10.0.9");
        assert_eq!(select_runtime(installed, "11").unwrap(), "11.0.1");
        assert!(select_runtime(installed, "1").is_err());
        assert!(select_runtime(installed, "10.0.30").is_err());
    }

    #[test]
    fn forwarded_arguments_are_not_reparsed_as_launcher_options() {
        let arguments = [
            "--runtime",
            "11",
            "--dump-il",
            "--",
            "--runtime",
            "value with spaces",
        ];
        let options = Options::parse(arguments.into_iter().map(OsString::from))
            .unwrap()
            .unwrap();
        assert_eq!(options.runtime.as_deref(), Some("11"));
        assert!(options.dump_il);
        assert_eq!(options.arguments, ["--runtime", "value with spaces"]);
        for arguments in [
            vec!["--runtime"],
            vec!["--runtime", "10.0"],
            vec!["--unknown"],
        ] {
            assert!(Options::parse(arguments.into_iter().map(OsString::from)).is_err());
        }
    }

    #[test]
    fn build_paths_follow_profile_target_and_custom_directory() {
        let base = Path::new("custom output");
        for (directory, profile, explicit) in [
            (base.join("debug"), "dev", false),
            (base.join("release"), "release", false),
            (base.join(TARGET).join("release"), "release", true),
            (base.join("custom-profile"), "custom-profile", false),
        ] {
            let executable = directory.join("examples/launcher");
            assert_eq!(
                build_location(&executable).unwrap(),
                (base.into(), profile.into(), explicit)
            );
        }
    }

    #[test]
    fn profiling_environment_filter_includes_architecture_overrides() {
        for key in [
            "CORECLR_PROFILER_PATH_64",
            "cor_enable_profiling",
            "DOTNET_PROFILER_PATH_32",
            "DOTNET_STARTUP_HOOKS",
            "CLR_LOADER_TEST_THROW",
            "CLR_ENTRY_EXIT_DUMP_IL",
        ] {
            assert!(profiler_setting(key), "{key}");
        }
        for key in [
            "PATH",
            "RUSTUP_TOOLCHAIN",
            "CARGO_TARGET_DIR",
            "SDK_FAILURE_MODE",
            "ELASTIC_APM_SERVER_URL",
            "OTEL_EXPORTER_OTLP_ENDPOINT",
            "CORECLR_CUSTOM_SETTING",
            "COR_CUSTOM_SETTING",
            "DOTNET_PROFILER_CUSTOM",
            "DOTNET_STARTUP_HOOKS_EXTRA",
            "CLR_LOADER_CUSTOM_SETTING",
        ] {
            assert!(!profiler_setting(key), "{key}");
        }
    }
}
