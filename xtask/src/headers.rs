// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Verify uniform license headers and that packaged license files match the root.
use crate::Result;
use std::{
    fmt, fs,
    path::{Path, PathBuf},
};

/// Copyright line that follows the SPDX identifier in every source file.
pub(crate) const COPYRIGHT: &str = "// Copyright Russ Cam and contributors.";
const SPDX: &str = "// SPDX-License-Identifier: ";
const APACHE: &str = "Apache-2.0";
const APACHE_AND_MIT: &str = "Apache-2.0 AND MIT";
/// Directories that never contain project source: build output, ignored reports,
/// third-party vendor files and .NET build output (ignored everywhere by Git).
const SKIPPED_DIRECTORIES: &[&str] = &[
    ".git",
    ".cache",
    ".idea",
    ".vs",
    "artifacts",
    "bin",
    "corpus",
    "obj",
    "plans",
    "target",
    "vendor",
];
const SDK_CRATES: &[&str] = &["clr-profiler", "clr-profiler-il", "clr-profiler-sys"];
const LICENSE_FILES: &[&str] = &["LICENSE", "LICENSE-DOTNET-MIT", "NOTICE"];

#[derive(Debug, PartialEq, Eq)]
enum Problem {
    Missing,
    Misplaced,
    Expression(String),
    Copyright,
    UnattributedMit,
    UndeclaredMit,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(
                f,
                "missing license header; the first two lines must be `{SPDX}{APACHE}` and `{COPYRIGHT}` (`cargo xtask check-headers --fix` adds them)"
            ),
            Self::Misplaced => write!(f, "the SPDX license identifier must be the first line"),
            Self::Expression(found) => write!(
                f,
                "unsupported SPDX expression `{found}`; use `{APACHE}` or `{APACHE_AND_MIT}`"
            ),
            Self::Copyright => write!(f, "the second line must be `{COPYRIGHT}`"),
            Self::UnattributedMit => write!(
                f,
                "declares `{APACHE_AND_MIT}` but the header contains no MIT-licensed notice"
            ),
            Self::UndeclaredMit => write!(
                f,
                "the header contains an MIT-licensed notice; declare `{APACHE_AND_MIT}`"
            ),
        }
    }
}

/// Check every Rust, C# and C++ source file, plus the per-crate license copies.
pub(crate) fn check(root: &Path, fix: bool) -> Result<()> {
    let mut files = Vec::new();
    collect(root, &mut files)?;
    files.sort();
    let mut problems = Vec::new();
    let mut fixed = 0;
    for path in &files {
        let relative = path.strip_prefix(root).unwrap_or(path).display();
        let text = fs::read_to_string(path)
            .map_err(|error| format!("cannot read {relative} as UTF-8: {error}"))?;
        match inspect(&text) {
            Ok(()) => {}
            Err(Problem::Missing) if fix => {
                let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
                let header = format!("{SPDX}{APACHE}{newline}{COPYRIGHT}{newline}{newline}");
                fs::write(path, header + &text)?;
                println!("added header: {relative}");
                fixed += 1;
            }
            Err(problem) => problems.push(format!("{relative}: {problem}")),
        }
    }
    for krate in SDK_CRATES {
        for name in LICENSE_FILES {
            let expected = normalized(&root.join(name))?;
            let packaged = root.join("crates").join(krate).join(name);
            if normalized(&packaged)? != expected {
                problems.push(format!(
                    "crates/{krate}/{name}: differs from the repository root copy; copy ../../{name} over it"
                ));
            }
        }
    }
    if !problems.is_empty() {
        return Err(format!(
            "{} license header problem(s):\n{}",
            problems.len(),
            problems.join("\n")
        )
        .into());
    }
    println!(
        "Checked license headers in {} source files and {} packaged license files{}",
        files.len(),
        SDK_CRATES.len() * LICENSE_FILES.len(),
        if fixed > 0 {
            format!("; added {fixed} header(s)")
        } else {
            String::new()
        }
    );
    Ok(())
}

fn inspect(text: &str) -> std::result::Result<(), Problem> {
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default();
    let Some(expression) = first.strip_prefix(SPDX) else {
        // A header below attributes or other comments, not the string in code.
        let misplaced = text
            .lines()
            .take(12)
            .any(|line| line.starts_with(SPDX.trim_end()));
        return Err(if misplaced {
            Problem::Misplaced
        } else {
            Problem::Missing
        });
    };
    if expression != APACHE && expression != APACHE_AND_MIT {
        return Err(Problem::Expression(expression.to_owned()));
    }
    if lines.next() != Some(COPYRIGHT) {
        return Err(Problem::Copyright);
    }
    // The header is the leading run of plain `//` comments, excluding doc comments.
    let header: Vec<_> = text
        .lines()
        .take_while(|line| {
            line.starts_with("//") && !line.starts_with("///") && !line.starts_with("//!")
        })
        .collect();
    let has_mit_notice = header
        .iter()
        .any(|line| line.contains("MIT License") || line.contains("MIT license"));
    match (expression == APACHE_AND_MIT, has_mit_notice) {
        (true, false) => Err(Problem::UnattributedMit),
        (false, true) => Err(Problem::UndeclaredMit),
        _ => Ok(()),
    }
}

