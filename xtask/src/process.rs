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

/// Run a fixture that waits for a profiler: each time that it says that it is
/// ready, ask its runtime to attach the next of `requests`, if one is left, and let
/// it go on; see [`attach::drive`].
///
/// The log holds what the fixture and the profilers print, and the answers of the
/// runtime, which are also returned. A fixture that is never ready has none.
pub(crate) fn run_attached(
    cmd: &mut Command,
    log: &Path,
    seconds: u64,
    requests: Vec<attach::Request>,
) -> Result<(ExitStatus, String, Vec<u32>)> {
    drive(cmd, log, seconds, requests, attach::attach)
}

/// [`run_attached`] with the function that makes a request, which a test replaces.
fn drive(
    cmd: &mut Command,
    log: &Path,
    seconds: u64,
    requests: Vec<attach::Request>,
    attach: impl Fn(u32, &attach::Request) -> std::io::Result<u32> + Send + 'static,
) -> Result<(ExitStatus, String, Vec<u32>)> {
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
    let driver = attach::drive(&mut child, requests, file, attach)?;
    // Ending the child closes its output, which ends the driver.
    let status = wait(&mut child, &description, log, seconds);
    let answer = driver
        .join()
        .map_err(|_| "the attach driver panicked")?
        .map_err(|error| format!("cannot attach to {description}: {error}"));
    let (status, answers) = (status?, answer?);
    let output = String::from_utf8_lossy(&fs::read(log)?).replace("\r\n", "\n");
    Ok((status, output, answers))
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
            // A fixture that is ready twice and waits to be let go each time, as the
            // fixture of the attach example does, with what a profiler that detaches
            // in between prints. No runtime is in this process.
            Ok("rounds") => {
                let told = |round: u32| {
                    let mut line = String::new();
                    if std::io::stdin().read_line(&mut line).unwrap() == 0 {
                        println!("round={round} abandoned");
                        std::process::exit(3);
                    }
                    println!("round={round} told={}", line.trim());
                    line.trim().to_owned()
                };
                println!("before");
                println!("{}{} round=1", attach::READY, std::process::id());
                told(1);
                // The fixture is ready again before the first profiler is gone.
                println!("{}{} round=2", attach::READY, std::process::id());
                println!("{}", attach::RELEASED);
                while told(2) == "unloaded" {
                    println!("{} profiler_libraries=0", attach::UNLOADED);
                }
                std::process::exit(0);
            }
            _ => {}
        }
    }

    fn request(data: &[u8]) -> attach::Request {
        attach::Request {
            clsid: "{B74E3B42-182D-4E43-89C0-37E954B81820}".into(),
            library: "profiler.dll".into(),
            data: data.to_vec(),
            timeout: Duration::from_secs(1),
        }
    }

    /// Where each of `needles` is in `output`, which has them in this order.
    fn in_order(output: &str, needles: &[&str]) {
        let mut from = 0;
        for needle in needles {
            let found = output[from..].find(needle);
            from += found.unwrap_or_else(|| panic!("{needle:?} is not after the rest:\n{output}"));
        }
    }

    #[test]
    fn a_fixture_is_let_go_when_each_request_was_made_and_the_last_profiler_is_gone() {
        use std::sync::{Arc, Mutex};
        let scratch = Scratch::new(&std::env::temp_dir()).unwrap();
        let log = scratch.path().join("attach.log");
        let requests = || vec![request(attach::DETACH_DATA), request(attach::STAY_DATA)];

        // The runtime attaches both. The second request waits until the first
        // profiler has been released and the fixture has seen its library go.
        let asked = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&asked);
        let attached = move |pid: u32, request: &attach::Request| {
            record.lock().unwrap().push((pid, request.data.clone()));
            Ok(0)
        };
        let (status, output, answers) =
            drive(&mut child("rounds"), &log, 10, requests(), attached).unwrap();
        assert_eq!(status.code(), Some(0), "{output}");
        assert_eq!(answers, [0, 0]);
        let ok = format!("{}0x00000000", attach::RESPONSE);
        in_order(
            &output,
            &[
                "before",
                "round=1\n",
                &ok,
                "round=1 told=go",
                "round=2\n",
                attach::RELEASED,
                "round=2 told=unloaded",
                attach::UNLOADED,
                &ok,
                "round=2 told=go",
            ],
        );
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 2);
        assert_eq!(asked[0].0, asked[1].0);
        assert_eq!(asked[0].1, attach::DETACH_DATA);
        assert_eq!(asked[1].1, attach::STAY_DATA);

        // A profiler that the runtime turns away is not waited for.
        let refused = |_: u32, _: &attach::Request| Ok(0x8013_1368);
        let (status, output, answers) =
            drive(&mut child("rounds"), &log, 10, requests(), refused).unwrap();
        assert_eq!(status.code(), Some(0), "{output}");
        assert_eq!(answers, [0x8013_1368, 0x8013_1368]);
        let no = format!("{}0x80131368", attach::RESPONSE);
        in_order(&output, &[&no, "round=1 told=go", &no, "round=2 told=go"]);
        assert!(!output.contains("told=unloaded"), "{output}");

        // Without a request the fixture is let go as soon as it is ready.
        let (status, output, answers) =
            run_attached(&mut child("rounds"), &log, 10, Vec::new()).unwrap();
        assert_eq!(status.code(), Some(0), "{output}");
        assert!(answers.is_empty());
        in_order(&output, &["round=1 told=go", "round=2 told=go"]);
        assert!(!output.contains(attach::RESPONSE), "{output}");
        assert!(!output.contains("told=unloaded"), "{output}");

        // A request that cannot be made is an error, and the fixture is not let go:
        // it sees the end of its input instead.
        let unreadable = attach::Request {
            clsid: "not a class id".into(),
            ..request(attach::STAY_DATA)
        };
        let error = run_attached(&mut child("rounds"), &log, 10, vec![unreadable]).unwrap_err();
        assert!(error.to_string().contains("is not a class id"), "{error}");
        let output = fs::read_to_string(&log).unwrap();
        assert!(output.contains("round=1 abandoned"), "{output}");

        // A fixture that never gets ready has no answer, and one that never ends is
        // ended with its driver.
        let (status, _, answers) =
            run_attached(&mut child("output"), &log, 10, requests()).unwrap();
        assert_eq!(status.code(), Some(7));
        assert!(answers.is_empty());
        let started = Instant::now();
        let error = run_attached(&mut child("sleep"), &log, 1, requests()).unwrap_err();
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
