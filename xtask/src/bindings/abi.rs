// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Compare interface identity/order/parameter names to IDL and generate ABI checks.
//!
//! Both the declaration inputs and checked-in COM output must retain IDL parameter
//! spelling. Rust's `r#` escape is syntax, not part of the native identifier.
use super::text::{
    Ordered, apache_generated_header, read_text, repr_list, sorted_files, strip, uncomment,
    write_text,
};
use crate::Result;
use std::path::Path;

type Methods = Vec<(String, Vec<String>)>;

/// Lowercase IID, parent and ordered methods with parameter names.
struct Declaration {
    iid: String,
    parent: String,
    methods: Methods,
}

type Declarations = Ordered<String, Declaration>;

fn native_parameters(arguments: &str) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for argument in arguments.split(',') {
        let argument = strip(argument);
        if argument.is_empty() || argument == "void" {
            continue;
        }
        let name = regex!(r"(\w+)\s*(?:\[\s*\])?$")
            .captures(argument)
            .ok_or_else(|| format!("Unrecognized IDL parameter: {argument}"))?;
        names.push(name[1].to_string());
    }
    Ok(names)
}

fn rust_methods(body: &str) -> Result<Methods> {
    let mut methods = Vec::new();
    for method in
        regex!(r"(?s)(?:pub )?(?:unsafe )?fn (\w+)\((.*?)\)\s*->\s*\w+;").captures_iter(body)
    {
        let mut names = Vec::new();
        for argument in method[2].split(',') {
            if strip(argument).is_empty() || strip(argument) == "&self" {
                continue;
            }
            let name = regex!(r"(?s)^(?:\s*(?:r#)?(\w+)\s*:\s*.+)$")
                .captures(argument)
                .ok_or_else(|| {
                    format!("Unrecognized Rust parameter in {}: {argument}", &method[1])
                })?;
            names.push(name[1].to_string());
        }
        methods.push((method[1].to_string(), names));
    }
    Ok(methods)
}

fn native(root: &Path) -> Result<Declarations> {
    let idl = uncomment(&read_text(&root.join("tests/abi/vendor/corprof.idl"))?);
    let mut native = Declarations::default();
    for interface in
        regex!(r"(?s)\[[^\]]*uuid\(([^)]+)\)[^\]]*\]\s*interface (\w+)\s*:\s*(\w+)\s*\{(.*?)\}")
            .captures_iter(&idl)
    {
        let body = regex!(r"\[[^\]]+\]").replace_all(&interface[4], "");
        let methods = regex!(r"(?s)(?:HRESULT|PVOID)\s+(\w+)\s*\((.*?)\);")
            .captures_iter(&body)
            .map(|method| Ok((method[1].to_string(), native_parameters(&method[2])?)))
            .collect::<Result<Methods>>()?;
        native.insert(
            interface[2].to_string(),
            Declaration {
                iid: interface[1].to_lowercase(),
                parent: interface[3].to_string(),
                methods,
            },
        );
    }
    Ok(native)
}

fn rust(
    directory: &Path,
    suffix: &str,
    pattern: &regex::Regex,
    groups: [usize; 4],
    duplicate: &str,
) -> Result<Declarations> {
    let [iid, name, parent, body] = groups;
    let mut declarations = Declarations::default();
    for file in sorted_files(directory, suffix)? {
        let text = uncomment(&read_text(&file)?);
        for interface in pattern.captures_iter(&text) {
            let interface_name = interface[name].to_string();
            if declarations.contains_key(&interface_name) {
                return Err(format!("{duplicate}: {interface_name}").into());
            }
            declarations.insert(
                interface_name,
                Declaration {
                    iid: interface[iid].to_lowercase(),
                    parent: interface[parent].to_string(),
                    methods: rust_methods(&interface[body])?,
                },
            );
        }
    }
    Ok(declarations)
}

fn slots(native: &Declarations, name: &str) -> Result<usize> {
    if name == "IUnknown" {
        return Ok(3);
    }
    let declaration = native
        .get(name)
        .ok_or_else(|| format!("Missing pinned IDL parent interface: {name}"))?;
    Ok(slots(native, &declaration.parent)? + declaration.methods.len())
}

