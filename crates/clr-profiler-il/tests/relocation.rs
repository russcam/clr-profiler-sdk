// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Branch, switch, prefix and exception-region relocation regressions, and the stack
//! bound that edits and probes leave in the header.
//!
//! The later tests edit each body through [`Differential`], which compares every emitted
//! body byte for byte with an independent reference model, and then assert the fields
//! that matter directly so that the model is not the only witness.
use clr_profiler_il::*;
use std::ops::Range;

#[path = "support/reference.rs"]
mod reference;
use reference::{Differential, Handler, Region, Step};

/// The signature blob of `static void ()`.
const STATIC_VOID: &[u8] = &[0x00, 0x00, 0x01];
/// The signature blob of `instance int32 (int32, int32)`.
const INSTANCE_INT_OF_TWO: &[u8] = &[0x20, 0x02, 0x08, 0x08, 0x08];

/// A probe with one value on the stack: ldc.i4.0; pop
fn shallow_probe() -> Vec<Step> {
    vec![(Instruction::ldc_i4_0(), None), (Instruction::pop(), None)]
}

/// A probe with three values on the stack, which calls an instance method and drops
/// the result.
fn calling_probe() -> Vec<Step> {
    let method = Token::from_raw(0x0a00_0001);
    vec![
        (Instruction::ldnull(), None),
        (Instruction::ldc_i4_1(), None),
        (Instruction::ldc_i4_2(), None),
        (Instruction::callvirt(method), Some(INSTANCE_INT_OF_TWO)),
        (Instruction::pop(), None),
    ]
}

/// Every branch with a one-byte displacement.
const SHORT_BRANCHES: [Opcode; 14] = [
    Opcode::BR_S,
    Opcode::BRFALSE_S,
    Opcode::BRTRUE_S,
    Opcode::BEQ_S,
    Opcode::BGE_S,
    Opcode::BGT_S,
    Opcode::BLE_S,
    Opcode::BLT_S,
    Opcode::BNE_UN_S,
    Opcode::BGE_UN_S,
    Opcode::BGT_UN_S,
    Opcode::BLE_UN_S,
    Opcode::BLT_UN_S,
    Opcode::LEAVE_S,
];

/// How many branches a cascade has. Each one is widened by a separate pass over the body.
const CHAIN: usize = 8;

/// The short branches to test. This crate has no unsafe code, so Miri, which takes
/// seconds to interpret each emission, gets `br.s` and `leave.s` and the other runs get
/// all of them.
fn short_branches() -> impl Iterator<Item = Opcode> {
    let step = if cfg!(miri) {
        SHORT_BRANCHES.len() - 1
    } else {
        1
    };
    SHORT_BRANCHES.into_iter().step_by(step)
}

fn short(opcode: Opcode, displacement: i8) -> Instruction {
    Instruction {
        opcode,
        operand: Operand::ShortInlineBrTarget(displacement),
    }
}

/// The name of the four-byte form of a short branch.
fn long_name(opcode: Opcode) -> &'static str {
    opcode.name.trim_end_matches(".s")
}

/// The offset of each instruction of `code`, and then of its end.
fn offsets(code: &[Instruction]) -> Vec<usize> {
    let mut offsets = vec![0];
    for instruction in code {
        offsets.push(offsets[offsets.len() - 1] + instruction.len());
    }
    offsets
}

/// Replace each `leave.s` displacement with the one that reaches the instruction whose
/// index it holds, so that bodies can be written with instruction indexes.
fn resolve_leaves(mut code: Vec<Instruction>) -> Vec<Instruction> {
    let offsets = offsets(&code);
    for (index, instruction) in code.iter_mut().enumerate() {
        if let (Opcode::LEAVE_S, Operand::ShortInlineBrTarget(target)) =
            (instruction.opcode, &mut instruction.operand)
        {
            *target = (offsets[*target as usize] as i64 - offsets[index + 1] as i64) as i8;
        }
    }
    code
}

/// A small clause over instruction indexes of `code`. `last` is the class token, or the
/// index of the first filter instruction when `flag` is a filter.
fn region(
    code: &[Instruction],
    flag: CorExceptionFlag,
    block: Range<usize>,
    handler: Range<usize>,
    last: u32,
) -> SmallSectionClause {
    let offsets = offsets(code);
    SmallSectionClause {
        flag,
        try_offset: offsets[block.start] as u16,
        try_length: (offsets[block.end] - offsets[block.start]) as u8,
        handler_offset: offsets[handler.start] as u16,
        handler_length: (offsets[handler.end] - offsets[handler.start]) as u8,
        class_token_or_filter_offset: if flag == CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FILTER {
            offsets[last as usize] as u32
        } else {
            last
        },
    }
}

/// `code` behind a fat header, followed by one small exception section if there are clauses.
fn body(code: &[Instruction], clauses: &[SmallSectionClause]) -> Vec<u8> {
    let code: Vec<u8> = code.iter().flat_map(Instruction::to_bytes).collect();
    let header = MethodHeader::fat(!clauses.is_empty(), false, 8, code.len() as u32, Token::NIL);
    let mut body = header.to_bytes();
    body.extend(code);
    if !clauses.is_empty() {
        body.resize(body.len().next_multiple_of(4), 0);
        let header = SmallSectionHeader {
            is_eh_table: true,
            more_sects: false,
            data_size: (4 + 12 * clauses.len()) as u8,
        };
        body.extend(header.to_bytes());
        body.extend(clauses.iter().flat_map(SmallSectionClause::to_bytes));
    }
    body
}

/// The try offset and length, handler offset and length, and last field of each clause of
/// an emitted body, which always has one fat section.
fn clauses(emitted: &[u8]) -> Vec<[u32; 5]> {
    let method = Method::parse(emitted).unwrap();
    let [Section::FatSection(_, clauses)] = &method.sections[..] else {
        panic!("expected one fat section, not {:?}", method.sections);
    };
    clauses
        .iter()
        .map(|clause| {
            [
                clause.try_offset,
                clause.try_length,
                clause.handler_offset,
                clause.handler_length,
                clause.class_token_or_filter_offset,
            ]
        })
        .collect()
}

/// Insert `instructions` before or after instruction `at` of `body`, check the emission
/// against the reference and return it.
fn inserted(body: &[u8], at: usize, after: bool, instructions: &[Instruction]) -> Vec<u8> {
    let mut both = Differential::parse(body).unwrap();
    let accepted = if after {
        both.insert_after(at, instructions)
    } else {
        both.insert_before(at, instructions)
    };
    assert!(accepted, "insertion at {at} was rejected");
    both.emit()
}

/// Insert one instruction, and enough to move every short branch out of range, before
/// and after every instruction of `body` in turn.
///
/// Miri gets one position and the insertions before it.
fn sweep(body: &[u8]) {
    let count = Differential::parse(body).unwrap().count();
    let positions: Vec<usize> = if cfg!(miri) {
        vec![count / 2]
    } else {
        (0..count).collect()
    };
    let many = if cfg!(miri) { 130 } else { 300 };
    for at in positions {
        for instructions in [vec![Instruction::nop()], vec![Instruction::nop(); many]] {
            inserted(body, at, false, &instructions);
            if !cfg!(miri) {
                inserted(body, at, true, &instructions);
            }
        }
    }
}

#[test]
fn short_forward_and_backward_branches_expand_to_long() {
    let mut editor = MethodEditor::parse(&[18, 0x2b, 0, 0x00, 0x2a]).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    editor
        .insert_before(labels[1], vec![Instruction::nop(); 200])
        .unwrap();
    let decoded = Method::parse(&editor.emit().unwrap()).unwrap();
    assert_eq!(decoded.instructions[0], Instruction::br(200));
    let mut editor = MethodEditor::parse(&[18, 0x00, 0x2b, 0xfd, 0x2a]).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    editor
        .insert_before(labels[1], vec![Instruction::nop(); 200])
        .unwrap();
    let decoded = Method::parse(&editor.emit().unwrap()).unwrap();
    assert_eq!(decoded.instructions[201], Instruction::br(-206));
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
    let decoded = Method::parse(&editor.emit().unwrap()).unwrap();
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
    let emitted = editor.emit().unwrap();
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
        MethodEditor::parse(&emitted).unwrap().emit().unwrap(),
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
    let before = editor.emit().unwrap();
    // Reject the whole insertion, including the valid first instruction.
    assert!(
        editor
            .insert_after(ret, [Instruction::nop(), Instruction::br_s(0)])
            .is_err()
    );
    assert_eq!(editor.emit().unwrap(), before);
    editor
        .replace(ret, Instruction::call(Token::from_raw(0x0a00_0001)))
        .unwrap();
    editor.insert_after(ret, [Instruction::ret()]).unwrap();
    let body = editor.emit().unwrap();
    let parsed = Method::parse(&body).unwrap();
    assert_eq!(
        parsed.instructions,
        [
            Instruction::call(Token::from_raw(0x0a00_0001)),
            Instruction::ret()
        ]
    );
    assert_eq!(MethodEditor::parse(&body).unwrap().emit().unwrap(), body);
}

#[test]
fn widening_a_forward_branch_pushes_the_branch_before_it_out_of_range() {
    for opcode in short_branches() {
        // The last branch reaches exactly 127 bytes. Each branch before it has three more
        // bytes to spare than the one after, so it reaches its target until every branch
        // after it has grown by three bytes.
        let chain = |spare: i8| {
            let mut code: Vec<_> = (1..=CHAIN)
                .map(|branch| short(opcode, 127 - spare - 3 * (CHAIN - branch) as i8))
                .collect();
            code.extend(vec![Instruction::nop(); 128]);
            code.push(Instruction::ret());
            body(&code, &[])
        };
        let original = chain(0);
        // Untouched, every branch still reaches.
        assert_eq!(Differential::parse(&original).unwrap().emit(), original);
        // One more byte inside every span widens the last branch and then, one pass after
        // another, all the others. Each ends up exactly one byte over the limit.
        let emitted = inserted(&original, CHAIN, false, &[Instruction::nop()]);
        for branch in &Method::parse(&emitted).unwrap().instructions[..CHAIN] {
            assert_eq!(branch.opcode.name, long_name(opcode));
            assert_eq!(branch.operand, Operand::InlineBrTarget(128));
        }
        // With one byte to spare in each branch, the same insertion widens nothing.
        let emitted = inserted(&chain(1), CHAIN, false, &[Instruction::nop()]);
        for (index, branch) in Method::parse(&emitted).unwrap().instructions[..CHAIN]
            .iter()
            .enumerate()
        {
            let displacement = 127 - 3 * (CHAIN - 1 - index) as i8;
            assert_eq!(*branch, short(opcode, displacement));
        }
    }
}

#[test]
fn widening_a_backward_branch_pushes_the_branch_after_it_out_of_range() {
    for opcode in short_branches() {
        // The first branch reaches back exactly 128 bytes. A backward branch spans the
        // branches before it, so each has three more bytes to spare than the one before.
        let chain = |spare: i8| {
            let mut code = vec![Instruction::nop(); 126];
            code.extend((0..CHAIN).map(|branch| short(opcode, -128 + spare + 3 * branch as i8)));
            code.push(Instruction::ret());
            body(&code, &[])
        };
        let original = chain(0);
        assert_eq!(Differential::parse(&original).unwrap().emit(), original);
        let emitted = inserted(&original, 126, false, &[Instruction::nop()]);
        for branch in &Method::parse(&emitted).unwrap().instructions[127..127 + CHAIN] {
            assert_eq!(branch.opcode.name, long_name(opcode));
            // 128 bytes back, the inserted byte, and the three more of the branch itself.
            assert_eq!(branch.operand, Operand::InlineBrTarget(-132));
        }
        let emitted = inserted(&chain(1), 126, false, &[Instruction::nop()]);
        for (index, branch) in Method::parse(&emitted).unwrap().instructions[127..127 + CHAIN]
            .iter()
            .enumerate()
        {
            assert_eq!(*branch, short(opcode, -128 + 3 * index as i8));
        }
    }
}

#[test]
fn a_branch_at_its_limit_is_widened_only_by_code_inside_its_span() {
    for opcode in short_branches() {
        // Forward: the branch, 127 bytes, then its target.
        let mut code = vec![short(opcode, 127)];
        code.extend(vec![Instruction::nop(); 127]);
        code.push(Instruction::ret());
        let forward = body(&code, &[]);
        let branch = |emitted: &[u8], index: usize| {
            Method::parse(emitted).unwrap().instructions[index].clone()
        };
        let nop = [Instruction::nop()];
        // Before the branch and after the target, the span is unchanged.
        assert_eq!(branch(&inserted(&forward, 0, false, &nop), 1), code[0]);
        assert_eq!(branch(&inserted(&forward, 128, true, &nop), 0), code[0]);
        // Before the target is inside the span, because the target stays the instruction
        // that it was.
        let widened = branch(&inserted(&forward, 128, false, &nop), 0);
        assert_eq!(widened.opcode.name, long_name(opcode));
        assert_eq!(widened.operand, Operand::InlineBrTarget(128));

        // Backward: the target, 125 more bytes, then the branch, whose own two bytes count.
        let mut code = vec![Instruction::nop(); 126];
        code.push(short(opcode, -128));
        code.push(Instruction::ret());
        let backward = body(&code, &[]);
        assert_eq!(branch(&inserted(&backward, 0, false, &nop), 127), code[126]);
        assert_eq!(
            branch(&inserted(&backward, 126, true, &nop), 126),
            code[126]
        );
        let widened = branch(&inserted(&backward, 0, true, &nop), 127);
        assert_eq!(widened.opcode.name, long_name(opcode));
        assert_eq!(widened.operand, Operand::InlineBrTarget(-132));
    }
}

#[test]
fn branches_that_span_each_other_are_widened_together() {
    // A forward branch over a backward branch that reaches back over it. Both are at
    // their limits, and the byte is inserted where only the forward branch spans it.
    let mut code = vec![Instruction::br_s(127)];
    code.extend(vec![Instruction::nop(); 124]);
    code.push(Instruction::br_s(-128));
    code.push(Instruction::nop());
    code.push(Instruction::ret());
    let original = body(&code, &[]);
    assert_eq!(Differential::parse(&original).unwrap().emit(), original);
    let emitted = inserted(&original, 127, false, &[Instruction::nop()]);
    let instructions = Method::parse(&emitted).unwrap().instructions;
    // The forward branch grows by three bytes inside the span of the backward branch,
    // which grows by three bytes inside the span of the forward branch.
    assert_eq!(instructions[0], Instruction::br(131));
    assert_eq!(instructions[125], Instruction::br(-134));
    sweep(&original);
}

