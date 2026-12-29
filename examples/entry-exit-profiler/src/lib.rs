// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Cross-assembly entry/normal-exit probes implemented in a Reflection.Emit module.
//! Build and enable the accompanying managed startup hook before running the fixture.
use clr_profiler::{
    AssemblyMetadata, Error, Result, Token,
    il::{
        DecodedInstruction, InsertPolicy, Instruction, Method, MethodEditor, Opcode, Probe,
        Signature, decode_instructions,
    },
    prelude::*,
};
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};

const PROBES: &str = "Sdk.DynamicProbes";
const PROBE_TYPE: &str = "Sdk.DynamicProbes.Hooks";
const VOID_METHOD: &[u8] = &[0, 0, 1]; // default calling convention, zero args, void

struct EntryExitProfiler {
    probe_assembly: OnceLock<AssemblyMetadata>,
    dump_il: bool,
    rewrites: AtomicUsize,
}

impl Profiler for EntryExitProfiler {
    fn initialize(ctx: &ProfilerContext<'_>) -> Result<Self> {
        println!("SDK_INITIALIZED runtime={}", ctx.runtime_info().version);
        ctx.set_event_mask(
            EventMask::MODULE_LOADS | EventMask::JIT_COMPILATION | EventMask::DISABLE_INLINING,
        )?;
        Ok(Self {
            probe_assembly: OnceLock::new(),
            dump_il: std::env::var("CLR_ENTRY_EXIT_DUMP_IL").as_deref() == Ok("1"),
            rewrites: AtomicUsize::new(0),
        })
    }

    fn module_load_finished(&self, ctx: &ModuleContext<'_>, event: ModuleLoadFinished) -> Result {
        if event.status.is_err() {
            return Ok(());
        }
        let Ok(metadata) = ctx.metadata() else {
            return Ok(());
        };
        let Ok(Some(assembly)) = metadata.assembly() else {
            return Ok(());
        };
        if assembly.name == PROBES {
            // Store only an owned identity. The startup hook roots the dynamic
            // assembly for the process lifetime; retaining a CLR ID would not.
            println!(
                "SDK_PROBE_MODULE name={} version={}",
                assembly.name, assembly.version
            );
            self.probe_assembly
                .set(assembly)
                .map_err(|_| Error::InvalidState("the probe assembly was already recorded"))?;
        }
        Ok(())
    }

    fn jit_compilation_started(
        &self,
        ctx: &JitContext<'_>,
        event: JitCompilationStarted,
    ) -> Result {
        if !event.safe_to_block {
            return Ok(());
        }
        let Ok(method) = ctx.method() else {
            return Ok(());
        };
        if method.type_name != "EntryExitFixture.Program" || method.name != "Target" {
            return Ok(());
        }
        let metadata = ctx.metadata()?;
        if !metadata
            .assembly()?
            .is_some_and(|a| a.name == "EntryExitFixture")
        {
            return Ok(());
        }
        if method.signature != [0, 1, 8, 8] {
            // static int32(int32), no generics
            return Err(Error::InvalidInput("expected static int Target(int)"));
        }
        let Some(assembly) = self.probe_assembly.get() else {
            eprintln!("SDK_PROBES_UNAVAILABLE: enable the managed startup hook");
            return Ok(());
        };
        // SAFETY: the hook creates this exact public, noncollectible assembly,
        // type and two static void() methods before Main, and registers a resolver
        // for its exact identity. No user locks span these metadata operations.
        let (enter, exit) = unsafe {
            let assembly_ref = metadata.define_assembly_ref(assembly)?;
            let type_ref = metadata.define_type_ref(assembly_ref, PROBE_TYPE)?;
            (
                metadata.define_member_ref(type_ref, "Enter", VOID_METHOD)?,
                metadata.define_member_ref(type_ref, "Exit", VOID_METHOD)?,
            )
        };
        let original = ctx.il_body()?;
        let Some((body, returns)) = rewrite(&original, enter, exit)? else {
            return Ok(()); // A repeated JIT callback must not stack probes.
        };
        if self.dump_il {
            // Runtime snapshots are owned; logging occurs after native operations
            // release their gate. The emitted body is decoded entirely in Rust.
            for (title, bytes) in [("Before", original.as_slice()), ("After", body.as_slice())] {
                let parsed = Method::parse(bytes)?;
                println!("{}", metadata.il_listing(title, &parsed, &method)?);
            }
            // Structured rows let the integration harness independently compare
            // original offsets/opcodes/bytes against managed reflection.
            print_il("before", &ctx.il_instructions()?);
            print_il("after", &decode_instructions(&body)?);
        }
        // SAFETY: selection validates the fixture's nongeneric static signature.
        // Enter and Exit are probes built from the static void() signature that their
        // references were defined with, so an int32 already on the stack at ret stays
        // there and the stack bound of the method is still enough. The editor keeps
        // locals, branch/switch destinations and EH boundaries; tailcall/jmp are
        // rejected. The helper stays live/resolvable through managed shutdown.
        unsafe { ctx.set_il(&body) }?;
        self.rewrites.fetch_add(1, Ordering::Relaxed);
        println!("SDK_ENTRY_EXIT_INSTRUMENTED returns={returns} enter={enter} exit={exit}");
        Ok(())
    }

