// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Opt-in safety checks; prerequisites are installed explicitly by the maintainer.
use crate::{
    Result,
    cli::{FuzzArgs, SafetyArgs},
    process as p,
};
use std::{fs, path::Path};

pub(crate) fn fuzz(root: &Path, args: &FuzzArgs) -> Result<()> {
    let seconds = args.seconds;
    let destination = root.join("fuzz/corpus/binary_parsers");
    fs::create_dir_all(&destination)?;
    let mut count = 0;
    for entry in fs::read_dir(root.join("crates/clr-profiler-il/tests/fixtures/managed"))? {
        let path = entry?.path();
        if path.extension().is_some_and(|s| s == "bin") {
            let stem = path
                .file_stem()
                .ok_or("invalid corpus fixture")?
                .to_string_lossy();
            fs::copy(&path, destination.join(format!("managed-{stem}")))?;
            count += 1;
        }
    }
    if count == 0 {
        return Err("no managed fuzz seeds found".into());
    }
    println!("Seeded {count} managed method bodies");
    if args.seed_only {
        return Ok(());
    }
    // cargo-fuzz defaults to the triple it was built for. Prebuilt binaries are
    // musl builds, and a statically linked libc cannot host the sanitizer
    // runtime, so always fuzz for the nightly toolchain's own host.
    let version = p::checked(
        p::command("rustc", root).args(["+nightly", "-vV"]),
        &root.join("artifacts/safety/rustc-nightly.log"),
        60,
    )?;
    let host = host_triple(&version).ok_or("rustc -vV did not report a host triple")?;
    p::checked(
        p::command("cargo", root)
            .args([
                "+nightly",
                "fuzz",
                "run",
                "binary_parsers",
                "--fuzz-dir",
                "fuzz",
                "--target",
                host,
                "--",
            ])
            .arg(format!("-max_total_time={seconds}"))
            .args([
                "-max_len=4096",
                "-seed=335",
                "-verbosity=0",
                "-print_final_stats=1",
            ])
            .env("CARGO_TARGET_DIR", root.join("artifacts/safety-target")),
        &root.join("artifacts/safety/fuzz-seeded.log"),
        seconds + 600,
    )?;
    Ok(())
}

/// The host triple in the output of `rustc -vV`.
fn host_triple(version: &str) -> Option<&str> {
    version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .map(str::trim)
}

pub(crate) fn check(root: &Path, args: &SafetyArgs) -> Result<()> {
    if !args.sdk_only {
        p::checked(
            p::command("cargo", root).args(["audit", "--json"]),
            &root.join("artifacts/safety/audit.json"),
            120,
        )?;
        // Every run sets MIRIFLAGS so that a value inherited from the caller cannot change it.
        // The IL tests read the checked-in method-body fixtures, which Miri's host isolation
        // would reject; the ownership tests need no host access and stay isolated.
        for (package, extra, label, flags) in [
            ("clr-profiler-il", vec![], "il", "-Zmiri-disable-isolation"),
            (
                "clr-profiler-sys",
                vec!["--test", "ownership"],
                "ownership",
                "",
            ),
        ] {
            p::checked(
                p::command("cargo", root)
                    .args(["+nightly", "miri", "test", "-p", package, "--locked"])
                    .args(extra)
                    .env("MIRIFLAGS", flags)
                    .env("CARGO_TARGET_DIR", root.join("artifacts/safety-target")),
                &root.join(format!("artifacts/safety/miri-{label}.log")),
                1800,
            )?;
        }
    }
    // Panic containment intentionally quarantines payloads whose destructors may
    // panic again. Disable leak checking for that suite only, retaining UB checks.
    p::checked(
        p::command("cargo", root)
            .args([
                "+nightly",
                "miri",
                "test",
                "-p",
                "clr-profiler",
                "--lib",
                "--locked",
            ])
            .env("MIRIFLAGS", "-Zmiri-ignore-leaks -Zmiri-strict-provenance")
            .env("CARGO_TARGET_DIR", root.join("artifacts/safety-target")),
        &root.join("artifacts/safety/miri-sdk.log"),
        1800,
    )?;
    if !args.sdk_only && !args.skip_fuzz {
        fuzz(root, &FuzzArgs::default())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::host_triple;

    #[test]
    fn host_triple_comes_from_the_verbose_rustc_version() {
        let version = "rustc 1.101.0-nightly (708c94ef0 2026-11-03)\nbinary: rustc\nhost: x86_64-unknown-linux-gnu\nrelease: 1.101.0-nightly\n";
        assert_eq!(host_triple(version), Some("x86_64-unknown-linux-gnu"));
        assert_eq!(host_triple("rustc 1.101.0-nightly\nbinary: rustc\n"), None);
    }
}
