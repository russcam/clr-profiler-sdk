// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Shared repository-only CLR launch policy; not an SDK dependency.
use std::{env, ffi::OsStr, path::Path, process::Command};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub(crate) struct Fixture {
    pub(crate) name: &'static str,
    pub(crate) arguments: &'static [&'static str],
    pub(crate) helper: Option<&'static str>,
}

pub(crate) fn fixture(name: &str) -> Result<Fixture> {
    let (name, arguments, helper): (_, &[_], _) = match name {
        "minimal-profiler" | "failure-profiler" => ("BasicFixture", &[], None),
        "instrumentation-profiler" => ("BasicFixture", &["--profiled"], None),
        "benchmark-profiler" => ("BenchmarkFixture", &[], None),
        "shutdown-race-profiler" => ("ShutdownFixture", &[], None),
        "handle-profiler" => ("HandleFixture", &[], None),
        "eventpipe-profiler" => ("EventPipeFixture", &[], None),
        "allocation-sampling-profiler" => ("AllocationSamplingFixture", &[], None),
        "attach-profiler" => ("AttachFixture", &[], None),
        "enter-leave-profiler" => ("EnterLeaveFixture", &[], None),
        "cpu-sampling-profiler" => ("CpuSamplingFixture", &[], None),
        "module-profiler" => ("RuntimeFixture", &["--module-metadata"], None),
        "coverage-profiler" => ("RuntimeFixture", &["--coverage"], None),
        "rejit-profiler" => ("RuntimeFixture", &["--rejit"], None),
        "entry-exit-profiler" => (
            "EntryExitFixture",
            &[],
            Some("examples/entry-exit-profiler/managed/StartupHook"),
        ),
        "assembly-loader-profiler" => (
            "AssemblyLoaderFixture",
            &[],
            Some("examples/assembly-loader-profiler/managed/Helper"),
        ),
        "allocation-profiler"
        | "exception-profiler"
        | "gc-profiler"
        | "jit-profiler"
        | "stack-profiler" => ("RuntimeFixture", &[], None),
        _ => return Err(format!("no managed fixture configured for {name}").into()),
    };
    Ok(Fixture {
        name,
        arguments,
        helper,
    })
}

pub(crate) fn valid_version(version: &str) -> bool {
    let parts: Vec<_> = version.split('.').collect();
    matches!(parts.len(), 1 | 3)
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

pub(crate) fn select_runtime(output: &str, requested: &str) -> Result<String> {
    let mut candidates = Vec::new();
    for line in output.lines() {
        let mut fields = line.split_whitespace();
        if fields.next() != Some("Microsoft.NETCore.App") {
            continue;
        }
        let Some(version) = fields.next() else {
            continue;
        };
        if version != requested && !version.starts_with(&format!("{requested}.")) {
            continue;
        }
        let Ok(parts) = version
            .split('.')
            .map(str::parse::<u32>)
            .collect::<std::result::Result<Vec<_>, _>>()
        else {
            continue;
        };
        if parts.len() == 3 {
            candidates.push((parts, version));
        }
    }
    let selected = candidates.into_iter().max_by(|a, b| a.0.cmp(&b.0));
    selected
        .map(|(_, version)| version.to_owned())
        .ok_or_else(|| {
            format!(
                "no installed CoreCLR runtime matches {requested}; \
            install it or use --runtime <version>\n{output}"
            )
            .into()
        })
}

// Never modify this process's environment. In particular, dotnet build and its
// long-lived build servers must not inherit the selected profiler/startup hook.
pub(crate) fn clean_command(program: impl AsRef<OsStr>, root: &Path) -> Command {
    let mut command = Command::new(program);
    command.current_dir(root);
    for (key, _) in env::vars_os() {
        if profiler_setting(&key.to_string_lossy()) {
            command.env_remove(key);
        }
    }
    command.env("DOTNET_CLI_HOME", root.join("artifacts/dotnet-cli"));
    command
}

pub(crate) fn profiler_setting(key: &str) -> bool {
    // Only the CLR loading controls and this SDK's fixture options belong here.
    // Other runtime/application/vendor settings must pass through unchanged.
    include_str!("profiler-settings.txt")
        .lines()
        .any(|name| key.eq_ignore_ascii_case(name))
}