#[test]
fn a_switch_relocates_targets_before_it_after_it_and_at_itself() {
    // nop; ldc.i4.0; switch; nop; ret. The switch is 25 bytes and ends at offset 27.
    let cases = [0, -27, -25, -26, 1];
    let code = [
        Instruction::nop(),
        Instruction::ldc_i4_0(),
        Instruction::switch(5, cases.to_vec()),
        Instruction::nop(),
        Instruction::ret(),
    ];
    let original = body(&code, &[]);
    let targets = |emitted: &[u8], index: usize| match &Method::parse(emitted).unwrap().instructions
        [index]
        .operand
    {
        Operand::InlineSwitch(count, targets) => {
            assert_eq!(*count as usize, targets.len());
            targets.clone()
        }
        operand => panic!("expected a switch, not {operand:?}"),
    };
    assert_eq!(targets(&original, 2), cases);
    let nops = vec![Instruction::nop(); 300];
    // Before the first instruction: the body moves as one, so nothing changes.
    assert_eq!(targets(&inserted(&original, 0, false, &nops), 302), cases);
    // After the first instruction, which only the second case reaches back over.
    assert_eq!(
        targets(&inserted(&original, 0, true, &nops), 302),
        [0, -327, -25, -26, 1]
    );
    // Between ldc.i4.0 and the switch, which the case that names ldc.i4.0 also spans.
    assert_eq!(
        targets(&inserted(&original, 2, false, &nops), 302),
        [0, -327, -25, -326, 1]
    );
    // Straight after the table: the case with displacement zero follows its instruction.
    assert_eq!(
        targets(&inserted(&original, 3, false, &nops), 2),
        [300, -27, -25, -26, 301]
    );
    // Before the last instruction, which the last case names.
    assert_eq!(
        targets(&inserted(&original, 4, false, &nops), 2),
        [0, -27, -25, -26, 301]
    );
    sweep(&original);
}

#[test]
fn a_switch_without_targets_and_a_large_table_relocate() {
    // A switch may have no cases, which leaves a count and nothing to relocate.
    let empty = body(
        &[
            Instruction::ldc_i4_0(),
            Instruction::switch(0, vec![]),
            Instruction::ret(),
        ],
        &[],
    );
    let emitted = inserted(&empty, 1, false, &[Instruction::nop()]);
    assert_eq!(
        Method::parse(&emitted).unwrap().instructions[2],
        Instruction::switch(0, vec![])
    );
    sweep(&empty);

    // A table larger than a short branch or a small section could describe, with cases
    // that go back to the first instruction and on to the last in turn.
    let count: usize = if cfg!(miri) { 300 } else { 20_000 };
    let table = 5 + 4 * count as i32;
    let cases: Vec<i32> = (0..count)
        .map(|case| if case % 2 == 0 { -table - 1 } else { 1 })
        .collect();
    let code = [
        Instruction::ldc_i4_0(),
        Instruction::switch(count as u32, cases),
        Instruction::nop(),
        Instruction::ret(),
    ];
    let mut both = Differential::parse(&body(&code, &[])).unwrap();
    // Code between the first instruction and the switch, and between the switch and
    // the last instruction.
    let filler: usize = if cfg!(miri) { 20 } else { 1000 };
    let nops = vec![Instruction::nop(); filler];
    assert!(both.insert_before(1, &nops));
    assert!(both.insert_after(2, &nops));
    let emitted = Method::parse(&both.emit()).unwrap();
    let Operand::InlineSwitch(_, targets) = &emitted.instructions[filler + 1].operand else {
        panic!("expected the switch");
    };
    assert_eq!(targets.len(), count);
    let filler = filler as i32;
    for (case, target) in targets.iter().enumerate() {
        let expected = if case % 2 == 0 {
            -table - 1 - filler
        } else {
            1 + filler
        };
        assert_eq!(*target, expected, "case {case}");
    }
}

/// A body whose try block, filter, handler and the code around them are all separate
/// instructions, so that every boundary can be told from its neighbours:
///
/// ```text
/// 0 nop          offset 0
/// 1 nop          offset 1, the try block starts
/// 2 leave.s 8    offset 2
/// 3 pop          offset 4, the try block ends and the filter starts
/// 4 endfilter    offset 5
/// 5 pop          offset 7, the handler starts
/// 6 leave.s 8    offset 8
/// 7 nop          offset 10, the handler ends
/// 8 ret          offset 11
/// ```
///
/// Clauses that are not filters keep the two instructions between the try block and the
/// handler as code that belongs to neither.
fn guarded(flag: CorExceptionFlag) -> Vec<u8> {
    let code = resolve_leaves(vec![
        Instruction::nop(),
        Instruction::nop(),
        Instruction::leave_s(8),
        Instruction::pop(),
        Instruction::endfilter(),
        Instruction::pop(),
        Instruction::leave_s(8),
        Instruction::nop(),
        Instruction::ret(),
    ]);
    let last = if flag == CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FILTER {
        3
    } else if flag == CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE {
        0x0100_0002
    } else {
        0
    };
    body(&code, &[region(&code, flag, 1..3, 5..7, last)])
}

const CLAUSE_KINDS: [CorExceptionFlag; 4] = [
    CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE,
    CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FILTER,
    CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FINALLY,
    CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FAULT,
];

#[test]
fn code_inserted_at_a_region_boundary_stays_before_the_instruction_it_was_put_before() {
    // The try offset and length, handler offset and length, and filter offset after one
    // byte is inserted before each instruction of `guarded` in turn. A boundary stays
    // with its instruction, so code put before the first instruction of a block is
    // outside the block, and code put before the instruction after a block is inside it.
    let expected = [
        [2, 3, 8, 3, 5],
        [2, 3, 8, 3, 5],
        [1, 4, 8, 3, 5],
        [1, 4, 8, 3, 5],
        [1, 3, 8, 3, 4],
        [1, 3, 8, 3, 4],
        [1, 3, 7, 4, 4],
        [1, 3, 7, 4, 4],
        [1, 3, 7, 3, 4],
    ];
    let nop = [Instruction::nop()];
    for flag in CLAUSE_KINDS {
        let original = guarded(flag);
        // The class token of a catch clause, or the unused field, is copied; only the
        // last field of a filter clause is an offset.
        let last = |fields: [u32; 5]| {
            let last = match flag {
                CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FILTER => fields[4],
                CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE => 0x0100_0002,
                _ => 0,
            };
            [fields[0], fields[1], fields[2], fields[3], last]
        };
        assert_eq!(
            clauses(&Differential::parse(&original).unwrap().emit()),
            [last([1, 3, 7, 3, 4])]
        );
        for (at, fields) in expected.into_iter().enumerate() {
            let emitted = inserted(&original, at, false, &nop);
            assert_eq!(clauses(&emitted), [last(fields)], "{flag:?} before {at}");
            // Inserting after an instruction is inserting before the next one.
            let fields = expected.get(at + 1).copied().unwrap_or([1, 3, 7, 3, 4]);
            let emitted = inserted(&original, at, true, &nop);
            assert_eq!(clauses(&emitted), [last(fields)], "{flag:?} after {at}");
        }
        sweep(&original);
    }
}

#[test]
fn a_handler_that_ends_the_body_grows_with_code_inserted_after_its_last_instruction() {
    // nop in a try block; ret; then a handler of pop and rethrow that runs to the end.
    let code = [
        Instruction::nop(),
        Instruction::ret(),
        Instruction::pop(),
        Instruction::rethrow(),
    ];
    let flag = CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE;
    let original = body(&code, &[region(&code, flag, 0..1, 2..4, 0x0100_0002)]);
    assert_eq!(
        clauses(&original_emission(&original)),
        [[0, 1, 2, 3, 0x0100_0002]]
    );
    let emitted = inserted(&original, 3, true, &vec![Instruction::nop(); 2]);
    assert_eq!(clauses(&emitted), [[0, 1, 2, 5, 0x0100_0002]]);
    sweep(&original);
}

#[test]
fn inserted_instructions_are_named_as_the_parsed_ones_are() {
    // The editor returns one label for each inserted instruction, in order.
    let mut editor = MethodEditor::parse(&[0x06, 0x2a]).unwrap();
    let ret = editor.labels().next().unwrap();
    let pair = editor
        .insert_before(ret, [Instruction::ldnull(), Instruction::pop()])
        .unwrap();
    assert_eq!(editor.labels().collect::<Vec<_>>(), [pair[0], pair[1], ret]);
    assert_eq!(editor.instruction(pair[0]), Some(&Instruction::ldnull()));
    assert_eq!(editor.instruction(pair[1]), Some(&Instruction::pop()));
    let probe = Probe::builder()
        .instructions([Instruction::ldc_i4_0(), Instruction::pop()])
        .unwrap()
        .build()
        .unwrap();
    let probed = editor.insert_probe_after(ret, &probe).unwrap();
    assert_eq!(
        editor.labels().collect::<Vec<_>>(),
        [pair[0], pair[1], ret, probed[0], probed[1]]
    );
    assert_eq!(
        editor.instruction(probed[0]),
        Some(&Instruction::ldc_i4_0())
    );
    // Nothing inserted is nothing named, and a rejected insertion names nothing.
    assert!(editor.insert_after(ret, []).unwrap().is_empty());
    assert!(
        editor
            .insert_probe_before(ret, &Probe::builder().build().unwrap())
            .unwrap()
            .is_empty()
    );
    assert!(editor.insert_before(ret, [Instruction::br_s(0)]).is_err());
    let next = editor.insert_before(ret, [Instruction::nop()]).unwrap();
    assert_eq!(editor.labels().count(), 6);
    assert!(!pair.contains(&next[0]) && !probed.contains(&next[0]));

    // nop; nop; ret, edited through the labels of what was inserted.
    let code = [Instruction::nop(), Instruction::nop(), Instruction::ret()];
    let mut both = Differential::parse(&body(&code, &[])).unwrap();
    assert_eq!(both.count(), 3);
    // Two instructions before the second nop are numbered 3 and 4, and one after the
    // first of them is numbered 5.
    assert!(both.insert_before(1, &[Instruction::nop(), Instruction::nop()]));
    assert!(both.insert_after(3, &[Instruction::break_()]));
    assert_eq!(both.count(), 6);
    // A branch can go to an inserted instruction, which then cannot be removed.
    assert_eq!(both.insert_branch_before(0, Opcode::BR_S, 4), Some(6));
    assert!(!both.remove(4));
    // The others can be replaced and removed, and inserted at.
    assert!(both.replace(3, Instruction::ldnull()));
    assert!(both.remove(5));
    assert!(both.insert_probe_before(3, &shallow_probe()));
    assert_eq!(both.count(), 9);
    assert!(both.remove(7) && both.remove(8) && both.replace(3, Instruction::nop()));
    // br.s over two instructions; nop; nop; nop; nop; ret
    assert_eq!(both.emit()[12..], [0x2b, 2, 0, 0, 0, 0, 0x2a]);
}

/// Both choices for incoming branches with both choices for regions.
const POLICIES: [InsertPolicy; 4] = [
    InsertPolicy::DETACHED,
    InsertPolicy::ATTACHED,
    InsertPolicy {
        incoming: Incoming::Redirect,
        regions: RegionMembership::Preceding,
    },
    InsertPolicy {
        incoming: Incoming::Keep,
        regions: RegionMembership::Following,
    },
];

/// The clause kinds to give `guarded`, and the instructions of it to insert at.
///
/// Miri gets a catch clause and a filter clause, and the instructions that start the try
/// block and the handler: it takes seconds to interpret each emission of a crate that
/// has no unsafe code.
fn sampled() -> (Vec<CorExceptionFlag>, Vec<usize>) {
    if cfg!(miri) {
        (CLAUSE_KINDS[..2].to_vec(), vec![1, 5])
    } else {
        (CLAUSE_KINDS.to_vec(), (0..9).collect())
    }
}

/// Every branch displacement and switch case of an emitted body, in order.
fn displacements(emitted: &[u8]) -> Vec<i32> {
    let method = Method::parse(emitted).unwrap();
    let of = |instruction: &Instruction| match &instruction.operand {
        Operand::ShortInlineBrTarget(displacement) => vec![i32::from(*displacement)],
        Operand::InlineBrTarget(displacement) => vec![*displacement],
        Operand::InlineSwitch(_, cases) => cases.clone(),
        _ => Vec::new(),
    };
    method.instructions.iter().flat_map(of).collect()
}

/// Insert `instructions` before or after instruction `at` of `body` under `policy`, check
/// the emission against the reference and return it.
fn inserted_with(
    body: &[u8],
    at: usize,
    after: bool,
    policy: InsertPolicy,
    instructions: &[Instruction],
) -> Vec<u8> {
    let mut both = Differential::parse(body).unwrap();
    let accepted = if after {
        both.insert_after_with(at, policy, instructions)
    } else {
        both.insert_before_with(at, policy, instructions)
    };
    assert!(accepted, "insertion at {at} was rejected");
    both.emit()
}

#[test]
fn the_named_policies_are_the_two_ways_to_take_a_side() {
    assert_eq!(
        InsertPolicy::DETACHED,
        InsertPolicy {
            incoming: Incoming::Keep,
            regions: RegionMembership::Preceding,
        }
    );
    assert_eq!(
        InsertPolicy::ATTACHED,
        InsertPolicy {
            incoming: Incoming::Redirect,
            regions: RegionMembership::Following,
        }
    );
    // The methods that take no policy are detached, for instructions and for probes.
    let nop = [Instruction::nop()];
    let (kinds, positions) = sampled();
    for flag in kinds {
        let original = guarded(flag);
        for &at in &positions {
            for after in [false, true] {
                assert_eq!(
                    inserted_with(&original, at, after, InsertPolicy::DETACHED, &nop),
                    inserted(&original, at, after, &nop)
                );
                let mut plain = Differential::parse(&original).unwrap();
                let mut detached = Differential::parse(&original).unwrap();
                if after {
                    assert!(plain.insert_probe_after(at, &shallow_probe()));
                    assert!(detached.insert_probe_after_with(
                        at,
                        InsertPolicy::DETACHED,
                        &shallow_probe()
                    ));
                } else {
                    assert!(plain.insert_probe_before(at, &shallow_probe()));
                    assert!(detached.insert_probe_before_with(
                        at,
                        InsertPolicy::DETACHED,
                        &shallow_probe()
                    ));
                }
                assert_eq!(plain.emit(), detached.emit());
            }
        }
    }
}

#[test]
fn inserted_code_joins_the_regions_that_its_policy_names() {
    // The try offset and length, handler offset and length, and filter offset after one
    // byte is inserted before each instruction of `guarded` in turn.
    //
    // With the regions of the instruction before, a boundary stays with its instruction:
    // code put before the first instruction of a block is outside the block, and code
    // put before the instruction after a block is inside it.
    let preceding = [
        [2, 3, 8, 3, 5],
        [2, 3, 8, 3, 5],
        [1, 4, 8, 3, 5],
        [1, 4, 8, 3, 5],
        [1, 3, 8, 3, 4],
        [1, 3, 8, 3, 4],
        [1, 3, 7, 4, 4],
        [1, 3, 7, 4, 4],
        [1, 3, 7, 3, 4],
    ];
    // With the regions of the instruction after, a boundary moves to the inserted code:
    // code put before the first instruction of a block starts the block, and code put
    // before the instruction after a block follows the block. Before the handler of a
    // filter clause the code starts the handler, so the filter ends in front of it.
    let following = [
        [2, 3, 8, 3, 5],
        [1, 4, 8, 3, 5],
        [1, 4, 8, 3, 5],
        [1, 3, 8, 3, 4],
        [1, 3, 8, 3, 4],
        [1, 3, 7, 4, 4],
        [1, 3, 7, 4, 4],
        [1, 3, 7, 3, 4],
        [1, 3, 7, 3, 4],
    ];
    let unchanged = [1, 3, 7, 3, 4];
    let nop = [Instruction::nop()];
    let (kinds, positions) = sampled();
    for flag in kinds {
        let original = guarded(flag);
        // The class token of a catch clause, or the unused field, is copied; only the
        // last field of a filter clause is an offset.
        let last = |fields: [u32; 5]| {
            let last = match flag {
                CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FILTER => fields[4],
                CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE => 0x0100_0002,
                _ => 0,
            };
            [fields[0], fields[1], fields[2], fields[3], last]
        };
        for policy in POLICIES {
            let expected = match policy.regions {
                RegionMembership::Preceding => preceding,
                RegionMembership::Following => following,
                _ => unreachable!("a choice that this test does not know"),
            };
            for &at in &positions {
                let emitted = inserted_with(&original, at, false, policy, &nop);
                let fields = expected[at];
                assert_eq!(
                    clauses(&emitted),
                    [last(fields)],
                    "{flag:?} before {at}, {policy:?}"
                );
                // Inserting after an instruction is inserting before the next one.
                let fields = expected.get(at + 1).copied().unwrap_or(unchanged);
                let emitted = inserted_with(&original, at, true, policy, &nop);
                assert_eq!(
                    clauses(&emitted),
                    [last(fields)],
                    "{flag:?} after {at}, {policy:?}"
                );
            }
            // The two leaves go to the ret, seven bytes and one byte ahead of them. Code
            // in front of the ret is either skipped by them or reached by them.
            let emitted = inserted_with(&original, 8, false, policy, &nop);
            let expected = match policy.incoming {
                Incoming::Keep => [8, 2],
                Incoming::Redirect => [7, 1],
                _ => unreachable!("a choice that this test does not know"),
            };
            assert_eq!(displacements(&emitted), expected, "{flag:?}, {policy:?}");
        }
    }
}

