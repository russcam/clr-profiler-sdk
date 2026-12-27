// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Randomized, process-isolated CLR profiler overhead measurements.
//!
//! Every observation is a fresh `dotnet` process with profiler settings only in
//! that child's environment; control runs have none. Raw observations are kept.
use crate::{
    Result,
    cli::{BenchArgs, Workload},
    clr, native, process as p, support,
};
use regex::Regex;
use serde_json::{Map, Number, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const SEED: u64 = 335;
const WARMUPS: usize = 3;
const TIMEOUT: Duration = Duration::from_secs(40);
const RESAMPLES: usize = 2000;
const METRICS: [&str; 5] = [
    "process_seconds",
    "wall_ms",
    "cpu_ms",
    "allocated_bytes",
    "peak_working_set",
];

struct Case {
    name: &'static str,
    library: Option<PathBuf>,
    jit: bool,
}

pub(crate) fn run(root: &Path, args: &BenchArgs) -> Result<()> {
    if args.native && !cfg!(all(windows, target_arch = "x86_64")) {
        return Err("--native builds the MSVC C++ comparator and requires Windows x64".into());
    }
    let workloads = workloads(&args.workloads);
    let logs = root.join("artifacts/benchmarks/logs");
    let target = p::target(root, args.runtime.target_dir.as_deref())?;
    let installed = p::checked(
        p::command(&args.dotnet, root).arg("--list-runtimes"),
        &logs.join("runtimes.log"),
        30,
    )?;
    let runtime = support::select_runtime(&installed, &args.runtime.runtime)?;
    let sdk = clr::library(&target, "benchmark-profiler");
    let fixture =
        root.join("tests/managed/BenchmarkFixture/bin/Release/net10.0/BenchmarkFixture.dll");
    let comparator = if args.skip_build {
        args.native
            .then(|| native::comparator_dir(root).join("native_profiler.dll"))
    } else {
        p::checked(
            p::command("cargo", root)
                .args(["build", "--release", "--locked", "-p", "benchmark-profiler"])
                .arg("--target-dir")
                .arg(&target),
            &logs.join("build-profiler.log"),
            600,
        )?;
        p::checked(
            p::command(&args.dotnet, root).args([
                "build",
                "tests/managed/BenchmarkFixture",
                "-c",
                "Release",
                "--nologo",
            ]),
            &logs.join("build-fixture.log"),
            600,
        )?;
        args.native
            .then(|| native::build_comparator(root))
            .transpose()?
    };
    for path in [&sdk, &fixture].into_iter().chain(comparator.as_ref()) {
        if !path.is_file() {
            return Err(format!("missing {}; run without --skip-build", path.display()).into());
        }
    }
    let cases = cases(&sdk, comparator.as_deref());
    let output = match &args.output {
        Some(path) => std::path::absolute(path)?,
        None => root.join(format!(
            "artifacts/benchmarks/{}-{}.json",
            std::env::consts::OS,
            std::env::consts::ARCH
        )),
    };
    // Record provenance first: nothing else should run while measuring.
    let environment = environment(root, &runtime, &cases, comparator.is_some(), args)?;
    let bench = Bench {
        root,
        dotnet: &args.dotnet,
        runtime: &runtime,
        fixture: &fixture,
        callbacks: Regex::new(r"BENCH_SHUTDOWN jit=(\d+)")?,
    };
    for workload in &workloads {
        for case in &cases {
            for _ in 0..WARMUPS {
                bench.observe(case, *workload)?;
            }
        }
    }
    let mut jobs = Vec::new();
    for _ in 0..args.repetitions {
        for workload in &workloads {
            jobs.extend((0..cases.len()).map(|case| (case, *workload)));
        }
    }
    let mut rng = Rng::new(SEED);
    rng.shuffle(&mut jobs);
    println!(
        "Measuring {} interleaved observations (cases: {}, workloads: {}, repetitions: {})",
        jobs.len(),
        cases.len(),
        workloads.len(),
        args.repetitions
    );
    let mut observations = Vec::with_capacity(jobs.len());
    for (index, (case, workload)) in jobs.iter().enumerate() {
        observations.push(bench.observe(&cases[*case], *workload)?);
        if (index + 1) % 100 == 0 {
            println!("{}/{} observations", index + 1, jobs.len());
        }
    }
    let summary = summary(&workloads, &cases, &observations, &mut rng)?;
    let count = observations.len();
    let report =
        json!({"environment": environment, "summary": summary, "observations": observations});
    fs::create_dir_all(output.parent().ok_or("report path has no parent")?)?;
    fs::write(&output, serde_json::to_string_pretty(&report)? + "\n")?;
    println!("Wrote {count} observations to {}", output.display());
    Ok(())
}

/// Requested workloads in order without repeats; all of them when none are given.
fn workloads(requested: &[Workload]) -> Vec<Workload> {
    let requested = if requested.is_empty() {
        &Workload::ALL[..]
    } else {
        requested
    };
    let mut workloads = Vec::new();
    for workload in requested {
        if !workloads.contains(workload) {
            workloads.push(*workload);
        }
    }
    workloads
}

fn cases(sdk: &Path, comparator: Option<&Path>) -> Vec<Case> {
    let case = |name, library: Option<&Path>, jit| Case {
        name,
        library: library.map(Path::to_path_buf),
        jit,
    };
    let mut cases = vec![
        case("control", None, false),
        case("sdk-noop", Some(sdk), false),
        case("sdk-jit", Some(sdk), true),
    ];
    if let Some(native) = comparator {
        cases.push(case("native-noop", Some(native), false));
        cases.push(case("native-jit", Some(native), true));
    }
    cases
}

/// Per workload and case statistics for every metric, in report order.
fn summary(
    workloads: &[Workload],
    cases: &[Case],
    observations: &[Map<String, Value>],
    rng: &mut Rng,
) -> Result<Map<String, Value>> {
    let mut summary = Map::new();
    for workload in workloads {
        let mut by_case = Map::new();
        for case in cases {
            let records: Vec<_> = observations
                .iter()
                .filter(|r| {
                    r.get("case").and_then(Value::as_str) == Some(case.name)
                        && r.get("workload").and_then(Value::as_str) == Some(workload.name())
                })
                .collect();
            let mut metrics = Map::new();
            for key in METRICS {
                let values: Vec<Number> = records
                    .iter()
                    .filter_map(|r| r.get(key).and_then(Value::as_number).cloned())
                    .collect();
                metrics.insert(key.into(), summarize(&values, rng)?);
            }
            by_case.insert(case.name.into(), Value::Object(metrics));
        }
        summary.insert(workload.name().into(), Value::Object(by_case));
    }
    Ok(summary)
}
fn environment(
    root: &Path,
    runtime: &str,
    cases: &[Case],
    native: bool,
    args: &BenchArgs,
) -> Result<Value> {
    let rustc = p::checked(
        p::command("rustc", root).arg("--version"),
        &root.join("artifacts/benchmarks/logs/rustc.log"),
        30,
    )?;
    let git = |arguments: &[&str]| {
        let output = p::command("git", root)
            .args(arguments)
            .stdin(Stdio::null())
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let revision = git(&["rev-parse", "HEAD"]);
    let dirty = revision
        .as_ref()
        .and_then(|_| git(&["-c", "core.excludesFile=", "status", "--porcelain"]))
        .map(|status| !status.is_empty());
    if revision.is_none() {
        eprintln!("warning: Git metadata is unavailable; the report records no revision");
    }
    let mut libraries = BTreeMap::new();
    for library in cases.iter().filter_map(|case| case.library.as_ref()) {
        let bytes =
            fs::read(library).map_err(|e| format!("cannot read {}: {e}", library.display()))?;
        let digest: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        // Repository-relative keys use `/` on every host; others stay absolute.
        let name = match library.strip_prefix(root) {
            Ok(relative) => relative
                .iter()
                .map(|part| part.to_string_lossy())
                .collect::<Vec<_>>()
                .join("/"),
            Err(_) => library.display().to_string(),
        };
        libraries.insert(name, json!({"bytes": bytes.len(), "sha256": digest}));
    }
    let mut environment = json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "logical_cpus": thread::available_parallelism().map(usize::from).ok(),
        "rustc": rustc.trim(),
        "runtime": runtime,
        "dotnet": args.dotnet.display().to_string(),
        "revision": revision,
        "dirty": dirty,
        "tiered_compilation": false,
        "ready_to_run": false,
        "seed": SEED,
        "warmups_per_case_workload": WARMUPS,
        "repetitions": args.repetitions,
        "process_timeout_seconds": TIMEOUT.as_secs(),
        "native_comparator": native,
        "libraries": libraries,
        "quantile_method": "nearest-rank",
    });
    let log = native::comparator_dir(root).join("build.log");
    if native && log.is_file() {
        environment["native_build_log"] = fs::read_to_string(log)?.into();
    }
    Ok(environment)
}

