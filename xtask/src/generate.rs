// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Generate in an isolated staging tree; checks never overwrite source output.
use crate::{Result, process as p};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) fn bindings(root: &Path, check: bool) -> Result<()> {
    let scratch = p::Scratch::new(&root.join("artifacts/xtask"))?;
    let stage = scratch.path();
    for directory in [
        "crates/clr-profiler-sys/bindings",
        "crates/clr-profiler-sys/src",
        "crates/clr-profiler-sys/tests",
        "crates/clr-profiler/src",
        "tests/abi",
    ] {
        p::copy_tree(&root.join(directory), &stage.join(directory))?;
    }
    crate::bindings::generate(stage)?;
    let mut outputs: Vec<PathBuf> = [
        "crates/clr-profiler/src/raw_callbacks.rs",
        "crates/clr-profiler/src/dispatch/generated.rs",
        "crates/clr-profiler-sys/tests/profiling_abi.rs",
        "crates/clr-profiler-sys/tests/metadata_abi.rs",
        "crates/clr-profiler-sys/tests/structures_abi.rs",
        "tests/abi/probe.cpp",
        "tests/abi/metadata-probe.cpp",
        "tests/abi/structure-probe.cpp",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();
    for entry in fs::read_dir(stage.join("crates/clr-profiler-sys/bindings"))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(name) = name.strip_suffix(".in") {
            outputs.push(PathBuf::from("crates/clr-profiler-sys/src/interfaces").join(name));
            outputs.push(PathBuf::from("crates/clr-profiler-sys/bindings").join(entry.file_name()));
        }
    }
    for relative in &outputs {
        if relative.extension().is_some_and(|s| s == "rs") {
            let bytes = crate::format_source(root, fs::read_to_string(stage.join(relative))?)
                .map_err(|e| format!("{}: {e}", relative.display()))?;
            fs::write(stage.join(relative), bytes)?;
        }
    }
    // Validate the formatted stage so a defective generator fails generation.
    crate::bindings::validate(stage)?;
    let mut changed = Vec::new();
    for relative in &outputs {
        let generated = fs::read(stage.join(relative))?;
        // Text files can be checked out with CRLF on Windows; compare content.
        let current = fs::read(root.join(relative)).unwrap_or_default();
        if normalize(&current) != normalize(&generated) {
            changed.push(relative);
        }
    }
    if check && !changed.is_empty() {
        return Err(format!(
            "generated bindings are stale (source files were not modified):\n{}",
            changed
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join("\n")
        )
        .into());
    }
    for relative in changed {
        fs::copy(stage.join(relative), root.join(relative))?;
        println!("generated: {}", relative.display());
    }
    println!("Binding declarations, native ABI fixtures and documentation verified");
    Ok(())
}

fn normalize(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

pub(crate) fn constants(root: &Path, idl: Option<&Path>) -> Result<()> {
    let idl = match idl {
        Some(idl) => std::path::absolute(idl)?,
        None => root.join("tests/abi/vendor/corprof.idl"),
    };
    let report = root.join("artifacts/abi/constants.json");
    fs::create_dir_all(report.parent().ok_or("report needs a parent")?)?;
    let audit = match crate::bindings::constants::audit(root, &idl) {
        Ok(audit) => audit,
        Err(error) => {
            // Never leave an earlier run's report looking current.
            let _ = fs::remove_file(&report);
            return Err(error);
        }
    };
    fs::write(&report, &audit.report)?;
    print!("{}", audit.report);
    if audit.differences {
        return Err("constants audit found differences; see artifacts/abi/constants.json".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_checks_leave_the_source_tree_untouched() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let scratch = p::Scratch::new(&std::env::temp_dir()).unwrap();
        let isolated = scratch.path();
        for directory in [
            "crates/clr-profiler-sys/bindings",
            "crates/clr-profiler-sys/src",
            "crates/clr-profiler-sys/tests",
            "crates/clr-profiler/src",
            "tests/abi",
        ] {
            p::copy_tree(&root.join(directory), &isolated.join(directory)).unwrap();
        }
        for file in ["rustfmt.toml", "rust-toolchain.toml"] {
            fs::copy(root.join(file), isolated.join(file)).unwrap();
        }
        let stale = isolated.join("crates/clr-profiler/src/raw_callbacks.rs");
        fs::write(&stale, "// stale, must survive --check\n").unwrap();
        let missing = isolated.join("tests/abi/probe.cpp");
        fs::remove_file(&missing).unwrap();
        let error = bindings(isolated, true).unwrap_err().to_string();
        assert!(error.contains("stale"), "{error}");
        assert_eq!(
            fs::read_to_string(&stale).unwrap(),
            "// stale, must survive --check\n"
        );
        assert!(!missing.exists());
        bindings(isolated, false).unwrap();
        bindings(isolated, true).unwrap();
        assert!(missing.is_file());
        assert!(fs::read_to_string(stale).unwrap().contains("pub trait"));
    }

    #[test]
    fn defective_inputs_fail_before_any_comparison() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let scratch = p::Scratch::new(&std::env::temp_dir()).unwrap();
        let isolated = scratch.path();
        for directory in [
            "crates/clr-profiler-sys/bindings",
            "crates/clr-profiler-sys/src",
            "crates/clr-profiler-sys/tests",
            "crates/clr-profiler/src",
            "tests/abi",
        ] {
            p::copy_tree(&root.join(directory), &isolated.join(directory)).unwrap();
        }
        for file in ["rustfmt.toml", "rust-toolchain.toml"] {
            fs::copy(root.join(file), isolated.join(file)).unwrap();
        }
        let input = isolated.join("crates/clr-profiler-sys/bindings/icor_profiler_info.rs.in");
        let original = fs::read_to_string(&input).unwrap();
        let interfaces = isolated.join("crates/clr-profiler-sys/src/interfaces");
        let before = fs::read_to_string(interfaces.join("icor_profiler_info.rs")).unwrap();
        // A renamed parameter breaks IDL spelling; a missing section marker
        // breaks profiling refresh. Neither may reach the source tree.
        fs::write(
            &input,
            original.replacen("classId: ClassID", "class: ClassID", 1),
        )
        .unwrap();
        let error = bindings(isolated, false).unwrap_err().to_string();
        assert!(error.contains("mismatch"), "{error}");
        fs::write(
            &input,
            original.replace("    // END GENERATED PROFILING INTERFACES", ""),
        )
        .unwrap();
        let error = bindings(isolated, false).unwrap_err().to_string();
        assert!(error.contains("Expected one generated section"), "{error}");
        assert_eq!(
            fs::read_to_string(interfaces.join("icor_profiler_info.rs")).unwrap(),
            before
        );
    }
}