/// Verify binding inputs and generated wrappers, then emit Rust and C slot checks.
pub(super) fn check(root: &Path) -> Result<()> {
    let native = native(root)?;
    let sys = root.join("crates/clr-profiler-sys");
    let inputs = rust(
        &sys.join("bindings"),
        ".rs.in",
        regex!(
            r#"(?s)#\[uuid\("([^"]+)"\)\]\s*pub unsafe interface (\w+)\s*:\s*(\w+)\s*\{(.*?)\n    \}"#
        ),
        [1, 2, 3, 4],
        "Duplicate declaration",
    )?;
    let generated = rust(
        &sys.join("src/interfaces"),
        ".rs",
        regex!(
            r#"(?s)crate::native_interface!\s*\{\s*(\w+),\s*\w+,\s*(\w+),\s*"([^"]+)",\s*\{(.*?)\}\s*\}"#
        ),
        [3, 1, 2, 4],
        "Duplicate generated interface",
    )?;
    let mut errors = Vec::new();
    for (label, interfaces) in [("binding input", &inputs), ("generated Rust", &generated)] {
        for (name, expected) in native.iter() {
            let Some(actual) = interfaces.get(name) else {
                errors.push(format!("Missing {label}: {name}"));
                continue;
            };
            if actual.iid != expected.iid || actual.parent != expected.parent {
                errors.push(format!("{label} {name}: IID/inheritance differs from IDL"));
            } else if !actual
                .methods
                .iter()
                .map(|(method, _)| method)
                .eq(expected.methods.iter().map(|(method, _)| method))
            {
                errors.push(format!("{label} {name}: method order differs from IDL"));
            } else {
                for ((method, parameters), (_, expected)) in
                    actual.methods.iter().zip(&expected.methods)
                {
                    if parameters != expected {
                        errors.push(format!(
                            "{label} {name}::{method}: expected parameters {}, found {}",
                            repr_list(expected),
                            repr_list(parameters)
                        ));
                    }
                }
            }
        }
    }
    if !errors.is_empty() {
        return Err(errors.join("\n").into());
    }
    let mut tests = String::from(
        "//! Profiling interface identity and slot checks against the pinned corprof.idl.\n#![allow(clippy::manual_bits)] // Eight pointer slots is not a bit count.\nuse clr_profiler_sys::*;\nuse std::mem::{size_of, offset_of};\n#[test]\nfn profiling_interface_identity_and_slots() {\n",
    );
    let mut cpp = String::from(
        "// Compiled against the official native headers by `cargo xtask test-abi`.\n#define CINTERFACE\n#include \"cor.h\"\n#include \"corprof.h\"\n#include <stddef.h>\n#include <stdio.h>\nint main() {\n",
    );
    for (name, declaration) in native.iter() {
        tests.push_str(&format!(
            "assert_eq!(format!(\"{{:?}}\", {name}::IID).to_lowercase(), \"{}\");\n",
            declaration.iid
        ));
        tests.push_str(&format!(
            "assert_eq!(size_of::<{name}VTable>(), {} * size_of::<usize>());\n",
            slots(&native, name)?
        ));
        let first = slots(&native, &declaration.parent)?;
        for (index, (method, _)) in (first..).zip(&declaration.methods) {
            tests.push_str(&format!(
                "assert_eq!(offset_of!({name}VTable, {method}), {index} * size_of::<usize>());\n"
            ));
            cpp.push_str(&format!(
                "if (offsetof({name}Vtbl, {method}) != {index} * sizeof(void*)) return {};\n",
                index + 1
            ));
        }
    }
    cpp.push_str("printf(\"Native CLR vtable layout verified\\n\"); return 0; }\n");
    tests.push_str("}\n");
    let header = apache_generated_header("tests/abi/vendor/corprof.idl") + "\n";
    write_text(
        &sys.join("tests/profiling_abi.rs"),
        &(header.clone() + &tests),
    )?;
    write_text(&root.join("tests/abi/probe.cpp"), &(header + &cpp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameter_names_ignore_raw_identifier_syntax() {
        assert_eq!(
            native_parameters(" ULONG count, BYTE data[ ], void").unwrap(),
            ["count", "data"]
        );
        assert!(native_parameters("ULONG *").is_err());
        let methods = rust_methods(
            "pub fn A(&self, r#type: ULONG,\n  data: *mut u8) -> HRESULT;\nfn B() -> HRESULT;",
        )
        .unwrap();
        assert_eq!(
            methods,
            [
                (
                    "A".to_string(),
                    vec!["type".to_string(), "data".to_string()]
                ),
                ("B".to_string(), Vec::new())
            ]
        );
        assert!(rust_methods("fn C(&self, ULONG) -> HRESULT;").is_err());
        assert!(rust_methods("fn D(&self, *x: ULONG) -> HRESULT;").is_err());
    }
}
