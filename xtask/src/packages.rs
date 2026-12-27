// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Verify archives in an unrelated consumer workspace; nothing is published.
use crate::{Result, cli::LaunchArgs, clr, native, process as p};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const PACKAGES: &[&str] = &["clr-profiler-sys", "clr-profiler-il", "clr-profiler"];
const REQUIRED: &[&str] = &["LICENSE", "NOTICE", "LICENSE-DOTNET-MIT"];
/// Build output, reports and version-control metadata never belong in a crate.
const DENIED_DIRECTORIES: &[&str] = &["artifacts", "target", ".git"];
/// Below the crate root these mark a copied checkout or another Cargo package.
const NESTED_ROOTS: &[&str] = &["Cargo.toml", "Cargo.lock", ".git"];

/// Validate a whole Cargo archive, then extract it below `destination`.
///
/// Only regular files and directories under `<crate>-<version>/` are accepted.
/// Absolute or parent paths, links, devices, duplicates, build output and nested
/// package roots are rejected before anything is written. The inventory lists
/// entry names in archive order.
fn extract(archive: &Path, destination: &Path, inventory: &Path) -> Result<()> {
    let filename = archive
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("invalid archive name: {}", archive.display()))?;
    let prefix = filename
        .strip_suffix(".crate")
        .ok_or_else(|| format!("{} is not a .crate archive", archive.display()))?;
    let file =
        fs::File::open(archive).map_err(|e| format!("cannot open {}: {e}", archive.display()))?;
    let mut reader = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let mut names = Vec::new();
    let mut contents = Vec::new();
    let mut seen = BTreeSet::new();
    for entry in reader
        .entries()
        .map_err(|e| format!("{filename}: cannot read archive: {e}"))?
    {
        let mut entry = entry.map_err(|e| format!("{filename}: cannot read entry: {e}"))?;
        let raw = entry.path_bytes().into_owned();
        let name = String::from_utf8(raw)
            .map_err(|e| format!("{filename}: entry name is not UTF-8: {e}"))?;
        let kind = entry.header().entry_type();
        if !kind.is_file() && !kind.is_dir() {
            return Err(format!(
                "{filename}: refusing {kind:?} entry {name:?}; only regular files and directories are allowed"
            )
            .into());
        }
        let (name, relative) =
            entry_path(prefix, &name, kind.is_dir()).map_err(|e| format!("{filename}: {e}"))?;
        if !seen.insert(name.clone()) {
            return Err(format!("{filename}: duplicate entry {name:?}").into());
        }
        let data = if kind.is_file() {
            let mut data = Vec::new();
            entry
                .read_to_end(&mut data)
                .map_err(|e| format!("{filename}: cannot read {name:?}: {e}"))?;
            Some(data)
        } else {
            None
        };
        names.push(name);
        contents.push((relative, data));
    }
    for required in REQUIRED {
        if !seen.contains(&format!("{prefix}/{required}")) {
            return Err(format!("{filename}: missing {required}").into());
        }
    }
    for (relative, data) in contents {
        let path = destination.join(relative);
        let Some(data) = data else {
            fs::create_dir_all(&path)?;
            continue;
        };
        fs::create_dir_all(path.parent().ok_or("archive entry has no parent")?)?;
        // Never replace or follow anything already present at the destination.
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut file| file.write_all(&data))
            .map_err(|e| format!("cannot extract {}: {e}", path.display()))?;
    }
    fs::write(inventory, serde_json::to_string_pretty(&names)? + "\n")?;
    Ok(())
}

