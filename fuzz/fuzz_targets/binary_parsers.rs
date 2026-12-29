// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Fuzz binary decoders and structural IL editing with arbitrary input bytes.
#![no_main]
use clr_profiler_il::{
    Error, ErrorKind, Incoming, InsertPolicy, Instruction, LocalSignature, Method, MethodEditor,
    Opcode, RegionMembership, Section, Signature, Token,
};

#[path = "../../crates/clr-profiler-il/tests/support/reference.rs"]
mod reference;
use reference::{Differential, Handler, Step};

/// Return the parsed value, checking that a failure names a position inside the input
/// or at its end.
/// Encode a signature that parsed. The encoding is no longer than the input, parses as
/// the same signature and is encoded as itself.
fn encode(signature: &Signature, input: &[u8]) {
    let encoded = signature.to_bytes().expect("a parsed signature is encoded");
    assert!(encoded.len() <= input.len());
    assert_eq!(Signature::parse(&encoded).as_ref(), Ok(signature));
    if let Signature::Locals(types) = signature {
        // The locals of a body, and one more of the type of each.
        let mut locals = LocalSignature::parse(input).ok();
        assert_eq!(locals.is_some(), types.len() <= 0xfffe);
        if let Some(locals) = &mut locals {
            assert_eq!(locals.len(), types.len());
            assert_eq!(Signature::parse(&locals.to_bytes()).as_ref(), Ok(signature));
            for local in types.iter().take(4) {
                let index = locals.push(local).expect("the type of a local is one");
                assert_eq!(usize::from(index) + 1, locals.len());
            }
            let Ok(Signature::Locals(more)) = Signature::parse(&locals.to_bytes()) else {
                panic!("a local signature with more locals is not one");
            };
            assert_eq!(more[..types.len()], types[..]);
            assert_eq!(more[types.len()..], types[..more.len() - types.len()]);
        }
    }
}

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
/// has to emit the body that the model predicts, byte for byte, with the stack bound that
/// the model predicts in its header.
fn edit(bytes: &[u8]) {
    let Some(mut both) = Differential::parse(bytes) else {
        return;
    };
    both.emit();
    let one = [Instruction::nop()];
    // Enough to move a short branch out of range from anywhere inside its span.
    let many = vec![Instruction::nop(); 130];
    // Three values for the stack bound to count.
    let pushes = [Instruction::ldnull(), Instruction::dup()];
    let method = Token::from_raw(0x0a00_0001);
    // One value on the stack, and three with a call of an instance int32 (int32, int32).
    let shallow: [Step; 2] = [(Instruction::ldc_i4_0(), None), (Instruction::pop(), None)];
    let calling: [Step; 5] = [
        (Instruction::ldnull(), None),
        (Instruction::ldc_i4_1(), None),
        (Instruction::ldc_i4_2(), None),
        (
            Instruction::callvirt(method),
            Some(&[0x20, 0x02, 0x08, 0x08, 0x08]),
        ),
        (Instruction::pop(), None),
    ];
    // Three bytes a step, read from the end of the input: what to do, the instruction to
    // do it at, and a second instruction for a branch or a case to go to or a block to
    // end at or, for an insertion that takes a policy, the policy.
    for step in bytes.rchunks_exact(3).take(12) {
        let at = step[1] as usize % both.count();
        let other = step[2] as usize % both.count();
        let after = (other + 1) % both.count();
        // An exception region, if there is one, and a kind to give it.
        let region = (both.region_count() > 0).then(|| step[1] as usize % both.region_count());
        let handler = [
            Handler::Finally,
            Handler::Catch(0x0100_0001),
            Handler::Filter(other),
            Handler::Fault,
        ][usize::from(step[2] >> 6)];
        // The local that a wrap keeps a returned value in, of each width of index.
        let result = [None, Some(1), Some(200), Some(u16::from(step[1]) * 257)]
            [usize::from(step[2] >> 4 & 3)];
        // What an insertion moves to its first instruction, for the steps that say.
        let policy = InsertPolicy {
            incoming: if step[2] & 1 == 0 {
                Incoming::Keep
            } else {
                Incoming::Redirect
            },
            regions: if step[2] & 2 == 0 {
                RegionMembership::Preceding
            } else {
                RegionMembership::Following
            },
        };
        match step[0] % 43 {
            0 => drop(both.insert_before(at, &one)),
            1 => drop(both.insert_after(at, &one)),
            2 => drop(both.insert_before(at, &many)),
            3 => drop(both.insert_after(at, &many)),
            4 => drop(both.insert_branch_before(at, Opcode::BR_S, other)),
            5 => drop(both.insert_branch_before(at, Opcode::BLT_UN, other)),
            6 => drop(both.insert_branch_before(at, Opcode::LEAVE_S, other)),
            7 => drop(both.remove(at)),
            8 => drop(both.replace(at, Instruction::ldc_i8(0))),
            9 => drop(both.insert_before(at, &pushes)),
            10 => drop(both.insert_probe_before(at, &shallow)),
            11 => drop(both.insert_probe_after(at, &calling)),
            // Any bound up to the largest, where every edit that adds to it is rejected.
            12 => both.set_max_stack(u16::from(step[2]) * 257),
            // Rejected whole: a branch has no target here, a prefix has nothing to
            // qualify, a switch is not a branch, and a probe returns nowhere.
            13 => assert!(!both.insert_before(at, &[Instruction::nop(), Instruction::br_s(0)])),
            14 => assert!(!both.insert_after(at, &[Instruction::volatile()])),
            15 => assert!(
                both.insert_branch_before(at, Opcode::SWITCH, other)
                    .is_none()
            ),
            16 => drop(both.insert_before_with(at, policy, &one)),
            17 => drop(both.insert_after_with(at, policy, &one)),
            18 => drop(both.insert_before_with(at, policy, &many)),
            19 => drop(both.insert_probe_before_with(at, policy, &shallow)),
            20 => drop(both.insert_probe_after_with(at, policy, &calling)),
            21 => drop(both.insert_branch_after(at, Opcode::BR_S, other)),
            22 => drop(both.insert_branch_after(at, Opcode::LEAVE, other)),
            // Where control goes: branches, switches and what goes to an instruction.
            23 => drop(both.set_branch_target(at, other)),
            24 => drop(both.set_branch_opcode(at, Opcode::BNE_UN_S)),
            25 => drop(both.set_branch_opcode(at, Opcode::LEAVE)),
            26 => drop(both.set_switch_target(at, usize::from(step[2] % 4), other)),
            27 => drop(both.set_switch_targets(at, &[other, at])),
            28 => drop(both.insert_switch_before(at, &[other])),
            29 => drop(both.insert_switch_after(at, &[])),
            30 => drop(both.retarget(at, other)),
            31 => drop(both.replace_with_branch(at, Opcode::BR_S, other)),
            32 => drop(both.remove_with(at, Incoming::Redirect)),
            // Exception regions: one of each kind wherever one may lie, around one
            // instruction or many, and the regions that are there changed and removed.
            33 => drop(both.add_region(handler, (at, at), (after, after))),
            34 => drop(both.add_region(handler, (at.min(other), at.max(other)), (0, 0))),
            35 => drop(both.add_region(handler, (0, at), (after, both.count() - 1))),
            36 => drop(both.add_region(Handler::Filter(at), (other, other), (after, after))),
            37..=39 => {
                if let Some(region) = region {
                    match step[0] % 43 {
                        37 => both.remove_region(region),
                        38 => both.set_region_bounds(region, (at, at), (other, after)),
                        _ => both.set_region_kind(region, handler),
                    };
                }
            }
            // The whole body in a protected block, with a local for a result or none.
            40 => drop(both.wrap_in_try_finally(result, &shallow)),
            41 => drop(both.wrap_in_try_fault(result, &calling[..usize::from(step[2] % 2) * 5])),
            _ => assert!(!both.insert_probe_before(at, &[(Instruction::ret(), None)])),
        }
        both.emit();
        assert!(both.regions().len() <= both.region_count());
    }
}