#[test]
fn code_after_the_last_instruction_is_outside_the_regions_only_when_it_follows() {
    // nop in a try block; ret; then a handler of pop and rethrow that runs to the end.
    let code = [
        Instruction::nop(),
        Instruction::ret(),
        Instruction::pop(),
        Instruction::rethrow(),
    ];
    let flag = CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE;
    let original = body(&code, &[region(&code, flag, 0..1, 2..4, 0x0100_0002)]);
    let two = [Instruction::nop(), Instruction::ret()];
    for policy in POLICIES {
        let emitted = inserted_with(&original, 3, true, policy, &two);
        let handler_length = match policy.regions {
            RegionMembership::Preceding => 5,
            RegionMembership::Following => 3,
            _ => unreachable!("a choice that this test does not know"),
        };
        assert_eq!(
            clauses(&emitted),
            [[0, 1, 2, handler_length, 0x0100_0002]],
            "{policy:?}"
        );
        // More code after that joins what the code before it is in: the handler if that
        // was extended, and nothing if it was closed.
        let mut both = Differential::parse(&original).unwrap();
        assert!(both.insert_after_with(3, policy, &two));
        assert!(both.insert_after(5, &two));
        let handler_length = match policy.regions {
            RegionMembership::Preceding => 7,
            _ => 3,
        };
        assert_eq!(
            clauses(&both.emit()),
            [[0, 1, 2, handler_length, 0x0100_0002]],
            "{policy:?}"
        );
    }
}

#[test]
fn incoming_branches_and_switch_cases_go_where_the_policy_sends_them() {
    // 0 ldc.i4.0
    // 1 switch      to 3 and to 5
    // 2 br.s        to 3
    // 3 nop
    // 4 br.s        to 4, itself
    // 5 ret
    let code = [
        Instruction::ldc_i4_0(),
        Instruction::switch(2, vec![2, 5]),
        Instruction::br_s(0),
        Instruction::nop(),
        Instruction::br_s(-2),
        Instruction::ret(),
    ];
    let original = body(&code, &[]);
    assert_eq!(displacements(&original_emission(&original)), [2, 5, 0, -2]);
    let nop = [Instruction::nop()];
    // The displacements after one byte is inserted before instructions 3, 4 and 5.
    let kept = [[3, 6, 1, -2], [2, 6, 0, -2], [2, 6, 0, -2]];
    let redirected = [[2, 6, 0, -2], [2, 6, 0, -3], [2, 5, 0, -2]];
    for policy in POLICIES {
        let expected = match policy.incoming {
            Incoming::Keep => kept,
            Incoming::Redirect => redirected,
            _ => unreachable!("a choice that this test does not know"),
        };
        for (at, displacements_at) in (3..).zip(expected) {
            let emitted = inserted_with(&original, at, false, policy, &nop);
            assert_eq!(
                displacements(&emitted),
                displacements_at,
                "before {at}, {policy:?}"
            );
            let emitted = inserted_with(&original, at - 1, true, policy, &nop);
            assert_eq!(
                displacements(&emitted),
                displacements_at,
                "after {}, {policy:?}",
                at - 1
            );
        }
        // Only the first inserted instruction takes anything over.
        let three = [Instruction::nop(), Instruction::nop(), Instruction::nop()];
        let emitted = inserted_with(&original, 3, false, policy, &three);
        let expected = match policy.incoming {
            Incoming::Redirect => [2, 8, 0, -2],
            _ => [5, 8, 3, -2],
        };
        assert_eq!(displacements(&emitted), expected, "{policy:?}");
    }
    // A probe is placed the same way.
    for policy in POLICIES {
        let mut both = Differential::parse(&original).unwrap();
        assert!(both.insert_probe_before_with(3, policy, &shallow_probe()));
        let before = both.emit();
        let mut both = Differential::parse(&original).unwrap();
        assert!(both.insert_probe_after_with(2, policy, &shallow_probe()));
        assert_eq!(both.emit(), before);
        let expected = match policy.incoming {
            Incoming::Redirect => [2, 7, 0, -2],
            _ => [4, 7, 2, -2],
        };
        assert_eq!(displacements(&before), expected, "{policy:?}");
    }
}

#[test]
fn an_insertion_that_inserts_nothing_moves_nothing() {
    let nop = [Instruction::nop()];
    let (kinds, positions) = sampled();
    for flag in kinds {
        let original = guarded(flag);
        let unedited = original_emission(&original);
        for policy in POLICIES {
            for &at in &positions {
                let mut both = Differential::parse(&original).unwrap();
                // No instructions, a probe without instructions, and a rejected insertion.
                assert!(both.insert_before_with(at, policy, &[]));
                assert!(both.insert_after_with(at, policy, &[]));
                assert!(both.insert_probe_before_with(at, policy, &[]));
                assert!(both.insert_probe_after_with(at, policy, &[]));
                assert!(!both.insert_before_with(
                    at,
                    policy,
                    &[Instruction::nop(), Instruction::br_s(0)]
                ));
                assert!(!both.insert_after_with(at, policy, &[Instruction::volatile()]));
                assert!(!both.insert_probe_before_with(at, policy, &[(Instruction::ret(), None)]));
                assert_eq!(both.emit(), unedited, "{flag:?} at {at}, {policy:?}");
                // What was inserted with a policy is an instruction like any other.
                assert!(both.insert_before_with(at, policy, &nop));
                assert!(both.replace(9, Instruction::ldnull()));
                assert!(both.insert_after_with(9, policy, &[Instruction::pop()]));
                both.emit();
            }
        }
    }
}

#[test]
fn a_branch_inserted_after_an_instruction_stays_with_that_instruction() {
    let (kinds, mut positions) = sampled();
    // After the last instruction, where there is no next one, in every run.
    positions.push(8);
    positions.dedup();
    for flag in kinds {
        let original = guarded(flag);
        let unedited = clauses(&original_emission(&original));
        for &at in &positions {
            // A branch after an instruction is a branch before the next one.
            let mut after = Differential::parse(&original).unwrap();
            assert_eq!(after.insert_branch_after(at, Opcode::BR_S, 0), Some(9));
            let after = after.emit();
            if at < 8 {
                let mut before = Differential::parse(&original).unwrap();
                assert_eq!(
                    before.insert_branch_before(at + 1, Opcode::BR_S, 0),
                    Some(9)
                );
                assert_eq!(after, before.emit(), "{flag:?} after {at}");
            } else {
                // After the last instruction nothing ends, so the clause is as it was.
                assert_eq!(clauses(&after), unedited);
                let last = Method::parse(&after).unwrap().instructions.pop().unwrap();
                assert_eq!(last, Instruction::br_s(-14));
            }
        }
        // Only a branch can be inserted this way, and only to an instruction.
        let mut both = Differential::parse(&original).unwrap();
        assert_eq!(both.insert_branch_after(0, Opcode::SWITCH, 0), None);
        assert_eq!(both.insert_branch_after(0, Opcode::NOP, 0), None);
        assert_eq!(both.insert_branch_after(8, Opcode::LEAVE, 8), Some(9));
        // The inserted branch is the last instruction now, and can be branched to.
        assert_eq!(both.insert_branch_after(9, Opcode::BR, 9), Some(10));
        both.emit();
    }
    // Nothing can come between a prefix and its instruction.
    // volatile. ldsfld 0x04000001; pop; ret
    let prefixed = [38, 0xfe, 0x13, 0x7e, 1, 0, 0, 4, 0x26, 0x2a];
    let mut both = Differential::parse(&prefixed).unwrap();
    assert_eq!(both.insert_branch_after(0, Opcode::BR_S, 3), None);
    assert_eq!(both.insert_branch_after(2, Opcode::BR_S, 1), None);
    assert_eq!(both.insert_branch_after(1, Opcode::BR_S, 3), Some(4));
    both.emit();
}

#[test]
fn the_end_conventions_of_pointer_based_rewriters_are_one_policy_each() {
    // The ILRewriter of the CLR profiler samples, which the Datadog tracer's rewriter
    // derives from, keeps a clause as four instruction pointers. Its try end points at
    // the first instruction after the try block, and its handler end at the last
    // instruction of the handler. Code that it inserts before the instruction after a
    // block therefore lands inside a try block and outside a handler.
    let catch = CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE;
    let original = guarded(catch);
    let nop = [Instruction::nop()];
    let preceding = InsertPolicy {
        incoming: Incoming::Keep,
        regions: RegionMembership::Preceding,
    };
    let following = InsertPolicy {
        incoming: Incoming::Keep,
        regions: RegionMembership::Following,
    };
    // Before instruction 3, which follows the try block: the block grows by one byte.
    assert_eq!(
        clauses(&inserted_with(&original, 3, false, preceding, &nop)),
        [[1, 4, 8, 3, 0x0100_0002]]
    );
    // Before instruction 7, which follows the handler: the handler is as long as it was.
    assert_eq!(
        clauses(&inserted_with(&original, 7, false, following, &nop)),
        [[1, 3, 7, 3, 0x0100_0002]]
    );

    // Where a handler and the try block around it end at the same instruction, those
    // pointers give the two ends different answers and one policy gives both the same:
    //
    // 0 nop          the outer try block starts
    // 1 leave.s 7    the inner try block
    // 2 pop          the inner handler starts
    // 3 leave.s 7
    // 4 pop          the inner handler and the outer try block end, the outer handler starts
    // 5 leave.s 7
    // 6 nop          the outer handler ends
    // 7 ret
    let code = resolve_leaves(vec![
        Instruction::nop(),
        Instruction::leave_s(7),
        Instruction::pop(),
        Instruction::leave_s(7),
        Instruction::pop(),
        Instruction::leave_s(7),
        Instruction::nop(),
        Instruction::ret(),
    ]);
    let original = body(
        &code,
        &[
            region(&code, catch, 1..2, 2..4, 0x0100_0002),
            region(&code, catch, 0..4, 4..6, 0x0100_0003),
        ],
    );
    assert_eq!(
        clauses(&original_emission(&original)),
        [[1, 2, 3, 3, 0x0100_0002], [0, 6, 6, 3, 0x0100_0003]]
    );
    // In the inner handler and in the outer try block, in front of the outer handler.
    assert_eq!(
        clauses(&inserted_with(&original, 4, false, preceding, &nop)),
        [[1, 2, 3, 4, 0x0100_0002], [0, 7, 7, 3, 0x0100_0003]]
    );
    // In neither, at the start of the outer handler.
    assert_eq!(
        clauses(&inserted_with(&original, 4, false, following, &nop)),
        [[1, 2, 3, 3, 0x0100_0002], [0, 6, 6, 4, 0x0100_0003]]
    );
}

/// A conditional branch with something to skip:
///
/// ```text
/// 0 ldc.i4.0     offset 0
/// 1 brtrue.s 3   offset 1
/// 2 nop          offset 3
/// 3 nop          offset 4
/// 4 ret          offset 5
/// ```
fn forked() -> Vec<u8> {
    let code = [
        Instruction::ldc_i4_0(),
        Instruction::brtrue_s(1),
        Instruction::nop(),
        Instruction::nop(),
        Instruction::ret(),
    ];
    body(&code, &[])
}

/// The same with a switch, whose two cases go to instructions 3 and 4 and whose table
/// ends at offset 14.
fn switched() -> Vec<u8> {
    let code = [
        Instruction::ldc_i4_0(),
        Instruction::switch(2, vec![1, 2]),
        Instruction::nop(),
        Instruction::nop(),
        Instruction::ret(),
    ];
    body(&code, &[])
}

/// A prefix and the instruction that it qualifies, behind a branch:
/// 0 br.s to 1; 1 volatile.; 2 ldsfld; 3 pop; 4 ret
fn prefixed() -> Vec<u8> {
    let code = [
        Instruction::br_s(0),
        Instruction::volatile(),
        Instruction::ldsfld(Token::from_raw(0x0400_0001)),
        Instruction::pop(),
        Instruction::ret(),
    ];
    body(&code, &[])
}

/// The opcodes of an emitted body.
fn opcodes(emitted: &[u8]) -> Vec<Opcode> {
    let method = Method::parse(emitted).unwrap();
    method.instructions.iter().map(|i| i.opcode).collect()
}

fn max_stack(emitted: &[u8]) -> u16 {
    MethodHeader::parse(emitted).unwrap().max_stack()
}

#[test]
fn a_branch_goes_where_it_is_told() {
    let original = forked();
    assert_eq!(displacements(&original_emission(&original)), [1]);
    // To each instruction in turn, the branch itself included. A displacement counts
    // from the instruction after the branch, at offset 3.
    for (target, displacement) in [(0, -3), (1, -2), (2, 0), (3, 1), (4, 2)] {
        let mut both = Differential::parse(&original).unwrap();
        assert!(both.set_branch_target(1, target));
        let emitted = both.emit();
        assert_eq!(displacements(&emitted), [displacement], "to {target}");
        // Nothing else changed, the stack bound included.
        assert_eq!(opcodes(&emitted), opcodes(&original));
        assert_eq!(max_stack(&emitted), 8);
    }
    // A target out of reach of one byte widens the branch, and one back in reach has
    // the form that the branch was given.
    let mut both = Differential::parse(&original).unwrap();
    assert!(both.insert_before(4, &vec![Instruction::nop(); 200]));
    assert!(both.set_branch_target(1, 4));
    let emitted = both.emit();
    assert_eq!(opcodes(&emitted)[1], Opcode::BRTRUE);
    assert_eq!(displacements(&emitted), [202]);
    assert!(both.set_branch_target(1, 2));
    let emitted = both.emit();
    assert_eq!(opcodes(&emitted)[1], Opcode::BRTRUE_S);
    assert_eq!(displacements(&emitted), [0]);
    // Only a branch has a target to set, and a switch is not a branch.
    assert!(!both.set_branch_target(0, 4));
    assert!(!both.set_branch_target(4, 0));
    let mut both = Differential::parse(&switched()).unwrap();
    assert!(!both.set_branch_target(1, 4));
    assert_eq!(both.emit(), original_emission(&switched()));
    // A branch can go to a prefix and not to what the prefix qualifies.
    let mut both = Differential::parse(&prefixed()).unwrap();
    assert!(!both.set_branch_target(0, 2));
    assert_eq!(both.emit(), original_emission(&prefixed()));
    assert!(both.set_branch_target(0, 3));
    assert!(both.set_branch_target(0, 1));
    assert_eq!(both.emit(), original_emission(&prefixed()));
}

