// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Equality, hashing and cloning of the IL value types, and the editor's stack bound.
use clr_profiler_il::*;
use std::{
    collections::HashSet,
    hash::{BuildHasher, RandomState},
};

/// A method body with a fat header, three instructions and one small exception clause.
fn body_with_a_region() -> Vec<u8> {
    // ldc.i4 0; pop; ret
    let code = [0x20, 0, 0, 0, 0, 0x26, 0x2a];
    let mut body = MethodHeader::fat(true, false, 8, code.len() as u32, Token::NIL).to_bytes();
    body.extend(code);
    body.resize(body.len().next_multiple_of(4), 0);
    body.extend([0x01, 16, 0, 0]);
    // Flags, try offset and length, handler offset and length, class token.
    body.extend([0, 0, 0, 0, 5, 5, 0, 1, 1, 0, 0, 1]);
    body
}

#[test]
fn instructions_compare_by_opcode_and_operand() {
    let token = Token::from_raw(0x0a00_0001);
    assert_eq!(Instruction::call(token), Instruction::call(token));
    assert_ne!(
        Instruction::call(token),
        Instruction::call(Token::from_raw(0x0a00_0002))
    );
    // The same token under another opcode is another instruction.
    assert_ne!(Instruction::call(token), Instruction::callvirt(token));
    // So is the same value in another encoding.
    assert_ne!(Instruction::ldc_i4(1), Instruction::ldc_i4_1());
    assert_eq!(
        Instruction::parse(&[0x28, 0x01, 0x00, 0x00, 0x0a]).unwrap(),
        Instruction::call(token)
    );
    let switch = |targets: Vec<i32>| Instruction {
        opcode: Opcode::SWITCH,
        operand: Operand::InlineSwitch(targets.len() as u32, targets),
    };
    assert_eq!(switch(vec![0, 4]), switch(vec![0, 4]));
    assert_ne!(switch(vec![0, 4]), switch(vec![0, 8]));
    // Operands of different kinds never compare equal, whatever they hold.
    assert_ne!(
        Operand::InlineMethod(token),
        Operand::InlineField(Token::from_raw(0x0a00_0001))
    );
    assert_ne!(
        Operand::ShortInlineI(SingleByte::Signed(1)),
        Operand::ShortInlineI(SingleByte::Unsigned(1))
    );
}

#[test]
fn floating_point_operands_compare_by_the_bits_they_encode() {
    // A NaN equals itself, so an instruction always equals its own clone.
    let nan = Instruction::ldc_r8(f64::NAN);
    assert_eq!(nan, nan.clone());
    assert_eq!(
        Operand::ShortInlineR(f32::NAN),
        Operand::ShortInlineR(f32::NAN)
    );
    // Positive and negative zero encode differently, so they differ.
    assert_ne!(Instruction::ldc_r8(0.0), Instruction::ldc_r8(-0.0));
    assert_ne!(Operand::ShortInlineR(0.0), Operand::ShortInlineR(-0.0));
    assert_ne!(
        Instruction::ldc_r8(0.0).to_bytes(),
        Instruction::ldc_r8(-0.0).to_bytes()
    );
    assert_eq!(Instruction::ldc_r4(1.5), Instruction::ldc_r4(1.5));
    assert_ne!(Instruction::ldc_r4(1.5), Instruction::ldc_r4(2.5));
}

#[test]
fn equal_values_hash_alike_and_work_as_set_members() {
    let hasher = RandomState::new();
    let token = Token::from_raw(0x0600_0001);
    for (left, right) in [
        (Instruction::call(token), Instruction::call(token)),
        (Instruction::ldc_r8(f64::NAN), Instruction::ldc_r8(f64::NAN)),
        (Instruction::ldc_r4(-0.0), Instruction::ldc_r4(-0.0)),
        (Instruction::ret(), Instruction::ret()),
    ] {
        assert_eq!(left, right);
        assert_eq!(hasher.hash_one(&left), hasher.hash_one(&right));
    }
    let distinct: HashSet<_> = [
        Instruction::nop(),
        Instruction::nop(),
        Instruction::ret(),
        Instruction::ldc_r8(0.0),
        Instruction::ldc_r8(-0.0),
        Instruction::ldc_r8(0.0),
    ]
    .into_iter()
    .collect();
    assert_eq!(distinct.len(), 4);
    assert!(distinct.contains(&Instruction::ret()));
    let opcodes: HashSet<_> = [Opcode::NOP, Opcode::RET, Opcode::NOP]
        .into_iter()
        .collect();
    assert_eq!(opcodes.len(), 2);
}

