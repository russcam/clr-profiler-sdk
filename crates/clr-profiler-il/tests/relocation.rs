// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Branch, switch, prefix and exception-region relocation regressions.
use clr_profiler_il::*;

#[test]
fn short_forward_and_backward_branches_expand_to_long() {
    let mut editor = MethodEditor::parse(&[18, 0x2b, 0, 0x00, 0x2a]).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    editor
        .insert_before(labels[1], vec![Instruction::nop(); 200])
        .unwrap();
    let decoded = Method::parse(&editor.emit(8).unwrap()).unwrap();
    assert_eq!(decoded.instructions[0].opcode, Opcode::BR);
    assert!(matches!(
        decoded.instructions[0].operand,
        Operand::InlineBrTarget(200)
    ));
    let mut editor = MethodEditor::parse(&[18, 0x00, 0x2b, 0xfd, 0x2a]).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    editor
        .insert_before(labels[1], vec![Instruction::nop(); 200])
        .unwrap();
    let decoded = Method::parse(&editor.emit(8).unwrap()).unwrap();
    assert!(matches!(
        decoded.instructions[201].operand,
        Operand::InlineBrTarget(-206)
    ));
}

#[test]
fn switch_targets_use_end_of_complete_table_as_base() {
    let body = Method::tiny(vec![
        Instruction::ldc_i4_0(),
        Instruction {
            opcode: Opcode::SWITCH,
            operand: Operand::InlineSwitch(2, vec![0, 1]),
        },
        Instruction::nop(),
        Instruction::ret(),
    ])
    .unwrap()
    .to_bytes();
    let mut editor = MethodEditor::parse(&body).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    editor
        .insert_before(labels[2], vec![Instruction::nop(); 160])
        .unwrap();
    let decoded = Method::parse(&editor.emit(8).unwrap()).unwrap();
    assert!(
        matches!(&decoded.instructions[1].operand, Operand::InlineSwitch(2, targets) if targets == &[160, 161])
    );
    assert!(editor.remove(labels[3]).is_err());
}

#[test]
fn exception_boundaries_and_leave_relocate_without_truncation() {
    let mut body = MethodHeader::fat(true, false, 8, 6, Token::NIL).to_bytes();
    body.extend([0x00, 0xde, 2, 0x00, 0xdc, 0x2a]); // try: nop leave.s; finally: nop endfinally; ret
    while !body.len().is_multiple_of(4) {
        body.push(0);
    }
    body.extend(
        SmallSectionHeader {
            is_eh_table: true,
            more_sects: false,
            data_size: 16,
        }
        .to_bytes(),
    );
    body.extend(
        SmallSectionClause {
            flag: CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FINALLY,
            try_offset: 0,
            try_length: 3,
            handler_offset: 3,
            handler_length: 2,
            class_token_or_filter_offset: 0,
        }
        .to_bytes(),
    );
    let mut editor = MethodEditor::parse(&body).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    editor
        .insert_before(labels[0], vec![Instruction::nop(); 300])
        .unwrap();
    editor
        .insert_before(labels[3], vec![Instruction::nop(); 200])
        .unwrap();
    let emitted = editor.emit(8).unwrap();
    let decoded = Method::parse(&emitted).unwrap();
    assert_eq!(decoded.instructions[301].opcode, Opcode::LEAVE);
    let Section::FatSection(_, clauses) = &decoded.sections[0] else {
        panic!("expected promoted EH");
    };
    assert_eq!((clauses[0].try_offset, clauses[0].try_length), (300, 6));
    assert_eq!(
        (clauses[0].handler_offset, clauses[0].handler_length),
        (306, 202)
    );
    assert_eq!(
        MethodEditor::parse(&emitted).unwrap().emit(8).unwrap(),
        emitted
    );
}

#[test]
fn prefixes_cannot_be_split_and_dangling_targets_are_rejected() {
    // volatile. ldsfld 0x04000001 pop ret
    let body = [38, 0xfe, 0x13, 0x7e, 1, 0, 0, 4, 0x26, 0x2a];
    let mut editor = MethodEditor::parse(&body).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    assert!(
        editor
            .insert_before(labels[1], [Instruction::nop()])
            .is_err()
    );
    assert!(editor.remove(labels[0]).is_err());
    assert!(
        editor
            .insert_after(labels[0], [Instruction::nop()])
            .is_err()
    );
    assert!(MethodEditor::parse(&[10, 0x2b, 0]).is_err()); // branch to end
    assert!(MethodEditor::parse(&[10, 0xfe, 0x13]).is_err()); // dangling prefix
}

#[test]
fn insertion_after_last_instruction_keeps_the_end_boundary_and_is_transactional() {
    let mut editor = MethodEditor::parse(&[6, 0x2a]).unwrap();
    let ret = editor.labels().next().unwrap();
    let before = editor.emit(8).unwrap();
    // Reject the whole insertion, including the valid first instruction.
    assert!(
        editor
            .insert_after(ret, [Instruction::nop(), Instruction::br_s(0)])
            .is_err()
    );
    assert_eq!(editor.emit(8).unwrap(), before);
    editor
        .replace(ret, Instruction::call(Token::from_raw(0x0a00_0001)))
        .unwrap();
    editor.insert_after(ret, [Instruction::ret()]).unwrap();
    let body = editor.emit(8).unwrap();
    let parsed = Method::parse(&body).unwrap();
    assert_eq!(parsed.instructions.len(), 2);
    assert_eq!(parsed.instructions[0].opcode, Opcode::CALL);
    assert_eq!(parsed.instructions[1].opcode, Opcode::RET);
    assert_eq!(MethodEditor::parse(&body).unwrap().emit(8).unwrap(), body);
}
