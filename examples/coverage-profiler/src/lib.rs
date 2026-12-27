// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Method-entry coverage for RuntimeFixture, using its managed counter as a probe.
//! Only public SDK APIs are used.
use clr_profiler::{
    il::{Instruction, MethodEditor, Signature},
    prelude::*,
};
#[derive(Default)]
struct Coverage;
impl Profiler for Coverage {
    fn initialize(&self, ctx: &ProfilerContext<'_>) -> Result {
        println!("SDK_INITIALIZED runtime={}", ctx.runtime_info().version);
        ctx.set_event_mask(EventMask::JIT_COMPILATION | EventMask::DISABLE_INLINING)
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
        let probe = metadata.find_method("RuntimeFixture.Program", "Hit")?;
        if probe.signature != [0, 0, 1] {
            return Err(Error::InvalidInput("probe must be static void()"));
        }
        Signature::parse(&method.signature).map_err(|_| Error::InvalidInput("method signature"))?;
        let class = metadata.find_type("RuntimeFixture.Program")?;
        let methods = metadata.methods(class)?;
        if !methods.iter().any(|m| m.token == probe.token) {
            return Err(Error::InvalidState);
        }
        // SAFETY: the parent and signature were resolved in the current live module.
        let reference = unsafe { metadata.define_member_ref(class, "Hit", &probe.signature) }?;
        let string = metadata.define_user_string("clr-profiler-sdk coverage")?;
        let bytes = ctx.il_body()?;
        let mut editor =
            MethodEditor::parse(&bytes).map_err(|_| Error::InvalidInput("method body"))?;
        let labels: Vec<_> = editor.labels().collect();
        // Exercise relocation with a larger interior block. Nops do not alter stack
        // or control-flow semantics. They are for this validation example only.
        editor
            .insert_before(labels[labels.len() / 2], vec![Instruction::nop(); 200])
            .map_err(|_| Error::InvalidInput("relocation"))?;
        editor
            .insert_before(labels[0], [Instruction::call(reference)])
            .map_err(|_| Error::InvalidInput("entry probe"))?;
        let body = editor
            .emit(editor.max_stack())
            .map_err(|_| Error::InvalidInput("emission"))?;
        // SAFETY: the no-argument void probe preserves stack height. Existing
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
