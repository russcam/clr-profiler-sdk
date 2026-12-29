// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Fuzz binary decoders and structural IL editing with arbitrary input bytes.
#![no_main]
use clr_profiler_il::{
    Error, ErrorKind, Instruction, Method, MethodEditor, Opcode, Section, Signature,
};

#[path = "../../crates/clr-profiler-il/tests/support/reference.rs"]
mod reference;
use reference::Differential;

/// Return the parsed value, checking that a failure names a position inside the input
/// or at its end.
fn checked<T>(result: Result<T, Error>, input: &[u8]) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            assert!(
                error.offset().is_none_or(|offset| offset <= input.len()),
                "{error} is outside {} bytes of input",
                input.len()
            );
            None
        }
    }
}

/// Edit a body that the editor accepts with a script read from the same input, through
/// the editor and the reference model at once.
///
/// The two have to agree on which edits are accepted, and after every step the editor
/// has to emit the body that the model predicts, byte for byte.
fn edit(bytes: &[u8]) {
    let Some(mut both) = Differential::parse(bytes) else {
        return;
    };
    both.emit();
    let one = [Instruction::nop()];
    // Enough to move a short branch out of range from anywhere inside its span.
    let many = vec![Instruction::nop(); 130];
    // Three bytes a step, read from the end of the input: what to do, the instruction to
    // do it at, and a second instruction for a branch to go to.
    for step in bytes.rchunks_exact(3).take(12) {
        let at = step[1] as usize % both.count();
        let other = step[2] as usize % both.count();
        match step[0] % 12 {
            0 => drop(both.insert_before(at, &one)),
            1 => drop(both.insert_after(at, &one)),
            2 => drop(both.insert_before(at, &many)),
            3 => drop(both.insert_after(at, &many)),
            4 => drop(both.insert_branch_before(at, Opcode::BR_S, other)),
            5 => drop(both.insert_branch_before(at, Opcode::BLT_UN, other)),
            6 => drop(both.insert_branch_before(at, Opcode::LEAVE_S, other)),
            7 => drop(both.remove(at)),
            8 => drop(both.replace(at, Instruction::ldc_i8(0))),
            // Rejected whole: a branch has no target here, a prefix has nothing to
            // qualify, and a switch is not a branch.
            9 => assert!(!both.insert_before(at, &[Instruction::nop(), Instruction::br_s(0)])),
            10 => assert!(!both.insert_after(at, &[Instruction::volatile()])),
            _ => assert!(
                both.insert_branch_before(at, Opcode::SWITCH, other)
                    .is_none()
            ),
        }
        both.emit();
    }
}

libfuzzer_sys::fuzz_target!(|bytes: &[u8]| {
    checked(Instruction::parse(bytes), bytes);
    checked(Section::parse(bytes), bytes);
    checked(Method::parse(bytes), bytes);
    checked(Signature::parse(bytes), bytes);
    let editor = MethodEditor::parse(bytes);
    if let Err(error) = &editor {
        // The header is the whole of what failed; every other failure has a position.
        assert!(
            error.kind() == ErrorKind::InvalidMethodHeader || error.offset().is_some(),
            "{error} has no position"
        );
    }
    checked(editor, bytes);
    edit(bytes);
});
