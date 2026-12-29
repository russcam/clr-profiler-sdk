// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Cross-assembly entry and exit probes implemented in a Reflection.Emit module. Exit
//! runs however the method ends: when it returns and when an exception leaves it.
//! Build and enable the accompanying managed startup hook before running the fixture.
use clr_profiler::{
    AssemblyMetadata, Error, Result, Token,
    il::{
        DecodedInstruction, Instruction, LocalSignature, Method, MethodEditor, Opcode, Probe,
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
        let mut editor = MethodEditor::parse(&original)?;
        if instrumented(&editor, enter) {
            return Ok(()); // A repeated JIT callback must not stack probes.
        }
        // The method cannot return from inside a protected block, so the value that it
        // returns waits in a local of its own while Exit runs: one more local, after
        // the locals that the body has.
        let Signature::Method(signature) = Signature::parse(&method.signature)? else {
            return Err(Error::InvalidInput("target signature is not a method's"));
        };
        let token = editor.local_signature();
        let mut locals = if token.is_nil() {
            LocalSignature::new()
        } else {
            LocalSignature::parse(&metadata.standalone_signature(token)?)?
        };
        let result = locals.push_result(&signature)?;
        if result.is_some() {
            // SAFETY: the blob is the local signature that this module gave the
            // method, followed by the return type from the method's own signature,
            // so its tokens are tokens of this module and its types are loadable.
            let extended = unsafe { metadata.define_local_signature(&locals.to_bytes()) }?;
            // The new local is written before it is read, so a body with locals keeps
            // what its header says of clearing them. A body without locals has them
            // cleared: a method with a local that is not cleared does not verify.
            editor.set_local_signature(extended, editor.initializes_locals() || token.is_nil());
        }
        let returns = rewrite(&mut editor, result, enter, exit)?;
        let body = editor.emit()?;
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
        // references were defined with. The editor wraps the body: every ret stores
        // to a local of the method's return type and leaves the protected block, whose
        // finally handler holds Exit and which contains the regions that the body had.
        // It keeps the other locals and the branch and switch destinations, and it
        // rejects tail calls and jmp. The helper stays live and resolvable through
        // managed shutdown.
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

/// Whether a body already starts with the call of Enter.
fn instrumented(editor: &MethodEditor, enter: Token) -> bool {
    let first = editor.labels().next();
    first.and_then(|first| editor.instruction(first)) == Some(&Instruction::call(enter))
}

/// Call Enter before the body and Exit in a finally handler around it, and return how
/// many `ret` instructions the body had. `result` is the local that holds the returned
/// value on the way out, and `None` for a method that returns nothing.
fn rewrite(
    editor: &mut MethodEditor,
    result: Option<u16>,
    enter: Token,
    exit: Token,
) -> Result<usize> {
    let Signature::Method(void) = Signature::parse(VOID_METHOD)? else {
        return Err(Error::InvalidInput("probe signature is not a method's"));
    };
    let probe = |method: Token| {
        Probe::builder()
            .call(Instruction::call(method), &void)?
            .build()
    };
    let labels: Vec<_> = editor.labels().collect();
    let first = *labels.first().ok_or(Error::InvalidInput("empty method"))?;
    let returns = |label: &&_| editor.instruction(**label).map(|i| i.opcode) == Some(Opcode::RET);
    let returns = labels.iter().filter(returns).count();
    // Every ret becomes a leave to one ret after the handler, under the label that it
    // had, so the branches and leaves that went to a ret cannot bypass Exit. A body
    // with a tail call or a jmp is rejected, because neither may be in a protected
    // block.
    editor.wrap_in_try_finally(result, &probe(exit)?)?;
    // Enter goes in front of the protected block. Existing branches to the first
    // original instruction stay inside the block and skip Enter on loop iterations.
    editor.insert_probe_before(first, &probe(enter)?)?;
    Ok(returns)
}

export_profiler!(
    EntryExitProfiler,
    clsid = "B74E3B42-182D-4E43-89C0-37E954B81820"
);

#[cfg(test)]
mod tests {
    use super::*;
    use clr_profiler::il::{CorExceptionFlag, ErrorKind, Section};

    const ENTER: Token = Token::from_raw(0x0a00_0001);
    const EXIT: Token = Token::from_raw(0x0a00_0002);

    /// The rewritten body, and how many `ret` instructions the original had.
    fn rewritten(original: &[u8], result: Option<u16>) -> Result<(Vec<u8>, usize)> {
        let mut editor = MethodEditor::parse(original)?;
        assert!(!instrumented(&editor, ENTER));
        let returns = rewrite(&mut editor, result, ENTER, EXIT)?;
        assert!(instrumented(&editor, ENTER));
        Ok((editor.emit()?, returns))
    }

    #[test]
    fn a_branch_to_a_return_leaves_through_exit_with_its_value() {
        // ldc.i4.1; br.s ret; ret. The branch arrives with the value to return.
        let original = [18, 0x17, 0x2b, 0, 0x2a];
        let (body, count) = rewritten(&original, Some(0)).unwrap();
        assert_eq!(count, 1);
        let parsed = Method::parse(&body).unwrap();
        assert_eq!(
            parsed.instructions,
            [
                Instruction::call(ENTER),
                Instruction::ldc_i4_1(),
                // To the store that took the place of the ret.
                Instruction::br_s(0),
                Instruction::stloc_0(),
                Instruction::leave_s(6),
                Instruction::call(EXIT),
                Instruction::endfinally(),
                Instruction::ldloc_0(),
                Instruction::ret(),
            ]
        );
        // The protected block is the original body, after Enter, and the handler is
        // Exit and the endfinally.
        let [Section::FatSection(_, clauses)] = &parsed.sections[..] else {
            panic!("one exception section expected")
        };
        assert_eq!(clauses.len(), 1);
        assert_eq!(
            clauses[0].flag,
            CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FINALLY
        );
        assert_eq!((clauses[0].try_offset, clauses[0].try_length), (5, 6));
        assert_eq!(
            (clauses[0].handler_offset, clauses[0].handler_length),
            (11, 6)
        );
        // Neither probe leaves a value on the stack, so the bound is the one it was.
        assert_eq!(parsed.header.max_stack(), 8);
        // A second rewrite would start from a body that says it is instrumented.
        assert!(instrumented(&MethodEditor::parse(&body).unwrap(), ENTER));
    }

    #[test]
    fn every_return_leaves_the_block_and_tail_calls_are_rejected() {
        // ldc.i4.0; brfalse.s second; ldc.i4.1; ret; second: ldc.i4.2; ret
        let original = [30, 0x16, 0x2c, 2, 0x17, 0x2a, 0x18, 0x2a];
        let (body, count) = rewritten(&original, Some(3)).unwrap();
        assert_eq!(count, 2);
        let parsed = Method::parse(&body).unwrap();
        let count = |opcode: Opcode| {
            let same = |i: &&Instruction| i.opcode == opcode;
            parsed.instructions.iter().filter(same).count()
        };
        // Enter and Exit once each, and one way out of the method.
        assert_eq!((count(Opcode::CALL), count(Opcode::RET)), (2, 1));
        assert_eq!((count(Opcode::STLOC_3), count(Opcode::LEAVE_S)), (2, 2));
        assert_eq!(parsed.instructions[2], Instruction::brfalse_s(4));
        assert_eq!(parsed.instructions.last(), Some(&Instruction::ret()));

        // A method that returns nothing needs no local: ret
        let (body, count) = rewritten(&[6, 0x2a], None).unwrap();
        assert_eq!(count, 1);
        let parsed = Method::parse(&body).unwrap();
        assert_eq!(
            parsed.instructions,
            [
                Instruction::call(ENTER),
                Instruction::leave_s(6),
                Instruction::call(EXIT),
                Instruction::endfinally(),
                Instruction::ret(),
            ]
        );

        // tail.; call static int32(); ret -- a tail call cannot be in a protected block.
        let tail = [34, 0xfe, 0x14, 0x28, 1, 0, 0, 0x0a, 0x2a];
        let Err(Error::InvalidIl(error)) = rewritten(&tail, Some(0)) else {
            panic!("a tail call was wrapped")
        };
        assert_eq!(error.kind(), ErrorKind::Unwrappable);
    }
}