#[test]
fn parsed_values_compare_clone_and_hash_structurally() {
    let bytes = body_with_a_region();
    let method = Method::parse(&bytes).unwrap();
    let again = Method::parse(&bytes).unwrap();
    assert_eq!(method, again);
    assert_eq!(method.header, MethodHeader::parse(&bytes).unwrap());
    assert_eq!(method.sections, again.sections);
    assert_eq!(
        decode_instructions(&bytes).unwrap(),
        decode_instructions(&bytes).unwrap()
    );
    let hasher = RandomState::new();
    assert_eq!(hasher.hash_one(&method), hasher.hash_one(&again));
    let signature = Signature::parse(&[0x00, 0x01, 0x01, 0x08]).unwrap();
    let same_signature = Signature::parse(&[0x00, 0x01, 0x01, 0x08]).unwrap();
    assert_eq!(signature, same_signature);
    assert_eq!(
        hasher.hash_one(&signature),
        hasher.hash_one(&same_signature)
    );

    // A change to any part makes the method differ.
    let mut other_instruction = method.clone();
    other_instruction.instructions[1] = Instruction::nop();
    assert_ne!(method, other_instruction);
    let mut other_header = bytes.clone();
    other_header[2] = 9; // max stack
    assert_ne!(method, Method::parse(&other_header).unwrap());
    let mut other_clause = bytes;
    *other_clause.last_mut().unwrap() = 2; // class token
    assert_ne!(method, Method::parse(&other_clause).unwrap());
}

#[test]
fn the_header_names_the_instruction_bytes_as_a_range() {
    let tiny = [0x0a, 0x16, 0x2a];
    let header = MethodHeader::parse(&tiny).unwrap();
    assert_eq!(header.instructions(), 1..3);
    assert_eq!(tiny[header.instructions()], [0x16, 0x2a]);

    let fat = body_with_a_region();
    let header = MethodHeader::parse(&fat).unwrap();
    assert_eq!(header.instructions(), 12..19);
    assert_eq!(header.instructions().len(), header.code_size() as usize);
    assert_eq!(fat[header.instructions()], [0x20, 0, 0, 0, 0, 0x26, 0x2a]);
    // The range describes the header, not a body: it is not checked against one.
    assert_eq!(MethodHeader::tiny(0).instructions(), 1..1);
}

#[test]
fn the_editor_emits_the_stack_bound_it_holds() {
    // A local signature keeps the header fat, so the bound of three is written back.
    let locals = Token::from_raw(0x1100_0001);
    let mut bytes = MethodHeader::fat(false, true, 3, 1, locals).to_bytes();
    bytes.push(0x2a);
    let mut editor = MethodEditor::parse(&bytes).unwrap();
    assert_eq!(editor.max_stack(), 3);
    assert_eq!(editor.emit().unwrap(), bytes);

    editor.set_max_stack(12);
    assert_eq!(editor.max_stack(), 12);
    let emitted = editor.emit().unwrap();
    assert_eq!(MethodHeader::parse(&emitted).unwrap().max_stack(), 12);
    // Emitting does not consume or reset the bound, and a reparse carries it over.
    assert_eq!(editor.emit().unwrap(), emitted);
    assert_eq!(MethodEditor::parse(&emitted).unwrap().max_stack(), 12);
}

#[test]
fn a_stack_bound_above_eight_needs_a_fat_header() {
    // A tiny method: ldc.i4.1; pop; ret
    let tiny = [0x0e, 0x17, 0x26, 0x2a];
    let mut editor = MethodEditor::parse(&tiny).unwrap();
    assert_eq!(editor.max_stack(), 8);
    assert_eq!(editor.emit().unwrap(), tiny);
    editor.set_max_stack(9);
    let promoted = Method::parse(&editor.emit().unwrap()).unwrap();
    assert!(matches!(promoted.header, MethodHeader::Fat(_)));
    assert_eq!(promoted.header.max_stack(), 9);
    assert_eq!(
        promoted.instructions,
        Method::parse(&tiny).unwrap().instructions
    );
    // Lowering the bound again lets the body fit a tiny header.
    editor.set_max_stack(8);
    assert_eq!(editor.emit().unwrap(), tiny);
}

