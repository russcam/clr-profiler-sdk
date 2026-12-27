// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Prepare a release: set the shared SDK version and regenerate the changelog.
use crate::{Result, cli::ReleaseArgs, process as p};
use std::{fs, path::Path};

/// Workspace dependencies whose `version` requirement must track the release.
const SDK_CRATES: &[&str] = &["clr-profiler-sys", "clr-profiler-il", "clr-profiler"];

pub(crate) fn prepare(root: &Path, args: &ReleaseArgs) -> Result<()> {
    let version = args.version.as_str();
    let logs = root.join("artifacts/release");
    // A tagged version is released: preparing it again would rewrite its changelog entry.
    if tagged(root, version, &logs.join("git-tag.log"))? {
        return Err(
            format!("v{version} is already tagged; prepare the next version instead").into(),
        );
    }
    let manifest = root.join("Cargo.toml");
    let current = fs::read_to_string(&manifest)?;
    let updated = bump(&current, version)?;
    // Fail before changing anything when the changelog generator is unavailable.
    p::checked(
        p::command("git-cliff", root).arg("--version"),
        &logs.join("git-cliff-version.log"),
        30,
    )
    .map_err(|error| {
        format!(
            "git-cliff is required; install it with `cargo install git-cliff --locked`\n{error}"
        )
    })?;
    // The version is unchanged for the first release and when a preparation is repeated.
    let bumped = updated != current;
    if bumped {
        fs::write(&manifest, updated)?;
        p::checked(
            p::command("cargo", root).args(["update", "--workspace"]),
            &logs.join("cargo-update.log"),
            300,
        )?;
    }
    p::checked(
        p::command("git-cliff", root)
            .args(["--config", "cliff.toml", "--tag"])
            .arg(format!("v{version}"))
            .args(["--output", "CHANGELOG.md"]),
        &logs.join("git-cliff.log"),
        120,
    )?;
    if bumped {
        println!("Prepared release {version}: updated Cargo.toml, Cargo.lock and CHANGELOG.md.");
    } else {
        println!(
            "Prepared release {version}: the workspace version was already {version}, so only CHANGELOG.md was regenerated."
        );
    }
    println!(
        "Review the changes, open a pull request titled `chore(release): v{version}`, and tag the merged commit `v{version}`."
    );
    Ok(())
}

/// Whether the release tag `v<version>` exists in the repository at `root`.
fn tagged(root: &Path, version: &str, log: &Path) -> Result<bool> {
    let (status, output) = p::run(
        p::command("git", root)
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("refs/tags/v{version}")),
        log,
        30,
    )?;
    // `--verify --quiet` exits with 1, and prints nothing, for a reference that does not exist.
    match status.code() {
        Some(0) => Ok(true),
        Some(1) if output.trim().is_empty() => Ok(false),
        _ => Err(format!("cannot inspect release tags ({status}): {}", output.trim()).into()),
    }
}

/// Set the workspace package version and the SDK crates' dependency requirements.
///
/// Returns the manifest unchanged when it already has `version`.
fn bump(manifest: &str, version: &str) -> Result<String> {
    let mut document: toml_edit::DocumentMut = manifest.parse()?;
    let package = document["workspace"]["package"]
        .as_table_like_mut()
        .ok_or("Cargo.toml has no [workspace.package] table")?;
    let current = package
        .get_mut("version")
        .ok_or("[workspace.package] has no version")?;
    set_string(current, version)?;
    for name in SDK_CRATES {
        let requirement = document["workspace"]["dependencies"][*name]
            .as_table_like_mut()
            .and_then(|dependency| dependency.get_mut("version"))
            .ok_or_else(|| format!("[workspace.dependencies] {name} has no version requirement"))?;
        set_string(requirement, version)?;
    }
    Ok(document.to_string())
}

/// Replace a string value while keeping its surrounding whitespace and comments.
fn set_string(item: &mut toml_edit::Item, text: &str) -> Result<()> {
    let value = item.as_value_mut().ok_or("expected a string value")?;
    let decor = value.decor().clone();
    *value = toml_edit::Value::from(text);
    *value.decor_mut() = decor;
    Ok(())
}