struct Bench<'a> {
    root: &'a Path,
    dotnet: &'a Path,
    runtime: &'a str,
    fixture: &'a Path,
    callbacks: Regex,
}
impl Bench<'_> {
    /// Run one fresh process and return its validated observation record.
    fn observe(&self, case: &Case, workload: Workload) -> Result<Map<String, Value>> {
        let mut cmd = p::command(self.dotnet, self.root);
        cmd.arg("--fx-version")
            .arg(self.runtime)
            .arg(self.fixture)
            .arg(workload.name())
            .env("DOTNET_TieredCompilation", "0")
            .env("DOTNET_ReadyToRun", "0")
            .env("SDK_BENCH_JIT", if case.jit { "1" } else { "0" });
        if let Some(library) = &case.library {
            cmd.env("CORECLR_ENABLE_PROFILING", "1")
                .env("CORECLR_PROFILER", clr::CLSID)
                .env("CORECLR_PROFILER_PATH", library);
        }
        let measured = measure(&mut cmd, TIMEOUT)
            .map_err(|e| format!("{} {}: {e}", case.name, workload.name()))?;
        self.record(case, workload, &measured)
    }

    fn record(
        &self,
        case: &Case,
        workload: Workload,
        measured: &Measured,
    ) -> Result<Map<String, Value>> {
        let stdout = measured.stdout.replace("\r\n", "\n");
        let failure = |problem: &str| {
            format!(
                "{} {}: {problem} ({})\n{stdout}{}",
                case.name,
                workload.name(),
                measured.status,
                measured.stderr
            )
        };
        let profiled = case.library.is_some();
        if !measured.status.success() {
            return Err(failure("process failed").into());
        }
        if profiled && !(stdout.contains("BENCH_INITIALIZED") && stdout.contains("BENCH_SHUTDOWN"))
        {
            return Err(failure("profiler did not initialize and shut down").into());
        }
        let metrics = stdout
            .lines()
            .find_map(|line| line.strip_prefix("METRICS="))
            .ok_or_else(|| failure("missing METRICS"))?;
        let mut record: Map<String, Value> = serde_json::from_str(metrics)
            .map_err(|e| failure(&format!("invalid METRICS JSON: {e}")))?;
        if record.get("workload").and_then(Value::as_str) != Some(workload.name()) {
            return Err(failure("METRICS reports another workload").into());
        }
        for key in &METRICS[1..] {
            if !matches!(record.get(*key), Some(Value::Null | Value::Number(_))) {
                return Err(failure(&format!("METRICS {key} is not a number or null")).into());
            }
        }
        let callbacks = match self.callbacks.captures(&stdout) {
            Some(captures) => Some(
                captures[1]
                    .parse::<u64>()
                    .map_err(|e| failure(&format!("invalid JIT callback count: {e}")))?,
            ),
            None => None,
        };
        if profiled && callbacks.is_none_or(|count| (count > 0) != case.jit) {
            return Err(failure("callback count contradicts selected event mask").into());
        }
        record.insert("case".into(), case.name.into());
        record.insert(
            "process_seconds".into(),
            measured.elapsed.as_secs_f64().into(),
        );
        record.insert("jit_callbacks".into(), callbacks.into());
        Ok(record)
    }
}