#[test]
fn a_cloned_editor_is_edited_independently() {
    let original = MethodEditor::parse(&[0x06, 0x2a]).unwrap();
    let mut copy = original.clone();
    let ret = copy.labels().next().unwrap();
    copy.insert_before(ret, [Instruction::nop()]).unwrap();
    copy.set_max_stack(2);
    assert_eq!(original.emit().unwrap(), [0x06, 0x2a]);
    assert_eq!(copy.emit().unwrap(), [0x0a, 0x00, 0x2a]);
    assert!(format!("{original:?}").starts_with("MethodEditor"));
}

#[test]
fn coded_type_tokens_round_trip() {
    // The two low bits of a coded token name its table; the rest is the row.
    for (token, coded) in [
        (0x0200_0012, vec![0x48]),
        (0x0100_0012, vec![0x49]),
        (0x1b00_0012, vec![0x4a]),
        // The largest row takes the four-byte form.
        (0x02ff_ffff, vec![0xc3, 0xff, 0xff, 0xfc]),
        (0x1b00_1000, vec![0xc0, 0x00, 0x40, 0x02]),
    ] {
        let token = Token::from_raw(token);
        assert_eq!(compress_token(token), Some(coded.clone()), "{token:?}");
        assert_eq!(uncompress_token(&coded), (token, coded.len()), "{token:?}");
    }
    // Nothing to decode, and a two-byte form without its second byte.
    assert_eq!(uncompress_token(&[]), (Token::NIL, 0));
    assert_eq!(uncompress_token(&[0x80]), (Token::NIL, 0));
}

#[test]
fn only_a_fat_header_holds_a_local_signature() {
    let locals = Token::from_raw(0x1100_0001);
    let mut fat = MethodHeader::fat(false, true, 2, 1, Token::NIL);
    fat.set_local_var_sig_tok(locals);
    assert_eq!(fat.local_var_sig_tok(), locals);
    assert_eq!(MethodHeader::parse(&fat.to_bytes()).unwrap(), fat);
    // A tiny header has nowhere to put one.
    let mut tiny = MethodHeader::tiny(1);
    tiny.set_local_var_sig_tok(locals);
    assert_eq!(tiny.local_var_sig_tok(), Token::NIL);
    assert_eq!(tiny.to_bytes(), [0x06]);
}

#[test]
fn the_editor_keeps_and_replaces_the_local_signature() {
    let locals = Token::from_raw(0x1100_0001);
    // A tiny body: ret.
    let mut editor = MethodEditor::parse(&[0x06, 0x2a]).unwrap();
    assert_eq!(editor.local_signature(), Token::NIL);
    editor.set_local_signature(locals, true);
    assert_eq!(editor.local_signature(), locals);
    let emitted = editor.emit().unwrap();
    // A fat header with the flag that initializes locals, and the token.
    assert_eq!(
        emitted,
        MethodHeader::fat(false, true, 8, 1, locals)
            .to_bytes()
            .into_iter()
            .chain([0x2a])
            .collect::<Vec<_>>()
    );
    assert_eq!(emitted[0] & 0x10, 0x10);
    let mut editor = MethodEditor::parse(&emitted).unwrap();
    assert_eq!(editor.local_signature(), locals);
    // Without a token the request to initialize locals still needs a fat header.
    editor.set_local_signature(Token::NIL, true);
    assert_eq!(editor.emit().unwrap().len(), 13);
    // Without either, the body is tiny again.
    editor.set_local_signature(Token::NIL, false);
    assert_eq!(editor.emit().unwrap(), [0x06, 0x2a]);
}

#[test]
fn a_method_displays_its_parts_as_bytes() {
    let tiny = Method::parse(&[0x0a, 0x16, 0x2a]).unwrap();
    assert_eq!(
        tiny.to_string(),
        "Method { header: [10], instructions: [22, 42] }"
    );
    // Seven bytes of code are padded by one before the section.
    let displayed = Method::parse(&body_with_a_region()).unwrap().to_string();
    assert!(
        displayed.starts_with("Method { header: [11, 48, 8, 0, 7, 0, 0, 0, 0, 0, 0, 0], "),
        "{displayed}"
    );
    assert!(
        displayed.contains("instructions: [32, 0, 0, 0, 0, 38, 42], alignment: [0], "),
        "{displayed}"
    );
    assert!(
        displayed.ends_with("sections: [[1, 16, 0, 0, 0, 0, 0, 0, 5, 5, 0, 1, 1, 0, 0, 1]] }"),
        "{displayed}"
    );
}
