// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Independent C++ benchmark comparator generated from the pinned official IDL.
//!
//! The comparator implements every `ICorProfilerCallback*` method declared in
//! `corprof.idl`, so benchmark overhead never depends on the SDK's own bindings.
use crate::Result;
use regex::Regex;
use std::collections::BTreeMap;

/// Module definition keeping the COM entry points out of the import library.
pub(crate) const DEFINITION: &str = "EXPORTS\nDllGetClassObject PRIVATE\nDllCanUnloadNow PRIVATE\n";

const PREFIX: &str = r#"// Generated from pinned corprof.idl; .NET Foundation MIT license.
#include "cor.h"
#include "corprof.h"
#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <cstring>
static const GUID unknown_id = {0,0,0,{0xc0,0,0,0,0,0,0,0x46}};
static const GUID factory_id = {1,0,0,{0xc0,0,0,0,0,0,0,0x46}};
"#;

const PROFILER: &str = r#"class Profiler final : public ICorProfilerCallback11 {
    std::atomic<ULONG> references{1};
    std::atomic<unsigned long long> jit{0};
public:
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void** result) override {
        if (!result) return E_POINTER;
        *result = nullptr;
        bool found = !memcmp(&iid,&unknown_id,sizeof(GUID));
        for (const auto& supported : callback_ids) found |= !memcmp(&iid,&supported,sizeof(GUID));
        if (!found) return E_NOINTERFACE;
        *result = this; AddRef(); return S_OK;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return references.fetch_add(1,std::memory_order_relaxed)+1; }
    ULONG STDMETHODCALLTYPE Release() override { auto n=references.fetch_sub(1,std::memory_order_acq_rel)-1; if (!n) delete this; return n; }
"#;

const INITIALIZE: &str = r#"ICorProfilerInfo5* info=nullptr;
            HRESULT hr=pICorProfilerInfoUnk->QueryInterface(info_id,(void**)&info);
            if (hr<0) return hr;
            const char* selected=std::getenv("SDK_BENCH_JIT");
            hr=info->SetEventMask2(selected && selected[0]=='1' ? COR_PRF_MONITOR_JIT_COMPILATION : 0,0);
            info->Release(); std::puts("BENCH_INITIALIZED"); return hr;"#;

const SUFFIX: &str = r#"};
class Factory final : public IClassFactory {
    std::atomic<ULONG> references{1};
public:
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid,void** result) override {
        if (!result) return E_POINTER; *result=nullptr;
        if (memcmp(&iid,&unknown_id,sizeof(GUID)) && memcmp(&iid,&factory_id,sizeof(GUID))) return E_NOINTERFACE;
        *result=this; AddRef(); return S_OK;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return references.fetch_add(1)+1; }
    ULONG STDMETHODCALLTYPE Release() override { auto n=references.fetch_sub(1)-1; if (!n) delete this; return n; }
    HRESULT STDMETHODCALLTYPE CreateInstance(IUnknown* outer,REFIID iid,void** result) override {
        if (!result) return E_POINTER; *result=nullptr;
        if (outer) return CLASS_E_NOAGGREGATION;
        try { auto profiler=new Profiler; auto hr=profiler->QueryInterface(iid,result); profiler->Release(); return hr; }
        catch (...) { return E_OUTOFMEMORY; }
    }
    HRESULT STDMETHODCALLTYPE LockServer(BOOL) override { return S_OK; }
};
STDAPI DllGetClassObject(REFCLSID clsid,REFIID iid,void** result) {
    if (!result) return E_POINTER; *result=nullptr;
    if (memcmp(&clsid,&profiler_id,sizeof(GUID))) return CLASS_E_CLASSNOTAVAILABLE;
    try { auto factory=new Factory; auto hr=factory->QueryInterface(iid,result); factory->Release(); return hr; }
    catch (...) { return E_OUTOFMEMORY; }
}
STDAPI DllCanUnloadNow() { return S_FALSE; }
"#;

/// Format a textual UUID as a C++ `GUID` initializer.
fn guid(text: &str) -> Result<String> {
    let digits: String = text
        .trim_start_matches('{')
        .trim_end_matches('}')
        .chars()
        .filter(|c| *c != '-')
        .collect();
    if digits.len() != 32 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("invalid interface UUID {text:?}").into());
    }
    let field = |range: std::ops::Range<usize>| &digits[range];
    let bytes = (16..32)
        .step_by(2)
        .map(|i| format!("0x{}", field(i..i + 2).to_ascii_lowercase()))
        .collect::<Vec<_>>()
        .join(",");
    Ok(format!(
        "{{0x{},0x{},0x{},{{{bytes}}}}}",
        field(0..8).to_ascii_lowercase(),
        field(8..12).to_ascii_lowercase(),
        field(12..16).to_ascii_lowercase()
    ))
}

