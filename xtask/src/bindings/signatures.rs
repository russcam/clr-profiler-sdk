// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Compare ABI argument classes against pinned native declarations.
//!
//! Checks scalar width versus pointer passing, plus exact argument counts. This is
//! independent of vtable offsets; e.g. ULONG and ULONG* have different x64 ABIs.
//! Pointee semantics and struct fields additionally need native layout tests/audit.
use super::text::{
    Ordered, apache_generated_header, read_text, remove_sal, repr_list, sorted_files, strip,
    uncomment, words, write_text,
};
use crate::Result;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

/// Method name, raw argument text and return type.
type Method = (String, String, String);

const POINTER_ALIASES: &[&str] = &[
    "LPCBYTE",
    "LPCWSTR",
    "LPWSTR",
    "LPVOID",
    "PVOID",
    "LPCVOID",
    "REFIID",
    "REFGUID",
    "REFCLSID",
    "LPCGUID",
    "HANDLE",
    "HCORENUM",
    "PCCOR_SIGNATURE",
    "PCOR_SIGNATURE",
    "ObjectHandleID",
];

const NATIVE_SIZES: &[(&str, &str)] = &[
    ("void", "void"),
    ("HRESULT", "32"),
    ("BOOL", "32"),
    ("BYTE", "8"),
    ("UINT8", "8"),
    ("WCHAR", "16"),
    ("USHORT", "16"),
    ("WORD", "16"),
    ("UINT", "32"),
    ("UINT32", "32"),
    ("DWORD", "32"),
    ("ULONG", "32"),
    ("ULONG32", "32"),
    ("LONG", "32"),
    ("int", "32"),
    ("UINT64", "64"),
    ("ULONG64", "64"),
    ("ULONGLONG", "64"),
    ("LARGE_INTEGER", "64"),
    ("ULARGE_INTEGER", "64"),
    ("UINT_PTR", "ptr"),
    ("ULONG_PTR", "ptr"),
    ("SIZE_T", "ptr"),
    ("EVENTPIPE_PROVIDER", "ptr"),
    ("EVENTPIPE_EVENT", "ptr"),
    ("EVENTPIPE_SESSION", "64"),
    ("COR_PRF_EVENTPIPE_PROVIDER_CONFIG", "struct"),
];

const PREAMBLE: &str =
    "// cor.h's DECLARE_INTERFACE_ C form does not repeat inherited methods. Exercise
// the C++ compiler's real inherited vtables instead of that incomplete C form.
#include \"cor.h\"
#include <stdio.h>
#include <string.h>
static size_t observed;
template<class I, class R, class... A>
bool check_slot(I* instance, R (STDMETHODCALLTYPE I::*)(A...), size_t slot) {
    void** vtable;
    memcpy(&vtable, instance, sizeof(vtable));
    using Entry = R (STDMETHODCALLTYPE *)(I*, A...);
    observed = static_cast<size_t>(-1);
    reinterpret_cast<Entry>(vtable[slot])(instance, A{}...);
    return observed == slot;
}
";

fn native_class(declaration: &str) -> String {
    let declaration = words(declaration);
    let Some(&ty) = declaration.first() else {
        return "void".to_string();
    };
    if declaration == ["void"] {
        return "void".to_string();
    }
    if declaration
        .iter()
        .any(|word| word.contains('*') || word.contains('['))
    {
        return "ptr".to_string();
    }
    if POINTER_ALIASES.contains(&ty)
        || ty.ends_with("ID")
        || [
            "FunctionIDOrClientID",
            "COR_PRF_FRAME_INFO",
            "COR_PRF_ELT_INFO",
        ]
        .contains(&ty)
        || ["ObjectCallback", "ObjectReferenceCallback"].contains(&ty)
    {
        return "ptr".to_string();
    }
    if let Some((_, size)) = NATIVE_SIZES.iter().find(|(name, _)| *name == ty) {
        return size.to_string();
    }
    if ty.starts_with("md") || ty.starts_with("COR_PRF_") || ty.starts_with("Cor") {
        return "32".to_string();
    }
    format!("?{ty}")
}

struct RustTypes<'a> {
    interfaces: HashSet<&'a str>,
    aliases: &'a HashMap<String, String>,
}

