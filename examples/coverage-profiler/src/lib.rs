// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Method-entry coverage for RuntimeFixture, using its managed counter as a probe.
//! Only public SDK APIs are used.
use clr_profiler::{
    Error, Result,
    il::{Instruction, MethodEditor, Probe, Signature},
    prelude::*,
};
struct Coverage;
impl Profiler for Coverage {
    fn initialize(ctx: &ProfilerContext<'_>) -> Result<Self> {
        println!("SDK_INITIALIZED runtime={}", ctx.runtime_info().version);
        ctx.set_event_mask(EventMask::JIT_COMPILATION | EventMask::DISABLE_INLINING)?;
        Ok(Self)
    }
    fn jit_compilation_started(&self, ctx: &JitContext<'_>, _: JitCompilationStarted) -> Result {
        let Ok(method) = ctx.method() else {
            return Ok(());
        };
        if method.type_name.as_str() != "RuntimeFixture.Program"
            || method.name.as_str() != "CoverageWork"
        {
            return Ok(());
        }
        let metadata = ctx.metadata()?;
        let probe = metadata
            .find_method("RuntimeFixture.Program", "Hit")?
            .ok_or(Error::InvalidInput("the fixture has no Hit probe"))?;
        let Signature::Method(hit) = Signature::parse(&probe.signature)? else {
            return Err(Error::InvalidInput("Hit has no method signature"));
        };
        Signature::parse(&method.signature)?;
        let class = metadata
            .find_type("RuntimeFixture.Program")?
            .ok_or(Error::InvalidInput("the fixture has no Program type"))?;
        let methods = metadata.methods(class)?;
        if !methods.iter().any(|m| m.token == probe.token) {
            return Err(Error::InvalidInput("the probe is not a method of Program"));
        }
        // A name the module does not define is an ordinary outcome, not an error.
        println!(
            "SDK_COVERAGE_LOOKUPS missing_type={:?} missing_method={:?} method_of_missing_type={:?}",
            metadata.find_type("RuntimeFixture.Missing")?,
            metadata
                .find_method("RuntimeFixture.Program", "Missing")?
                .map(|m| m.token),
            metadata
                .find_method("RuntimeFixture.Missing", "Hit")?
                .map(|m| m.token),
        );
        // SAFETY: the parent and signature were resolved in the current live module.
        let reference = unsafe { metadata.define_member_ref(class, "Hit", &probe.signature) }?;
        let string = metadata.define_user_string("clr-profiler-sdk coverage")?;
        let bytes = ctx.il_body()?;
        let mut editor = MethodEditor::parse(&bytes)?;
        let labels: Vec<_> = editor.labels().collect();
        // Exercise relocation with a larger interior block. Nops do not alter stack
        // or control-flow semantics. They are for this validation example only.
        editor.insert_before(labels[labels.len() / 2], vec![Instruction::nop(); 200])?;
        // A probe is checked against the signature of what it calls: this fails unless
        // Hit takes nothing from the stack and leaves nothing on it.
        let hit = Probe::builder()
            .call(Instruction::call(reference), &hit)?
            .build()?;
        editor.insert_probe_before(labels[0], &hit)?;
        let body = editor.emit()?;
        // SAFETY: the probe is built from the signature that the member reference was
        // defined with, so the editor keeps the stack balanced and bounded. Existing
        // locals/tokens/prefixes/branches/EH regions are preserved by the editor.
        unsafe { ctx.set_il(&body) }?;
        println!(
            "SDK_COVERAGE_INSTRUMENTED methods={} string={string:x}",
            methods.len()
        );
        Ok(())
    }
    fn shutdown(&self) -> Result {
        println!("SDK_SHUTDOWN");
        Ok(())
    }
}
export_profiler!(Coverage, clsid = "B74E3B42-182D-4E43-89C0-37E954B81820");