#[test]
fn a_branch_takes_another_opcode_and_keeps_its_target() {
    let original = forked();
    let long = |opcode: Opcode| {
        if opcode == Opcode::LEAVE_S {
            Opcode::LEAVE
        } else {
            Opcode::short_to_long_form(opcode)
        }
    };
    for opcode in short_branches().flat_map(|opcode| [opcode, long(opcode)]) {
        let mut both = Differential::parse(&original).unwrap();
        assert!(both.set_branch_opcode(1, opcode));
        let emitted = both.emit();
        assert_eq!(opcodes(&emitted)[1], opcode);
        // The displacement is the one to instruction 3, from wherever the branch ends.
        assert_eq!(displacements(&emitted), [1], "{}", opcode.name);
        // brtrue.s took a value, which the new branch may leave on the stack.
        assert_eq!(max_stack(&emitted), 9, "{}", opcode.name);
        // The branch is an added instruction now, so changing it again adds nothing.
        assert!(both.set_branch_opcode(1, Opcode::BEQ));
        assert!(both.set_branch_opcode(1, Opcode::BR_S));
        let emitted = both.emit();
        assert_eq!(opcodes(&emitted)[1], Opcode::BR_S);
        assert_eq!(max_stack(&emitted), 9);
    }
    // Only a branch opcode will do, and only for a branch.
    let mut both = Differential::parse(&original).unwrap();
    for opcode in [Opcode::NOP, Opcode::SWITCH, Opcode::RET, Opcode::CALL] {
        assert!(!both.set_branch_opcode(1, opcode), "{}", opcode.name);
    }
    assert!(!both.set_branch_opcode(0, Opcode::BR_S));
    assert_eq!(both.emit(), original_emission(&original));
    let mut both = Differential::parse(&switched()).unwrap();
    assert!(!both.set_branch_opcode(1, Opcode::BR_S));

    // ldc.i4.0; ldc.i4.1; beq.s to the ret; nop; ret: a comparison took two values.
    let compared = body(
        &[
            Instruction::ldc_i4_0(),
            Instruction::ldc_i4_1(),
            Instruction::beq_s(1),
            Instruction::nop(),
            Instruction::ret(),
        ],
        &[],
    );
    let mut both = Differential::parse(&compared).unwrap();
    assert!(both.set_branch_opcode(2, Opcode::BR));
    assert_eq!(max_stack(&both.emit()), 10);
    // An unconditional branch took none.
    let mut both = Differential::parse(&prefixed()).unwrap();
    assert!(both.set_branch_opcode(0, Opcode::BRTRUE_S));
    assert_eq!(max_stack(&both.emit()), 8);
}

#[test]
fn the_cases_of_a_switch_are_set_one_by_one_and_all_at_once() {
    let original = switched();
    assert_eq!(displacements(&original_emission(&original)), [1, 2]);
    let mut both = Differential::parse(&original).unwrap();
    assert!(both.set_switch_target(1, 0, 4));
    assert_eq!(displacements(&both.emit()), [2, 2]);
    assert!(both.set_switch_target(1, 1, 2));
    assert_eq!(displacements(&both.emit()), [2, 0]);
    // The switch has two cases, and nothing else has any.
    assert!(!both.set_switch_target(1, 2, 4));
    assert!(!both.set_switch_target(0, 0, 4));
    let mut branch = Differential::parse(&forked()).unwrap();
    assert!(!branch.set_switch_target(1, 0, 4));
    assert!(!branch.set_switch_targets(1, &[4]));
    assert_eq!(branch.emit(), original_emission(&forked()));

    // More cases: the table ends at offset 22 now, and the last case goes to the
    // switch itself, at offset 1.
    let mut both = Differential::parse(&original).unwrap();
    assert!(both.set_switch_targets(1, &[2, 3, 4, 1]));
    let emitted = both.emit();
    assert_eq!(displacements(&emitted), [0, 1, 2, -21]);
    assert_eq!(max_stack(&emitted), 8);
    // Fewer, and none.
    assert!(both.set_switch_targets(1, &[0]));
    assert_eq!(displacements(&both.emit()), [-10]);
    assert!(both.set_switch_targets(1, &[]));
    let emitted = both.emit();
    let method = Method::parse(&emitted).unwrap();
    assert_eq!(method.instructions[1], Instruction::switch(0, Vec::new()));
    assert!(!both.set_switch_target(1, 0, 4));

    // A case can go to a prefix and not to what the prefix qualifies.
    let mut both = Differential::parse(&prefixed()).unwrap();
    assert_eq!(both.insert_switch_before(4, &[1, 3, 4]), Some(5));
    assert!(!both.set_switch_target(5, 0, 2));
    assert!(!both.set_switch_targets(5, &[0, 2]));
    assert_eq!(both.insert_switch_before(4, &[2]), None);
    assert_eq!(both.insert_switch_after(0, &[2]), None);
    // Nothing comes between the prefix and its instruction.
    assert_eq!(both.insert_switch_before(2, &[0]), None);
    assert_eq!(both.insert_switch_after(1, &[0]), None);
    both.emit();
}

#[test]
fn a_switch_is_inserted_before_and_after_an_instruction() {
    let original = switched();
    let mut both = Differential::parse(&original).unwrap();
    // Before the ret, which the second case of the first switch goes to. The new
    // switch is at offset 16 and its table ends at offset 29, where the ret is now.
    assert_eq!(both.insert_switch_before(4, &[0, 4]), Some(5));
    let emitted = both.emit();
    assert_eq!(displacements(&emitted), [1, 15, -29, 0]);
    assert_eq!(max_stack(&emitted), 8);
    // After the last instruction, with no cases.
    assert_eq!(both.insert_switch_after(4, &[]), Some(6));
    let emitted = both.emit();
    let method = Method::parse(&emitted).unwrap();
    assert_eq!(
        method.instructions.last(),
        Some(&Instruction::switch(0, Vec::new()))
    );
    // After an instruction is before the next one.
    let mut before = Differential::parse(&original).unwrap();
    let mut after = Differential::parse(&original).unwrap();
    assert_eq!(before.insert_switch_before(3, &[2, 2, 0]), Some(5));
    assert_eq!(after.insert_switch_after(2, &[2, 2, 0]), Some(5));
    assert_eq!(before.emit(), after.emit());
    // The inserted switch is in the regions of the instruction before it, and what
    // went to the instruction after it still does.
    for flag in sampled().0 {
        let original = guarded(flag);
        let unedited = clauses(&original_emission(&original));
        let mut both = Differential::parse(&original).unwrap();
        assert_eq!(both.insert_switch_before(8, &[0]), Some(9));
        let emitted = both.emit();
        assert_eq!(clauses(&emitted), unedited);
        // The leaves go past the nine bytes of the switch to the ret, and its case goes
        // back from offset 20 to the first instruction.
        assert_eq!(displacements(&emitted), [7 + 9, 1 + 9, -20]);
    }
}

#[test]
fn branches_and_cases_are_sent_from_one_instruction_to_another() {
    // The two leaves of `guarded` go to the ret, instruction 8.
    let catch = CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE;
    let original = guarded(catch);
    let unedited = clauses(&original_emission(&original));
    let mut both = Differential::parse(&original).unwrap();
    assert_eq!(both.retarget(8, 7), Some(2));
    let emitted = both.emit();
    assert_eq!(displacements(&emitted), [6, 0]);
    // The regions stay where they are, the one that ends at instruction 7 as well.
    assert_eq!(clauses(&emitted), unedited);
    // Nothing goes to the ret now, and what goes to instruction 7 can go there again.
    assert_eq!(both.retarget(8, 0), Some(0));
    assert_eq!(both.retarget(7, 7), Some(2));
    assert_eq!(both.emit(), emitted);
    assert_eq!(both.retarget(7, 8), Some(2));
    assert_eq!(both.emit(), original_emission(&original));

    // Each case of a switch is counted, and a branch with it.
    let mut both = Differential::parse(&switched()).unwrap();
    assert_eq!(both.retarget(4, 2), Some(1));
    assert_eq!(displacements(&both.emit()), [1, 0]);
    assert!(both.set_switch_targets(1, &[3, 3, 3]));
    assert_eq!(both.insert_branch_before(0, Opcode::BR, 3), Some(5));
    assert_eq!(both.retarget(3, 0), Some(4));
    // The branch is five bytes long and the table ends at offset 23.
    assert_eq!(displacements(&both.emit()), [0, -18, -18, -18]);

    // Not to what a prefix qualifies.
    let mut both = Differential::parse(&prefixed()).unwrap();
    assert_eq!(both.retarget(1, 2), None);
    assert_eq!(both.retarget(1, 4), Some(1));
    // From offset 2, over the two bytes of the prefix, the five of ldsfld and the pop.
    assert_eq!(displacements(&both.emit()), [8]);
}

#[test]
fn an_instruction_becomes_a_branch_and_keeps_what_went_to_it() {
    // 0 ldc.i4.0; 1 brtrue.s to 3; 2 ret; 3 ret
    let code = [
        Instruction::ldc_i4_0(),
        Instruction::brtrue_s(1),
        Instruction::ret(),
        Instruction::ret(),
    ];
    let original = body(&code, &[]);
    let mut both = Differential::parse(&original).unwrap();
    // One ret after the others, which both of them then go to.
    assert!(both.insert_after(3, &[Instruction::ret()]));
    assert!(both.replace_with_branch(2, Opcode::BR_S, 4));
    assert!(both.replace_with_branch(3, Opcode::LEAVE_S, 4));
    let emitted = both.emit();
    assert_eq!(
        opcodes(&emitted),
        [
            Opcode::LDC_I4_0,
            Opcode::BRTRUE_S,
            Opcode::BR_S,
            Opcode::LEAVE_S,
            Opcode::RET
        ]
    );
    // The conditional branch still goes to instruction 3, which is the leave now.
    assert_eq!(displacements(&emitted), [2, 2, 0]);
    // Each ret may have taken a value, which the branch leaves.
    assert_eq!(max_stack(&emitted), 10);
    // A branch can be replaced with a branch, to itself as well.
    assert!(both.replace_with_branch(1, Opcode::BR, 1));
    assert_eq!(displacements(&both.emit()), [-5, 2, 0]);

    // Only with a branch, which a switch is not.
    let mut both = Differential::parse(&original).unwrap();
    for opcode in [Opcode::NOP, Opcode::SWITCH, Opcode::RET] {
        assert!(!both.replace_with_branch(0, opcode, 1), "{}", opcode.name);
    }
    assert_eq!(both.emit(), original_emission(&original));
    // Not a prefix, not what it qualifies, and not to what it qualifies.
    let mut both = Differential::parse(&prefixed()).unwrap();
    assert!(!both.replace_with_branch(1, Opcode::BR_S, 4));
    assert!(!both.replace_with_branch(2, Opcode::BR_S, 4));
    assert!(!both.replace_with_branch(3, Opcode::BR_S, 2));
    assert_eq!(both.emit(), original_emission(&prefixed()));
    assert!(both.replace_with_branch(3, Opcode::BR_S, 1));
    both.emit();
}

#[test]
fn a_removed_instruction_hands_what_went_to_it_to_the_next_one() {
    // The try offset and length, handler offset and length, and filter offset after
    // each instruction of `guarded` but the last is removed in turn. A region that
    // started or ended at the instruction starts or ends at the one after it.
    let expected = [
        [0, 3, 6, 3, 3],
        [1, 2, 6, 3, 3],
        [1, 1, 5, 3, 2],
        [1, 3, 6, 3, 4],
        [1, 3, 5, 3, 4],
        [1, 3, 7, 2, 4],
        [1, 3, 7, 1, 4],
        [1, 3, 7, 3, 4],
    ];
    for flag in sampled().0 {
        let original = guarded(flag);
        let last = |fields: [u32; 5]| {
            let last = match flag {
                CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FILTER => fields[4],
                CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE => 0x0100_0002,
                _ => 0,
            };
            [fields[0], fields[1], fields[2], fields[3], last]
        };
        for (at, fields) in expected.into_iter().enumerate() {
            let mut both = Differential::parse(&original).unwrap();
            assert!(both.remove_with(at, Incoming::Redirect), "{flag:?} at {at}");
            assert_eq!(clauses(&both.emit()), [last(fields)], "{flag:?} at {at}");
            // Without redirection only what nothing refers to can go: the instructions
            // inside the blocks, and the one in front of the try block.
            let mut both = Differential::parse(&original).unwrap();
            let unreferenced = [0, 2, 4, 6].contains(&at);
            assert_eq!(both.remove_with(at, Incoming::Keep), unreferenced);
            // It is gone then, or still referred to.
            assert!(!both.remove(at));
        }
        // The leaves go to the ret, which nothing follows.
        let mut both = Differential::parse(&original).unwrap();
        assert!(!both.remove_with(8, Incoming::Redirect));
        assert!(!both.remove_with(8, Incoming::Keep));
        assert_eq!(both.emit(), original_emission(&original));
    }

    // Branches and cases follow as well: the brtrue.s that went to instruction 3 goes
    // to the ret, and so do the cases of the switch.
    let mut both = Differential::parse(&forked()).unwrap();
    assert!(both.remove_with(3, Incoming::Redirect));
    assert_eq!(displacements(&both.emit()), [1]);
    assert!(both.remove_with(2, Incoming::Redirect));
    assert_eq!(displacements(&both.emit()), [0]);
    let mut both = Differential::parse(&switched()).unwrap();
    assert!(both.remove_with(3, Incoming::Redirect));
    assert_eq!(displacements(&both.emit()), [1, 1]);
    // A removed instruction took what it took: the brtrue.s a value.
    let mut both = Differential::parse(&forked()).unwrap();
    assert!(both.remove_with(1, Incoming::Redirect));
    assert_eq!(max_stack(&both.emit()), 9);
    // A prefix and what it qualifies stay.
    let mut both = Differential::parse(&prefixed()).unwrap();
    assert!(!both.remove_with(1, Incoming::Redirect));
    assert!(!both.remove_with(2, Incoming::Redirect));
    // The branch to the prefix can go, and then nothing goes to the prefix.
    assert!(both.remove_with(0, Incoming::Redirect));
    both.emit();
}

