// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Process execution, reports and exclusively owned scratch directories.
use crate::{Result, support};
use std::{
    ffi::OsStr,
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

pub(crate) fn command(program: impl AsRef<OsStr>, root: &Path) -> Command {
    support::clean_command(program, root)
}

pub(crate) fn run(cmd: &mut Command, log: &Path, seconds: u64) -> Result<(ExitStatus, String)> {
    fs::create_dir_all(log.parent().ok_or("log needs a parent")?)?;
    let file = File::create(log)?;
    cmd.stdin(Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file);
    own_process_group(cmd);
    let description = format!(
        "{:?} {:?}",
        cmd.get_program(),
        cmd.get_args().collect::<Vec<_>>()
    );
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("cannot start {description}: {e}"))?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() >= Duration::from_secs(seconds) {
            kill_tree(child.id());
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "{description} timed out after {seconds}s; see {}",
                log.display()
            )
            .into());
        }
        thread::sleep(Duration::from_millis(25));
    };
    let output = String::from_utf8_lossy(&fs::read(log)?).replace("\r\n", "\n");
    Ok((status, output))
}

/// Start the child as a process-group leader so `kill_tree` reaches descendants.
pub(crate) fn own_process_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = cmd;
}

/// Forcibly end a child that has not been reaped yet, including its descendants.
///
/// Managed build servers or descendants can retain inherited handles. Never leave
/// a timed-out fixture running unnoticed.
pub(crate) fn kill_tree(pid: u32) {
    #[cfg(windows)]
    let _ = Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .output();
    #[cfg(unix)]
    let _ = Command::new("kill")
        .args(["-KILL", "--", &format!("-{pid}")])
        .output();
}

pub(crate) fn checked(cmd: &mut Command, log: &Path, seconds: u64) -> Result<String> {
    let (status, output) = run(cmd, log, seconds)?;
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

pub(crate) fn target(root: &Path, supplied: Option<&Path>) -> Result<PathBuf> {
    let path = supplied
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from))
        .unwrap_or_else(|| root.join("target"));
    Ok(std::path::absolute(path)?)
}

pub(crate) fn copy_tree(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            return Err(format!("unexpected symlink: {}", entry.path().display()).into());
        }
        if kind.is_dir() {
            copy_tree(&entry.path(), &destination.join(entry.file_name()))?;
        } else {
            fs::copy(entry.path(), destination.join(entry.file_name()))?;
        }
    }
    Ok(())
}

pub(crate) struct Scratch {
    path: PathBuf,
    resolved: PathBuf,
}
impl Scratch {
    pub(crate) fn new(base: &Path) -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        fs::create_dir_all(base)?;
        let base = std::path::absolute(base)?;
        for _ in 0..100 {
            let path = base.join(format!(
                "clr-xtask-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => {
                    let resolved = fs::canonicalize(&path)?;
                    return Ok(Self { path, resolved });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Err("cannot allocate exclusive scratch directory".into())
    }
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        // Only remove the absolute, exclusively-created directory we own. Refuse
        // replacement symlinks/reparse points instead of following them on cleanup.
        if fs::symlink_metadata(&self.path).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
            && fs::canonicalize(&self.path).is_ok_and(|p| p == self.resolved)
            && let Err(e) = fs::remove_dir_all(&self.path)
        {
            eprintln!("scratch cleanup {}: {e}", self.path.display());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const CHILD_MODE: &str = "CLR_XTASK_TEST_CHILD";

    /// Re-run this test binary, selecting only `child_process_helper` in `mode`:
    /// `output` writes 100000 `x` to stdout and `y` to stderr, then exits 7;
    /// `sleep` waits 30 seconds.
    pub(crate) fn child(mode: &str) -> Command {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut cmd = command(std::env::current_exe().unwrap(), root);
        cmd.args([
            "--exact",
            "process::tests::child_process_helper",
            "--nocapture",
            "--quiet",
            "--test-threads=1",
        ])
        .env(CHILD_MODE, mode);
        cmd
    }

    /// Child behavior for the capture test; ordinary test runs return immediately.
    #[test]
    fn child_process_helper() {
        use std::io::Write;
        match std::env::var(CHILD_MODE).as_deref() {
            Ok("output") => {
                let mut stdout = std::io::stdout();
                stdout.write_all(&[b'x'; 100_000]).unwrap();
                stdout.flush().unwrap();
                std::io::stderr().write_all(&[b'y'; 100_000]).unwrap();
                std::process::exit(7);
            }
            Ok("sleep") => thread::sleep(Duration::from_secs(30)),
            _ => {}
        }
    }

    #[test]
    fn capture_handles_large_output_failures_and_timeouts() {
        let scratch = Scratch::new(&std::env::temp_dir()).unwrap();
        let log = scratch.path().join("child.log");
        let (status, output) = run(&mut child("output"), &log, 10).unwrap();
        assert_eq!(status.code(), Some(7), "{output}");
        assert_eq!(output.matches('x').count(), 100000);
        assert_eq!(output.matches('y').count(), 100000);
        let started = Instant::now();
        let error = run(&mut child("sleep"), &log, 1).unwrap_err();
        assert!(error.to_string().contains("timed out"));
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
