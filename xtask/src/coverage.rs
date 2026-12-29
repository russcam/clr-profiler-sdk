// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Line and branch coverage of the IL crate tests and the SDK unit tests.
//!
//! The task measures with an explicitly installed cargo-llvm-cov on the nightly
//! toolchain, which branch coverage needs. It reports and never fails on a percentage:
//! thresholds on shared runners are noise, and a number is no substitute for reading
//! which branches are missed.
use crate::{Result, process as p};
use serde_json::Value;
use std::{
    ffi::OsStr,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

/// What to install when the tools are missing. The task never installs software.
const INSTALL: &str = "coverage needs the nightly toolchain with the llvm-tools component, and \
cargo-llvm-cov; install them explicitly:\n  \
rustup toolchain install nightly --profile minimal --component llvm-tools\n  \
cargo install cargo-llvm-cov --locked";

/// The test runs that are measured: a name for the log, and the tests that cargo selects.
const RUNS: [(&str, &[&str]); 2] = [
    ("il", &["-p", "clr-profiler-il"]),
    ("sdk", &["-p", "clr-profiler", "--lib"]),
];

/// The marker that every generated source file carries in its header.
const GENERATED: &str = "// @generated";

pub(crate) fn run(root: &Path) -> Result<()> {
    let reports = root.join("artifacts/coverage");
    let cargo = OsStr::new("cargo");
    require(cargo, root, &reports)?;
    let llvm_cov = || {
        let mut command = p::command(cargo, root);
        command.args(["+nightly", "llvm-cov"]).env(
            "CARGO_LLVM_COV_TARGET_DIR",
            root.join("artifacts/coverage-target"),
        );
        command
    };
    // Counters from an earlier run would be merged into this one.
    p::checked(
        llvm_cov().args(["clean", "--workspace"]),
        &reports.join("clean.log"),
        300,
    )?;
    for (name, tests) in RUNS {
        p::checked(
            llvm_cov()
                .args(["--no-report", "--branch", "--locked"])
                .args(tests),
            &reports.join(format!("test-{name}.log")),
            1800,
        )?;
    }
    // Generated tables and bindings are not written by hand and would swamp the totals.
    let generated = generated(root)?;
    let ignored = ignore_pattern(&generated);
    let report = |format: &[&str], output: &Path, log: &str| {
        p::checked(
            llvm_cov()
                .args(["report", "--branch"])
                .args(format)
                .args(["--ignore-filename-regex", &ignored, "--output-path"])
                .arg(output),
            &reports.join(log),
            300,
        )
    };
    let summary = reports.join("summary.json");
    report(&["--json", "--summary-only"], &summary, "report-json.log")?;
    report(&["--lcov"], &reports.join("lcov.info"), "report-lcov.log")?;
    let rows = rows(&fs::read_to_string(&summary)?, root)?;
    if rows.is_empty() {
        return Err(format!("{} lists no source files", summary.display()).into());
    }
    // llvm-cov drops a pattern it cannot compile without a word, and with it the tool's
    // own exclusions of tests and dependencies. Make that failure loud.
    if let Some(row) = rows
        .iter()
        .find(|row| !row.file.starts_with("crates/") || generated.contains(&row.file))
    {
        return Err(format!(
            "the coverage report includes {}, which the pattern {ignored} should exclude",
            row.file
        )
        .into());
    }
    let rows = totalled(rows);
    fs::write(reports.join("summary.md"), markdown(&rows))?;
    print!("{}", text(&rows));
    println!("Reports are in {}", reports.display());
    Ok(())
}

/// Fail with the install instructions unless `cargo +nightly llvm-cov` runs.
fn require(cargo: &OsStr, root: &Path, reports: &Path) -> Result<()> {
    let mut probe = p::command(cargo, root);
    probe.args(["+nightly", "llvm-cov", "--version"]);
    match p::run(&mut probe, &reports.join("version.log"), 60) {
        Ok((status, _)) if status.success() => Ok(()),
        Ok((status, output)) => {
            Err(format!("cargo +nightly llvm-cov failed ({status}): {output}\n{INSTALL}").into())
        }
        Err(error) => Err(format!("{error}\n{INSTALL}").into()),
    }
}

/// The generated source files of the SDK crates, relative to the workspace root with
/// forward slashes.
fn generated(root: &Path) -> Result<Vec<String>> {
    let mut pending = vec![root.join("crates")];
    let mut found = Vec::new();
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs")
                && is_generated(&fs::read_to_string(&path)?)
            {
                found.push(relative(&path, root));
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Whether `source` has the generated-file marker in its header.
fn is_generated(source: &str) -> bool {
    source
        .lines()
        .take(8)
        .any(|line| line.starts_with(GENERATED))
}

/// `path` relative to `root` when it is inside it, with forward slashes.
fn relative(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// A regular expression that matches exactly the paths in `files`, with either path
/// separator, at the end of a file name.
///
/// llvm-cov compiles it as a POSIX extended expression, which has no `(?:` groups.
fn ignore_pattern(files: &[String]) -> String {
    let alternatives: Vec<String> = files
        .iter()
        .map(|file| regex::escape(file).replace('/', r"[/\\]"))
        .collect();
    format!("({})$", alternatives.join("|"))
}

/// How many lines or branches a file has, and how many of them the tests ran.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counts {
    count: u64,
    covered: u64,
}

impl Counts {
    fn add(self, other: Self) -> Self {
        Self {
            count: self.count + other.count,
            covered: self.covered + other.covered,
        }
    }

    /// The share that was covered, or a dash when there is nothing to cover.
    fn cell(self) -> String {
        if self.count == 0 {
            "-".into()
        } else {
            let percent = self.covered as f64 * 100.0 / self.count as f64;
            format!("{percent:.1}% ({} of {})", self.covered, self.count)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Row {
    file: String,
    lines: Counts,
    branches: Counts,
}

/// The per-file counts in an `llvm-cov export -summary-only` document, in path order.
fn rows(summary: &str, root: &Path) -> Result<Vec<Row>> {
    let document: Value = serde_json::from_str(summary)?;
    let files = document["data"][0]["files"]
        .as_array()
        .ok_or("the coverage summary has no file list")?;
    let mut rows = Vec::with_capacity(files.len());
    for file in files {
        let name = file["filename"]
            .as_str()
            .ok_or("a file in the coverage summary has no name")?;
        let counts = |kind: &str| -> Result<Counts> {
            let field = |field: &str| {
                file["summary"][kind][field]
                    .as_u64()
                    .ok_or_else(|| format!("{name} has no {kind} {field} in the coverage summary"))
            };
            Ok(Counts {
                count: field("count")?,
                covered: field("covered")?,
            })
        };
        rows.push(Row {
            file: relative(&PathBuf::from(name), root),
            lines: counts("lines")?,
            branches: counts("branches")?,
        });
    }
    rows.sort_by(|left, right| left.file.cmp(&right.file));
    Ok(rows)
}

/// `rows` followed by a row that totals them.
fn totalled(mut rows: Vec<Row>) -> Vec<Row> {
    let (lines, branches) = rows.iter().fold(
        (Counts::default(), Counts::default()),
        |(lines, branches), row| (lines.add(row.lines), branches.add(row.branches)),
    );
    rows.push(Row {
        file: "Total".into(),
        lines,
        branches,
    });
    rows
}

/// The table for a terminal, in aligned columns.
fn text(rows: &[Row]) -> String {
    let cells: Vec<[String; 3]> = rows
        .iter()
        .map(|row| [row.file.clone(), row.lines.cell(), row.branches.cell()])
        .collect();
    let headings = ["File", "Lines", "Branches"];
    let width = |column: usize| {
        cells
            .iter()
            .map(|row| row[column].len())
            .chain([headings[column].len()])
            .max()
            .unwrap_or(0)
    };
    let (file, lines) = (width(0), width(1));
    let mut table = String::new();
    // Writing to a String cannot fail.
    let _ = writeln!(
        table,
        "{:<file$}  {:>lines$}  {}",
        headings[0], headings[1], headings[2]
    );
    for row in &cells {
        let _ = writeln!(table, "{:<file$}  {:>lines$}  {}", row[0], row[1], row[2]);
    }
    table
}

/// The table as Markdown, for a job summary.
fn markdown(rows: &[Row]) -> String {
    let mut table = String::from(
        "### Coverage of the IL crate tests and the SDK unit tests\n\n\
         | File | Lines | Branches |\n| --- | ---: | ---: |\n",
    );
    for row in rows {
        // Writing to a String cannot fail.
        let _ = writeln!(
            table,
            "| `{}` | {} | {} |",
            row.file,
            row.lines.cell(),
            row.branches.cell()
        );
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUMMARY: &str = r#"{"data":[{"files":[
        {"filename":"/work/sdk/crates/clr-profiler-il/src/editor.rs","summary":{
            "branches":{"count":120,"covered":90,"notcovered":30,"percent":75.0},
            "lines":{"count":400,"covered":380,"percent":95.0}}},
        {"filename":"/work/sdk/crates/clr-profiler-il/src/decode.rs","summary":{
            "branches":{"count":0,"covered":0,"notcovered":0,"percent":0.0},
            "lines":{"count":10,"covered":10,"percent":100.0}}}],
        "totals":{}}],"type":"llvm.coverage.json.export","version":"2.0.1"}"#;

    #[test]
    fn rows_are_relative_sorted_and_totalled() {
        let rows = totalled(rows(SUMMARY, Path::new("/work/sdk")).unwrap());
        let files: Vec<_> = rows.iter().map(|row| row.file.as_str()).collect();
        assert_eq!(
            files,
            [
                "crates/clr-profiler-il/src/decode.rs",
                "crates/clr-profiler-il/src/editor.rs",
                "Total"
            ]
        );
        assert_eq!(
            rows[2],
            Row {
                file: "Total".into(),
                lines: Counts {
                    count: 410,
                    covered: 390
                },
                branches: Counts {
                    count: 120,
                    covered: 90
                },
            }
        );
        assert_eq!(rows[1].branches.cell(), "75.0% (90 of 120)");
        // A file without branches has nothing to report, which is not zero percent.
        assert_eq!(rows[0].branches.cell(), "-");
    }

    #[test]
    fn tables_list_every_row() {
        let rows = totalled(rows(SUMMARY, Path::new("/work/sdk")).unwrap());
        let text = text(&rows);
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 4);
        assert!(lines[0].starts_with("File "));
        assert!(lines[2].starts_with("crates/clr-profiler-il/src/editor.rs  "));
        assert!(lines[2].ends_with("95.0% (380 of 400)  75.0% (90 of 120)"));
        assert!(lines[3].starts_with("Total "));
        let markdown = markdown(&rows);
        assert!(markdown.contains("| File | Lines | Branches |\n| --- | ---: | ---: |\n"));
        assert!(markdown.contains(
            "| `crates/clr-profiler-il/src/editor.rs` | 95.0% (380 of 400) | 75.0% (90 of 120) |\n"
        ));
        assert!(markdown.ends_with("| `Total` | 95.1% (390 of 410) | 75.0% (90 of 120) |\n"));
    }

    #[test]
    fn malformed_summaries_are_errors() {
        assert!(rows("{}", Path::new("/")).is_err());
        assert!(rows("not json", Path::new("/")).is_err());
        let missing = r#"{"data":[{"files":[{"filename":"a.rs","summary":{"lines":{}}}]}]}"#;
        let error = rows(missing, Path::new("/")).unwrap_err().to_string();
        assert_eq!(error, "a.rs has no lines count in the coverage summary");
        // No files is not an error here; the task reports it with the path of the summary.
        assert!(
            rows(r#"{"data":[{"files":[]}]}"#, Path::new("/"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn generated_files_are_ignored_with_either_separator() {
        assert!(is_generated(
            "// SPDX-License-Identifier: Apache-2.0 AND MIT\n// Copyright\n//\n// @generated by x\n"
        ));
        assert!(!is_generated(
            "// SPDX\n//! Mentions // @generated later.\n"
        ));
        let pattern = ignore_pattern(&[
            "crates/clr-profiler-il/src/cil/opcode.rs".into(),
            "crates/clr-profiler/src/raw_callbacks.rs".into(),
        ]);
        // Nothing that a POSIX extended expression lacks.
        assert!(!pattern.contains("(?"), "{pattern}");
        let pattern = regex::Regex::new(&pattern).unwrap();
        assert!(pattern.is_match("/work/sdk/crates/clr-profiler-il/src/cil/opcode.rs"));
        assert!(pattern.is_match(r"D:\sdk\crates\clr-profiler\src\raw_callbacks.rs"));
        assert!(!pattern.is_match("/work/sdk/crates/clr-profiler-il/src/cil/opcode_rs"));
        assert!(!pattern.is_match("/work/sdk/crates/clr-profiler-il/src/cil/opcode.rs.in"));
        assert!(!pattern.is_match("/work/sdk/crates/clr-profiler-il/src/editor.rs"));
    }

    #[test]
    fn the_generated_files_of_this_workspace_are_found() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let generated = generated(root).unwrap();
        assert!(generated.contains(&"crates/clr-profiler-il/src/cil/opcode.rs".to_string()));
        assert!(generated.contains(&"crates/clr-profiler/src/dispatch/generated.rs".to_string()));
        assert!(!generated.contains(&"crates/clr-profiler-il/src/editor.rs".to_string()));
    }

    #[test]
    fn a_missing_tool_fails_with_the_install_instructions() {
        let scratch = p::Scratch::new(&std::env::temp_dir()).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        // A cargo that does not exist stands for one without the subcommand.
        let cargo = OsStr::new("cargo-that-is-not-installed");
        let error = require(cargo, root, scratch.path())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("cargo install cargo-llvm-cov --locked"),
            "{error}"
        );
        assert!(error.contains("--component llvm-tools"), "{error}");
    }
}