#[test]
fn a_block_keeps_its_last_instruction() {
    let catch = CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE;
    // try { 0 leave.s } catch { 1 pop; 2 leave.s } 3 ret
    let code = resolve_leaves(vec![
        Instruction::leave_s(3),
        Instruction::pop(),
        Instruction::leave_s(3),
        Instruction::ret(),
    ]);
    let original = body(&code, &[region(&code, catch, 0..1, 1..3, 0x0100_0002)]);
    let mut both = Differential::parse(&original).unwrap();
    // The try block has one instruction.
    assert!(!both.remove_with(0, Incoming::Redirect));
    // The handler has two, and then one.
    assert!(both.remove_with(1, Incoming::Redirect));
    assert_eq!(clauses(&both.emit()), [[0, 2, 2, 2, 0x0100_0002]]);
    assert!(!both.remove_with(2, Incoming::Redirect));
    assert_eq!(clauses(&both.emit()), [[0, 2, 2, 2, 0x0100_0002]]);

    // try { 0 leave.s } filter { 1 endfilter } { 2 pop; 3 leave.s } 4 ret
    let filter = CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FILTER;
    let code = resolve_leaves(vec![
        Instruction::leave_s(4),
        Instruction::endfilter(),
        Instruction::pop(),
        Instruction::leave_s(4),
        Instruction::ret(),
    ]);
    let original = body(&code, &[region(&code, filter, 0..1, 2..4, 1)]);
    let mut both = Differential::parse(&original).unwrap();
    // The filter has one instruction, although its handler has more.
    assert!(!both.remove_with(1, Incoming::Redirect));
    assert!(both.remove_with(2, Incoming::Redirect));
    assert_eq!(clauses(&both.emit()), [[0, 2, 4, 2, 2]]);

    // A handler that runs to the end of the body: nop in a try block; ret; pop; rethrow
    let code = [
        Instruction::nop(),
        Instruction::ret(),
        Instruction::pop(),
        Instruction::rethrow(),
    ];
    let original = body(&code, &[region(&code, catch, 0..1, 2..4, 0x0100_0002)]);
    let mut both = Differential::parse(&original).unwrap();
    assert!(!both.remove_with(0, Incoming::Redirect));
    assert!(both.remove_with(2, Incoming::Redirect));
    assert_eq!(clauses(&both.emit()), [[0, 1, 2, 2, 0x0100_0002]]);
    // The last instruction is all that the handler has now.
    assert!(!both.remove_with(3, Incoming::Redirect));
    // Nothing refers to the last instruction of a handler that has another, so it can
    // go either way, and the handler still ends where the body does.
    let mut both = Differential::parse(&original).unwrap();
    assert!(both.remove_with(3, Incoming::Keep));
    assert_eq!(clauses(&both.emit()), [[0, 1, 2, 1, 0x0100_0002]]);
}

#[test]
fn a_removal_does_not_make_two_handlers_start_together() {
    let token = Handler::Catch(0x0100_0002);
    // A handler from 2 to 8 for a block before it, and inside the handler a region
    // whose own handler comes first: no compiler lays one out this way, and it is valid.
    let mut both = plain();
    assert_eq!(both.add_region(token, (0, 1), (2, 8)), Some(0));
    assert_eq!(both.add_region(token, (5, 6), (3, 4)), Some(1));
    // Without instruction 2 the two handlers would start at instruction 3, which the
    // runtime refuses.
    assert!(!both.remove_with(2, Incoming::Redirect));
    // A filter is no different: one at instruction 3, for a handler at instruction 4.
    assert!(both.set_region_bounds(1, (5, 6), (4, 4)));
    assert!(both.set_region_kind(1, Handler::Filter(3)));
    assert!(!both.remove_with(2, Incoming::Redirect));
    // A protected block may start where the handler around it does.
    assert!(both.set_region_kind(1, token));
    assert!(both.set_region_bounds(1, (3, 4), (5, 6)));
    assert!(both.remove_with(2, Incoming::Redirect));
    assert_eq!(
        both.regions()[1],
        Region {
            number: 0,
            handler: token,
            protected: (0, 1),
            handled: (3, 8)
        }
    );
    both.emit();
}

#[test]
fn the_editor_says_where_control_goes() {
    let mut editor = MethodEditor::parse(&switched()).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    assert_eq!(editor.branch_target(labels[1]), None);
    assert_eq!(
        editor.switch_targets(labels[1]),
        Some(&[labels[3], labels[4]][..])
    );
    assert_eq!(editor.switch_targets(labels[0]), None);
    assert_eq!(editor.incoming(labels[3]), [labels[1]]);
    assert!(editor.incoming(labels[2]).is_empty());
    // A branch before the switch to where its first case goes.
    let branch = editor
        .insert_branch_before(labels[1], Opcode::BR_S, labels[3])
        .unwrap();
    assert_eq!(editor.branch_target(branch), Some(labels[3]));
    assert_eq!(editor.switch_targets(branch), None);
    // In the order of the body, and a switch once for all its cases.
    editor
        .set_switch_targets(labels[1], [labels[3], labels[3]])
        .unwrap();
    assert_eq!(editor.incoming(labels[3]), [branch, labels[1]]);
    assert!(editor.incoming(labels[4]).is_empty());
    // A removed instruction goes nowhere and nothing goes to it.
    editor.remove(branch).unwrap();
    assert_eq!(editor.branch_target(branch), None);
    assert!(editor.incoming(branch).is_empty());
    assert_eq!(editor.incoming(labels[3]), [labels[1]]);
    // Regions are not listed: the try block of `guarded` starts at instruction 1.
    let catch = CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE;
    let editor = MethodEditor::parse(&guarded(catch)).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    assert!(editor.incoming(labels[1]).is_empty());
    assert_eq!(editor.incoming(labels[8]), [labels[2], labels[6]]);
    assert_eq!(editor.branch_target(labels[2]), Some(labels[8]));
}

/// The kind that `guarded` gives its region for each clause flag.
fn handler_of(flag: CorExceptionFlag) -> Handler {
    match flag {
        CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FILTER => Handler::Filter(3),
        CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FINALLY => Handler::Finally,
        CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FAULT => Handler::Fault,
        _ => Handler::Catch(0x0100_0002),
    }
}

/// Twelve `nop`s and a `ret`, numbered from 0 to 12, to lay blocks out in.
fn plain() -> Differential {
    let mut code = vec![Instruction::nop(); 12];
    code.push(Instruction::ret());
    Differential::new(&code).unwrap()
}

/// The numbers of the regions in the order of the exception table.
fn table(both: &Differential) -> Vec<usize> {
    both.regions().iter().map(|region| region.number).collect()
}

/// The flags of every clause of an emitted body, in order.
fn clause_flags(emitted: &[u8]) -> Vec<CorExceptionFlag> {
    let method = Method::parse(emitted).unwrap();
    let flags = |section: &Section| match section {
        Section::FatSection(_, clauses) => clauses.iter().map(|clause| clause.flag).collect(),
        Section::SmallSection(_, clauses) => {
            clauses.iter().map(|clause| clause.flag).collect::<Vec<_>>()
        }
    };
    method.sections.iter().flat_map(flags).collect()
}

#[test]
fn the_regions_of_a_body_are_listed_with_their_blocks() {
    for flag in sampled().0 {
        let mut both = Differential::parse(&guarded(flag)).unwrap();
        let region = Region {
            number: 0,
            handler: handler_of(flag),
            protected: (1, 2),
            handled: (5, 6),
        };
        assert_eq!(both.regions(), [region]);
        // The view is of the body as it is. Code that joins the protected block is its
        // last instruction then, and code in front of the handler is not in it.
        assert!(both.insert_before(3, &[Instruction::nop()]));
        assert!(both.insert_before(5, &[Instruction::nop()]));
        let grown = Region {
            protected: (1, 9),
            ..region
        };
        assert_eq!(both.regions(), [grown]);
        // Code that takes the place of the first instruction of the handler is its
        // first instruction.
        assert!(both.insert_before_with(5, InsertPolicy::ATTACHED, &[Instruction::nop()]));
        let attached = Region {
            handled: (11, 6),
            ..grown
        };
        assert_eq!(both.regions(), [attached]);
        both.emit();
    }
    // A body without regions has none to list, and a name names nothing once its
    // region is removed.
    assert!(Differential::parse(&forked()).unwrap().regions().is_empty());
    let catch = CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE;
    let mut editor = MethodEditor::parse(&guarded(catch)).unwrap();
    let region = editor.regions().next().unwrap();
    assert_eq!(editor.region(region.id), Some(region.clone()));
    editor.remove_region(region.id).unwrap();
    assert_eq!(editor.region(region.id), None);
    assert_eq!(editor.regions().count(), 0);
}

#[test]
fn a_removed_region_that_is_added_again_is_the_clause_it_was() {
    for flag in sampled().0 {
        let original = guarded(flag);
        let mut both = Differential::parse(&original).unwrap();
        assert!(both.remove_region(0));
        assert!(both.regions().is_empty());
        // Without its region the body has no exception section, and a tiny header.
        let emitted = both.emit();
        assert!(Method::parse(&emitted).unwrap().sections.is_empty());
        assert_eq!(emitted.len(), 1 + 12);
        // What the region referred to can be removed now.
        let mut bare = Differential::parse(&original).unwrap();
        assert!(!bare.remove(7));
        assert!(bare.remove_region(0));
        assert!(bare.remove(7));
        bare.emit();
        // A region that is gone cannot be removed or changed.
        assert!(!both.remove_region(0));
        assert!(!both.set_region_bounds(0, (1, 2), (5, 6)));
        assert!(!both.set_region_kind(0, Handler::Finally));

        assert_eq!(both.add_region(handler_of(flag), (1, 2), (5, 6)), Some(1));
        assert_eq!(both.emit(), original_emission(&original), "{flag:?}");
        assert_eq!(clause_flags(&both.emit()), [flag]);
    }
}

#[test]
fn a_body_is_built_from_instructions_branches_and_regions() {
    // The instructions of `guarded` that are not branches, numbered from 0 to 6.
    let code = [
        Instruction::nop(),
        Instruction::nop(),
        Instruction::pop(),
        Instruction::endfilter(),
        Instruction::pop(),
        Instruction::nop(),
        Instruction::ret(),
    ];
    for flag in sampled().0 {
        let original = guarded(flag);
        let mut both = Differential::new(&code).unwrap();
        // The two leaves are instructions 7 and 8.
        assert_eq!(both.insert_branch_after(1, Opcode::LEAVE_S, 6), Some(7));
        assert_eq!(both.insert_branch_after(4, Opcode::LEAVE_S, 6), Some(8));
        let handler = match handler_of(flag) {
            Handler::Filter(_) => Handler::Filter(2),
            handler => handler,
        };
        assert_eq!(both.add_region(handler, (1, 7), (4, 8)), Some(0));
        // Nothing here pushes, so the bound is zero until it is stated.
        assert_eq!(max_stack(&both.emit()), 0);
        both.set_max_stack(max_stack(&original));
        assert_eq!(both.emit(), original_emission(&original), "{flag:?}");
    }

    // A body that needs no fat header gets a tiny one: ldc.i4.1; pop; ret
    let small = [
        Instruction::ldc_i4_1(),
        Instruction::pop(),
        Instruction::ret(),
    ];
    let both = Differential::new(&small).unwrap();
    assert_eq!(both.emit(), [0x0e, 0x17, 0x26, 0x2a]);
    // The bound is everything that is pushed, with a call counted as pushing a result,
    // and past eight values the header is a fat one.
    let mut deep = vec![Instruction::ldc_i4_1(); 8];
    deep.push(Instruction::call(Token::from_raw(0x0600_0001)));
    deep.push(Instruction::ret());
    let both = Differential::new(&deep).unwrap();
    assert_eq!(max_stack(&both.emit()), 9);
    // A body has an instruction, and none that goes to another or qualifies one.
    assert!(Differential::new(&[]).is_none());
    for instruction in [
        Instruction::br_s(0),
        Instruction::leave(0),
        Instruction::switch(0, Vec::new()),
        Instruction::volatile(),
    ] {
        assert!(Differential::new(&[instruction, Instruction::ret()]).is_none());
    }
    // More than a header can state. Miri would take most of an hour to interpret the
    // validation of that many instructions in a crate that has no unsafe code.
    if !cfg!(miri) {
        let wide = vec![Instruction::ldc_i4_1(); 0x1_0000];
        assert!(Differential::new(&wide).is_none());
        assert!(Differential::new(&wide[1..]).is_some());
    }
}

#[test]
fn the_blocks_of_a_region_are_apart_and_in_order() {
    let token = Handler::Catch(0x0100_0002);
    for (handler, protected, handled, accepted) in [
        // The handler follows the protected block, or comes before it.
        (token, (1, 3), (4, 4), true),
        (token, (9, 10), (0, 1), true),
        (token, (0, 0), (12, 12), true),
        // A block ends before it starts.
        (token, (3, 2), (5, 6), false),
        (token, (1, 3), (6, 5), false),
        // The handler shares an instruction with the protected block, is inside it, or
        // is around it.
        (token, (1, 3), (3, 4), false),
        (token, (1, 5), (2, 3), false),
        (token, (2, 3), (1, 5), false),
        (token, (1, 3), (1, 3), false),
        // A filter runs from its first instruction to the handler.
        (Handler::Filter(2), (0, 1), (4, 5), true),
        (Handler::Filter(0), (2, 3), (1, 1), true),
        // It has an instruction, and that is before the handler.
        (Handler::Filter(4), (0, 1), (4, 5), false),
        (Handler::Filter(5), (0, 1), (4, 5), false),
        (Handler::Filter(8), (0, 1), (4, 5), false),
        // It shares no instruction with the protected block.
        (Handler::Filter(1), (0, 1), (4, 5), false),
        (Handler::Filter(0), (2, 3), (5, 6), false),
        (Handler::Finally, (0, 3), (4, 6), true),
        (Handler::Fault, (0, 3), (4, 6), true),
    ] {
        let mut both = plain();
        let added = both.add_region(handler, protected, handled);
        assert_eq!(
            added.is_some(),
            accepted,
            "{handler:?} {protected:?} {handled:?}"
        );
        both.emit();
    }
    // A removed instruction is no end of a block.
    let mut both = plain();
    assert!(both.remove(11));
    assert_eq!(both.add_region(token, (9, 11), (0, 1)), None);
    assert_eq!(both.add_region(token, (9, 10), (11, 11)), None);
    assert_eq!(both.add_region(Handler::Filter(11), (0, 1), (12, 12)), None);
    assert_eq!(both.add_region(token, (9, 10), (0, 1)), Some(0));

    // 0 br.s to 1; 1 volatile.; 2 ldsfld; 3 pop; 4 ret: no block parts the prefix from
    // its instruction, by starting after it or by ending with it.
    for (handler, protected, handled, accepted) in [
        (token, (0, 2), (3, 3), true),
        (token, (1, 2), (3, 3), true),
        (token, (2, 2), (3, 3), false),
        (token, (0, 1), (3, 3), false),
        (token, (3, 3), (2, 2), false),
        (token, (3, 3), (0, 1), false),
        (Handler::Filter(1), (4, 4), (3, 3), true),
        (Handler::Filter(2), (4, 4), (3, 3), false),
    ] {
        let mut both = Differential::parse(&prefixed()).unwrap();
        let added = both.add_region(handler, protected, handled);
        assert_eq!(
            added.is_some(),
            accepted,
            "{handler:?} {protected:?} {handled:?}"
        );
        both.emit();
    }
}

