# Benchmarks

`cargo xtask bench` measures the end-to-end process overhead of loading a profiler built with the SDK, compared with an unprofiled control and, on Windows, with an equivalent profiler written directly in C++.

Run it from the repository root with other builds and heavy workloads stopped:

```sh
cargo xtask bench --repetitions 30 --runtime 10
```

On Windows x64 with MSVC, add `--native` to build and include the C++ comparator:

```sh
cargo xtask bench --native --output artifacts/benchmarks/windows-x64.json
```

| Option | Default | Meaning |
| --- | --- | --- |
| `--repetitions N` | 30 | Measured processes per case and workload (at least 2) |
| `--runtime VERSION` | 10 | Installed CoreCLR major or exact version |
| `--workload NAME` | all | Repeat to select workloads: `startup`, `methods`, `allocations`, `jit`, `concurrent`, `exceptions`, `gc` |
| `--native` | off | Include the C++ comparator (Windows x64, MSVC) |
| `--output PATH` | `artifacts/benchmarks/<os>-<arch>.json` | Report location |
| `--skip-build` | off | Reuse existing profiler and fixture builds |
| `--target-dir PATH` | workspace target | Native target directory |

The task builds the `benchmark-profiler` example in release mode and the `BenchmarkFixture` managed application.
A [manual workflow](../.github/workflows/benchmarks.yml) runs the benchmark on a hosted Windows runner and uploads the report.
Hosted runners are noisy, so their results are observations, not regression thresholds.

## Method

The comparison has up to five cases:

| Case | Profiler | Events |
| --- | --- | --- |
| `control` | None | |
| `sdk-noop` | SDK | None |
| `sdk-jit` | SDK | JIT compilation, counting `JITCompilationStarted` |
| `native-noop` | C++ | None |
| `native-jit` | C++ | JIT compilation, counting `JITCompilationStarted` |

The C++ comparator is generated from the official `corprof.idl` callback declarations and built with `/O2 /MD`, so both profilers use the dynamic C runtime.
Event masks, managed workloads, the runtime, and tiered compilation and ReadyToRun settings (both disabled) are matched.
The SDK probes more runtime interface versions during initialization than the deliberately minimal C++ profiler; that work is included in startup time rather than attributed to callbacks.

Seven workloads cover startup, 5 million method calls, 200,000 allocations, 500 dynamically compiled methods, eight concurrent workers, 2,000 exceptions and forced garbage collections.
Each case and workload pair gets three discarded warm-up runs, then the measured processes run in a randomized interleaved order with a fixed seed.
Profiler settings are applied to each child process only.
The runner checks that profiled runs initialize and shut down, and that the JIT callback count is zero for no-event cases and non-zero for JIT cases.

Each report keeps every raw observation, the environment (OS, CPU count, compiler and runtime versions, Git revision and whether the tree was dirty), the size and SHA-256 of each measured library, and per-case summaries.
Summaries give the median, nearest-rank p95 and p99, and a 2,000-resample bootstrap 95% interval for the median.
With 30 samples per cell, tail estimates are coarse.

Process wall time includes launch, initialization, the workload, metrics reporting and shutdown.
For workloads other than startup, the fixture also reports the workload's wall time, process CPU time, managed bytes allocated and peak working set.
Managed allocation counts exclude native allocations.

These measurements do not cover per-callback latency, operation-gate contention, native allocation counts, CPU sampling cost or application throughput.

## Reference results

[`results/sdk-windows-x64.json`](results/sdk-windows-x64.json) holds 1,050 observations on Windows 11 x64 (32 logical processors) with CoreCLR 10.0.15, comparing the SDK with the C++ comparator.
It was recorded before the public history of this repository began, so the `revision` it records is not a commit here.

Median process wall time in milliseconds (30 observations per cell):

| Workload | Unprofiled | SDK no events | C++ no events | SDK JIT counter | C++ JIT counter |
| --- | ---: | ---: | ---: | ---: | ---: |
| Startup | 235.732 | 236.443 | 235.324 | 236.492 | 237.222 |
| Method calls | 269.196 | 267.207 | 269.407 | 267.586 | 268.760 |
| Allocations | 273.308 | 273.012 | 270.905 | 273.940 | 272.630 |
| Dynamic JIT | 274.364 | 276.000 | 276.863 | 279.096 | 278.360 |
| Concurrent | 301.698 | 301.454 | 301.224 | 303.532 | 301.639 |
| Exceptions | 285.938 | 287.246 | 285.328 | 288.042 | 290.450 |
| GC | 273.127 | 272.577 | 273.413 | 275.163 | 273.174 |

Every matched SDK and C++ pair has overlapping bootstrap intervals for its median.
For example, the startup no-event intervals are 234.984-239.732 ms (SDK) and 234.711-236.481 ms (C++).
This is descriptive evidence at process-timing resolution, not an equivalence test or proof of zero callback overhead.
Some profiled medians are below the control; that is noise, not evidence that profiling speeds the application up.

The JIT counter does not query metadata in its callback, so it does not exercise the runtime operation gate.
The dynamic JIT workload compiles 500 dynamic methods, but both profilers count ordinary `JITCompilationStarted` callbacks, not dynamic-method callbacks.

The measured Rust library was 122,368 bytes and the C++ library 16,896 bytes, excluding debug symbols and the shared C runtime.
The Rust library includes the SDK lifecycle, panic containment and interface negotiation.

To publish new reference results, run on a quiet, dedicated machine, review the report, and replace the file and table in the same pull request.
