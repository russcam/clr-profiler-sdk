// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! MSVC discovery shared by native ABI probes, PRIVATE exports and comparator builds.
use crate::{Result, cli::ExportArgs, process as p};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// MSVC toolset that builds and inspects binaries for the architecture this task runs on.
struct Toolset {
    /// Architecture name used in messages.
    name: &'static str,
    /// Visual Studio component that provides the compiler.
    component: &'static str,
    /// Environment script in `VC/Auxiliary/Build`.
    script: &'static str,
    /// Tool directory below `VC/Tools/MSVC/<version>/bin`.
    tools: &'static str,
}
impl Toolset {
    fn host() -> Option<Self> {
        if cfg!(all(windows, target_arch = "x86_64")) {
            Some(Self {
                name: "x64",
                component: "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                script: "vcvars64.bat",
                tools: "Hostx64/x64",
            })
        } else if cfg!(all(windows, target_arch = "aarch64")) {
            Some(Self {
                name: "ARM64",
                component: "Microsoft.VisualStudio.Component.VC.Tools.ARM64",
                script: "vcvarsarm64.bat",
                tools: "Hostarm64/arm64",
            })
        } else {
            None
        }
    }
}

struct Msvc {
    env: BTreeMap<String, String>,
    dumpbin: PathBuf,
}
impl Msvc {
    fn find(root: &Path) -> Result<Self> {
        let toolset = Toolset::host().ok_or(
            "native probes and PRIVATE export validation require Windows x64 or ARM64 with MSVC",
        )?;
        let vswhere = PathBuf::from(
            std::env::var_os("ProgramFiles(x86)").ok_or("ProgramFiles(x86) is missing")?,
        )
        .join("Microsoft Visual Studio/Installer/vswhere.exe");
        let installation = p::checked(
            p::command(vswhere, root).args([
                "-latest",
                "-products",
                "*",
                "-requires",
                toolset.component,
                "-property",
                "installationPath",
            ]),
            &root.join("artifacts/abi/vswhere.log"),
            30,
        )?;
        if installation.trim().is_empty() {
            return Err(format!("MSVC {} tools not found", toolset.name).into());
        }
        let install = Path::new(installation.trim());
        let script = install.join("VC/Auxiliary/Build").join(toolset.script);
        let script = script.to_str().ok_or("MSVC path is not Unicode")?;
        if script.contains(['"', '%', '!', '\r', '\n']) {
            return Err("unsupported shell characters in MSVC installation path".into());
        }
        // Only the trusted installed environment script goes through cmd; all
        // compiler inputs, output paths and filesystem operations use direct APIs.
        // Keep inherited environment values in memory, never in a report/error.
        let mut setup = p::command("cmd.exe", root);
        setup.args(["/d", "/s", "/c"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // cmd parses quotes itself; Rust's normal CRT argument escaping is
            // inappropriate for a /c command string. The script was checked above.
            setup.raw_arg(format!("\"call \"{script}\" >nul && set\""));
        }
        #[cfg(not(windows))]
        setup.arg(format!("call \"{script}\" >nul && set"));
        let environment = setup.output()?;
        if !environment.status.success() {
            return Err("MSVC environment setup failed".into());
        }
        let env = String::from_utf8_lossy(&environment.stdout)
            .lines()
            .filter_map(|s| s.split_once('='))
            .filter(|(k, _)| !k.is_empty())
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        let version = fs::read_to_string(
            install.join("VC/Auxiliary/Build/Microsoft.VCToolsVersion.default.txt"),
        )?;
        Ok(Self {
            env,
            dumpbin: install.join(format!(
                "VC/Tools/MSVC/{}/bin/{}/dumpbin.exe",
                version.trim(),
                toolset.tools
            )),
        })
    }
    fn compiler(&self, root: &Path) -> Command {
        let mut cmd = p::command(self.dumpbin.with_file_name("cl.exe"), root);
        cmd.envs(&self.env)
            .args(["/nologo", "/EHsc"])
            .arg(format!("/I{}", root.join("tests/abi/vendor").display()));
        cmd
    }
}

pub(crate) fn abi(root: &Path) -> Result<()> {
    crate::generate::bindings(root, true)?;
    let msvc = Msvc::find(root)?;
    for probe in ["probe", "metadata-probe", "structure-probe"] {
        let executable = root.join(format!("artifacts/abi/{probe}.exe"));
        p::checked(
            msvc.compiler(root)
                .arg(root.join(format!("tests/abi/{probe}.cpp")))
                .arg(format!("/Fe{}", executable.display()))
                .arg(format!(
                    "/Fo{}",
                    root.join(format!("artifacts/abi/{probe}.obj")).display()
                )),
            &root.join(format!("artifacts/abi/{probe}-build.log")),
            120,
        )?;
        let output = p::checked(
            &mut p::command(&executable, root),
            &root.join(format!("artifacts/abi/{probe}.log")),
            30,
        )?;
        if probe == "structure-probe" {
            let actual: serde_json::Value = serde_json::from_str(&output)?;
            let expected: serde_json::Value =
                serde_json::from_slice(&fs::read(root.join("tests/abi/windows-x64-layout.json"))?)?;
            fs::write(root.join("artifacts/abi/structure-layout.json"), &output)?;
            if actual != expected {
                return Err(
                    "native structure layout differs from tests/abi/windows-x64-layout.json".into(),
                );
            }
        }
        println!("PASS native ABI {probe}");
    }
    Ok(())
}

pub(crate) fn check_exports(root: &Path, libraries: &[PathBuf]) -> Result<()> {
    if libraries.is_empty() {
        return Err("no profiler DLLs found; build the examples first".into());
    }
    let msvc = Msvc::find(root)?;
    for library in libraries {
        let name = library
            .file_name()
            .ok_or("invalid library path")?
            .to_string_lossy();
        let exports = p::checked(
            p::command(&msvc.dumpbin, root)
                .args(["/nologo", "/exports"])
                .arg(library),
            &root.join(format!("artifacts/linker-exports/{name}.exports.txt")),
            30,
        )?;
        for symbol in ["DllGetClassObject", "DllCanUnloadNow"] {
            let pattern = regex::Regex::new(&format!(
                r"(?m)^\s*\d+\s+[0-9A-F]+\s+[0-9A-F]+\s+{symbol}(?:\s+=.*)?\s*$"
            ))?;
            if !pattern.is_match(&exports) {
                return Err(format!("missing named export {symbol}: {}", library.display()).into());
            }
        }
        let mut import = library.as_os_str().to_owned();
        import.push(".lib");
        let imports = p::checked(
            p::command(&msvc.dumpbin, root)
                .args(["/nologo", "/linkermember:1"])
                .arg(import),
            &root.join(format!("artifacts/linker-exports/{name}.imports.txt")),
            30,
        )?;
        if ["DllGetClassObject", "DllCanUnloadNow"]
            .iter()
            .any(|s| imports.contains(s))
        {
            return Err(format!("COM entry points must be PRIVATE: {name}").into());
        }
        println!("PASS named COM exports and PRIVATE import-library entries: {name}");
    }
    Ok(())
}

pub(crate) fn exports(root: &Path, args: &ExportArgs) -> Result<()> {
    let mut libraries: Vec<PathBuf> = args
        .libraries
        .iter()
        .map(std::path::absolute)
        .collect::<std::io::Result<_>>()?;
    if libraries.is_empty() {
        for entry in fs::read_dir(p::target(root, args.target_dir.as_deref())?.join("release"))? {
            let path = entry?.path();
            if path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().ends_with("_profiler.dll"))
            {
                libraries.push(path);
            }
        }
    }
    check_exports(root, &libraries)
}