#[test]
fn a_region_lies_apart_from_another_or_inside_one_of_its_blocks() {
    let token = Handler::Catch(0x0100_0002);
    // With a catch region that protects instructions 2 to 5 and handles in 6 to 8.
    for (handler, protected, handled, accepted) in [
        // Apart from it, on either side or on both.
        (token, (0, 1), (9, 10), true),
        (token, (9, 10), (0, 1), true),
        (Handler::Fault, (10, 11), (12, 12), true),
        // Inside its protected block, and inside its handler.
        (token, (2, 3), (4, 4), true),
        (token, (3, 4), (5, 5), true),
        (Handler::Finally, (7, 7), (8, 8), true),
        // Of two blocks that start together one is a protected block.
        (token, (6, 6), (7, 8), true),
        (token, (7, 7), (6, 6), false),
        // Around all of it, with the protected block or with the handler.
        (token, (1, 9), (10, 11), true),
        (token, (2, 8), (9, 9), true),
        (token, (0, 1), (2, 9), true),
        (token, (0, 0), (1, 8), true),
        // Some instructions of a block and not all of them.
        (token, (4, 6), (9, 10), false),
        (token, (0, 2), (9, 10), false),
        (token, (9, 10), (8, 8), false),
        (token, (0, 1), (5, 6), false),
        // Inside a block with one block and not with the other.
        (token, (3, 4), (9, 10), false),
        (token, (9, 10), (3, 4), false),
        (token, (3, 4), (7, 7), false),
        // Around one of its blocks and not the other.
        (token, (1, 5), (9, 10), false),
        (token, (6, 9), (10, 11), false),
        (token, (0, 0), (1, 5), false),
        // The same protected block, for another catch or a filter.
        (token, (2, 5), (9, 10), true),
        (Handler::Filter(9), (2, 5), (10, 11), true),
        // A finally and a fault are the only handler of what they protect.
        (Handler::Finally, (2, 5), (9, 10), false),
        (Handler::Fault, (2, 5), (9, 10), false),
        // A handler is not shared, and is no protected block of another region.
        (token, (0, 1), (6, 8), false),
        (token, (6, 8), (9, 10), false),
        (token, (9, 10), (2, 5), false),
        // Nothing lies in a filter.
        (Handler::Filter(1), (0, 0), (9, 10), false),
        (Handler::Filter(9), (0, 1), (10, 11), true),
    ] {
        let mut both = plain();
        assert_eq!(both.add_region(token, (2, 5), (6, 8)), Some(0));
        let added = both.add_region(handler, protected, handled);
        assert_eq!(
            added.is_some(),
            accepted,
            "{handler:?} {protected:?} {handled:?}"
        );
        // A rejected region leaves the table as it was.
        assert_eq!(table(&both).len(), 1 + usize::from(accepted));
        both.emit();
    }

    // A catch does not share what a finally or a fault protects either.
    for alone in [Handler::Finally, Handler::Fault] {
        let mut both = plain();
        assert_eq!(both.add_region(alone, (2, 5), (6, 8)), Some(0));
        assert_eq!(both.add_region(token, (2, 5), (9, 10)), None);
        assert_eq!(both.add_region(alone, (2, 5), (9, 10)), None);
    }
    // Nothing goes into the filter of a region that is there: one from 2 to 5.
    let mut both = plain();
    assert_eq!(both.add_region(Handler::Filter(2), (0, 1), (6, 8)), Some(0));
    assert_eq!(both.add_region(token, (3, 3), (4, 4)), None);
    assert_eq!(both.add_region(token, (9, 9), (2, 5)), None);
    assert_eq!(both.add_region(token, (6, 6), (7, 7)), Some(1));
    both.emit();
}

#[test]
fn a_new_region_comes_before_the_regions_around_it() {
    let token = Handler::Catch(0x0100_0002);
    let mut both = plain();
    // Region 0 protects 1 to 6 and handles in 7 to 8.
    assert_eq!(both.add_region(token, (1, 6), (7, 8)), Some(0));
    // Inside its protected block: before it in the table.
    assert_eq!(both.add_region(token, (2, 3), (4, 4)), Some(1));
    assert_eq!(table(&both), [1, 0]);
    // Another handler for the same block: after the first one, which the runtime asks
    // first, and before the region around both.
    assert_eq!(both.add_region(Handler::Filter(5), (2, 3), (6, 6)), Some(2));
    assert_eq!(table(&both), [1, 2, 0]);
    // Inside the handler of region 0: before it as well, although only a protected
    // block has to come after what it holds.
    assert_eq!(both.add_region(Handler::Finally, (7, 7), (8, 8)), Some(3));
    assert_eq!(table(&both), [1, 2, 3, 0]);
    // Around everything: last.
    assert_eq!(both.add_region(Handler::Fault, (0, 9), (10, 11)), Some(4));
    assert_eq!(table(&both), [1, 2, 3, 0, 4]);
    // A handler in the handler of region 4 for a block that is not in it is refused.
    assert_eq!(both.add_region(token, (12, 12), (11, 11)), None);
    assert_eq!(table(&both), [1, 2, 3, 0, 4]);
    let emitted = both.emit();
    // The clauses are emitted in that order: try offset and length, handler offset and
    // length, and the token or the filter offset.
    assert_eq!(
        clauses(&emitted),
        [
            [2, 2, 4, 1, 0x0100_0002],
            [2, 2, 6, 1, 5],
            [7, 1, 8, 1, 0],
            [1, 6, 7, 2, 0x0100_0002],
            [0, 10, 10, 2, 0],
        ]
    );
    assert_eq!(
        clause_flags(&emitted),
        [
            CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE,
            CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FILTER,
            CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FINALLY,
            CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE,
            CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FAULT,
        ]
    );

    // A table may list a region in a handler after the region that the handler is of.
    // What is then added around the first goes after it, where it has to be, and not
    // before the region whose handler holds them both.
    let code = vec![Instruction::nop(); 11];
    let outer = region(
        &code,
        CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE,
        1..3,
        5..9,
        0x0100_0002,
    );
    let inner = region(
        &code,
        CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FINALLY,
        6..7,
        7..8,
        0,
    );
    let mut both = Differential::parse(&body(&code, &[outer, inner])).unwrap();
    assert_eq!(table(&both), [0, 1]);
    assert_eq!(both.add_region(token, (5, 7), (8, 8)), Some(2));
    assert_eq!(table(&both), [0, 1, 2]);
    // With nothing inside it, a region in that handler goes before region 0.
    assert!(both.remove_region(2));
    assert_eq!(both.add_region(token, (5, 5), (8, 8)), Some(3));
    assert_eq!(table(&both), [3, 0, 1]);
    both.emit();
}

#[test]
fn a_region_is_given_other_blocks_and_another_kind() {
    let catch = CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE;
    let original = guarded(catch);
    let mut both = Differential::parse(&original).unwrap();
    // One boundary: the protected block starts an instruction earlier.
    assert!(both.set_region_bounds(0, (0, 2), (5, 6)));
    assert_eq!(clauses(&both.emit()), [[0, 4, 7, 3, 0x0100_0002]]);
    // Both blocks at once, and back.
    assert!(both.set_region_bounds(0, (1, 1), (5, 7)));
    assert_eq!(clauses(&both.emit()), [[1, 1, 7, 4, 0x0100_0002]]);
    assert!(both.set_region_bounds(0, (1, 2), (5, 6)));
    assert_eq!(both.emit(), original_emission(&original));
    // Blocks that make no region change nothing.
    assert!(!both.set_region_bounds(0, (1, 5), (5, 6)));
    assert!(!both.set_region_bounds(0, (2, 1), (5, 6)));
    assert_eq!(both.emit(), original_emission(&original));

    // Another type to catch, and each other kind in turn.
    assert!(both.set_region_kind(0, Handler::Catch(0x0200_0003)));
    assert_eq!(clauses(&both.emit()), [[1, 3, 7, 3, 0x0200_0003]]);
    for flag in CLAUSE_KINDS {
        assert!(both.set_region_kind(0, handler_of(flag)));
        assert_eq!(both.emit(), original_emission(&guarded(flag)), "{flag:?}");
    }
    // A filter has to lie before the handler and apart from the protected block.
    for filter in [2, 5, 6, 8] {
        assert!(!both.set_region_kind(0, Handler::Filter(filter)));
    }
    assert!(both.set_region_kind(0, Handler::Filter(4)));
    assert_eq!(clauses(&both.emit()), [[1, 3, 7, 3, 5]]);
    // The filter of a region stays where it is when the blocks change, and has to end
    // where the handler then starts.
    assert!(both.set_region_bounds(0, (0, 2), (5, 7)));
    assert_eq!(
        both.regions()[0],
        Region {
            number: 0,
            handler: Handler::Filter(4),
            protected: (0, 2),
            handled: (5, 7)
        }
    );
    assert!(!both.set_region_bounds(0, (0, 2), (4, 7)));
    assert!(!both.set_region_bounds(0, (0, 4), (5, 7)));
    both.emit();
}

#[test]
fn a_region_keeps_its_place_in_the_table_while_the_order_allows_it() {
    let token = Handler::Catch(0x0100_0002);
    // Two handlers for one block: the runtime asks region 0 first.
    let mut both = plain();
    assert_eq!(both.add_region(token, (1, 2), (3, 4)), Some(0));
    assert_eq!(both.add_region(token, (1, 2), (5, 6)), Some(1));
    assert_eq!(table(&both), [0, 1]);
    // Another handler for region 0 leaves it first.
    assert!(both.set_region_bounds(0, (1, 2), (7, 8)));
    assert_eq!(table(&both), [0, 1]);
    // A kind that cannot share the block is rejected while the block is shared.
    assert!(!both.set_region_kind(0, Handler::Finally));
    assert!(!both.set_region_kind(1, Handler::Fault));
    assert!(both.remove_region(1));
    assert!(both.set_region_kind(0, Handler::Finally));
    both.emit();

    // Two regions side by side: 0 protects 1 to 2, and 1 protects 5 to 6.
    let mut both = plain();
    assert_eq!(both.add_region(token, (1, 2), (3, 3)), Some(0));
    assert_eq!(both.add_region(token, (5, 6), (7, 7)), Some(1));
    // Region 1 around region 0 is still after it.
    assert!(both.set_region_bounds(1, (0, 8), (9, 9)));
    assert_eq!(table(&both), [0, 1]);
    assert!(both.set_region_bounds(1, (5, 6), (7, 7)));
    // Region 0 around region 1 has to come after it, so it moves.
    assert!(both.set_region_bounds(0, (4, 8), (9, 9)));
    assert_eq!(table(&both), [1, 0]);
    // Back where it was, it stays behind region 1: nothing requires another order.
    assert!(both.set_region_bounds(0, (1, 2), (3, 3)));
    assert_eq!(table(&both), [1, 0]);
    // Inside region 1 it has to come first, which it does not, so it moves.
    assert!(both.set_region_bounds(1, (0, 8), (9, 9)));
    assert_eq!(table(&both), [0, 1]);
    assert!(both.set_region_bounds(1, (5, 6), (7, 7)));
    assert!(both.set_region_bounds(0, (5, 5), (6, 6)));
    assert_eq!(table(&both), [0, 1]);
    both.emit();
}

/// Two ways to return a value, and a branch to one of the returns:
///
/// ```text
/// 0 ldc.i4.0     offset 0
/// 1 brtrue.s 4   offset 1
/// 2 ldc.i4.1     offset 3
/// 3 ret          offset 4
/// 4 ldc.i4.2     offset 5
/// 5 br.s 3       offset 6
/// ```
fn returning() -> Vec<u8> {
    let code = [
        Instruction::ldc_i4_0(),
        Instruction::brtrue_s(2),
        Instruction::ldc_i4_1(),
        Instruction::ret(),
        Instruction::ldc_i4_2(),
        Instruction::br_s(-4),
    ];
    body(&code, &[])
}

#[test]
fn a_wrapped_body_returns_its_result_from_one_place_after_the_handler() {
    let mut both = Differential::parse(&returning()).unwrap();
    let (region, handler, epilogue) = both.wrap_in_try_finally(Some(1), &shallow_probe()).unwrap();
    // Six new instructions: the handler, the two that return, and a leave.
    assert_eq!((region, both.count()), (0, 12));
    assert_eq!(
        (&handler[..], &epilogue[..]),
        (&[6, 7, 8][..], &[9, 10][..])
    );
    let emitted = both.emit();
    assert_eq!(
        opcodes(&emitted),
        [
            Opcode::LDC_I4_0,
            Opcode::BRTRUE_S,
            Opcode::LDC_I4_1,
            // The `ret`, under its label, and the leave after it.
            Opcode::STLOC_1,
            Opcode::LEAVE_S,
            Opcode::LDC_I4_2,
            Opcode::BR_S,
            Opcode::LDC_I4_0,
            Opcode::POP,
            Opcode::ENDFINALLY,
            Opcode::LDLOC_1,
            Opcode::RET,
        ]
    );
    // The branch to the `ret` stores the value that it brings and leaves with it.
    assert_eq!(displacements(&emitted), [4, 6, -6]);
    assert_eq!(clauses(&emitted), [[0, 10, 10, 3, 0]]);
    assert_eq!(
        clause_flags(&emitted),
        [CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FINALLY]
    );
    let wrapped = Region {
        number: 0,
        handler: Handler::Finally,
        protected: (0, 5),
        handled: (6, 8),
    };
    assert_eq!(both.regions(), [wrapped]);
    // The bound of eight had room for the probe and for the result.
    assert_eq!(max_stack(&emitted), 8);

    // Code put in front of the first instruction afterwards is outside the block, and
    // code that takes the place of the first instruction that returns runs on the way
    // out, after the handler.
    assert!(both.insert_before(0, &[Instruction::nop()]));
    assert!(both.insert_before_with(epilogue[0], InsertPolicy::ATTACHED, &[Instruction::nop()]));
    let emitted = both.emit();
    assert_eq!(clauses(&emitted), [[1, 10, 11, 3, 0]]);
    assert_eq!(displacements(&emitted), [4, 6, -6]);
    assert_eq!(
        opcodes(&emitted)[11..],
        [Opcode::NOP, Opcode::LDLOC_1, Opcode::RET]
    );
}

#[test]
fn a_body_that_returns_nothing_is_wrapped_without_a_local() {
    // The same body with nothing to return: 0 nop; 1 br.s 3; 2 ret; 3 nop; 4 br.s 2
    let code = [
        Instruction::nop(),
        Instruction::br_s(1),
        Instruction::ret(),
        Instruction::nop(),
        Instruction::br_s(-4),
    ];
    let mut both = Differential::parse(&body(&code, &[])).unwrap();
    // A fault with nothing in it but the instruction that ends it.
    let (region, handler, epilogue) = both.wrap_in_try_fault(None, &[]).unwrap();
    assert_eq!((region, handler, epilogue), (0, vec![5], vec![6]));
    let emitted = both.emit();
    assert_eq!(
        opcodes(&emitted),
        [
            Opcode::NOP,
            Opcode::BR_S,
            Opcode::LEAVE_S,
            Opcode::NOP,
            Opcode::BR_S,
            Opcode::ENDFINALLY,
            Opcode::RET,
        ]
    );
    assert_eq!(displacements(&emitted), [2, 4, -5]);
    assert_eq!(clauses(&emitted), [[0, 8, 8, 1, 0]]);
    assert_eq!(
        clause_flags(&emitted),
        [CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FAULT]
    );

    // A body that never returns gets the instructions that return all the same, where
    // nothing reaches them: 0 nop; 1 br.s 0
    let code = [Instruction::nop(), Instruction::br_s(-3)];
    let mut both = Differential::parse(&body(&code, &[])).unwrap();
    assert!(both.wrap_in_try_finally(Some(300), &[]).is_some());
    let emitted = both.emit();
    assert_eq!(
        opcodes(&emitted),
        [
            Opcode::NOP,
            Opcode::BR_S,
            Opcode::ENDFINALLY,
            Opcode::LDLOC,
            Opcode::RET
        ]
    );
}

