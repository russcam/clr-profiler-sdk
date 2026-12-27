// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Render COM method and parameter rustdoc from pinned native contracts offline.
//!
//! Native declarations and comments come from MIT-licensed dotnet/runtime
//! headers in tests/abi/vendor; generated crates retain LICENSE-DOTNET-MIT.
use super::text::{
    COMMENTS, Ordered, dedent, is_space, line_number, lstrip, mask_comments, read_text, remove_sal,
    repr, rstrip, sorted_files, splitlines, squash, strip, try_replace_all,
};
use crate::Result;
use regex::Captures;
use std::path::Path;

pub(super) const NATIVE: &str = "https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/inc/";

/// Native parameters with rendered descriptions, a source link and method prose.
#[derive(Debug)]
pub(super) struct NativeContract {
    pub(super) parameters: Vec<(String, String)>,
    pub(super) url: String,
    pub(super) documentation: String,
}

/// Contracts keyed by (interface, method) in declaration order.
pub(super) type Contracts = Ordered<(String, String), NativeContract>;

fn key(interface: &str, method: &str) -> (String, String) {
    (interface.to_string(), method.to_string())
}

fn key_repr(interface: &str, method: &str) -> String {
    format!("({}, {})", repr(interface), repr(method))
}

/// Read the nearest standalone block comment or run of `//` comment lines.
///
/// Stop at declarations, ignore trailing comments on the previous method, and
/// do not merge an earlier section-heading block into the method's own block.
fn preceding_documentation(body: &str, start: usize) -> String {
    let prefix = &body[..start];
    let comments: Vec<_> = COMMENTS.find_iter(prefix).collect();
    let mut selected = Vec::new();
    let mut end = start;
    for comment in comments.iter().rev() {
        if !strip(&prefix[comment.end()..end]).is_empty() {
            break;
        }
        let line_start = prefix[..comment.start()]
            .rfind('\n')
            .map_or(0, |index| index + 1);
        if !strip(&prefix[line_start..comment.start()]).is_empty() {
            break;
        }
        let block = comment.as_str().starts_with("/*");
        if block && !selected.is_empty() {
            break;
        }
        selected.push(comment.as_str());
        end = comment.start();
        if block {
            break;
        }
    }
    let Some(first) = selected.first() else {
        return String::new();
    };
    let content = if first.starts_with("/*") {
        regex!(r"(?m)^[ \t]*\* ?")
            .replace_all(&first[2..first.len() - 2], "")
            .into_owned()
    } else {
        selected
            .iter()
            .rev()
            .map(|line| line[2..].strip_prefix(' ').unwrap_or(&line[2..]))
            .collect::<Vec<_>>()
            .join("\n")
    };
    rstrip(dedent(&content).trim_matches(['\n', ' '])).to_string()
}

/// Parse IDL declarations outside comments, preserving offsets into the original text.
pub(super) fn idl_contracts(text: &str) -> Result<Contracts> {
    let masked = mask_comments(text);
    let mut contracts = Contracts::default();
    for interface in regex!(r"(?s)interface (\w+)\s*:\s*\w+\s*\{(.*?)\n\}").captures_iter(&masked) {
        let name = &interface[1];
        let span = interface.get(2).ok_or("interface without a body")?;
        let masked_body = span.as_str();
        let body = text
            .get(span.range())
            .ok_or("comment masking moved a body")?;
        for method in
            regex!(r"(?s)(?:HRESULT|PVOID)\s+(\w+)\s*\((.*?)\);").captures_iter(masked_body)
        {
            let whole = method.get(0).ok_or("method without a span")?;
            let arguments = method.get(2).ok_or("method without arguments")?;
            let arguments = body
                .get(arguments.range())
                .ok_or("comment masking moved arguments")?;
            let parameters = split_parameters(arguments)?
                .iter()
                .map(|argument| native_parameter(argument))
                .collect::<Result<Vec<_>>>()?;
            let line = line_number(text, span.start() + whole.start());
            contracts.insert(
                key(name, &method[1]),
                NativeContract {
                    parameters,
                    url: format!("{NATIVE}corprof.idl#L{line}"),
                    documentation: preceding_documentation(body, whole.start()),
                },
            );
        }
    }
    Ok(contracts)
}

