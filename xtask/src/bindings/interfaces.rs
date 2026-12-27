// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Translate binding declarations into audited, dependency-free COM wrappers.
//!
//! Generation is a maintainer step; published crates contain the generated Rust.
use super::docs::{Contracts, NATIVE, method_docs, parameter_docs};
use super::text::{
    generated_header, read_text, rstrip, sorted_files, split_license_header, splitlines, strip,
    try_replace_all, write_text,
};
use crate::Result;
use regex::Captures;
use std::path::Path;

fn contract(name: &str) -> String {
    if name.starts_with("ICorProfiler") || name.starts_with("IMethodMalloc") {
        format!("[corprof.idl]({NATIVE}corprof.idl)")
    } else if name.starts_with("IMetaData") || name == "IMapToken" {
        format!("[cor.h]({NATIVE}cor.h)")
    } else {
        "[COM interface contracts](https://learn.microsoft.com/en-us/windows/win32/com/com-technical-overview)".to_string()
    }
}

fn trim_doc_lines(documentation: &str) -> String {
    splitlines(documentation)
        .iter()
        .map(|line| strip(line))
        .collect::<Vec<_>>()
        .join("\n")
}

fn method(contracts: &Contracts, name: &str, captures: &Captures) -> Result<String> {
    let method = &captures[2];
    let arguments = regex!(r"//[^\n]*").replace_all(&captures[3], "");
    let arguments = arguments.replace("&self", "");
    let arguments = strip(strip(&arguments).trim_start_matches(',')).trim_end_matches(',');
    let names: Vec<String> = arguments
        .split(',')
        .filter(|argument| !strip(argument).is_empty())
        .map(|argument| strip(argument.split(':').next().unwrap_or_default()).to_string())
        .collect();
    let mut documentation = trim_doc_lines(&captures[1]);
    let native = method_docs(contracts, name, method);
    if native.is_empty() {
        if !documentation.is_empty() {
            documentation.push_str("\n///\n");
        }
        documentation.push_str(&format!("/// Invoke native `{name}::{method}`.\n"));
    } else {
        let mut native = native;
        if !documentation.is_empty() {
            native.push_str(&format!("///\n/// # Binding notes\n///\n{documentation}\n"));
        }
        documentation = native;
    }
    documentation.push_str(rstrip(&parameter_docs(contracts, name, method, &names)?));
    let returns = strip(captures.get(4).map_or("()", |returns| returns.as_str()));
    Ok(format!(
        "{documentation}\n    fn {method}({arguments}) -> {returns};"
    ))
}

fn interface(contracts: &Contracts, captures: &Captures) -> Result<String> {
    let (iid, name, parent) = (&captures[2], &captures[3], &captures[4]);
    let methods = regex!(
        r"(?s)((?:[ \t]*///[^\n]*\n)*)[ \t]*(?:pub )?(?:unsafe )?fn (\w+)\((.*?)\)\s*(?:->\s*([^;]+))?;"
    )
    .captures_iter(&captures[5])
    .map(|captures| method(contracts, name, &captures))
    .collect::<Result<Vec<_>>>()?;
    let mut documentation = trim_doc_lines(&captures[1]);
    if !documentation.is_empty() {
        documentation.push_str("\n///\n");
    }
    documentation.push_str(&format!(
        "/// An owning reference to native `{name}`, inheriting [`{parent}`].\n\
         ///\n\
         /// Cloning calls `AddRef`; dropping calls `Release`. Ownership does not keep\n\
         /// the CLR alive or relax its callback and thread restrictions. All native\n\
         /// methods are unsafe; consult {}.\n",
        contract(name)
    ));
    Ok(format!(
        "crate::native_interface! {{\n{documentation}{name}, {name}VTable, {parent}, \"{iid}\", {{\n{}\n}} }}",
        methods.join("\n")
    ))
}

/// Write `src/interfaces/<family>.rs` for every `bindings/<family>.rs.in`.
pub(super) fn generate(root: &Path, contracts: &Contracts) -> Result<()> {
    let base = root.join("crates/clr-profiler-sys");
    for path in sorted_files(&base.join("bindings"), ".rs.in")? {
        let source = read_text(&path)?;
        let (header, body) = split_license_header(&source, &path)?;
        // Interfaces are declared inside an `interfaces! { ... }` block, whose
        // closing brace is the final non-whitespace character.
        let text = body.replacen("interfaces! {", "", 1);
        let mut characters = rstrip(&text).chars();
        if characters.next_back() != Some('}') {
            return Err(format!("{} must end with the interfaces! block", path.display()).into());
        }
        let text = try_replace_all(
            regex!(
                r#"(?s)((?:[ \t]*///[^\n]*\n)*)[ \t]*#\[uuid\("([^"]+)"\)\]\s*pub unsafe interface (\w+): (\w+)\s*\{(.*?)\n    \}"#
            ),
            characters.as_str(),
            |captures| interface(contracts, captures),
        )?;
        if text.contains("pub unsafe interface") {
            return Err(format!("Unparsed interface in {}", path.display()).into());
        }
        let file_name = path.file_name().unwrap_or_default().to_string_lossy();
        let output = file_name.strip_suffix(".in").unwrap_or(&file_name);
        let header = generated_header(
            header,
            &format!("crates/clr-profiler-sys/bindings/{file_name}"),
        );
        write_text(
            &base.join("src/interfaces").join(output),
            &format!("{header}\n{text}\n"),
        )?;
    }
    Ok(())
}