impl RustTypes<'_> {
    fn class(&self, ty: &str) -> String {
        let ty = strip(ty);
        if ty.starts_with('*') || ty.starts_with("Option<") || self.interfaces.contains(ty) {
            return "ptr".to_string();
        }
        match ty {
            "usize" | "isize" => return "ptr".to_string(),
            "u8" | "i8" | "u16" | "i16" | "u32" | "i32" | "u64" | "i64" => {
                return ty[1..].to_string();
            }
            "()" => return "void".to_string(),
            "HRESULT" => return "32".to_string(),
            "COR_PRF_EVENTPIPE_PROVIDER_CONFIG" => return "struct".to_string(),
            "LARGE_INTEGER" | "ULARGE_INTEGER" => return "64".to_string(),
            "ObjectCallback" => return "ptr".to_string(),
            _ => {}
        }
        if let Some(alias) = self.aliases.get(ty) {
            if alias.contains("fn(") || alias.contains("fn (") {
                return "ptr".to_string();
            }
            return self.class(alias);
        }
        if ty.starts_with("md") || ty.starts_with("COR_PRF_") || ty.starts_with("Cor") {
            return "32".to_string();
        }
        format!("?{ty}")
    }
}

/// Pinned corprof.idl and cor.h methods per interface, plus cor.h parents.
struct Native {
    methods: Ordered<String, Vec<Method>>,
    parents: HashMap<String, String>,
    guids: HashMap<String, String>,
}

/// Python `int(literal, 0)`: surrounding whitespace and one sign are accepted.
fn python_int(literal: &str) -> Result<i128> {
    let text = strip(literal);
    let (negative, digits) = match text.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    super::constants::parse_int(digits)
        .map(|value| if negative { -value } else { value })
        .ok_or_else(|| format!("Unrecognized GUID field: {literal}").into())
}

fn hex_field(value: i128, width: usize) -> String {
    if value < 0 {
        format!(
            "-{:0width$x}",
            value.unsigned_abs(),
            width = width.saturating_sub(1)
        )
    } else {
        format!("{value:0width$x}")
    }
}

fn native(root: &Path) -> Result<Native> {
    let vendor = root.join("tests/abi/vendor");
    let idl = uncomment(&read_text(&vendor.join("corprof.idl"))?);
    let idl = regex!(r"\[[^\]]+\]").replace_all(&idl, "");
    let mut methods = Ordered::default();
    for interface in regex!(r"(?s)interface (\w+)\s*:\s*\w+\s*\{(.*?)\}").captures_iter(&idl) {
        let declared = regex!(r"(?s)(HRESULT|PVOID)\s+(\w+)\s*\((.*?)\);")
            .captures_iter(&interface[2])
            .map(|method| {
                (
                    method[2].to_string(),
                    method[3].to_string(),
                    method[1].to_string(),
                )
            })
            .collect();
        methods.insert(interface[1].to_string(), declared);
    }
    let cor = remove_sal(&uncomment(&read_text(&vendor.join("cor.h"))?));
    for interface in
        regex!(r"(?s)DECLARE_INTERFACE_\((\w+),\s*\w+\)\s*\{(.*?)\n\};").captures_iter(&cor)
    {
        let declared =
            regex!(r"(?s)STDMETHOD\s*(?:_\(([^,]+),\s*(\w+)\)|\((\w+)\))\s*\((.*?)\)\s*PURE")
                .captures_iter(&interface[2])
                .map(|method| {
                    let name = method
                        .get(2)
                        .or(method.get(3))
                        .map_or("", |name| name.as_str());
                    let returns = match method.get(1).map_or("", |returns| returns.as_str()) {
                        "" => "HRESULT",
                        returns => returns,
                    };
                    (name.to_string(), method[4].to_string(), returns.to_string())
                })
                .collect();
        methods.insert(interface[1].to_string(), declared);
    }
    let parents = regex!(r"DECLARE_INTERFACE_\((\w+),\s*(\w+)\)")
        .captures_iter(&cor)
        .map(|captures| (captures[1].to_string(), captures[2].to_string()))
        .collect();
    let mut guids = HashMap::new();
    for guid in regex!(r"EXTERN_GUID\(IID_(\w+),([^;]+)\);").captures_iter(&cor) {
        let parts = guid[2]
            .split(',')
            .map(python_int)
            .collect::<Result<Vec<_>>>()?;
        if parts.len() != 11 {
            return Err(format!("Unrecognized GUID for {}", &guid[1]).into());
        }
        let tail: String = parts[5..].iter().map(|part| hex_field(*part, 2)).collect();
        guids.insert(
            guid[1].to_string(),
            format!(
                "{}-{}-{}-{}{}-{tail}",
                hex_field(parts[0], 8),
                hex_field(parts[1], 4),
                hex_field(parts[2], 4),
                hex_field(parts[3], 2),
                hex_field(parts[4], 2)
            ),
        );
    }
    Ok(Native {
        methods,
        parents,
        guids,
    })
}

impl Native {
    fn interface(&self, name: &str) -> Result<&[Method]> {
        self.methods
            .get(name)
            .map(Vec::as_slice)
            .ok_or_else(|| format!("Missing native interface: {name}").into())
    }

    fn parent(&self, name: &str) -> Result<&str> {
        self.parents
            .get(name)
            .map(String::as_str)
            .ok_or_else(|| format!("Missing native parent for {name}").into())
    }