    fn shutdown(&self) -> Result {
        println!(
            "SDK_SHUTDOWN rewrites={}",
            self.rewrites.load(Ordering::Relaxed)
        );
        Ok(())
    }
}

fn print_il(phase: &str, instructions: &[DecodedInstruction]) {
    for decoded in instructions {
        let instruction = &decoded.instruction;
        println!(
            "SDK_IL phase={phase} offset=0x{:04x} opcode={} operand={:?} bytes={:02x?}",
            decoded.offset,
            instruction.opcode.name,
            instruction.operand,
            instruction.to_bytes(),
        );
    }
}

fn rewrite(original: &[u8], enter: Token, exit: Token) -> Result<Option<(Vec<u8>, usize)>> {
    let mut editor = MethodEditor::parse(original)?;
    let labels: Vec<_> = editor.labels().collect();
    let first = *labels.first().ok_or(Error::InvalidInput("empty method"))?;
    if editor.instruction(first) == Some(&Instruction::call(enter)) {
        return Ok(None);
    }
    let Signature::Method(void) = Signature::parse(VOID_METHOD)? else {
        return Err(Error::InvalidInput("probe signature is not a method's"));
    };
    let probe = |method: Token| {
        Probe::builder()
            .call(Instruction::call(method), &void)?
            .build()
    };
    let (enter, exit) = (probe(enter)?, probe(exit)?);
    let mut returns = 0;
    for label in labels {
        let instruction = editor
            .instruction(label)
            .ok_or(Error::InvalidInput("label has no instruction"))?;
        if instruction.opcode == Opcode::TAILCALL || instruction.opcode == Opcode::JMP {
            return Err(Error::Unsupported("tail calls and jmp in this example"));
        }
        if instruction.opcode == Opcode::RET {
            // Exit takes the place of the ret: branches and leaves that went to the
            // ret go to the call, and the call is in the exception regions that the
            // ret is in. A plain insertion before the ret would let them skip it.
            editor.insert_probe_before_with(label, InsertPolicy::ATTACHED, &exit)?;
            returns += 1;
        }
    }
    if returns == 0 {
        return Err(Error::Unsupported("method without normal returns"));
    }
    // Existing branches to the first original instruction skip Enter on loop
    // iterations. Entry is outside original protected regions.
    editor.insert_probe_before(first, &enter)?;
    let body = editor.emit()?;
    Ok(Some((body, returns)))
}

export_profiler!(
    EntryExitProfiler,
    clsid = "B74E3B42-182D-4E43-89C0-37E954B81820"
);

#[cfg(test)]
mod tests {
    use super::*;

    const ENTER: Token = Token::from_raw(0x0a00_0001);
    const EXIT: Token = Token::from_raw(0x0a00_0002);

    #[test]
    fn branch_to_ret_executes_exit_and_rewriting_is_idempotent() {
        // ldc.i4.1; br.s ret; ret. Leave the return value on the evaluation stack.
        let original = [18, 0x17, 0x2b, 0, 0x2a];
        let (body, count) = rewrite(&original, ENTER, EXIT).unwrap().unwrap();
        assert_eq!(count, 1);
        let parsed = Method::parse(&body).unwrap();
        assert_eq!(parsed.instructions.len(), 5);
        assert_eq!(parsed.instructions[0], Instruction::call(ENTER));
        assert_eq!(parsed.instructions[2], Instruction::br_s(0));
        assert_eq!(parsed.instructions[3], Instruction::call(EXIT));
        assert_eq!(parsed.instructions[4], Instruction::ret());
        // Neither probe leaves a value on the stack, so the bound is the one it was.
        assert_eq!(parsed.header.max_stack(), 8);
        assert!(rewrite(&body, ENTER, EXIT).unwrap().is_none());
    }

    #[test]
    fn every_return_is_instrumented_and_tail_calls_are_rejected() {
        // ldc.i4.0; brfalse.s second; ldc.i4.1; ret; second: ldc.i4.2; ret
        let original = [30, 0x16, 0x2c, 2, 0x17, 0x2a, 0x18, 0x2a];
        let (body, count) = rewrite(&original, ENTER, EXIT).unwrap().unwrap();
        assert_eq!(count, 2);
        let parsed = Method::parse(&body).unwrap();
        let calls: Vec<_> = parsed
            .instructions
            .iter()
            .filter(|i| i.opcode == Opcode::CALL)
            .collect();
        assert_eq!(calls.len(), 3);
        assert_eq!(parsed.instructions[2], Instruction::brfalse_s(7));
        // tail.; call static int32(); ret -- adding a call would break tail semantics.
        let tail = [34, 0xfe, 0x14, 0x28, 1, 0, 0, 0x0a, 0x2a];
        assert!(matches!(
            rewrite(&tail, ENTER, EXIT),
            Err(Error::Unsupported(_))
        ));
    }
}