#[test]
fn the_regions_of_a_wrapped_body_lie_inside_the_new_one() {
    for flag in sampled().0 {
        // The handler of `guarded` runs to instruction 6, and 7 and 8 follow it.
        let mut both = Differential::parse(&guarded(flag)).unwrap();
        let (region, handler, epilogue) = both.wrap_in_try_finally(None, &shallow_probe()).unwrap();
        // The region of the body is first in the table, as the runtime requires of a
        // region inside another, and its blocks are where they were.
        assert_eq!(table(&both), [0, 1]);
        assert_eq!(region, 1);
        let regions = both.regions();
        assert_eq!((regions[0].protected, regions[0].handled), ((1, 2), (5, 6)));
        assert_eq!(regions[1].protected, (0, 8));
        assert_eq!(regions[1].handled, (handler[0], handler[2]));
        let emitted = both.emit();
        assert_eq!(
            clause_flags(&emitted)[1],
            CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FINALLY
        );
        // The `ret` at offset 11 is a leave of two bytes, so the block is 13 bytes.
        assert_eq!(clauses(&emitted)[1][..4], [0, 13, 13, 3]);
        assert_eq!(opcodes(&emitted).last(), Some(&Opcode::RET));
        assert_eq!(epilogue.len(), 1);
    }
    // A handler that ran to the end of the code ends in front of the new handler:
    // 0 nop; 1 leave.s 4; 2 pop; 3 leave.s 4; 4 ret, turned round so that the handler
    // is last: 0 br.s 2; 1 ret; 2 nop; 3 leave.s 1; 4 pop; 5 leave.s 1
    let code = resolve_leaves(vec![
        Instruction::br_s(1),
        Instruction::ret(),
        Instruction::nop(),
        Instruction::leave_s(1),
        Instruction::pop(),
        Instruction::leave_s(1),
    ]);
    let catch = CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE;
    let last = region(&code, catch, 2..4, 4..6, 0x0100_0002);
    // `region` reads the end of the last block from an offset that the code has none
    // for, so the code gets one more instruction to measure to.
    let mut both = Differential::parse(&body(&code, &[last])).unwrap();
    let (_, handler, _) = both.wrap_in_try_fault(None, &[]).unwrap();
    let regions = both.regions();
    assert_eq!(regions[0].handled, (4, 5));
    assert_eq!(regions[1].protected, (0, 5));
    assert_eq!(regions[1].handled, (handler[0], handler[0]));
    both.emit();
}

#[test]
fn a_wrap_raises_the_stack_bound_only_as_far_as_it_must() {
    let code: Vec<u8> = [Instruction::nop(), Instruction::ret()]
        .iter()
        .flat_map(Instruction::to_bytes)
        .collect();
    let stated = |bound: u16| {
        let mut body = MethodHeader::fat(false, false, bound, 2, Token::NIL).to_bytes();
        body.extend(&code);
        body
    };
    // The calling probe has three values on the stack, the shallow one has one.
    let (shallow, calling) = (shallow_probe(), calling_probe());
    // Miri takes seconds for each emission of a crate that has no unsafe code.
    let bounds: &[u16] = if cfg!(miri) { &[1] } else { &[0, 1, 2, 3, 9] };
    for &bound in bounds {
        for (result, steps, needed) in [
            (None, &[][..], 0),
            (Some(0), &[][..], 1),
            (None, &shallow[..], 1),
            (Some(4), &calling[..], 3),
            (None, &calling[..], 3),
        ] {
            let mut both = Differential::parse(&stated(bound)).unwrap();
            assert!(both.wrap_in_try_finally(result, steps).is_some());
            assert_eq!(max_stack(&both.emit()), bound.max(needed));
            // An edit afterwards adds to the bound as it does in any body.
            assert!(both.insert_before(0, &[Instruction::ldnull(), Instruction::pop()]));
            assert_eq!(max_stack(&both.emit()), bound.max(needed) + 1);
        }
    }
    // Edits before the wrap count as the body that the bound has to hold.
    let mut both = Differential::parse(&stated(1)).unwrap();
    assert!(both.insert_probe_before(0, &calling));
    assert!(both.wrap_in_try_fault(Some(0), &shallow).is_some());
    assert_eq!(max_stack(&both.emit()), 4);
}

#[test]
fn a_body_that_leaves_another_way_or_returns_from_a_block_is_not_wrapped() {
    let method = Token::from_raw(0x0a00_0001);
    let wraps = |code: &[Instruction], clauses: &[SmallSectionClause]| {
        let mut both = Differential::parse(&body(code, clauses)).unwrap();
        let before = both.emit();
        let wrapped = both.wrap_in_try_finally(None, &shallow_probe()).is_some()
            && both.wrap_in_try_fault(Some(2), &[]).is_some();
        // A body that is not wrapped is as it was.
        assert!(wrapped || both.emit() == before);
        wrapped
    };
    assert!(wraps(&[Instruction::nop(), Instruction::ret()], &[]));
    assert!(!wraps(&[Instruction::jmp(method)], &[]));
    let tail = [
        Instruction::tailcall(),
        Instruction::call(method),
        Instruction::ret(),
    ];
    assert!(!wraps(&tail, &[]));

    // 0 nop; 1 ret; 2 pop; 3 endfilter; 4 pop; 5 leave.s 6; 6 ret
    let code = resolve_leaves(vec![
        Instruction::nop(),
        Instruction::ret(),
        Instruction::pop(),
        Instruction::endfilter(),
        Instruction::pop(),
        Instruction::leave_s(6),
        Instruction::ret(),
    ]);
    let catch = CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE;
    let filter = CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FILTER;
    // The `ret` at 1 in the protected block, in the handler and in the filter.
    assert!(!wraps(&code, &[region(&code, catch, 0..2, 4..6, 1)]));
    assert!(!wraps(&code, &[region(&code, catch, 0..1, 1..3, 1)]));
    assert!(!wraps(&code, &[region(&code, filter, 0..1, 2..4, 1)]));
    // Between the blocks it is a `ret` like the last one.
    assert!(wraps(&code, &[region(&code, catch, 0..1, 4..6, 1)]));
    assert!(wraps(&code, &[region(&code, filter, 0..1, 4..6, 2)]));
}

/// The body that the editor emits for `body` when nothing is edited.
fn original_emission(body: &[u8]) -> Vec<u8> {
    Differential::parse(body).unwrap().emit()
}

#[test]
fn nested_and_adjacent_regions_relocate_together() {
    // A catch nested in the try block of a finally, and a second catch whose try block
    // starts where the finally handler ends:
    //
    //  0 nop          the outer and inner try blocks start
    //  1 leave.s 4
    //  2 pop          the inner try block ends and its handler starts
    //  3 leave.s 4
    //  4 nop          the inner handler ends
    //  5 leave.s 8
    //  6 nop          the outer try block ends and the finally handler starts
    //  7 endfinally
    //  8 nop          the finally handler ends and the second try block starts
    //  9 leave.s 12
    // 10 pop          the second try block ends and its handler starts
    // 11 leave.s 12
    // 12 ret          the second handler ends
    let code = resolve_leaves(vec![
        Instruction::nop(),
        Instruction::leave_s(4),
        Instruction::pop(),
        Instruction::leave_s(4),
        Instruction::nop(),
        Instruction::leave_s(8),
        Instruction::nop(),
        Instruction::endfinally(),
        Instruction::nop(),
        Instruction::leave_s(12),
        Instruction::pop(),
        Instruction::leave_s(12),
        Instruction::ret(),
    ]);
    let catch = CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE;
    let finally = CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FINALLY;
    let original = body(
        &code,
        &[
            region(&code, catch, 0..2, 2..4, 0x0100_0002),
            region(&code, finally, 0..6, 6..8, 0),
            region(&code, catch, 8..10, 10..12, 0x0100_0003),
        ],
    );
    assert_eq!(
        clauses(&original_emission(&original)),
        [
            [0, 3, 3, 3, 0x0100_0002],
            [0, 9, 9, 2, 0],
            [11, 3, 14, 3, 0x0100_0003]
        ]
    );
    let nop = [Instruction::nop()];
    // Before the first instruction, the byte is outside both try blocks that start there.
    assert_eq!(
        clauses(&inserted(&original, 0, false, &nop)),
        [
            [1, 3, 4, 3, 0x0100_0002],
            [1, 9, 10, 2, 0],
            [12, 3, 15, 3, 0x0100_0003]
        ]
    );
    // Inside the inner handler, which is inside the outer try block.
    assert_eq!(
        clauses(&inserted(&original, 3, false, &nop)),
        [
            [0, 3, 3, 4, 0x0100_0002],
            [0, 10, 10, 2, 0],
            [12, 3, 15, 3, 0x0100_0003]
        ]
    );
    // Where the finally handler ends and the second try block starts, the byte goes to
    // the handler: it is before the instruction that starts the try block.
    assert_eq!(
        clauses(&inserted(&original, 8, false, &nop)),
        [
            [0, 3, 3, 3, 0x0100_0002],
            [0, 9, 9, 3, 0],
            [12, 3, 15, 3, 0x0100_0003]
        ]
    );
    sweep(&original);
}

#[test]
#[cfg_attr(
    miri,
    ignore = "inserts 22,000 instructions into a crate without unsafe code"
)]
fn small_clause_fields_that_outgrow_their_width_are_not_truncated() {
    let original = guarded(CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FILTER);
    // Enough nine-byte instructions to pass the sixteen bits of a small offset, and
    // enough one-byte instructions to pass the eight bits of a small length.
    let far = vec![Instruction::ldc_i8(0); 7300];
    let long = vec![Instruction::nop(); 300];
    // The try offset, and with it the filter and handler offsets.
    assert_eq!(
        clauses(&inserted(&original, 0, false, &far)),
        [[65_701, 3, 65_707, 3, 65_704]]
    );
    // The try length.
    assert_eq!(
        clauses(&inserted(&original, 2, false, &long)),
        [[1, 303, 307, 3, 304]]
    );
    // The handler offset alone. The leave.s of the try block is widened to reach past
    // the inserted code, which makes the try block three bytes longer.
    assert_eq!(
        clauses(&inserted(&original, 4, false, &far)),
        [[1, 6, 65_710, 3, 7]]
    );
    // The filter offset alone: the code goes into the try block, before the filter.
    assert_eq!(
        clauses(&inserted(&original, 3, false, &far)),
        [[1, 65_706, 65_710, 3, 65_707]]
    );
    // The handler length. The leave.s of the try block reaches over the handler, so it
    // is widened here as well.
    assert_eq!(
        clauses(&inserted(&original, 6, false, &long)),
        [[1, 6, 10, 303, 7]]
    );
}