/// Start a body from instructions that the input picks, some of which no body starts
/// from, and give it branches and regions where the input says.
fn build(bytes: &[u8]) {
    let pick = |byte: &u8| match byte % 11 {
        0 => Instruction::ldnull(),
        1 => Instruction::pop(),
        2 => Instruction::dup(),
        3 => Instruction::ldc_i4(i32::from(*byte)),
        4 => Instruction::call(Token::from_raw(0x0a00_0001)),
        5 => Instruction::ret(),
        6 => Instruction::endfinally(),
        // Rejected, with every body that has one: a branch and a prefix.
        7 if *byte > 200 => Instruction::br_s(0),
        8 if *byte > 200 => Instruction::volatile(),
        _ => Instruction::nop(),
    };
    let instructions: Vec<Instruction> = bytes.iter().take(24).map(pick).collect();
    let Some(mut both) = Differential::new(&instructions) else {
        return;
    };
    both.emit();
    for step in bytes.rchunks_exact(3).take(6) {
        let at = step[1] as usize % both.count();
        let other = step[2] as usize % both.count();
        let after = (other + 1) % both.count();
        match step[0] % 7 {
            6 => drop(both.wrap_in_try_finally(Some(u16::from(step[2])), &[])),
            0 => drop(both.insert_branch_after(at, Opcode::LEAVE_S, other)),
            1 => drop(both.insert_branch_before(at, Opcode::BRTRUE, other)),
            2 => drop(both.add_region(Handler::Finally, (at, other), (after, after))),
            3 => drop(both.add_region(Handler::Catch(0x0100_0001), (at, at), (other, after))),
            4 => drop(both.insert_after(at, &[Instruction::nop()])),
            _ => both.set_max_stack(u16::from(step[2])),
        }
        both.emit();
    }
}

libfuzzer_sys::fuzz_target!(|bytes: &[u8]| {
    checked(Instruction::parse(bytes), bytes);
    checked(Section::parse(bytes), bytes);
    checked(Method::parse(bytes), bytes);
    if let Some(signature) = checked(Signature::parse(bytes), bytes) {
        encode(&signature, bytes);
    }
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
    build(bytes);
});