    fn slots(&self, name: &str) -> Result<usize> {
        if name == "IUnknown" {
            return Ok(3);
        }
        Ok(self.slots(self.parent(name)?)? + self.interface(name)?.len())
    }

    fn inherited(&self, name: &str) -> Result<Vec<&Method>> {
        if name == "IUnknown" {
            return Ok(Vec::new());
        }
        let mut methods = self.inherited(self.parent(name)?)?;
        methods.extend(self.interface(name)?);
        Ok(methods)
    }
}

/// Audit every binding input against native argument classes, then emit
/// metadata slot checks for Rust and the C++ compiler's real vtables.
pub(super) fn audit(root: &Path) -> Result<()> {
    let native = native(root)?;
    let aliases: HashMap<String, String> = regex!(r"pub type (\w+)\s*=\s*([^;]+);")
        .captures_iter(&read_text(
            &root.join("crates/clr-profiler-sys/src/ffi.rs"),
        )?)
        .map(|alias| (alias[1].to_string(), alias[2].to_string()))
        .collect();
    let mut interfaces: HashSet<&str> = native
        .methods
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    interfaces.extend(["IUnknown", "IStream", "IMethodMalloc"]);
    let types = RustTypes {
        interfaces,
        aliases: &aliases,
    };
    let mut errors = Vec::new();
    let mut metadata = Vec::new();
    for path in sorted_files(&root.join("crates/clr-profiler-sys/bindings"), ".rs.in")? {
        let text = uncomment(&read_text(&path)?);
        for declared in
            regex!(r#"#\[uuid\("([^"]+)"\)\]\s*pub unsafe interface (\w+)"#).captures_iter(&text)
        {
            let (guid, name) = (&declared[1], &declared[2]);
            if let Some(native_guid) = native.guids.get(name)
                && guid.to_lowercase() != *native_guid
            {
                errors.push(format!(
                    "{name}: GUID {guid} differs from native {native_guid}"
                ));
            }
        }
        for interface in
            regex!(r"(?s)pub unsafe interface (\w+): \w+\s*\{(.*?)\n    \}").captures_iter(&text)
        {
            let name = &interface[1];
            let Some(expected) = native.methods.get(name) else {
                continue;
            };
            if name.starts_with("IMetaData") || name == "IMapToken" {
                metadata.push(name.to_string());
            }
            let declared: Vec<Method> =
                regex!(r"(?s)(?:pub )?(?:unsafe )?fn (\w+)\((.*?)\)\s*(?:->\s*([^;]+))?;")
                    .captures_iter(&interface[2])
                    .map(|method| {
                        let returns = method.get(3).map_or("()", |returns| returns.as_str());
                        (
                            method[1].to_string(),
                            method[2].to_string(),
                            returns.to_string(),
                        )
                    })
                    .collect();
            let declared_names: Vec<&str> =
                declared.iter().map(|(name, ..)| name.as_str()).collect();
            let expected_names: Vec<&str> =
                expected.iter().map(|(name, ..)| name.as_str()).collect();
            if declared_names != expected_names {
                errors.push(format!(
                    "{name}: method order differs\nRust {}\nNative {}",
                    repr_list(&declared_names),
                    repr_list(&expected_names)
                ));
                continue;
            }
            for ((method, arguments, returns), (_, native_arguments, native_returns)) in
                declared.iter().zip(expected)
            {
                let rust_arguments = arguments
                    .replace("&self", "")
                    .split(',')
                    .filter(|argument| !strip(argument).is_empty())
                    .map(|argument| {
                        strip(argument)
                            .split_once(':')
                            .map(|(_, ty)| ty.to_string())
                            .ok_or_else(|| format!("{name}::{method}: untyped argument {argument}"))
                    })
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let mut actual: Vec<String> =
                    rust_arguments.iter().map(|ty| types.class(ty)).collect();
                actual.push(types.class(returns));
                let mut expected_classes: Vec<String> = native_arguments
                    .split(',')
                    .filter(|argument| !strip(argument).is_empty() && strip(argument) != "void")
                    .map(native_class)
                    .collect();
                expected_classes.push(native_class(native_returns));
                if actual != expected_classes {
                    errors.push(format!(
                        "{name}::{method}: Rust {}, native {}",
                        repr_list(&actual),
                        repr_list(&expected_classes)
                    ));
                }
                // A native function typedef decays to a callback address. A pointer to
                // Rust's already-pointer fn alias would instead pass address storage.
                for argument in &rust_arguments {
                    let pointer = strip(argument);
                    let pointee = regex!(r"^\*(?:const|mut)\s+").replace(pointer, "");
                    if pointee != pointer
                        && aliases
                            .get(pointee.as_ref())
                            .is_some_and(|alias| alias.contains("extern \"system\" fn"))
                    {
                        errors.push(format!(
                            "{name}::{method}: pointer to function-pointer alias {argument}"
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
        "//! Metadata interface slot checks against the pinned cor.h.\n#![allow(clippy::manual_bits)] // Eight pointer slots is not a bit count.\nuse clr_profiler_sys::*;\nuse std::mem::{size_of, offset_of};\n#[test]\nfn metadata_interface_layout() {\n",
    );
    let mut cpp = String::from(PREAMBLE);
    for name in &metadata {
        cpp.push_str(&format!(
            "class Probe{name} final : public {name} {{ public:\n"
        ));
        cpp.push_str("HRESULT STDMETHODCALLTYPE QueryInterface(REFIID, void**) override { return E_NOTIMPL; }\nULONG STDMETHODCALLTYPE AddRef() override { return 1; }\nULONG STDMETHODCALLTYPE Release() override { return 1; }\n");
        for (index, (method, arguments, returns)) in (3..).zip(native.inherited(name)?) {
            let result = if strip(returns) == "void" {
                ""
            } else {
                "return {};"
            };
            cpp.push_str(&format!(
                "{returns} STDMETHODCALLTYPE {method}({arguments}) override {{ observed = {index}; {result} }}\n"
            ));
        }
        cpp.push_str("};\n");
    }
    cpp.push_str("int main() {\n");
    for name in &metadata {
        let guid = native
            .guids
            .get(name)
            .ok_or_else(|| format!("Missing native IID for {name}"))?;
        cpp.push_str(&format!(
            "Probe{name} object{name}; {name}* pointer{name} = &object{name};\n"
        ));
        tests.push_str(&format!(
            "assert_eq!(format!(\"{{:?}}\", {name}::IID).to_lowercase(), \"{guid}\");\n"
        ));
        tests.push_str(&format!(
            "assert_eq!(size_of::<{name}VTable>(), {} * size_of::<usize>());\n",
            native.slots(name)?
        ));
        let first = native.slots(native.parent(name)?)?;
        for (index, (method, ..)) in (first..).zip(native.interface(name)?) {
            tests.push_str(&format!(
                "assert_eq!(offset_of!({name}VTable, {method}), {index} * size_of::<usize>());\n"
            ));
            cpp.push_str(&format!(
                "if (!check_slot(pointer{name}, &{name}::{method}, {index})) {{ printf(\"{name}::{method}: reached slot %zu, expected {index}\\n\", observed); return {}; }}\n",
                index + 1
            ));
        }
    }
    tests.push_str("}\n");
    cpp.push_str("return 0; }\n");
    let header = apache_generated_header("tests/abi/vendor/cor.h") + "\n";
    write_text(
        &root.join("crates/clr-profiler-sys/tests/metadata_abi.rs"),
        &(header.clone() + &tests),
    )?;
    write_text(&root.join("tests/abi/metadata-probe.cpp"), &(header + &cpp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_classes_follow_declaration_shape() {
        assert_eq!(native_class(" void "), "void");
        assert_eq!(native_class(""), "void");
        assert_eq!(native_class("const WCHAR *name"), "ptr");
        assert_eq!(native_class("BYTE data[]"), "ptr");
        assert_eq!(native_class("ULONG count"), "32");
        assert_eq!(native_class("ClassID classId"), "ptr");
        assert_eq!(native_class("mdToken token"), "32");
        assert_eq!(native_class("Unknown value"), "?Unknown");
        let aliases = HashMap::from([
            ("ULONG".to_string(), "u32".to_string()),
            (
                "Callback".to_string(),
                "unsafe extern \"system\" fn()".to_string(),
            ),
        ]);
        let types = RustTypes {
            interfaces: HashSet::from(["IUnknown"]),
            aliases: &aliases,
        };
        assert_eq!(types.class(" ULONG "), "32");
        assert_eq!(types.class("Callback"), "ptr");
        assert_eq!(types.class("IUnknown"), "ptr");
        assert_eq!(types.class("*const u8"), "ptr");
        assert_eq!(types.class("()"), "void");
        assert_eq!(types.class("Missing"), "?Missing");
    }

    #[test]
    fn guid_fields_format_like_python() {
        assert_eq!(hex_field(0x7396, 4), "7396");
        assert_eq!(hex_field(0x16, 2), "16");
        assert_eq!(hex_field(0, 8), "00000000");
        assert_eq!(hex_field(-1, 8), "-0000001");
        assert_eq!(python_int(" 0x00 ").unwrap(), 0);
        assert_eq!(python_int("\n0xA6 ").unwrap(), 0xa6);
        assert_eq!(python_int("-0x1").unwrap(), -1);
        assert!(python_int("09").is_err());
        assert!(python_int("- 1").is_err());
    }
}
