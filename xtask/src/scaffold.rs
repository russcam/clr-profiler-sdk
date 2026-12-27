// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Independent profiler scaffolds inherit the workspace compiler and lint policy.
use crate::{Result, cli::ScaffoldArgs};
use std::{fs, path::Path};

pub(crate) fn create(root: &Path, args: &ScaffoldArgs) -> Result<()> {
    let name = args.name.as_str();
    let destination = std::path::absolute(&args.destination)?;
    if destination.exists() {
        return Err("destination already exists; existing work was preserved".into());
    }
    let workspace: toml::Value = toml::from_str(&fs::read_to_string(root.join("Cargo.toml"))?)?;
    let package = &workspace["workspace"]["package"];
    let mut manifest = toml::Table::new();
    let mut metadata = toml::Table::new();
    metadata.insert("name".into(), name.into());
    metadata.insert("version".into(), "0.1.0".into());
    for key in ["edition", "rust-version"] {
        metadata.insert(key.into(), package[key].clone());
    }
    manifest.insert("package".into(), metadata.into());
    manifest.insert("workspace".into(), toml::Table::new().into());
    let dependency = root
        .join("crates/clr-profiler")
        .to_string_lossy()
        .replace('\\', "/");
    let extra: toml::Table = toml::from_str(&format!(
        "[lib]\ncrate-type=[\"cdylib\"]\n[dependencies]\nclr-profiler={{path={dependency:?}}}\n[profile.release]\npanic=\"unwind\"\n"
    ))?;
    manifest.extend(extra);
    manifest.insert("lints".into(), workspace["workspace"]["lints"].clone());
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| format!("cannot generate CLSID: {e}"))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
    let clsid = format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    );
    let source = fs::read_to_string(root.join("examples/minimal-profiler/src/lib.rs"))?
        .replace("B74E3B42-182D-4E43-89C0-37E954B81820", &clsid);
    // Exclusive creation preserves existing work, including a race with another tool.
    fs::create_dir_all(destination.parent().ok_or("destination needs a parent")?)?;
    fs::create_dir(&destination)?;
    fs::create_dir(destination.join("src"))?;
    fs::write(
        destination.join("Cargo.toml"),
        toml::to_string_pretty(&manifest)?,
    )?;
    fs::write(destination.join("src/lib.rs"), source)?;
    for filename in ["rust-toolchain.toml", "rustfmt.toml"] {
        fs::copy(root.join(filename), destination.join(filename))?;
    }
    fs::copy(root.join("examples/build.rs"), destination.join("build.rs"))?;
    fs::write(destination.join(".gitignore"), "/target\n")?;
    fs::write(
        destination.join("README.md"),
        format!(
            "# {name}\n\nBuild with `cargo build --release`.\n\nSet child-process environment:\n\n```text\nCORECLR_ENABLE_PROFILING=1\nCORECLR_PROFILER={{{clsid}}}\nCORECLR_PROFILER_PATH=<absolute native library path>\n```\n\nThen launch `dotnet YourApplication.dll`. Replace the local dependency with the\npublished crate version when available. No COM registration is required.\n"
        ),
    )?;
    println!("Created {}; CLSID={{{clsid}}}", destination.display());
    Ok(())
}