#[derive(Debug)]
struct Measured {
    status: ExitStatus,
    stdout: String,
    stderr: String,
    elapsed: Duration,
}

/// Time a child from just before spawn until `wait` returns, without polling.
///
/// Threads drain both pipes while a watchdog ends the process tree on timeout.
fn measure(cmd: &mut Command, timeout: Duration) -> Result<Measured> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    p::own_process_group(cmd);
    let program = cmd.get_program().to_owned();
    let started = Instant::now();
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("cannot start {program:?}: {e}"))?;
    let pid = child.id();
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let (finished, done) = mpsc::channel::<()>();
    let watchdog = thread::spawn(move || {
        let expired = matches!(
            done.recv_timeout(timeout),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        if expired {
            p::kill_tree(pid);
        }
        expired
    });
    let status = child.wait();
    let elapsed = started.elapsed();
    let stdout = stdout.join().map_err(|_| "stdout reader panicked")?;
    let stderr = stderr.join().map_err(|_| "stderr reader panicked")?;
    drop(finished);
    if watchdog.join().map_err(|_| "process watchdog panicked")? {
        return Err(format!("{program:?} timed out after {}s", timeout.as_secs()).into());
    }
    Ok(Measured {
        status: status?,
        stdout: String::from_utf8_lossy(&stdout?).into_owned(),
        stderr: String::from_utf8_lossy(&stderr?).into_owned(),
        elapsed,
    })
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> thread::JoinHandle<std::io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut data = Vec::new();
        if let Some(mut pipe) = pipe {
            pipe.read_to_end(&mut data)?;
        }
        Ok(data)
    })
}