fn collect(directory: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            if !SKIPPED_DIRECTORIES.contains(&name.as_ref()) {
                collect(&path, files)?;
            }
        } else if kind.is_file()
            && [".rs", ".rs.in", ".cs", ".cpp"]
                .iter()
                .any(|extension| name.ends_with(extension))
        {
            files.push(path);
        }
    }
    Ok(())
}

fn normalized(path: &Path) -> Result<String> {
    Ok(fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?
        .replace("\r\n", "\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::Scratch;

    #[test]
    fn headers_require_spdx_copyright_and_matching_mit_attribution() {
        let apache = format!("{SPDX}{APACHE}\n{COPYRIGHT}\n\n//! Docs.\nfn main() {{}}\n");
        assert_eq!(inspect(&apache), Ok(()));
        assert_eq!(inspect(&apache.replace('\n', "\r\n")), Ok(()));
        let derived = format!(
            "{SPDX}{APACHE_AND_MIT}\n{COPYRIGHT}\n//\n//   Copyright 2019 Example\n//   MIT License\n"
        );
        assert_eq!(inspect(&derived), Ok(()));
        assert_eq!(inspect("fn main() {}\n"), Err(Problem::Missing));
        assert_eq!(
            inspect(&format!("#![allow(dead_code)]\n{SPDX}{APACHE}\n")),
            Err(Problem::Misplaced)
        );
        assert_eq!(
            inspect(&format!("{SPDX}MIT\n{COPYRIGHT}\n")),
            Err(Problem::Expression("MIT".into()))
        );
        assert_eq!(
            inspect(&format!("{SPDX}{APACHE}\n// Copyright someone else\n")),
            Err(Problem::Copyright)
        );
        assert_eq!(
            inspect(&format!("{SPDX}{APACHE_AND_MIT}\n{COPYRIGHT}\n")),
            Err(Problem::UnattributedMit)
        );
        assert_eq!(
            inspect(&format!(
                "{SPDX}{APACHE}\n{COPYRIGHT}\n// The Foundation licenses this file to you under the MIT license.\n"
            )),
            Err(Problem::UndeclaredMit)
        );
        // Code that mentions the identifier is not a misplaced header.
        assert_eq!(
            inspect("const SPDX: &str = \"// SPDX-License-Identifier: \";\n"),
            Err(Problem::Missing)
        );
        // MIT text in documentation after the header does not count as a notice.
        assert_eq!(
            inspect(&format!(
                "{SPDX}{APACHE}\n{COPYRIGHT}\n\n//! Compatible with MIT License tooling.\n"
            )),
            Ok(())
        );
    }

    #[test]
    fn fix_adds_missing_headers_and_reports_other_problems() {
        let scratch = Scratch::new(&std::env::temp_dir()).unwrap();
        let root = scratch.path();
        for name in LICENSE_FILES {
            fs::write(root.join(name), format!("{name}\n")).unwrap();
            for krate in SDK_CRATES {
                let directory = root.join("crates").join(krate);
                fs::create_dir_all(&directory).unwrap();
                fs::write(directory.join(name), format!("{name}\r\n")).unwrap();
            }
        }
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("tests/abi/vendor")).unwrap();
        fs::write(root.join("src/lib.rs"), "//! Library.\r\n").unwrap();
        fs::write(root.join("tests/abi/vendor/cor.cpp"), "// third party\n").unwrap();
        check(root, true).unwrap();
        let fixed = fs::read_to_string(root.join("src/lib.rs")).unwrap();
        assert_eq!(
            fixed,
            format!("{SPDX}{APACHE}\r\n{COPYRIGHT}\r\n\r\n//! Library.\r\n")
        );
        check(root, false).unwrap();

        fs::write(root.join("src/wrong.cs"), format!("{SPDX}GPL-3.0\n")).unwrap();
        fs::write(root.join("crates/clr-profiler/NOTICE"), "stale\n").unwrap();
        let error = check(root, true).unwrap_err().to_string();
        assert!(
            error.contains("src") && error.contains("wrong.cs"),
            "{error}"
        );
        assert!(error.contains("GPL-3.0"), "{error}");
        assert!(error.contains("crates/clr-profiler/NOTICE"), "{error}");
        assert_eq!(
            fs::read_to_string(root.join("src/wrong.cs")).unwrap(),
            format!("{SPDX}GPL-3.0\n")
        );
    }
}