/// Accept `MAJOR.MINOR.PATCH` with an optional pre-release suffix, and an optional `v` prefix.
pub(crate) fn version(value: &str) -> std::result::Result<String, String> {
    let value = value.strip_prefix('v').unwrap_or(value);
    let (core, pre) = match value.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (value, None),
    };
    let numeric = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'))
    };
    let parts: Vec<_> = core.split('.').collect();
    let valid_pre = pre.is_none_or(|pre| {
        pre.split('.').all(|identifier| {
            !identifier.is_empty()
                && identifier
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    });
    if parts.len() == 3 && parts.iter().all(|part| numeric(part)) && valid_pre {
        Ok(value.to_owned())
    } else {
        Err("expected a semantic version such as 0.2.0 or 0.2.0-rc.1".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"[workspace]
members = ["crates/*"]

[workspace.package]
version = "0.1.0" # shared SDK version
edition = "2024"

[workspace.dependencies]
clr-profiler-sys = { version = "0.1.0", path = "crates/clr-profiler-sys" }
clr-profiler-il = { version = "0.1.0", path = "crates/clr-profiler-il" }
clr-profiler = { version = "0.1.0", path = "crates/clr-profiler" }
bitflags = "2.13.2"
"#;

    #[test]
    fn bump_updates_only_sdk_versions_and_preserves_formatting() {
        let updated = bump(MANIFEST, "0.2.0").unwrap();
        assert_eq!(
            updated,
            MANIFEST.replace("version = \"0.1.0\"", "version = \"0.2.0\"")
        );
        assert!(updated.contains("bitflags = \"2.13.2\""));
        assert!(updated.contains("# shared SDK version"));
        // Preparing the version the manifest already has, as for the first release, is a no-op.
        assert_eq!(bump(MANIFEST, "0.1.0").unwrap(), MANIFEST);
        assert!(bump("[workspace]\n", "0.2.0").is_err());
    }

    #[test]
    fn bump_keeps_the_real_workspace_manifest_parseable() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let manifest = fs::read_to_string(root.join("Cargo.toml")).unwrap();
        let updated = bump(&manifest, "99.0.0").unwrap();
        let parsed: toml::Value = toml::from_str(&updated).unwrap();
        assert_eq!(
            parsed["workspace"]["package"]["version"].as_str(),
            Some("99.0.0")
        );
        for name in SDK_CRATES {
            assert_eq!(
                parsed["workspace"]["dependencies"][*name]["version"].as_str(),
                Some("99.0.0")
            );
        }
        let current: toml::Value = toml::from_str(&manifest).unwrap();
        let current = current["workspace"]["package"]["version"].as_str().unwrap();
        assert_eq!(bump(&manifest, current).unwrap(), manifest);
    }

    #[test]
    fn only_existing_release_tags_count_as_tagged() {
        let scratch = p::Scratch::new(&std::env::temp_dir()).unwrap();
        let root = scratch.path();
        let log = root.join("git.log");
        let git = |arguments: &[&str]| {
            p::checked(
                p::command("git", root)
                    .args([
                        "-c",
                        "user.name=Test",
                        "-c",
                        "user.email=test@example.invalid",
                        // Ignore signing preferences in the developer's global configuration.
                        "-c",
                        "commit.gpgsign=false",
                        "-c",
                        "tag.gpgsign=false",
                    ])
                    .args(arguments),
                &log,
                30,
            )
            .unwrap();
        };
        git(&["init", "--quiet"]);
        git(&[
            "commit",
            "--quiet",
            "--allow-empty",
            "--no-verify",
            "-m",
            "chore: initial commit",
        ]);
        assert!(!tagged(root, "0.1.0", &root.join("tag.log")).unwrap());
        git(&["tag", "v0.1.0"]);
        assert!(tagged(root, "0.1.0", &root.join("tag.log")).unwrap());
        assert!(!tagged(root, "0.1.1", &root.join("tag.log")).unwrap());
        // A branch with the tag's name is not a release.
        git(&["branch", "v0.2.0"]);
        assert!(!tagged(root, "0.2.0", &root.join("tag.log")).unwrap());
    }

    #[test]
    fn versions_follow_semver_syntax() {
        for valid in ["0.2.0", "v1.0.0", "1.2.3-rc.1", "10.20.30-alpha-2"] {
            assert!(version(valid).is_ok(), "{valid}");
        }
        assert_eq!(version("v0.2.0").unwrap(), "0.2.0");
        for invalid in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "01.2.3",
            "1.2.x",
            "1.2.3-",
            "1.2.3-rc..1",
        ] {
            assert!(version(invalid).is_err(), "{invalid}");
        }
    }
}