fn real(value: &Number) -> f64 {
    value.as_f64().unwrap_or(f64::NAN)
}

fn sorted(values: &[Number]) -> Vec<Number> {
    let mut ordered = values.to_vec();
    ordered.sort_by(|a, b| real(a).total_cmp(&real(b)));
    ordered
}

/// Median keeping the observed number for odd counts, like Python's `statistics`.
fn median(values: &[Number]) -> Result<Number> {
    let ordered = sorted(values);
    let middle = ordered.len() / 2;
    if ordered.len() % 2 == 1 {
        return Ok(ordered[middle].clone());
    }
    let (low, high) = (
        ordered
            .get(middle.wrapping_sub(1))
            .ok_or("median of no values")?,
        &ordered[middle],
    );
    Number::from_f64((real(low) + real(high)) / 2.0).ok_or_else(|| "non-finite median".into())
}

/// n, median, nearest-rank p95/p99, bootstrap median interval and range.
fn summarize(values: &[Number], rng: &mut Rng) -> Result<Value> {
    if values.is_empty() {
        return Ok(Value::Null);
    }
    let ordered = sorted(values);
    let n = ordered.len();
    let rank = |p: f64| ordered[((n as f64 * p).ceil() as usize).clamp(1, n) - 1].clone();
    let mut bootstrap = Vec::with_capacity(RESAMPLES);
    for _ in 0..RESAMPLES {
        let sample: Vec<_> = (0..n).map(|_| values[rng.below(n)].clone()).collect();
        bootstrap.push(median(&sample)?);
    }
    let bootstrap = sorted(&bootstrap);
    Ok(json!({
        "n": n,
        "median": median(values)?,
        "p95": rank(0.95),
        "p99": rank(0.99),
        "median_bootstrap_95_interval": [bootstrap[50], bootstrap[RESAMPLES - 51]],
        "minimum": ordered[0],
        "maximum": ordered[n - 1],
    }))
}

/// xoshiro256** seeded through SplitMix64: deterministic and dependency-free.
struct Rng([u64; 4]);
impl Rng {
    fn new(seed: u64) -> Self {
        let mut state = seed;
        let mut split = || {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        };
        Self([split(), split(), split(), split()])
    }

    fn next_u64(&mut self) -> u64 {
        let s = &mut self.0;
        let result = s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let shifted = s[1] << 17;
        s[2] ^= s[0];
        s[3] ^= s[1];
        s[1] ^= s[2];
        s[0] ^= s[3];
        s[2] ^= shifted;
        s[3] = s[3].rotate_left(45);
        result
    }