#[test]
#[cfg_attr(
    miri,
    ignore = "emits thousands of bodies from a crate without unsafe code"
)]
fn every_edit_of_the_compiler_produced_bodies_matches_the_reference() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/managed");
    let manifest = include_str!("fixtures/managed/manifest.txt");
    let code_size = |body: &[u8]| MethodHeader::parse(body).unwrap().code_size() as usize;
    let one = [Instruction::nop()];
    let many = vec![Instruction::nop(); 200];
    let (shallow, calling) = (shallow_probe(), calling_probe());
    // What the sweep reached, so that it cannot pass by doing nothing.
    let (mut bodies, mut widened, mut removed, mut kept, mut probed) = (0, 0, 0, 0, 0);
    // How often a policy sent a branch or a switch case, or a region boundary, somewhere
    // else than the detached insertion did.
    let (mut redirected, mut rejoined) = (0, 0);
    // How many branches and cases were retargeted, how many referenced instructions were
    // removed with what referred to them, and how many branches and switches were edited.
    let (mut retargeted, mut handed_over, mut branches, mut switches) = (0, 0, 0, 0);
    // How many regions the bodies have, and how many were added and refused.
    let (mut listed, mut added, mut refused) = (0, 0, 0);
    // How many instructions returned from the bodies that were wrapped.
    let mut returned = 0;
    for line in manifest.lines().filter(|line| !line.starts_with('#')) {
        let name = line.split_whitespace().next().unwrap();
        let original = std::fs::read(directory.join(format!("{name}.bin"))).unwrap();
        let parse = || Differential::parse(&original).unwrap();
        let count = parse().count();
        let size = code_size(&parse().emit());
        bodies += 1;
        // The regions of the body, taken out and put back in the order of its table:
        // the table is then as the compiler wrote it, which is a table that the runtime
        // takes.
        let regions = parse().regions();
        listed += regions.len();
        let mut both = parse();
        for region in &regions {
            assert!(both.remove_region(region.number), "{name}: {region:?}");
        }
        for region in &regions {
            let again = both.add_region(region.handler, region.protected, region.handled);
            assert!(again.is_some(), "{name}: {region:?}");
        }
        assert_eq!(both.emit(), parse().emit(), "{name}");
        // A region that is given the blocks and the kind that it has stays as it is.
        let mut both = parse();
        for region in &regions {
            assert!(both.set_region_bounds(region.number, region.protected, region.handled));
            assert!(both.set_region_kind(region.number, region.handler));
        }
        assert_eq!(both.emit(), parse().emit(), "{name}");
        // The body in a protected block of each kind, with and without a result to
        // keep. A compiler returns from no block and leaves no other way, so every body
        // is wrapped, and it returns from one place afterwards.
        let returns = |body: &[u8]| opcodes(body).iter().filter(|o| **o == Opcode::RET).count();
        let leaves = |body: &[u8]| {
            let leave = |opcode: &&Opcode| **opcode == Opcode::LEAVE_S || **opcode == Opcode::LEAVE;
            opcodes(body).iter().filter(leave).count()
        };
        let unwrapped = parse().emit();
        for (fault, result, steps) in [
            (false, None, &shallow[..]),
            (false, Some(0), &calling[..]),
            (true, Some(7), &[][..]),
            (true, None, &calling[..]),
        ] {
            let mut both = parse();
            let wrapped = if fault {
                both.wrap_in_try_fault(result, steps)
            } else {
                both.wrap_in_try_finally(result, steps)
            };
            let (region, handler, epilogue) = wrapped.expect(name);
            let emitted = both.emit();
            assert_eq!(returns(&emitted), 1, "{name}");
            assert_eq!(
                leaves(&emitted),
                leaves(&unwrapped) + returns(&unwrapped),
                "{name}"
            );
            // The new region is the last of the table and holds every other one.
            assert_eq!(table(&both).last(), Some(&region), "{name}");
            assert_eq!(region, regions.len(), "{name}");
            let listed = both.regions();
            assert_eq!(listed[region].handled, (handler[0], handler[steps.len()]));
            assert_eq!(listed[region].protected.0, 0, "{name}");
            // A wrapped body is edited like any other: at the instructions that were
            // there, in the handler and where the method returns.
            for at in [0, count - 1, handler[0], epilogue[0]] {
                both.insert_before_with(at, InsertPolicy::ATTACHED, &one);
                both.insert_probe_after(at, &shallow);
            }
            both.emit();
            returned += returns(&unwrapped);
        }
        for at in 0..count {
            for instructions in [&one[..], &many[..]] {
                for after in [false, true] {
                    let mut both = parse();
                    let accepted = if after {
                        both.insert_after(at, instructions)
                    } else {
                        both.insert_before(at, instructions)
                    };
                    let emitted = code_size(&both.emit());
                    // Any growth beyond what was inserted is a branch that was widened.
                    let inserted = if accepted { instructions.len() } else { 0 };
                    assert!(emitted >= size + inserted, "{name} at {at}");
                    widened += usize::from(emitted > size + inserted);
                }
            }
            // One instruction under each policy. The body differs from the detached one
            // exactly when something referred to the place and the policy moved it.
            for after in [false, true] {
                let insert = |policy: InsertPolicy| {
                    let mut both = parse();
                    let accepted = if after {
                        both.insert_after_with(at, policy, &one)
                    } else {
                        both.insert_before_with(at, policy, &one)
                    };
                    (accepted, both.emit())
                };
                let [detached, attached, redirect, rejoin] = POLICIES.map(insert);
                assert_eq!(
                    [&attached, &redirect, &rejoin].map(|other| other.0),
                    [detached.0; 3]
                );
                redirected += usize::from(redirect.1 != detached.1);
                rejoined += usize::from(rejoin.1 != detached.1);
                // Taking over the place is both moves at once.
                assert_eq!(
                    attached.1 == detached.1,
                    redirect.1 == detached.1 && rejoin.1 == detached.1,
                    "{name} at {at}"
                );
            }
            let mut both = parse();
            both.insert_before_with(at, InsertPolicy::ATTACHED, &many);
            both.emit();
            let mut both = parse();
            if both.remove(at) {
                removed += 1;
            } else {
                kept += 1;
            }
            both.emit();
            let mut both = parse();
            both.replace(at, Instruction::ldc_i8(1));
            both.emit();
            for (steps, after) in [(&shallow, false), (&calling, true)] {
                let mut both = parse();
                let accepted = if after {
                    both.insert_probe_after(at, steps)
                } else {
                    both.insert_probe_before(at, steps)
                };
                probed += usize::from(accepted);
                both.emit();
                let mut both = parse();
                let attached = if after {
                    both.insert_probe_after_with(at, InsertPolicy::ATTACHED, steps)
                } else {
                    both.insert_probe_before_with(at, InsertPolicy::ATTACHED, steps)
                };
                assert_eq!(attached, accepted);
                both.emit();
            }
            for (opcode, target) in [
                (Opcode::BR_S, (at + count / 2) % count),
                (Opcode::BRTRUE, 0),
                (Opcode::LEAVE_S, count - 1),
                (Opcode::NOP, at),
            ] {
                let mut both = parse();
                let branch = both.insert_branch_before(at, opcode, target);
                assert_eq!(branch.is_some(), both.count() > count);
                both.emit();
                let mut both = parse();
                let branch = both.insert_branch_after(at, opcode, target);
                assert_eq!(branch.is_some(), both.count() > count);
                both.emit();
            }
            // Edits of where control goes, each on a body of its own.
            let target = (at + count / 2) % count;
            let mut both = parse();
            retargeted += both.retarget(at, target).unwrap_or(0);
            both.emit();
            let mut both = parse();
            let unreferenced = parse().remove(at);
            if both.remove_with(at, Incoming::Redirect) {
                handed_over += usize::from(!unreferenced);
            } else {
                // Redirection only ever lets more be removed.
                assert!(!unreferenced, "{name} at {at}");
            }
            both.emit();
            for opcode in [Opcode::BR_S, Opcode::LEAVE] {
                let mut both = parse();
                both.replace_with_branch(at, opcode, target);
                both.emit();
            }
            let mut both = parse();
            if both.set_branch_target(at, 0) {
                branches += 1;
                assert!(both.set_branch_opcode(at, Opcode::BGE_UN_S));
                both.set_branch_target(at, target);
            }
            both.emit();
            let mut both = parse();
            if both.set_switch_targets(at, &[0, at, 0]) {
                switches += 1;
                assert!(both.set_switch_target(at, 2, at));
                both.set_switch_target(at, 0, target);
            }
            both.emit();
            let mut both = parse();
            both.insert_switch_before(at, &[target, 0]);
            both.insert_switch_after(at, &[]);
            both.emit();
            // A region of each kind wherever one may lie, each on a body of its own.
            let next = (at + 1) % count;
            for (protected, handled) in [
                ((at, at), (next, next)),
                ((at, target), (0, 0)),
                ((0, at), (target, count - 1)),
            ] {
                for handler in [Handler::Finally, Handler::Catch(1), Handler::Filter(target)] {
                    let mut both = parse();
                    match both.add_region(handler, protected, handled) {
                        Some(_) => added += 1,
                        None => refused += 1,
                    }
                    both.emit();
                }
            }
        }
        // Many edits to one editor, checked as they accumulate.
        let mut both = parse();
        for at in 0..count {
            both.insert_before(at, &one);
            if at % 5 == 0 {
                both.insert_after(at, &many);
            }
            // A branch from every third instruction, and an instruction before the branch.
            let target = at * 7 % count;
            if at % 3 == 0
                && let Some(branch) = both.insert_branch_before(at, Opcode::BLT_S, target)
            {
                both.insert_before(branch, &one);
            }
            if at % 4 == 1 {
                both.remove(at);
            }
            // The stack bound: probes, a replacement that pushes, and a stated bound.
            if at % 6 == 2 {
                both.insert_probe_after(at, &calling);
            }
            if at % 7 == 3 {
                both.replace(at, Instruction::ldnull());
            }
            if at % 11 == 5 {
                both.insert_probe_before(at, &shallow);
                both.set_max_stack(3);
            }
            // Insertions that move what refers to the place, and a branch after it.
            if at % 5 == 2 {
                both.insert_before_with(at, POLICIES[at % 4], &one);
            }
            if at % 9 == 4 {
                both.insert_probe_after_with(at, InsertPolicy::ATTACHED, &shallow);
            }
            if at % 13 == 6 {
                both.insert_branch_after(at, Opcode::BR, at * 3 % count);
            }
            // Edits of where control goes.
            if at % 8 == 3 {
                both.retarget(at, at * 5 % count);
            }
            if at % 6 == 1 {
                both.set_branch_target(at, at * 11 % count);
                both.set_branch_opcode(at, Opcode::BLE);
            }
            if at % 10 == 7 {
                both.remove_with(at, Incoming::Redirect);
            }
            if at % 12 == 9 {
                both.replace_with_branch(at, Opcode::BR_S, at * 3 % count);
            }
            if at % 14 == 11
                && let Some(inserted) = both.insert_switch_before(at, &[at, 0])
            {
                both.set_switch_targets(inserted, &[0, at * 2 % count, at]);
                both.set_switch_target(inserted, 1, 0);
            }
            // Regions that come, change and go while the instructions do.
            if at % 9 == 8 {
                let next = (at + 1) % count;
                both.add_region(Handler::Finally, (at, at), (next, next));
            }
            if at % 16 == 15 && both.region_count() > 0 {
                let number = at % both.region_count();
                both.set_region_bounds(number, (at, at), (0, 0));
                both.set_region_kind(number, Handler::Fault);
                if at % 32 == 31 {
                    both.remove_region(number);
                }
            }
            if at % 4 == 0 {
                both.emit();
            }
        }
        both.emit();
        // Whatever the edits left is wrapped or is not, as the reference says.
        both.wrap_in_try_finally(Some(1), &shallow);
        both.emit();
    }
    assert!(bodies >= 10, "the sweep covered {bodies} bodies");
    for (what, reached) in [
        ("widened", widened),
        ("removed", removed),
        ("kept", kept),
        ("probed", probed),
        ("redirected a branch to", redirected),
        ("moved a region boundary to", rejoined),
        ("retargeted a branch to", retargeted),
        ("handed what went to it over from", handed_over),
        ("changed the branch at", branches),
        ("changed the switch at", switches),
        ("listed a region of", listed),
        ("added a region at", added),
        ("refused a region at", refused),
        ("wrapped a body that returned from", returned),
    ] {
        assert!(reached > 0, "no edit {what} an instruction");
    }
}

#[test]
fn probes_and_edits_raise_the_stack_bound_that_the_reference_predicts() {
    let method = Token::from_raw(0x0a00_0001);
    // ldc.i4.1; ldc.i4.2; call; pop; ret, behind a header that allows eight values.
    let original = body(
        &[
            Instruction::ldc_i4_1(),
            Instruction::ldc_i4_2(),
            Instruction::call(method),
            Instruction::pop(),
            Instruction::ret(),
        ],
        &[],
    );
    let parse = || Differential::parse(&original).unwrap();
    let max_stack = |both: &Differential| MethodHeader::parse(&both.emit()).unwrap().max_stack();
    let plain = |instruction: Instruction| -> Step { (instruction, None) };
    let call = |signature: &'static [u8]| -> Step { (Instruction::call(method), Some(signature)) };
    let site = Token::from_raw(0x1100_0001);
    // The steps of each probe and the most values it has on the stack.
    let probes: Vec<(Vec<Step>, u16)> = vec![
        (vec![], 0),
        (vec![plain(Instruction::break_())], 0),
        (vec![call(STATIC_VOID)], 0),
        (shallow_probe(), 1),
        (calling_probe(), 3),
        // static void (int32)
        (
            vec![
                plain(Instruction::ldc_i4_7()),
                call(&[0x00, 0x01, 0x01, 0x08]),
            ],
            1,
        ),
        // A constructor that takes an int32.
        (
            vec![
                plain(Instruction::ldc_i4_7()),
                (Instruction::newobj(method), Some(&[0x20, 0x01, 0x01, 0x08])),
                plain(Instruction::pop()),
            ],
            1,
        ),
        // An unmanaged int32 (int32) through a function pointer.
        (
            vec![
                plain(Instruction::ldc_i4_7()),
                plain(Instruction::ldc_i4_0()),
                (Instruction::calli(site), Some(&[0x09, 0x01, 0x08, 0x08])),
                plain(Instruction::pop()),
            ],
            2,
        ),
        // A generic void <T>(!!0), and a void with a modifier.
        (
            vec![
                plain(Instruction::ldnull()),
                call(&[0x10, 0x01, 0x01, 0x01, 0x1e, 0x00]),
                call(&[0x00, 0x00, 0x1f, 0x05, 0x01]),
            ],
            1,
        ),
        (
            vec![
                plain(Instruction::ldnull()),
                plain(Instruction::dup()),
                plain(Instruction::pop()),
                plain(Instruction::pop()),
            ],
            2,
        ),
    ];
    for (steps, depth) in &probes {
        for at in 0..5 {
            for after in [false, true] {
                let mut both = parse();
                let accepted = if after {
                    both.insert_probe_after(at, steps)
                } else {
                    both.insert_probe_before(at, steps)
                };
                assert!(accepted, "{steps:?} at {at}");
                assert_eq!(max_stack(&both), 8 + depth, "{steps:?} at {at}");
            }
        }
    }
    // Steps that are not a probe: the builder and the model both have to say so.
    let rejected: Vec<Vec<Step>> = vec![
        vec![plain(Instruction::pop())],
        vec![plain(Instruction::ldnull())],
        vec![plain(Instruction::ret())],
        vec![plain(Instruction::ldnull()), plain(Instruction::throw())],
        vec![plain(Instruction::rethrow())],
        vec![plain(Instruction::endfinally())],
        vec![
            plain(Instruction::ldnull()),
            plain(Instruction::endfilter()),
        ],
        vec![plain(Instruction::jmp(method))],
        vec![
            plain(Instruction::ldc_i4_1()),
            plain(Instruction::localloc()),
            plain(Instruction::pop()),
        ],
        vec![plain(Instruction::br_s(0))],
        vec![plain(Instruction::leave(0))],
        vec![
            plain(Instruction::ldnull()),
            plain(Instruction::brtrue_s(0)),
        ],
        vec![
            plain(Instruction::ldnull()),
            plain(Instruction::switch(0, vec![])),
        ],
        vec![plain(Instruction::volatile())],
        // A call without its signature, and a signature without a call.
        vec![plain(Instruction::call(method))],
        vec![(Instruction::nop(), Some(STATIC_VOID))],
        vec![(Instruction::jmp(method), Some(STATIC_VOID))],
        // A vararg method, a property, and newobj of what is not a constructor.
        vec![
            plain(Instruction::ldnull()),
            call(&[0x05, 0x01, 0x01, 0x08]),
        ],
        vec![call(&[0x28, 0x00, 0x08]), plain(Instruction::pop())],
        vec![
            (Instruction::newobj(method), Some(STATIC_VOID)),
            plain(Instruction::pop()),
        ],
        // An argument missing, and a result left behind.
        vec![call(&[0x00, 0x01, 0x01, 0x08])],
        vec![
            plain(Instruction::ldnull()),
            plain(Instruction::ldnull()),
            (Instruction::callvirt(method), Some(INSTANCE_INT_OF_TWO)),
        ],
    ];
    for steps in &rejected {
        let mut both = parse();
        assert!(!both.insert_probe_before(2, steps), "{steps:?}");
        assert!(!both.insert_probe_after(2, steps), "{steps:?}");
        assert_eq!(both.emit(), parse().emit());
    }

    // Edits to one body, with the bound after each.
    let mut both = parse();
    assert!(both.insert_probe_before(0, &shallow_probe()));
    assert!(both.insert_probe_after(4, &calling_probe()));
    assert!(both.insert_probe_before(3, &shallow_probe()));
    assert_eq!(max_stack(&both), 11);
    // ldnull pushes a value.
    assert!(both.insert_before(1, &[Instruction::ldnull(), Instruction::pop()]));
    assert_eq!(max_stack(&both), 12);
    // The call of the parsed body took arguments that nothing counts: at most eight.
    assert!(both.remove(2));
    assert_eq!(max_stack(&both), 20);
    // The parsed pop took a value.
    assert!(both.replace(3, Instruction::nop()));
    assert_eq!(max_stack(&both), 21);
    // A stated bound replaces the count, and later edits add to it.
    both.set_max_stack(40);
    assert_eq!(max_stack(&both), 40);
    assert!(both.insert_probe_after(0, &shallow_probe()));
    assert_eq!(max_stack(&both), 41);

    // At the largest bound, only edits that add nothing are accepted.
    let mut both = parse();
    both.set_max_stack(u16::MAX - 1);
    assert!(both.insert_probe_before(0, &shallow_probe()));
    assert!(both.insert_probe_after(0, &shallow_probe()));
    assert_eq!(max_stack(&both), u16::MAX);
    assert!(!both.insert_probe_before(0, &calling_probe()));
    assert!(!both.insert_before(0, &[Instruction::ldnull()]));
    assert!(!both.insert_after(0, &[Instruction::nop(), Instruction::dup()]));
    assert!(!both.replace(0, Instruction::ldnull()));
    assert!(!both.replace(3, Instruction::nop()));
    assert!(!both.remove(2));
    assert!(both.insert_before(0, &[Instruction::nop()]));
    assert!(both.replace(1, Instruction::nop()));
    assert!(both.remove(1));
    assert_eq!(max_stack(&both), u16::MAX);
}