/// Comparator directory relative to the repository root.
const COMPARATOR_DIR: &str = "artifacts/benchmarks/native";

/// Directory holding the generated comparator source, module definition and build.
pub(crate) fn comparator_dir(root: &Path) -> PathBuf {
    root.join(COMPARATOR_DIR)
}

/// Generate and compile the official-IDL C++ comparator; returns the DLL path.
pub(crate) fn build_comparator(root: &Path) -> Result<PathBuf> {
    let msvc = Msvc::find(root)?;
    let directory = comparator_dir(root);
    fs::create_dir_all(&directory)?;
    let source = directory.join("profiler.cpp");
    let definition = directory.join("profiler.def");
    let library = directory.join("native_profiler.dll");
    let idl = fs::read_to_string(root.join("tests/abi/vendor/corprof.idl"))?;
    fs::write(&source, crate::comparator::generate(&idl)?)?;
    fs::write(&definition, crate::comparator::DEFINITION)?;
    // Benchmark reports embed this build log. The compiler runs in the repository root, so it is
    // given paths relative to that root and the log names no directory of the build machine.
    let relative = Path::new(COMPARATOR_DIR);
    p::checked(
        msvc.compiler(root)
            .args(["/LD", "/O2", "/MD"])
            .arg(relative.join("profiler.cpp"))
            .arg(format!(
                "/Fe{}",
                relative.join("native_profiler.dll").display()
            ))
            .arg(format!(
                "/Fo{}",
                relative.join("native_profiler.obj").display()
            ))
            .arg("/link")
            .arg(format!("/DEF:{}", relative.join("profiler.def").display())),
        &directory.join("build.log"),
        120,
    )?;
    println!("Built independent native benchmark comparator (/O2 /MD)");
    Ok(library)
}