    /// Unbiased value in `0..bound` (Lemire's multiply-and-reject method).
    fn below(&mut self, bound: usize) -> usize {
        let bound = bound as u64;
        let threshold = bound.wrapping_neg() % bound;
        loop {
            let product = u128::from(self.next_u64()) * u128::from(bound);
            if product as u64 >= threshold {
                return (product >> 64) as usize;
            }
        }
    }

    /// Fisher-Yates shuffle.
    fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.below(i + 1);
            items.swap(i, j);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(values: &[Value]) -> Vec<Number> {
        values
            .iter()
            .map(|v| v.as_number().unwrap().clone())
            .collect()
    }

    #[test]
    fn generator_matches_reference_vectors_and_stays_in_bounds() {
        // SplitMix64(0) and xoshiro256** from state {1, 2, 3, 4} reference outputs.
        assert_eq!(Rng::new(0).0[0], 0xe220_a839_7b1d_cdaf);
        let mut rng = Rng([1, 2, 3, 4]);
        let first: Vec<_> = (0..4).map(|_| rng.next_u64()).collect();
        assert_eq!(first, [11520, 0, 1_509_978_240, 1_215_971_899_390_074_240]);
        let mut rng = Rng::new(SEED);
        let mut counts = [0usize; 7];
        for _ in 0..70_000 {
            counts[rng.below(7)] += 1;
        }
        assert!(
            counts.iter().all(|c| (9_000..11_000).contains(c)),
            "{counts:?}"
        );
        let mut a: Vec<_> = (0..100).collect();
        let mut b = a.clone();
        Rng::new(SEED).shuffle(&mut a);
        Rng::new(SEED).shuffle(&mut b);
        assert_eq!(a, b, "a fixed seed reproduces the interleaving");
        assert_ne!(a, (0..100).collect::<Vec<_>>());
        a.sort_unstable();
        assert_eq!(a, (0..100).collect::<Vec<_>>(), "shuffles are permutations");
    }

    #[test]
    fn workloads_default_to_all_and_cases_isolate_the_control() {
        assert_eq!(workloads(&[]), Workload::ALL);
        assert_eq!(
            workloads(&[Workload::Gc, Workload::Startup, Workload::Gc]),
            [Workload::Gc, Workload::Startup]
        );
        let shape = |cases: Vec<Case>| {
            cases
                .into_iter()
                .map(|c| (c.name, c.library, c.jit))
                .collect::<Vec<_>>()
        };
        let (sdk, native) = (PathBuf::from("sdk"), PathBuf::from("native"));
        assert_eq!(
            shape(cases(&sdk, Some(&native))),
            [
                ("control", None, false),
                ("sdk-noop", Some(sdk.clone()), false),
                ("sdk-jit", Some(sdk.clone()), true),
                ("native-noop", Some(native.clone()), false),
                ("native-jit", Some(native), true),
            ]
        );
        assert_eq!(shape(cases(&sdk, None)).len(), 3);
    }

    #[test]
    fn summaries_use_nearest_rank_quantiles_and_bootstrap_medians() {
        let mut rng = Rng::new(SEED);
        let values: Vec<Value> = (1..=30).rev().map(Value::from).collect();
        let summary = summarize(&numbers(&values), &mut rng).unwrap();
        assert_eq!(summary["n"], 30);
        assert_eq!(summary["median"], 15.5);
        assert_eq!(summary["p95"], 29, "ordered[ceil(30 * 0.95) - 1]");
        assert_eq!(summary["p99"], 30);
        assert_eq!(
            (summary["minimum"].clone(), summary["maximum"].clone()),
            (1.into(), 30.into())
        );
        let interval = summary["median_bootstrap_95_interval"].as_array().unwrap();
        let (low, high) = (interval[0].as_f64().unwrap(), interval[1].as_f64().unwrap());
        assert!(
            (1.0..=15.5).contains(&low) && (15.5..=30.0).contains(&high),
            "{interval:?}"
        );

        let odd = summarize(&numbers(&[json!(3), json!(1), json!(2)]), &mut rng).unwrap();
        assert_eq!(
            odd["median"].to_string(),
            "2",
            "odd medians keep the observed integer"
        );
        let floats = summarize(&numbers(&[json!(0.25), json!(0.5)]), &mut rng).unwrap();
        assert_eq!(floats["median"], 0.375);
        assert_eq!(floats["p95"], 0.5);
        assert_eq!(summarize(&[], &mut rng).unwrap(), Value::Null);
    }

