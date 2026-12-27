// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Emit a native layout probe, or import its JSON output as x64 Rust assertions.
use super::text::{Ordered, apache_generated_header, read_text, write_text};
use crate::Result;
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};

/// Audited native structures and their public fields, in ffi.rs declaration order.
fn structures(root: &Path) -> Result<Ordered<String, Vec<String>>> {
    let source = read_text(&root.join("crates/clr-profiler-sys/src/ffi.rs"))?;
    let mut structures = Ordered::default();
    for declared in regex!(r"pub struct (\w+)\s*\{([^{}]*)\}").captures_iter(&source) {
        let name = &declared[1];
        if name.starts_with("COR_")
            || ["ASSEMBLYMETADATA", "OSINFO", "FILETIME", "STATSTG"].contains(&name)
        {
            let fields = regex!(r"pub (\w+|r#\w+):")
                .captures_iter(&declared[2])
                .map(|field| field[1].to_string())
                .collect();
            structures.insert(name.to_string(), fields);
        }
    }
    for name in [
        "GUID",
        "LARGE_INTEGER",
        "ULARGE_INTEGER",
        "FunctionIDOrClientID",
    ] {
        structures.insert(name.to_string(), Vec::new());
    }
    Ok(structures)
}

/// Write the C++ probe that prints native size, alignment and offsets as JSON.
pub(super) fn probe(root: &Path) -> Result<()> {
    let mut output = String::from(
        "// Prints native structure layouts as JSON for `cargo xtask test-abi`.\n#include \"cor.h\"\n#include \"corprof.h\"\n#include <stdio.h>\n#include <stddef.h>\nint main() { puts(\"{\");\n",
    );
    for (index, (name, fields)) in structures(root)?.iter().enumerate() {
        let comma = if index == 0 { "" } else { "," };
        output.push_str(&format!(
            "printf(\"{comma}\\\"{name}\\\":{{\\\"size\\\":%zu,\\\"align\\\":%zu,\\\"fields\\\":{{\", sizeof({name}), alignof({name}));\n"
        ));
        for (index, field) in fields.iter().enumerate() {
            let comma = if index == 0 { "" } else { "," };
            let native = field.strip_prefix("r#").unwrap_or(field);
            output.push_str(&format!(
                "printf(\"{comma}\\\"{field}\\\":%zu\", offsetof({name}, {native}));\n"
            ));
        }
        output.push_str("printf(\"}}\");\n");
    }
    output.push_str("puts(\"}\"); return 0; }\n");
    let header = apache_generated_header("crates/clr-profiler-sys/src/ffi.rs") + "\n";
    write_text(
        &root.join("tests/abi/structure-probe.cpp"),
        &(header + &output),
    )
}

fn integer<'a>(record: &'a Value, name: &str, key: &str) -> Result<&'a serde_json::Number> {
    match record.get(key) {
        Some(Value::Number(number)) if number.is_u64() => Ok(number),
        other => {
            Err(format!("{name}.{key} must be a non-negative integer, found {other:?}").into())
        }
    }
}

/// Convert probe JSON into Rust layout assertions.
///
/// Structures and fields are emitted in ffi.rs order, which is also the probe's
/// output order. Both the structure and per-structure field sets must match.
pub(super) fn import(root: &Path, json: &Path) -> Result<()> {
    let structures = structures(root)?;
    let layout: Value = serde_json::from_str(&read_text(json)?)
        .map_err(|error| format!("{}: {error}", json.display()))?;
    let layout = layout
        .as_object()
        .ok_or_else(|| format!("{} must contain a JSON object", json.display()))?;
    let expected: BTreeSet<&str> = structures.iter().map(|(name, _)| name.as_str()).collect();
    let actual: BTreeSet<&str> = layout.keys().map(String::as_str).collect();
    if expected != actual {
        return Err(format!(
            "{} structures differ from ffi.rs: missing {:?}, unexpected {:?}",
            json.display(),
            expected.difference(&actual).collect::<Vec<_>>(),
            actual.difference(&expected).collect::<Vec<_>>()
        )
        .into());
    }
    let mut output = String::from(
        "//! Native structure layouts measured from the MSVC x64 headers.\n#![cfg(target_pointer_width = \"64\")]\nuse clr_profiler_sys::*;\nuse std::mem::{size_of,align_of,offset_of};\n#[test]\nfn native_x64_structure_layouts() {\n",
    );
    for (name, fields) in structures.iter() {
        let record = &layout[name];
        output.push_str(&format!(
            "assert_eq!(size_of::<{name}>(), {});\nassert_eq!(align_of::<{name}>(), {});\n",
            integer(record, name, "size")?,
            integer(record, name, "align")?
        ));
        let offsets = record
            .get("fields")
            .and_then(Value::as_object)
            .ok_or_else(|| format!("{name}.fields must be a JSON object"))?;
        let expected: BTreeSet<&str> = fields.iter().map(String::as_str).collect();
        let actual: BTreeSet<&str> = offsets.keys().map(String::as_str).collect();
        if expected != actual {
            return Err(format!(
                "{name} fields differ from ffi.rs: expected {expected:?}, found {actual:?}"
            )
            .into());
        }
        for field in fields {
            let offset = integer(&record["fields"], name, field)?;
            output.push_str(&format!(
                "assert_eq!(offset_of!({name}, {field}), {offset});\n"
            ));
        }
    }
    output.push_str("}\n");
    let header = apache_generated_header("tests/abi/windows-x64-layout.json") + "\n";
    write_text(
        &root.join("crates/clr-profiler-sys/tests/structures_abi.rs"),
        &(header + &output),
    )
}