/// Render native prose without interpreting native examples as Rust doctests.
///
/// Preserve paragraphs and list markers. Indented paragraphs/examples become
/// text fences; indented continuations of prose (notably NOTEs) remain prose.
/// Escape native notation rather than letting rustdoc treat it as HTML/links.
pub(super) fn method_docs(contracts: &Contracts, interface: &str, method: &str) -> String {
    let Some(contract) = contracts.get(&key(interface, method)) else {
        return String::new();
    };
    if contract.documentation.is_empty() {
        return String::new();
    }
    let lines = splitlines(&contract.documentation);
    let mut rendered: Vec<String> = Vec::new();
    let mut in_text = false;
    for (index, &line) in lines.iter().enumerate() {
        // A new indented block or an example following its introducing label.
        let indented = line.starts_with("    ") || line.starts_with('\t');
        let starts_block = indented
            && (index == 0
                || strip(lines[index - 1]).is_empty()
                || rstrip(lines[index - 1]).ends_with("Example:"));
        if in_text && !indented && !strip(line).is_empty() {
            rendered.extend(["```".to_string(), String::new()]);
            in_text = false;
        }
        if starts_block && !in_text {
            rendered.extend([String::new(), "```text".to_string()]);
            in_text = true;
        }
        if in_text {
            rendered.push(line.to_string());
        } else {
            let mut escaped = String::new();
            for character in lstrip(line).chars() {
                if matches!(character, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>') {
                    escaped.push('\\');
                }
                escaped.push(character);
            }
            rendered.push(escaped);
        }
    }
    if in_text {
        rendered.push("```".to_string());
    }
    let mut output = rendered
        .iter()
        .map(|line| {
            if line.is_empty() {
                "///".to_string()
            } else {
                format!("/// {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    output.push('\n');
    output
}

/// Split commas outside IDL attributes and SAL expressions; retain comments.
pub(super) fn split_parameters(text: &str) -> Result<Vec<String>> {
    // cor.h puts parameter comments after the separating comma. Move the comma
    // after that comment so it stays with the parameter it documents.
    let text = regex!(r",[ \t]*//([^\n]*)").replace_all(text, " /*${1}*/ ,");
    let mut comments = Vec::new();
    let text = COMMENTS.replace_all(&text, |comment: &Captures| {
        comments.push(comment[0].to_string());
        format!("\0{}\0", comments.len() - 1)
    });
    let mut parts = Vec::new();
    let (mut start, mut depth) = (0, 0i64);
    for (index, character) in text.char_indices() {
        match character {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
        if depth < 0 {
            return Err("Unbalanced native parameter annotations".into());
        }
    }
    if depth != 0 {
        return Err("Unbalanced native parameter annotations".into());
    }
    parts.push(&text[start..]);
    parts
        .into_iter()
        .filter(|part| !strip(part).is_empty() && strip(part) != "void")
        .map(|part| {
            try_replace_all(regex!(r"\x00(\d+)\x00"), part, |placeholder| {
                let index: usize = placeholder[1].parse()?;
                Ok(comments
                    .get(index)
                    .ok_or("native parameter comment placeholder out of range")?
                    .clone())
            })
        })
        .collect()
}

/// Return the native parameter name and its rendered description.
pub(super) fn native_parameter(text: &str) -> Result<(String, String)> {
    let declaration = squash(&COMMENTS.replace_all(text, ""));
    // Attributes and SAL expressions are documentation, not parameter names.
    let plain = regex!(r"\[[^\]]*\]").replace_all(&declaration, "");
    let plain = remove_sal(&plain);
    let name = regex!(r"(\w+)\s*$")
        .captures(&plain)
        .ok_or_else(|| format!("Unrecognized native parameter: {text}"))?[1]
        .to_string();
    let mut notes = Vec::new();
    for comment in COMMENTS.find_iter(text) {
        let comment = regex!(r"^/\*|\*/$|^//").replace_all(comment.as_str(), "");
        let comment = regex!(r"(?m)^\s*\*\s?").replace_all(strip(&comment), "");
        let comment = squash(&comment);
        // Rustdoc must not interpret native [IN] or <type> notation as links/HTML.
        let comment = regex!(r"\[([^\]]+)\]|<([^>]+)>")
            .replace_all(&comment, |notation: &Captures| {
                format!("`{}`", &notation[0])
            });
        if !comment.is_empty() {
            notes.push(comment.into_owned());
        }
    }
    let detail = notes.join(" ");
    let separator = if detail.is_empty() { "" } else { " " };
    Ok((
        name,
        format!("{detail}{separator}Native declaration: `{declaration}`."),
    ))
}

/// Load native parameters, source links and available IDL method comments.
pub(super) fn load_contracts(root: &Path) -> Result<Contracts> {
    let vendor = root.join("tests/abi/vendor");
    let mut contracts = idl_contracts(&read_text(&vendor.join("corprof.idl"))?)?;
    let text = read_text(&vendor.join("cor.h"))?;
    let interfaces = regex!(r"(?s)DECLARE_INTERFACE_\((\w+),\s*\w+\)\s*\{(.*?)\n\};");
    let methods =
        regex!(r"(?s)STDMETHOD\s*(?:_\([^,]+,\s*(\w+)\)|\((\w+)\))\s*\((.*?)\)\s*PURE;([^\n]*)");
    for interface in interfaces.captures_iter(&text) {
        let name = &interface[1];
        let body = interface.get(2).ok_or("interface without a body")?;
        for method in methods.captures_iter(body.as_str()) {
            let method_name = method.get(1).or(method.get(2)).ok_or("unnamed method")?;
            // The comment just inside the opening '(' describes the return
            // status, whereas the trailing PURE comment describes the last arg.
            let mut arguments = regex!(r"^\s*//[^\n]*")
                .replace_all(&method[3], "")
                .into_owned();
            if !strip(&arguments).is_empty() && strip(&arguments) != "void" {
                arguments.push_str(&method[4]);
            }
            let parameters = split_parameters(&arguments)?
                .iter()
                .map(|argument| native_parameter(argument))
                .collect::<Result<Vec<_>>>()?;
            let whole = method.get(0).ok_or("method without a span")?;
            let line = line_number(&text, body.start() + whole.start());
            contracts.insert(
                key(name, method_name.as_str()),
                NativeContract {
                    parameters,
                    url: format!("{NATIVE}cor.h#L{line}"),
                    documentation: String::new(),
                },
            );
        }
    }
    Ok(contracts)
}

type StreamParameters = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

/// These COM stream interfaces are not declared in corprof.idl/cor.h. Summaries
/// follow the linked objidl contracts, including writable outputs in the retained
/// upstream Rust declarations that are spelled `*const`.
const STREAM_PARAMETERS: &[StreamParameters] = &[
    (
        "ISequentialStream",
        "Read",
        &[
            ("pv", "Output buffer writable for `cb` bytes."),
            ("cb", "Input maximum number of bytes to read."),
            (
                "pcbRead",
                "Output actual byte count, which may be less than `cb`.",
            ),
        ],
    ),
    (
        "ISequentialStream",
        "Write",
        &[
            ("pv", "Input buffer readable for `cb` bytes."),
            ("cb", "Input number of bytes to write."),
            (
                "pcbWritten",
                "Optional writable output for the actual byte count.",
            ),
        ],
    ),
    (
        "IStream",
        "Seek",
        &[
            (
                "dlibMove",
                "Input displacement in bytes, interpreted relative to `dwOrigin`.",
            ),
            (
                "dwOrigin",
                "Input `STREAM_SEEK` origin: beginning, current position or end.",
            ),
            (
                "plibNewPosition",
                "Optional writable output for the new absolute byte position.",
            ),
        ],
    ),
    (
        "IStream",
        "SetSize",
        &[("libNewSize", "Input new stream length in bytes.")],
    ),
    (
        "IStream",
        "CopyTo",
        &[
            (
                "pstm",
                "Input borrowed destination stream interface; it must remain live during the call.",
            ),
            (
                "cb",
                "Input maximum number of bytes to copy from the current position.",
            ),
            (
                "pcbRead",
                "Optional writable output for bytes read from this stream.",
            ),
            (
                "pcbWritten",
                "Optional writable output for bytes written to the destination.",
            ),
        ],
    ),
    (
        "IStream",
        "Commit",
        &[(
            "grfCommitFlags",
            "Input `STGC` flags controlling the commit operation.",
        )],
    ),
    ("IStream", "Revert", &[]),
    (
        "IStream",
        "LockRegion",
        &[
            (
                "libOffset",
                "Input starting byte offset of the region to lock.",
            ),
            ("cb", "Input region length in bytes."),
            (
                "dwLockType",
                "Input `LOCKTYPE` flags specifying access restrictions.",
            ),
        ],
    ),
    (
        "IStream",
        "UnlockRegion",
        &[
            (
                "libOffset",
                "Input starting byte offset of the previously locked region.",
            ),
            (
                "cb",
                "Input length of the previously locked region in bytes.",
            ),
            (
                "dwLockType",
                "Input lock type matching the earlier `LockRegion` call.",
            ),
        ],
    ),
    (
        "IStream",
        "Stat",
        &[
            (
                "pstatstg",
                "Writable output record. Free a returned name with the COM task allocator.",
            ),
            (
                "grfStatFlag",
                "Input `STATFLAG` controlling whether the returned record includes a name.",
            ),
        ],
    ),
    (
        "IStream",
        "Clone",
        &[(
            "ppstm",
            "Writable output receiving one owned stream reference on success; release it when finished.",
        )],
    ),
];

/// Fail closed on missing contracts/counts; use Rust names for metadata aliases.
pub(super) fn parameter_docs(
    contracts: &Contracts,
    interface: &str,
    method: &str,
    rust_names: &[String],
) -> Result<String> {
    let (parameters, url): (Vec<(&str, &str)>, String) = if let Some((.., parameters)) =
        STREAM_PARAMETERS
            .iter()
            .find(|(name, stream_method, _)| *name == interface && *stream_method == method)
    {
        if !parameters
            .iter()
            .map(|(name, _)| *name)
            .eq(rust_names.iter().map(String::as_str))
        {
            return Err(format!(
                "COM parameter documentation mismatch: {}",
                key_repr(interface, method)
            )
            .into());
        }
        let url = format!(
            "https://learn.microsoft.com/en-us/windows/win32/api/objidl/nf-objidl-{}-{}",
            interface.to_lowercase(),
            method.to_lowercase()
        );
        (parameters.to_vec(), url)
    } else {
        let contract = contracts
            .get(&key(interface, method))
            .ok_or_else(|| format!("Missing native contract: {}", key_repr(interface, method)))?;
        let parameters: Vec<(&str, &str)> = contract
            .parameters
            .iter()
            .map(|(name, description)| (name.as_str(), description.as_str()))
            .collect();
        if parameters.len() != rust_names.len() {
            return Err(format!(
                "Native parameter count mismatch: {}",
                key_repr(interface, method)
            )
            .into());
        }
        if (interface.starts_with("ICorProfiler") || interface.starts_with("IMethodMalloc"))
            && !parameters
                .iter()
                .map(|(name, _)| *name)
                .eq(rust_names.iter().map(|name| unraw(name)))
        {
            return Err(format!(
                "IDL parameter spelling mismatch: {}",
                key_repr(interface, method)
            )
            .into());
        }
        (parameters, contract.url.clone())
    };
    let mut documentation = format!("///\n/// Native contract: [{interface}::{method}]({url}).\n");
    if !parameters.is_empty() {
        documentation.push_str("///\n/// # Parameters\n///\n");
        for (rust_name, (native_name, description)) in rust_names.iter().zip(parameters) {
            let alias = if unraw(rust_name) == native_name {
                String::new()
            } else {
                format!(" (`{native_name}` in the native declaration)")
            };
            documentation.push_str(&format!("/// - `{rust_name}`{alias}: {description}\n"));
        }
    }
    Ok(documentation)
}

fn unraw(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// Every generated-output and pinned-header check, run against `root`.
pub(super) fn validate(root: &Path) -> Result<()> {
    let contracts = load_contracts(root)?;
    generated_interfaces_document_each_explicit_parameter(root)?;
    pinned_contracts_keep_direction_optional_and_size_annotations(&contracts)?;
    finally_enter_retains_the_entire_gc_warning(root, &contracts)?;
    pinned_block_line_and_undocumented_methods(&contracts)?;
    every_extracted_idl_comment_is_emitted_on_its_com_method(root)
}

fn interface_sources(root: &Path) -> Result<Vec<(String, String)>> {
    sorted_files(&root.join("crates/clr-profiler-sys/src/interfaces"), ".rs")?
        .into_iter()
        .map(|path| {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            Ok((name, read_text(&path)?))
        })
        .collect()
}

fn contract<'a>(
    contracts: &'a Contracts,
    interface: &str,
    method: &str,
) -> Result<&'a NativeContract> {
    contracts
        .get(&key(interface, method))
        .ok_or_else(|| format!("missing pinned contract {interface}::{method}").into())
}

fn require(condition: bool, message: impl FnOnce() -> String) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(message().into())
    }
}

fn generated_interfaces_document_each_explicit_parameter(root: &Path) -> Result<()> {
    let mut count = 0;
    for (file, text) in interface_sources(root)? {
        let declared: Vec<&str> = regex!(r"(?m)^\s*fn (\w+)\(")
            .captures_iter(&text)
            .map(|captures| captures.get(1).map_or("", |name| name.as_str()))
            .collect();
        let mut covered = Vec::new();
        for method in
            regex!(r"(?s)((?:[ \t]*///[^\n]*\n)+)[ \t]*fn (\w+)\((.*?)\)\s*->").captures_iter(&text)
        {
            let name = method.get(2).map_or("", |name| name.as_str());
            covered.push(name);
            let names: Vec<&str> = method[3]
                .split(',')
                .filter(|argument| !strip(argument).is_empty())
                .map(|argument| strip(argument.split(':').next().unwrap_or_default()))
                .collect();
            let documented: Vec<&str> = regex!(r"/// - `([^`]+)`")
                .captures_iter(&method[1])
                .map(|captures| captures.get(1).map_or("", |name| name.as_str()))
                .collect();
            require(documented == names, || {
                format!("{file}: {name}: documented parameters {documented:?}, declared {names:?}")
            })?;
            count += 1;
        }
        require(covered == declared, || {
            format!("{file}: undocumented methods; documented {covered:?}, declared {declared:?}")
        })?;
    }
    // 392 CLR/metadata slots plus 11 COM stream slots; changing the public
    // interface set requires deliberately updating this coverage assertion.
    require(count == 403, || {
        format!("expected 403 documented COM methods, found {count}")
    })
}

fn pinned_contracts_keep_direction_optional_and_size_annotations(
    contracts: &Contracts,
) -> Result<()> {
    let class = contract(contracts, "ICorProfilerInfo", "GetClassFromObject")?;
    let names: Vec<&str> = class
        .parameters
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    require(names == ["objectId", "pClassId"], || {
        format!("GetClassFromObject parameters changed: {names:?}")
    })?;
    require(class.parameters[1].1.contains("[out]"), || {
        "GetClassFromObject lost its [out] annotation".into()
    })?;
    require(class.url.contains("corprof.idl#L"), || {
        format!("GetClassFromObject source link changed: {}", class.url)
    })?;
    let scope = &contract(contracts, "IMetaDataImport", "GetScopeProps")?.parameters;
    require(
        scope
            .first()
            .is_some_and(|(_, description)| description.contains("_Out_writes_to_opt_")),
        || "GetScopeProps lost its SAL buffer annotation".into(),
    )?;
    require(
        scope
            .last()
            .is_some_and(|(_, description)| description.contains("[OUT, OPTIONAL]")),
        || "GetScopeProps lost its optional output annotation".into(),
    )?;
    let find = &contract(contracts, "IMetaDataImport", "FindMethod")?.parameters;
    require(
        find.last()
            .is_some_and(|(_, description)| description.contains("matching memberdef")),
        || "FindMethod lost its trailing parameter comment".into(),
    )
}

fn finally_enter_retains_the_entire_gc_warning(root: &Path, contracts: &Contracts) -> Result<()> {
    let docs = method_docs(
        contracts,
        "ICorProfilerCallback",
        "ExceptionUnwindFinallyEnter",
    );
    let text = splitlines(&docs)
        .iter()
        .map(|line| strip(line.strip_prefix("///").unwrap_or(line)))
        .collect::<Vec<_>>()
        .join(" ");
    let expected = "The CLR calls ExceptionUnwindFinallyEnter to notify the profiler
that the unwind phase of exception is entering a finally clause contained
in the specified function.
NOTE: The profiler should not block here, since the stack may not be in a
GC-friendly state and so preemptive GC cannot be enabled. If the
profiler blocks here and a GC is attempted, the runtime will block
until this callback returns. Also, the profiler may NOT call into
managed code or in any way cause a managed memory allocation.";
    require(squash(&text) == squash(expected), || {
        format!("ExceptionUnwindFinallyEnter documentation changed:\n{docs}")
    })?;
    for path in [
        "crates/clr-profiler-sys/src/interfaces/icor_profiler_callback.rs",
        "crates/clr-profiler/src/raw_callbacks.rs",
    ] {
        // rustfmt indents trait docs; ignore indentation but not content.
        let actual = splitlines(&read_text(&root.join(path))?)
            .iter()
            .map(|line| lstrip(line))
            .collect::<Vec<_>>()
            .join("\n");
        require(actual.contains(rstrip(&docs)), || {
            format!("{path} lost the ExceptionUnwindFinallyEnter GC warning")
        })?;
    }
    Ok(())
}

fn pinned_block_line_and_undocumented_methods(contracts: &Contracts) -> Result<()> {
    for (interface, method, phrase) in [
        (
            "ICorProfilerInfo",
            "GetClassFromToken",
            "V2 MIGRATION WARNING",
        ),
        (
            "ICorProfilerInfo14",
            "EventPipeCreateProvider2",
            "Session A enables your provider",
        ),
    ] {
        require(
            contract(contracts, interface, method)?
                .documentation
                .contains(phrase),
            || format!("{interface}::{method} documentation lost {phrase:?}"),
        )?;
    }
    let undocumented = &contract(contracts, "ICorProfilerInfo13", "CreateHandle")?.documentation;
    require(undocumented.is_empty(), || {
        format!("ICorProfilerInfo13::CreateHandle unexpectedly documented: {undocumented}")
    })
}

fn every_extracted_idl_comment_is_emitted_on_its_com_method(root: &Path) -> Result<()> {
    let contracts = idl_contracts(&read_text(&root.join("tests/abi/vendor/corprof.idl"))?)?;
    let mut generated = Ordered::default();
    for (_, source) in interface_sources(root)? {
        for interface in
            regex!(r#"(?ms)^(\w+), \w+VTable, \w+, "[^"]+", \{(.*?)\n\} \}"#).captures_iter(&source)
        {
            for method in
                regex!(r"((?:[ \t]*///[^\n]*\n)+)[ \t]*fn (\w+)\(").captures_iter(&interface[2])
            {
                generated.insert(key(&interface[1], &method[2]), method[1].to_string());
            }
        }
    }
    for ((interface, method), contract) in contracts.iter() {
        let emitted = generated
            .get(&key(interface, method))
            .ok_or_else(|| format!("{interface}::{method} has no generated COM method"))?;
        if !contract.documentation.is_empty() {
            let docs = method_docs(&contracts, interface, method);
            require(emitted.contains(docs.trim_matches(is_space)), || {
                format!("{interface}::{method} does not emit its IDL comment")
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
    }

    fn names(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn idl_counts_and_sal_commas_stay_with_their_parameter() {
        let parameters = split_parameters(
            "[in, size_is(count), length_is(*used)] BYTE data[], \
             _Out_writes_to_opt_(count, *used) WCHAR *name, [out] ULONG *used",
        )
        .unwrap();
        assert_eq!(parameters.len(), 3);
        let data = native_parameter(&parameters[0]).unwrap();
        assert!(data.1.contains("size_is(count)"));
        assert_eq!(data.0, "data");
        let name = native_parameter(&parameters[1]).unwrap();
        assert!(name.1.contains("_Out_writes_to_opt_(count, *used)"));
        assert_eq!(name.0, "name");
    }

    #[test]
    fn trailing_header_comment_belongs_to_previous_parameter() {
        let parameters =
            split_parameters("ULONG count, // [IN] capacity\nULONG *used // [OUT] actual\n")
                .unwrap();
        let count = native_parameter(&parameters[0]).unwrap();
        let used = native_parameter(&parameters[1]).unwrap();
        assert!(count.1.contains("`[IN]` capacity"));
        assert!(!used.1.contains("capacity"));
        assert!(used.1.contains("`[OUT]` actual"));
    }

    #[test]
    fn unbalanced_annotations_fail_closed() {
        assert!(split_parameters("[in ULONG count").is_err());
        assert!(split_parameters("ULONG count)").is_err());
        assert!(native_parameter("/* only a comment */").is_err());
    }

    #[test]
    fn keywords_metadata_aliases_and_missing_contracts() {
        let mut contracts = Contracts::default();
        contracts.insert(
            key("ICorProfilerInfo13", "CreateHandle"),
            NativeContract {
                parameters: vec![("type".into(), "Native handle strength.".into())],
                url: "source".into(),
                documentation: String::new(),
            },
        );
        let docs = parameter_docs(
            &contracts,
            "ICorProfilerInfo13",
            "CreateHandle",
            &names(&["r#type"]),
        )
        .unwrap();
        assert!(docs.contains("`r#type`"));
        assert!(!docs.contains("native declaration"));
        assert!(
            parameter_docs(
                &contracts,
                "ICorProfilerInfo13",
                "CreateHandle",
                &names(&["other"])
            )
            .is_err()
        );
        assert!(parameter_docs(&contracts, "ICorProfilerInfo13", "CreateHandle", &[]).is_err());
        assert!(parameter_docs(&contracts, "Unknown", "Unknown", &[]).is_err());
        let mut contracts = Contracts::default();
        contracts.insert(
            key("IMetaDataImport", "FindMethod"),
            NativeContract {
                parameters: vec![("pmb".into(), "Native output token.".into())],
                url: "source".into(),
                documentation: String::new(),
            },
        );
        let docs = parameter_docs(
            &contracts,
            "IMetaDataImport",
            "FindMethod",
            &names(&["method"]),
        )
        .unwrap();
        assert!(docs.contains("`pmb` in the native declaration"));
    }

    #[test]
    fn stream_contracts_are_explicit_and_exact() {
        let contracts = Contracts::default();
        let docs = parameter_docs(&contracts, "IStream", "Revert", &[]).unwrap();
        assert_eq!(
            docs,
            "///\n/// Native contract: [IStream::Revert](https://learn.microsoft.com/en-us/windows/win32/api/objidl/nf-objidl-istream-revert).\n"
        );
        let error = parameter_docs(&contracts, "IStream", "SetSize", &names(&["size"]));
        assert!(
            error
                .unwrap_err()
                .to_string()
                .contains("('IStream', 'SetSize')")
        );
    }

    #[test]
    fn comment_boundaries_and_declarations_inside_comments() {
        let source = "/* Interface description. */
interface ITest : IUnknown
{
    /* SECTION TITLE */
    /* Describes First.
     *
     * NOTE: Do not block.
     *       Do not allocate managed memory.
     * HRESULT NotAMethod([in] int example);
     * } This brace is prose, not the end of the interface.
     */
    HRESULT First([in] ULONG count);
    HRESULT Undocumented(); // A trailing comment is not documentation for Second.
    // Describes Second.
    //
    // Another paragraph.
    HRESULT Second();
    HRESULT Third(); // Never propagate this trailing comment to Fourth.
    HRESULT Fourth();
}
";
        let contracts = idl_contracts(source).unwrap();
        let methods: Vec<&str> = contracts
            .iter()
            .map(|((_, method), _)| method.as_str())
            .collect();
        assert_eq!(
            methods,
            ["First", "Undocumented", "Second", "Third", "Fourth"]
        );
        let first = contracts.get(&key("ITest", "First")).unwrap();
        assert!(first.documentation.starts_with("Describes First."));
        assert!(!first.documentation.contains("SECTION TITLE"));
        assert!(!first.documentation.contains("Interface description"));
        assert!(first.documentation.contains("\n\nNOTE: Do not block.\n"));
        assert_eq!(first.parameters[0].0, "count");
        let documentation = |method| &contracts.get(&key("ITest", method)).unwrap().documentation;
        assert_eq!(
            documentation("Second"),
            "Describes Second.\n\nAnother paragraph."
        );
        assert_eq!(documentation("Undocumented"), "");
        assert_eq!(documentation("Fourth"), "");
        let line = source
            .lines()
            .position(|line| line == "    HRESULT First([in] ULONG count);")
            .unwrap()
            + 1;
        assert!(first.url.ends_with(&format!("#L{line}")));
    }

    #[test]
    fn non_ascii_comments_keep_offsets_and_lines() {
        let source = "interface ITest : IUnknown\n{\n    // Prüft «Zeichen».\n    HRESULT First([in] ULONG count /* größe */);\n}\n";
        let contracts = idl_contracts(source).unwrap();
        let first = contracts.get(&key("ITest", "First")).unwrap();
        assert_eq!(first.documentation, "Prüft «Zeichen».");
        assert!(first.url.ends_with("#L4"));
        assert_eq!(first.parameters[0].0, "count");
        assert!(first.parameters[0].1.starts_with("größe "));
    }

    #[test]
    fn native_notation_and_examples_are_not_rust_or_html() {
        let mut contracts = Contracts::default();
        contracts.insert(
            key("ITest", "Example"),
            NativeContract {
                parameters: Vec::new(),
                url: "source".into(),
                documentation: "A pointer *output and an array [count] of List<T>.

NOTE: Do not block.
      Managed allocations are forbidden.

Example:
    callback with enabled == true
    callback with enabled == false

Returns a status."
                    .into(),
            },
        );
        let docs = method_docs(&contracts, "ITest", "Example");
        assert!(docs.contains(r"\*output"));
        assert!(docs.contains(r"\[count\]"));
        assert!(docs.contains(r"List\<T\>"));
        assert!(docs.contains("/// NOTE: Do not block.\n/// Managed allocations are forbidden."));
        assert!(docs.contains("/// ```text\n///     callback with enabled == true"));
        assert!(docs.contains("/// ```\n///\n/// Returns a status."));
        assert_eq!(method_docs(&Contracts::default(), "ITest", "Missing"), "");
    }

    #[test]
    fn checked_in_interfaces_document_each_explicit_parameter() {
        generated_interfaces_document_each_explicit_parameter(repository()).unwrap();
    }

    #[test]
    fn pinned_contracts_keep_annotations() {
        let contracts = load_contracts(repository()).unwrap();
        pinned_contracts_keep_direction_optional_and_size_annotations(&contracts).unwrap();
        pinned_block_line_and_undocumented_methods(&contracts).unwrap();
    }

    #[test]
    fn checked_in_finally_enter_retains_the_entire_gc_warning() {
        let contracts = load_contracts(repository()).unwrap();
        finally_enter_retains_the_entire_gc_warning(repository(), &contracts).unwrap();
    }

    #[test]
    fn checked_in_interfaces_emit_every_idl_comment() {
        every_extracted_idl_comment_is_emitted_on_its_com_method(repository()).unwrap();
    }

    #[test]
    fn validation_rejects_incomplete_generated_documentation() {
        let scratch = crate::process::Scratch::new(&std::env::temp_dir()).unwrap();
        let root = scratch.path();
        for directory in ["tests/abi/vendor", "crates/clr-profiler-sys/src/interfaces"] {
            crate::process::copy_tree(&repository().join(directory), &root.join(directory))
                .unwrap();
        }
        let callbacks = "crates/clr-profiler/src/raw_callbacks.rs";
        std::fs::create_dir_all(root.join(callbacks).parent().unwrap()).unwrap();
        std::fs::copy(repository().join(callbacks), root.join(callbacks)).unwrap();
        validate(root).unwrap();
        let tamper = |relative: &str, from: &str, to: &str| {
            let path = root.join(relative);
            let original = std::fs::read_to_string(&path).unwrap();
            assert!(original.contains(from), "{relative}: {from}");
            std::fs::write(&path, original.replacen(from, to, 1)).unwrap();
            let error = validate(root).unwrap_err().to_string();
            std::fs::write(&path, original).unwrap();
            error
        };
        let stream = "crates/clr-profiler-sys/src/interfaces/istream.rs";
        let error = tamper(stream, "/// - `cb`: Input region length in bytes.\n", "");
        assert!(error.contains("LockRegion"), "{error}");
        let error = tamper(
            callbacks,
            "ExceptionUnwindFinallyEnter to notify the profiler",
            "ExceptionUnwindFinallyEnter to tell the profiler",
        );
        assert!(
            error.contains("lost the ExceptionUnwindFinallyEnter GC warning"),
            "{error}"
        );
        // The first NOTE belongs to ExceptionThrown, outside the GC-warning check.
        let error = tamper(
            "crates/clr-profiler-sys/src/interfaces/icor_profiler_callback.rs",
            "/// NOTE: The profiler should not block here, since the stack may not be in a",
            "///",
        );
        assert!(
            error.contains("ICorProfilerCallback::ExceptionThrown does not emit its IDL comment"),
            "{error}"
        );
        validate(root).unwrap();
    }
}