    fn measured(code: i32, stdout: &str) -> Measured {
        #[cfg(windows)]
        let status = std::os::windows::process::ExitStatusExt::from_raw(code as u32);
        #[cfg(unix)]
        let status = std::os::unix::process::ExitStatusExt::from_raw(code << 8);
        Measured {
            status,
            stdout: stdout.into(),
            stderr: String::new(),
            elapsed: Duration::from_millis(250),
        }
    }

    #[test]
    fn records_validate_metrics_and_callback_counts() {
        let bench = Bench {
            root: Path::new("."),
            dotnet: Path::new("dotnet"),
            runtime: "10.0.0",
            fixture: Path::new("BenchmarkFixture.dll"),
            callbacks: Regex::new(r"BENCH_SHUTDOWN jit=(\d+)").unwrap(),
        };
        let case = |name, library: bool, jit| Case {
            name,
            library: library.then(|| PathBuf::from("profiler")),
            jit,
        };
        let metrics = r#"METRICS={"workload":"methods","wall_ms":3.5,"cpu_ms":0,"allocated_bytes":40,"peak_working_set":123,"sink":-7}"#;
        let profiled = format!("BENCH_INITIALIZED\r\n{metrics}\r\nBENCH_SHUTDOWN jit=12\n");

        let record = bench
            .record(
                &case("sdk-jit", true, true),
                Workload::Methods,
                &measured(0, &profiled),
            )
            .unwrap();
        assert_eq!(record["case"], "sdk-jit");
        assert_eq!(record["process_seconds"], 0.25);
        assert_eq!(record["jit_callbacks"], 12);
        assert_eq!(record["sink"], -7);
        let control = bench
            .record(
                &case("control", false, false),
                Workload::Methods,
                &measured(0, metrics),
            )
            .unwrap();
        assert_eq!(control["jit_callbacks"], Value::Null);

        let reject = |case: Case, workload, code, stdout: &str, needle: &str| {
            let error = bench
                .record(&case, workload, &measured(code, stdout))
                .unwrap_err()
                .to_string();
            assert!(error.contains(needle), "{needle:?} not in {error}");
        };
        reject(
            case("sdk-noop", true, false),
            Workload::Methods,
            0,
            &profiled,
            "callback count contradicts selected event mask",
        );
        reject(
            case("sdk-jit", true, true),
            Workload::Methods,
            0,
            &profiled.replace("jit=12", "jit=0"),
            "contradicts",
        );
        reject(
            case("sdk-jit", true, true),
            Workload::Methods,
            0,
            metrics,
            "profiler did not initialize and shut down",
        );
        reject(
            case("control", false, false),
            Workload::Methods,
            3,
            metrics,
            "process failed",
        );
        reject(
            case("control", false, false),
            Workload::Methods,
            0,
            "no metrics\n",
            "missing METRICS",
        );
        reject(
            case("control", false, false),
            Workload::Startup,
            0,
            metrics,
            "METRICS reports another workload",
        );
        reject(
            case("control", false, false),
            Workload::Methods,
            0,
            &metrics.replace("3.5", "\"slow\""),
            "METRICS wall_ms is not a number or null",
        );
        reject(
            case("control", false, false),
            Workload::Methods,
            0,
            "METRICS={broken",
            "invalid METRICS JSON",
        );
    }

    #[test]
    fn measurement_drains_pipes_and_enforces_timeouts() {
        let result = measure(&mut p::tests::child("output"), Duration::from_secs(20)).unwrap();
        assert_eq!(result.status.code(), Some(7));
        assert_eq!(result.stdout.matches('x').count(), 100_000);
        assert_eq!(result.stderr.matches('y').count(), 100_000);
        assert!(result.elapsed > Duration::ZERO && result.elapsed < Duration::from_secs(20));
        let started = Instant::now();
        let error = measure(&mut p::tests::child("sleep"), Duration::from_secs(1)).unwrap_err();
        assert!(error.to_string().contains("timed out after 1s"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