/// Generate the comparator source from the text of the pinned `corprof.idl`.
pub(crate) fn generate(idl: &str) -> Result<String> {
    let idl = idl.replace("\r\n", "\n");
    let idl = Regex::new(r"(?s)/\*.*?\*/|//[^\n]*")?.replace_all(&idl, "");
    let interface = Regex::new(
        r"(?s)\[[^\]]*uuid\(([^)]+)\)[^\]]*\]\s*interface (\w+)\s*:\s*(\w+)\s*\{(.*?)\}",
    )?;
    let attribute = Regex::new(r"\[[^\]]+\]")?;
    let method = Regex::new(r"(?s)HRESULT\s+(\w+)\s*\((.*?)\);")?;
    let mut ids = BTreeMap::new();
    let mut callbacks = Vec::new();
    for captures in interface.captures_iter(&idl) {
        let name = &captures[2];
        ids.insert(name.to_owned(), captures[1].to_owned());
        if name.starts_with("ICorProfilerCallback") {
            let body = attribute.replace_all(&captures[4], "");
            let methods: Vec<_> = method
                .captures_iter(&body)
                .map(|m| (m[1].to_owned(), m[2].to_owned()))
                .collect();
            callbacks.push((name.to_owned(), methods));
        }
    }
    if callbacks.is_empty() {
        return Err("no ICorProfilerCallback interfaces found in corprof.idl".into());
    }
    let id = |name: &str| -> Result<String> {
        guid(
            ids.get(name)
                .ok_or_else(|| format!("corprof.idl does not declare {name}"))?,
        )
    };
    let mut out = String::from(PREFIX);
    out += &format!(
        "static const GUID profiler_id = {};\n",
        guid(crate::clr::CLSID)?
    );
    out += &format!(
        "static const GUID info_id = {};\n",
        id("ICorProfilerInfo5")?
    );
    out += "static const GUID callback_ids[] = {\n";
    for (name, _) in &callbacks {
        out += &format!("{},\n", id(name)?);
    }
    out += "};\n";
    out += PROFILER;
    for (_, methods) in &callbacks {
        for (name, arguments) in methods {
            let body = match name.as_str() {
                "Initialize" => INITIALIZE,
                "Shutdown" => {
                    r#"std::printf("BENCH_SHUTDOWN jit=%llu\n",jit.load(std::memory_order_relaxed)); return S_OK;"#
                }
                "JITCompilationStarted" => {
                    "jit.fetch_add(1,std::memory_order_relaxed); return S_OK;"
                }
                "JITInlining" => "*pfShouldInline=TRUE; return S_OK;",
                "JITCachedFunctionSearchStarted" => "*pbUseCachedFunction=TRUE; return S_OK;",
                "LoadAsNotificationOnly" => "*pbNotificationOnly=FALSE; return S_OK;",
                "InitializeForAttach" => "return E_NOTIMPL;",
                _ => "return S_OK;",
            };
            out +=
                &format!("HRESULT STDMETHODCALLTYPE {name}({arguments}) override {{ {body} }}\n");
        }
    }
    out += SUFFIX;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;
    use std::path::Path;

    #[test]
    fn guid_initializers_match_the_official_layout() {
        assert_eq!(
            guid("176FBED1-A55C-4796-98CA-A9DA0EF883E7").unwrap(),
            "{0x176fbed1,0xa55c,0x4796,{0x98,0xca,0xa9,0xda,0x0e,0xf8,0x83,0xe7}}"
        );
        assert!(guid("176FBED1-A55C-4796-98CA").is_err());
        assert!(guid("176FBED1-A55C-4796-98CA-A9DA0EF883EZ").is_err());
    }

    #[test]
    fn comparator_implements_every_pinned_callback() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        // Git checks the pinned IDL out with the platform's line endings.
        let idl = std::fs::read_to_string(root.join("tests/abi/vendor/corprof.idl"))
            .unwrap()
            .replace("\r\n", "\n");
        let source = generate(&idl).unwrap();
        assert_eq!(source, generate(&idl.replace('\n', "\r\n")).unwrap());
        // Pins the reviewed comparator source: an unintended generator change fails
        // here, and a pinned IDL update intentionally changes this digest.
        let digest: String = sha2::Sha256::digest(source.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            digest,
            "7651cd8f596eaafd4b46e8d850a6e0b459d8709f896aa5bcab70743621ab6826"
        );
        let ids = source.split("callback_ids[] = {\n").nth(1).unwrap();
        let ids = ids.split("};").next().unwrap();
        assert_eq!(
            ids.lines().count(),
            11,
            "ICorProfilerCallback through Callback11"
        );
        for (method, body) in [
            ("Initialize", "SetEventMask2(selected && selected[0]=='1'"),
            ("Shutdown", r#"std::printf("BENCH_SHUTDOWN jit=%llu\n""#),
            ("JITCompilationStarted", "jit.fetch_add(1"),
            ("InitializeForAttach", "return E_NOTIMPL;"),
            ("LoadAsNotificationOnly", "*pbNotificationOnly=FALSE"),
            ("ExceptionThrown", "return S_OK;"),
        ] {
            let start = source
                .find(&format!("HRESULT STDMETHODCALLTYPE {method}("))
                .unwrap_or_else(|| panic!("missing {method}"));
            let end = start + source[start..].find(" }\n").unwrap();
            assert!(source[start..end].contains(body), "{method}");
        }
        let methods = source.matches("HRESULT STDMETHODCALLTYPE ").count();
        assert!(methods > 90, "only {methods} methods generated");
        assert!(source.ends_with("STDAPI DllCanUnloadNow() { return S_FALSE; }\n"));
        assert!(generate("interface IUnknown {}").is_err());
    }
}