/// Check one archive entry name, returning it without a directory's trailing slash.
fn entry_path(
    prefix: &str,
    name: &str,
    directory: bool,
) -> std::result::Result<(String, PathBuf), String> {
    let name = if directory {
        name.trim_end_matches('/')
    } else {
        name
    };
    let components: Vec<_> = name.split('/').collect();
    if name.starts_with('/')
        || name.contains(['\\', ':', '\0'])
        || components
            .iter()
            .any(|c| c.is_empty() || *c == "." || *c == "..")
    {
        return Err(format!("unsafe entry path {name:?}"));
    }
    let Some((&root, inner)) = components.split_first() else {
        return Err(format!("unsafe entry path {name:?}"));
    };
    if root != prefix || inner.is_empty() {
        return Err(format!("entry {name:?} is outside {prefix}/"));
    }
    let directories = if directory {
        inner
    } else {
        &inner[..inner.len() - 1]
    };
    if let Some(denied) = directories
        .iter()
        .find(|c| DENIED_DIRECTORIES.iter().any(|d| c.eq_ignore_ascii_case(d)))
    {
        return Err(format!("unexpected packaged {denied}/ content: {name:?}"));
    }
    if inner.len() > 1 && inner.last().is_some_and(|last| NESTED_ROOTS.contains(last)) {
        return Err(format!("unexpected nested package root: {name:?}"));
    }
    Ok((name.to_owned(), components.iter().collect()))
}
pub(crate) fn verify(root: &Path, args: &LaunchArgs) -> Result<()> {
    let mut config = clr::Config::new(root, &args.runtime, &args.dotnet, false, false)?;
    let output = root.join("artifacts/packages");
    fs::create_dir_all(&output)?;
    if !args.skip_build {
        config.build_managed(
            &[
                "tests/managed/BasicFixture",
                "tests/managed/RuntimeFixture",
                "tests/managed/EntryExitFixture",
                "examples/entry-exit-profiler/managed/StartupHook",
                "tests/managed/AssemblyLoaderFixture",
                "examples/assembly-loader-profiler/managed/Helper",
            ]
            .map(String::from),
        )?;
    }
    let workspace: toml::Value = toml::from_str(&fs::read_to_string(root.join("Cargo.toml"))?)?;
    let package = &workspace["workspace"]["package"];
    let version = package["version"]
        .as_str()
        .ok_or("missing workspace version")?;
    let mut cargo = p::command("cargo", root);
    cargo
        .args([
            "package",
            "--no-verify",
            "--offline",
            "--allow-dirty",
            "--target-dir",
        ])
        .arg(&config.target);
    for name in PACKAGES {
        cargo.args(["-p", name]);
    }
    p::checked(&mut cargo, &output.join("package.log"), 600)?;
    let scratch = p::Scratch::new(&std::env::temp_dir())?;
    let isolated = scratch.path();
    fs::copy(
        root.join("rust-toolchain.toml"),
        isolated.join("rust-toolchain.toml"),
    )?;
    let mut inventory = serde_json::Map::new();
    for name in PACKAGES {
        let filename = format!("{name}-{version}.crate");
        let archive = output.join(&filename);
        fs::copy(config.target.join("package").join(&filename), &archive)?;
        let list = output.join(format!("{name}-contents.json"));
        extract(&archive, isolated, &list)?;
        inventory.insert(
            (*name).into(),
            serde_json::from_slice::<Value>(&fs::read(list)?)?,
        );
    }
    let consumer = isolated.join("consumer");
    fs::create_dir_all(consumer.join("src"))?;
    let mut manifest = format!(
        "[package]\nname=\"external-consumer\"\nversion=\"0.0.0\"\nedition={}\nrust-version={}\n[workspace]\n[lib]\ncrate-type=[\"cdylib\"]\n[dependencies]\nclr-profiler=\"{version}\"\n[patch.crates-io]\n",
        package["edition"], package["rust-version"]
    );
    for name in PACKAGES {
        manifest += &format!("{name}={{path=\"../{name}-{version}\"}}\n");
    }
    manifest += "[profile.release]\npanic=\"unwind\"\n[lints.rust]\nlinker_messages=\"deny\"\n";
    fs::write(consumer.join("Cargo.toml"), manifest)?;
    fs::copy(root.join("examples/build.rs"), consumer.join("build.rs"))?;
    let target = isolated.join("target");
    let mut runs = Vec::new();
    for name in [
        "minimal-profiler",
        "module-profiler",
        "entry-exit-profiler",
        "assembly-loader-profiler",
    ] {
        // Write fresh contents: CopyFile on Windows preserves source timestamps,
        // which can make Cargo consider a previously-built consumer up to date.
        fs::write(
            consumer.join("src/lib.rs"),
            fs::read(root.join(format!("examples/{name}/src/lib.rs")))?,
        )?;
        p::checked(
            p::command("cargo", &consumer)
                .args(["build", "--release", "--offline", "--target-dir"])
                .arg(&target),
            &output.join(format!("{name}-build.log")),
            600,
        )?;
        let library = clr::library(&target, "external-consumer");
        if cfg!(windows) {
            native::check_exports(root, std::slice::from_ref(&library))?;
        }
        // Reuse the CLR oracle with the archive-built library. No source-workspace
        // SDK is reachable through the consumer's dependency graph.
        config.out = output.clone();
        if name == "module-profiler" {
            let log = output.join("assembly-metadata-consumer.log");
            let result = p::checked(
                config
                    .child(name, &library)?
                    .env_remove("CLR_MODULE_PROFILER_DETAILS"),
                &log,
                40,
            )?;
            clr::require(&result, &["SDK_SHUTDOWN".into()])?;
            config.oracle(name, &log, "summary")?;
        } else {
            let markers = if name == "minimal-profiler" {
                vec![
                    "SDK_INITIALIZED".into(),
                    "SDK_SHUTDOWN".into(),
                    "BASIC_RESULT=41".into(),
                ]
            } else {
                vec!["SDK_INITIALIZED".into(), "SDK_SHUTDOWN".into()]
            };
            config.validate(name, &library, &markers, false)?;
        }
        runs.push(json!({"example": name, "exit": 0}));
    }
    for name in PACKAGES {
        let mut cmd = p::command("cargo", isolated);
        cmd.args(["test", "--offline", "--target-dir"])
            .arg(&target)
            .arg("--manifest-path")
            .arg(isolated.join(format!("{name}-{version}/Cargo.toml")));
        for dependency in ["clr-profiler-sys", "clr-profiler-il"] {
            cmd.arg("--config").arg(format!(
                "patch.crates-io.{dependency}.path={:?}",
                isolated
                    .join(format!("{dependency}-{version}"))
                    .to_string_lossy()
                    .replace('\\', "/")
            ));
        }
        p::checked(&mut cmd, &output.join(format!("{name}-tests.log")), 600)?;
    }
    let compiler = p::checked(
        p::command("cargo", root).arg("--version"),
        &output.join("cargo-version.log"),
        30,
    )?;
    fs::write(
        output.join("verification.json"),
        serde_json::to_vec_pretty(
            &json!({"cargo": compiler.trim(), "packaged_files": inventory, "runtime": config.version, "consumers": runs}),
        )?,
    )?;
    // This target was created under the exclusively-owned temporary workspace.
    let resolved = fs::canonicalize(&target)?;
    if !resolved.starts_with(fs::canonicalize(isolated)?) {
        return Err("consumer target escaped temporary workspace".into());
    }
    p::checked(
        p::command("cargo", &consumer)
            .arg("clean")
            .arg("--target-dir")
            .arg(&resolved),
        &output.join("clean.log"),
        120,
    )?;
    println!("Packaged archives built, tested and loaded from an independent consumer repository");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tar::{EntryType, Header};

    struct Entry {
        name: &'static str,
        kind: EntryType,
        data: &'static [u8],
        link: Option<&'static str>,
    }

    fn file(name: &'static str) -> Entry {
        Entry {
            name,
            kind: EntryType::Regular,
            data: b"contents\n",
            link: None,
        }
    }

    fn special(name: &'static str, kind: EntryType, link: Option<&'static str>) -> Entry {
        Entry {
            name,
            kind,
            data: b"",
            link,
        }
    }

    /// Write raw header names so unsafe paths reach the reader unchanged.
    fn write_archive(path: &Path, entries: &[Entry]) {
        let encoder = flate2::write::GzEncoder::new(
            fs::File::create(path).unwrap(),
            flate2::Compression::default(),
        );
        let mut builder = tar::Builder::new(encoder);
        for entry in entries {
            let mut header = Header::new_gnu();
            let slot = &mut header.as_old_mut().name;
            slot.fill(0);
            slot[..entry.name.len()].copy_from_slice(entry.name.as_bytes());
            header.set_entry_type(entry.kind);
            header.set_mode(0o644);
            header.set_size(entry.data.len() as u64);
            if let Some(link) = entry.link {
                let slot = &mut header.as_old_mut().linkname;
                slot.fill(0);
                slot[..link.len()].copy_from_slice(link.as_bytes());
            }
            header.set_cksum();
            builder.append(&header, entry.data).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
    }

    fn licensed(extra: Entry) -> Vec<Entry> {
        vec![
            file("demo-0.1.0/LICENSE"),
            file("demo-0.1.0/NOTICE"),
            file("demo-0.1.0/LICENSE-DOTNET-MIT"),
            file("demo-0.1.0/src/lib.rs"),
            extra,
        ]
    }

    #[test]
    fn extraction_writes_inventory_and_contents() {
        let scratch = p::Scratch::new(&std::env::temp_dir()).unwrap();
        let archive = scratch.path().join("demo-0.1.0.crate");
        let destination = scratch.path().join("out");
        let inventory = scratch.path().join("contents.json");
        write_archive(
            &archive,
            &licensed(special("demo-0.1.0/tests/", EntryType::Directory, None)),
        );
        fs::create_dir(&destination).unwrap();
        extract(&archive, &destination, &inventory).unwrap();
        assert_eq!(
            fs::read_to_string(&inventory).unwrap(),
            "[\n  \"demo-0.1.0/LICENSE\",\n  \"demo-0.1.0/NOTICE\",\n  \"demo-0.1.0/LICENSE-DOTNET-MIT\",\n  \"demo-0.1.0/src/lib.rs\",\n  \"demo-0.1.0/tests\"\n]\n"
        );
        assert_eq!(
            fs::read(destination.join("demo-0.1.0/src/lib.rs")).unwrap(),
            b"contents\n"
        );
        assert!(destination.join("demo-0.1.0/tests").is_dir());
        // Re-extraction never overwrites files that already exist.
        let error = extract(&archive, &destination, &inventory)
            .unwrap_err()
            .to_string();
        assert!(error.contains("cannot extract"), "{error}");
    }

    #[test]
    fn malicious_archives_are_rejected_before_writing() {
        let scratch = p::Scratch::new(&std::env::temp_dir()).unwrap();
        let archive = scratch.path().join("demo-0.1.0.crate");
        let destination = scratch.path().join("out");
        let inventory = scratch.path().join("contents.json");
        fs::create_dir(&destination).unwrap();
        let cases = [
            (file("demo-0.1.0/../escape.txt"), "unsafe entry path"),
            (file("/tmp/absolute.txt"), "unsafe entry path"),
            (file("C:/absolute.txt"), "unsafe entry path"),
            (file("demo-0.1.0\\..\\escape.txt"), "unsafe entry path"),
            (file("demo-0.1.0/./src/lib.rs"), "unsafe entry path"),
            (file("other-0.1.0/src/lib.rs"), "outside demo-0.1.0/"),
            (file("demo-0.1.0"), "outside demo-0.1.0/"),
            (
                file("demo-0.1.0/target/release/demo.rlib"),
                "unexpected packaged target/ content",
            ),
            (
                file("demo-0.1.0/tests/Artifacts/report.json"),
                "unexpected packaged Artifacts/ content",
            ),
            (
                special("demo-0.1.0/artifacts/", EntryType::Directory, None),
                "unexpected packaged artifacts/ content",
            ),
            (
                file("demo-0.1.0/tests/.git/config"),
                "unexpected packaged .git/ content",
            ),
            (
                file("demo-0.1.0/tests/upstream/Cargo.toml"),
                "unexpected nested package root",
            ),
            (
                special(
                    "demo-0.1.0/src/link",
                    EntryType::Symlink,
                    Some("../../escape"),
                ),
                "refusing Symlink entry",
            ),
            (
                special(
                    "demo-0.1.0/src/hard",
                    EntryType::Link,
                    Some("demo-0.1.0/LICENSE"),
                ),
                "refusing Link entry",
            ),
            (
                special("demo-0.1.0/device", EntryType::Char, None),
                "refusing Char entry",
            ),
            (
                special("demo-0.1.0/fifo", EntryType::Fifo, None),
                "refusing Fifo entry",
            ),
            (file("demo-0.1.0/src/lib.rs"), "duplicate entry"),
        ];
        for (entry, expected) in cases {
            let name = entry.name;
            write_archive(&archive, &licensed(entry));
            let error = extract(&archive, &destination, &inventory)
                .unwrap_err()
                .to_string();
            assert!(error.contains(expected), "{name}: {error}");
            assert!(
                fs::read_dir(&destination).unwrap().next().is_none(),
                "{name} wrote output"
            );
            assert!(!inventory.exists() && !scratch.path().join("escape.txt").exists());
        }
        write_archive(
            &archive,
            &[
                file("demo-0.1.0/LICENSE"),
                file("demo-0.1.0/LICENSE-DOTNET-MIT"),
            ],
        );
        let error = extract(&archive, &destination, &inventory)
            .unwrap_err()
            .to_string();
        assert!(error.contains("missing NOTICE"), "{error}");
        let renamed = scratch.path().join("demo-0.1.0.tar.gz");
        fs::rename(&archive, &renamed).unwrap();
        assert!(
            extract(&renamed, &destination, &inventory)
                .unwrap_err()
                .to_string()
                .contains("not a .crate archive")
        );
    }
}
