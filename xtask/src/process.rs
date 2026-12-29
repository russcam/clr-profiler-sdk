// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Process execution, reports and exclusively owned scratch directories.
use crate::{Result, attach, support};
use std::{
    ffi::OsStr,
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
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
    let status = wait(&mut child, &description, log, seconds)?;
    let output = String::from_utf8_lossy(&fs::read(log)?).replace("\r\n", "\n");
    Ok((status, output))
}

/// Wait for `child` for at most `seconds`, and end it with its descendants after that.
fn wait(child: &mut Child, description: &str, log: &Path, seconds: u64) -> Result<ExitStatus> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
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
    }
}

/// Run a fixture that waits for a profiler: when it says that it is ready, ask its
/// runtime to attach `request`, if there is one, and let it go on.
///
/// The log holds what the fixture and the profiler print, and the answer of the
/// runtime, which is also returned. A fixture that is never ready has no answer.
pub(crate) fn run_attached(
    cmd: &mut Command,
    log: &Path,
    seconds: u64,
    request: Option<attach::Request>,
) -> Result<(ExitStatus, String, Option<u32>)> {
    fs::create_dir_all(log.parent().ok_or("log needs a parent")?)?;
    let file = File::create(log)?;
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(file.try_clone()?);
    own_process_group(cmd);
    let description = format!(
        "{:?} {:?}",
        cmd.get_program(),
        cmd.get_args().collect::<Vec<_>>()
    );
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("cannot start {description}: {e}"))?;
    let driver = attach::drive(&mut child, request, file)?;
    // Ending the child closes its output, which ends the driver.
    let status = wait(&mut child, &description, log, seconds);
    let answer = driver
        .join()
        .map_err(|_| "the attach driver panicked")?
        .map_err(|error| format!("cannot attach to {description}: {error}"));
    let (status, answer) = (status?, answer?);
    let output = String::from_utf8_lossy(&fs::read(log)?).replace("\r\n", "\n");
    Ok((status, output, answer))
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
            // A fixture that waits to be let go, as the fixture of the attach example
            // does. No runtime is in this process, so no request can be answered.
            Ok("ready") => {
                println!("before");
                println!("{}{}", attach::READY, std::process::id());
                let mut line = String::new();
                let read = std::io::stdin().read_line(&mut line).unwrap();
                println!("released={} line={}", read != 0, line.trim());
                std::process::exit(if read == 0 { 3 } else { 0 });
            }
            _ => {}
        }
    }

    #[test]
    fn a_waiting_fixture_is_let_go_only_when_its_request_was_made() {
        let scratch = Scratch::new(&std::env::temp_dir()).unwrap();
        let log = scratch.path().join("attach.log");
        // Without a request the fixture is let go as soon as it is ready.
        let (status, output, answer) = run_attached(&mut child("ready"), &log, 10, None).unwrap();
        assert_eq!(status.code(), Some(0), "{output}");
        assert_eq!(answer, None);
        let ready = output.find(attach::READY).unwrap();
        assert!(output.find("before").unwrap() < ready, "{output}");
        assert!(
            output.find("released=true line=go").unwrap() > ready,
            "{output}"
        );
        assert!(!output.contains(attach::RESPONSE), "{output}");

        // A request that cannot be made is an error, and the fixture is not let go:
        // it sees the end of its input instead.
        let request = attach::Request {
            clsid: "not a class id".into(),
            library: "profiler.dll".into(),
            data: attach::CLIENT_DATA.to_vec(),
            timeout: Duration::from_secs(1),
        };
        let error = run_attached(&mut child("ready"), &log, 10, Some(request)).unwrap_err();
        assert!(error.to_string().contains("is not a class id"), "{error}");
        let output = fs::read_to_string(&log).unwrap();
        assert!(output.contains("released=false"), "{output}");

        // A fixture that never gets ready has no answer, and one that never ends is
        // ended with its driver.
        let (status, _, answer) = run_attached(&mut child("output"), &log, 10, None).unwrap();
        assert_eq!((status.code(), answer), (Some(7), None));
        let started = Instant::now();
        let error = run_attached(&mut child("sleep"), &log, 1, None).unwrap_err();
        assert!(error.to_string().contains("timed out"));
        assert!(started.elapsed() < Duration::from_secs(10));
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
