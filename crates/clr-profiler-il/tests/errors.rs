// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Error kinds, the byte offsets they report and their messages.
use clr_profiler_il::*;

/// The kind and offset of the error that `result` holds.
fn failure<T: std::fmt::Debug>(result: Result<T, Error>) -> (ErrorKind, Option<usize>) {
    let error = result.unwrap_err();
    (error.kind(), error.offset())
}

/// A fat header followed by `code`, padded to the four-byte boundary where sections start.
fn fat_body(more_sections: bool, code: &[u8]) -> Vec<u8> {
    let mut body =
        MethodHeader::fat(more_sections, false, 8, code.len() as u32, Token::NIL).to_bytes();
    body.extend(code);
    body.resize(body.len().next_multiple_of(4), 0);
    body
}

#[test]
fn instruction_failures_report_the_first_byte_of_the_instruction() {
    // A tiny header, then nop; nop; ldc.i4 without its operand.
    let tiny = [0x0e, 0x00, 0x00, 0x20];
    assert_eq!(
        failure(Method::parse(&tiny)),
        (ErrorKind::InvalidCil, Some(3))
    );
    assert_eq!(
        failure(decode_instructions(&tiny)),
        (ErrorKind::InvalidCil, Some(3))
    );
    assert_eq!(
        failure(MethodEditor::parse(&tiny)),
        (ErrorKind::InvalidCil, Some(3))
    );
    // The same code behind a twelve-byte fat header.
    assert_eq!(
        failure(Method::parse(&fat_body(false, &[0x00, 0x00, 0x20]))),
        (ErrorKind::InvalidCil, Some(14))
    );
    // 0xfe 0xff is not a two-byte opcode.
    assert_eq!(
        failure(Method::parse(&[0x0e, 0x00, 0xfe, 0xff])),
        (ErrorKind::InvalidCilOpcode, Some(2))
    );
}

#[test]
fn a_body_that_ends_early_reports_where_it_ends() {
    // The tiny header declares three bytes of code and one follows.
    assert_eq!(
        failure(Method::parse(&[0x0e, 0x00])),
        (ErrorKind::InvalidCil, Some(2))
    );
    // A method without code fails where its first instruction would be.
    assert_eq!(
        failure(Method::parse(&[0x02])),
        (ErrorKind::InvalidCil, Some(1))
    );
    // The header is the whole of what failed, so there is no position to report.
    assert_eq!(
        failure(Method::parse(&[])),
        (ErrorKind::InvalidMethodHeader, None)
    );
    assert_eq!(
        failure(MethodHeader::parse(&[3, 0x30])),
        (ErrorKind::InvalidMethodHeader, None)
    );
}

#[test]
fn section_failures_report_the_first_byte_of_the_section() {
    let code = [0x2a];
    // The header promises a section and the body ends after the padded code.
    assert_eq!(
        failure(Method::parse(&fat_body(true, &code))),
        (ErrorKind::InvalidSectionHeader, Some(16))
    );
    // The first section is not an exception table.
    let mut unknown = fat_body(true, &code);
    unknown.extend([0x02, 0, 0, 0]);
    assert_eq!(
        failure(Method::parse(&unknown)),
        (ErrorKind::InvalidSectionHeader, Some(16))
    );
    // A small exception table with one clause, which promises another section.
    let mut table = fat_body(true, &code);
    table.extend([0x81, 16, 0, 0]);
    table.extend([0; 12]);
    assert_eq!(
        failure(Method::parse(&table)),
        (ErrorKind::InvalidSectionHeader, Some(32))
    );
    // The second section is reported at its own offset, not at the first one's.
    table.extend([0x02, 0, 0, 0]);
    assert_eq!(
        failure(Method::parse(&table)),
        (ErrorKind::InvalidSectionHeader, Some(32))
    );
    // Without the promise of another section the same table parses.
    table.truncate(32);
    table[16] = 0x01;
    assert_eq!(Method::parse(&table).unwrap().sections.len(), 1);
}

#[test]
fn parsers_of_one_element_report_no_position() {
    assert_eq!(
        failure(Instruction::parse(&[0x20])),
        (ErrorKind::InvalidCil, None)
    );
    assert_eq!(
        failure(Instruction::parse(&[0xfe, 0xff])),
        (ErrorKind::InvalidCilOpcode, None)
    );
    // Truncated sections and clauses are section failures, whichever field is missing.
    assert_eq!(
        failure(Section::parse(&[])),
        (ErrorKind::InvalidSectionHeader, None)
    );
    assert_eq!(
        failure(Section::parse(&[1, 3, 0, 0])),
        (ErrorKind::InvalidSectionHeader, None)
    );
    assert_eq!(
        failure(FatSectionClause::parse(&[0; 23])),
        (ErrorKind::InvalidSectionHeader, None)
    );
    assert_eq!(
        failure(SmallSectionClause::parse(&[0; 11])),
        (ErrorKind::InvalidSectionHeader, None)
    );
}

#[test]
fn the_editor_reports_the_instruction_that_failed_validation() {
    // br.s to the end of the body, which is not an instruction.
    assert_eq!(
        failure(MethodEditor::parse(&[0x0a, 0x2b, 0x00])),
        (ErrorKind::InvalidCil, Some(1))
    );
    // nop; br.s past the end of the body.
    assert_eq!(
        failure(MethodEditor::parse(&[0x0e, 0x00, 0x2b, 0x05])),
        (ErrorKind::InvalidCil, Some(2))
    );
    // nop; then a reserved prefix byte that the decoder knows and no method may contain.
    assert!(Method::parse(&[0x0a, 0x00, 0xf8]).is_ok());
    assert_eq!(
        failure(MethodEditor::parse(&[0x0a, 0x00, 0xf8])),
        (ErrorKind::InvalidCilOpcode, Some(2))
    );
}

#[test]
fn rejected_edits_and_sizes_report_no_position() {
    let mut editor = MethodEditor::parse(&[0x06, 0x2a]).unwrap();
    let ret = editor.labels().next().unwrap();
    // The last instruction cannot be removed.
    assert_eq!(failure(editor.remove(ret)), (ErrorKind::InvalidCil, None));
    // A branch has to be given as a label, not as a displacement.
    assert_eq!(
        failure(editor.insert_before(ret, [Instruction::br_s(0)])),
        (ErrorKind::InvalidCil, None)
    );
    // Sixty-four bytes of code do not fit a tiny header.
    assert_eq!(
        failure(Method::tiny(vec![Instruction::nop(); 64])),
        (ErrorKind::CodeSize, None)
    );
}

#[test]
fn edits_that_would_break_a_prefix_group_or_an_encoding_are_rejected() {
    // volatile. ldsfld 0x04000001; pop; ret
    let body = [38, 0xfe, 0x13, 0x7e, 1, 0, 0, 4, 0x26, 0x2a];
    let mut editor = MethodEditor::parse(&body).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    let invalid = (ErrorKind::InvalidCil, None);
    let split = (ErrorKind::SplitPrefix, None);
    // A prefix cannot be inserted: it would qualify whatever follows it.
    assert_eq!(
        failure(editor.insert_before(labels[2], [Instruction::volatile()])),
        invalid
    );
    // Nothing can come between the prefix and its instruction, by any kind of insertion.
    let probe = Probe::builder().build().unwrap();
    for result in [
        editor
            .insert_before(labels[1], [Instruction::nop()])
            .map(drop),
        editor
            .insert_after(labels[0], [Instruction::nop()])
            .map(drop),
        editor.insert_probe_before(labels[1], &probe).map(drop),
        editor.insert_probe_after(labels[0], &probe).map(drop),
        editor
            .insert_branch_before(labels[1], Opcode::BR_S, labels[3])
            .map(drop),
        editor
            .insert_branch_after(labels[0], Opcode::BR_S, labels[3])
            .map(drop),
        // Whatever the insertion would move.
        editor
            .insert_before_with(labels[1], InsertPolicy::ATTACHED, [Instruction::nop()])
            .map(drop),
        editor
            .insert_after_with(labels[0], InsertPolicy::ATTACHED, [Instruction::nop()])
            .map(drop),
        editor
            .insert_probe_before_with(labels[1], InsertPolicy::ATTACHED, &probe)
            .map(drop),
        editor
            .insert_probe_after_with(labels[0], InsertPolicy::ATTACHED, &probe)
            .map(drop),
        // A branch cannot go there either.
        editor
            .insert_branch_before(labels[3], Opcode::BR_S, labels[1])
            .map(drop),
        editor
            .insert_branch_after(labels[3], Opcode::BR_S, labels[1])
            .map(drop),
        // Neither of the two can be replaced or removed.
        editor.replace(labels[0], Instruction::nop()),
        editor.replace(labels[1], Instruction::nop()),
        editor.remove(labels[0]),
        editor.remove(labels[1]),
    ] {
        assert_eq!(failure(result), split);
    }
    // Nothing can be replaced by a prefix or a branch.
    assert_eq!(
        failure(editor.replace(labels[2], Instruction::volatile())),
        invalid
    );
    assert_eq!(
        failure(editor.replace(labels[2], Instruction::br_s(0))),
        invalid
    );
    // An operand that the opcode does not take, and an opcode without its operand.
    let extra = Instruction {
        opcode: Opcode::NOP,
        operand: Operand::InlineI(5),
    };
    let missing = Instruction {
        opcode: Opcode::LDC_I4,
        operand: Operand::InlineNone,
    };
    for instruction in [extra, missing] {
        assert_eq!(
            failure(editor.insert_before(labels[2], [instruction.clone()])),
            invalid
        );
        assert_eq!(failure(editor.replace(labels[2], instruction)), invalid);
    }
    // Nothing changed.
    assert_eq!(editor.emit().unwrap(), body);
}

/// A fat body of `code` with one small exception clause.
fn guarded(code: &[u8], clause: [u8; 12]) -> Vec<u8> {
    let mut body = vec![0x0b, 0x30, 2, 0];
    body.extend((code.len() as u32).to_le_bytes());
    body.extend([0; 4]);
    body.extend(code);
    body.resize(body.len().next_multiple_of(4), 0);
    body.extend([1, 16, 0, 0]);
    body.extend(clause);
    body
}

#[test]
fn a_rejected_edit_says_which_label_was_wrong() {
    let unknown = (ErrorKind::UnknownLabel, None);
    let referenced = (ErrorKind::ReferencedLabel, None);
    let probe = Probe::builder().build().unwrap();

    // br.s to the nop; nop; ret
    let body = [0x12, 0x2b, 0x00, 0x00, 0x2a];
    let mut editor = MethodEditor::parse(&body).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    // The target of a branch stays, and so does the body.
    assert_eq!(failure(editor.remove(labels[1])), referenced);
    assert_eq!(editor.emit().unwrap(), body);
    // A label whose instruction was removed names nothing, whatever the edit.
    let gone = editor
        .insert_before(labels[2], [Instruction::nop()])
        .unwrap()[0];
    editor.remove(gone).unwrap();
    assert_eq!(editor.instruction(gone), None);
    for result in [
        editor.insert_before(gone, [Instruction::nop()]).map(drop),
        editor.insert_after(gone, [Instruction::nop()]).map(drop),
        editor.insert_probe_before(gone, &probe).map(drop),
        editor.insert_probe_after(gone, &probe).map(drop),
        editor
            .insert_branch_before(gone, Opcode::BR_S, labels[2])
            .map(drop),
        editor
            .insert_branch_before(labels[2], Opcode::BR_S, gone)
            .map(drop),
        editor
            .insert_branch_after(gone, Opcode::BR_S, labels[2])
            .map(drop),
        editor
            .insert_branch_after(labels[2], Opcode::BR_S, gone)
            .map(drop),
        editor
            .insert_before_with(gone, InsertPolicy::ATTACHED, [Instruction::nop()])
            .map(drop),
        editor
            .insert_after_with(gone, InsertPolicy::ATTACHED, [Instruction::nop()])
            .map(drop),
        editor
            .insert_probe_before_with(gone, InsertPolicy::ATTACHED, &probe)
            .map(drop),
        editor
            .insert_probe_after_with(gone, InsertPolicy::ATTACHED, &probe)
            .map(drop),
        editor.replace(gone, Instruction::nop()),
        editor.remove(gone),
    ] {
        assert_eq!(failure(result), unknown);
    }
    // So does a label of a longer body.
    let longer = MethodEditor::parse(&[0x12, 0x00, 0x00, 0x00, 0x2a]).unwrap();
    let beyond = longer.labels().last().unwrap();
    assert_eq!(failure(editor.remove(beyond)), unknown);
    assert_eq!(editor.emit().unwrap(), body);
    // The branch can go once nothing refers to it, and then its target can.
    editor.remove(labels[0]).unwrap();
    editor.remove(labels[1]).unwrap();
    // The last instruction cannot be removed, which no label is to blame for.
    assert_eq!(
        failure(editor.remove(labels[2])),
        (ErrorKind::InvalidCil, None)
    );

    // ldc.i4.0; switch with one case, the nop; nop; ret
    let body = [0x32, 0x16, 0x45, 1, 0, 0, 0, 0, 0, 0, 0, 0x00, 0x2a];
    let mut editor = MethodEditor::parse(&body).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    assert_eq!(failure(editor.remove(labels[2])), referenced);

    // try { nop; nop; leave.s } filter { pop; ldc.i4.0; endfilter } { pop; leave.s } ret
    // Every boundary of a clause is a reference: the starts of the try block, the filter
    // and the handler, and the instructions after the try block and after the handler.
    let body = guarded(
        &[
            0x00, 0x00, 0xde, 7, 0x26, 0x16, 0xfe, 0x11, 0x26, 0xde, 0, 0x2a,
        ],
        [1, 0, 0, 0, 4, 8, 0, 3, 4, 0, 0, 0],
    );
    let editor = MethodEditor::parse(&body).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    for (index, label) in labels.iter().enumerate() {
        let result = editor.clone().remove(*label);
        if [0, 3, 6, 8].contains(&index) {
            assert_eq!(failure(result), referenced, "instruction {index}");
        } else {
            assert_eq!(result, Ok(()), "instruction {index}");
        }
    }
    // A handler that runs to the end of the body ends at no instruction.
    let body = guarded(
        &[0x00, 0x2a, 0x26, 0xfe, 0x1a],
        [0, 0, 0, 0, 1, 2, 0, 3, 2, 0, 0, 1],
    );
    let mut editor = MethodEditor::parse(&body).unwrap();
    let last = editor.labels().last().unwrap();
    assert_eq!(editor.remove(last), Ok(()));
}

#[test]
fn an_edit_of_where_control_goes_says_what_was_wrong() {
    let not_branch = (ErrorKind::NotBranch, None);
    let unknown = (ErrorKind::UnknownLabel, None);
    let split = (ErrorKind::SplitPrefix, None);
    let invalid = (ErrorKind::InvalidCil, None);
    let referenced = (ErrorKind::ReferencedLabel, None);

    // 0 ldc.i4.0; 1 switch to 3; 2 br.s to 3; 3 volatile.; 4 ldsfld; 5 pop; 6 ret,
    // behind a tiny header for 21 bytes of code. The table of the switch ends at
    // offset 10 and the branch at offset 12, where the prefix is.
    let body = [
        0x56, 0x16, 0x45, 1, 0, 0, 0, 2, 0, 0, 0, 0x2b, 0, 0xfe, 0x13, 0x7e, 1, 0, 0, 4, 0x26, 0x2a,
    ];
    let mut editor = MethodEditor::parse(&body).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    let [constant, switch, branch, prefix, qualified, pop, ret] = labels[..] else {
        panic!("seven instructions, not {}", labels.len());
    };
    let gone = editor.insert_before(ret, [Instruction::nop()]).unwrap()[0];
    editor.remove(gone).unwrap();

    // Only a branch has a target and an opcode to set, and only a switch has cases.
    for result in [
        editor.set_branch_target(constant, ret),
        editor.set_branch_target(switch, ret),
        editor.set_branch_opcode(pop, Opcode::BR_S),
        editor.set_branch_opcode(switch, Opcode::BR_S),
        editor.set_switch_target(branch, 0, ret),
        editor.set_switch_target(ret, 0, ret),
        // The switch has one case, which is case zero.
        editor.set_switch_target(switch, 1, ret),
        editor.set_switch_targets(branch, [ret]),
        editor.set_switch_targets(constant, []),
    ] {
        assert_eq!(failure(result), not_branch);
    }
    // A label that names nothing, as the instruction to edit and as where to go.
    for result in [
        editor.set_branch_target(gone, ret),
        editor.set_branch_target(branch, gone),
        editor.set_branch_opcode(gone, Opcode::BR_S),
        editor.set_switch_target(gone, 0, ret),
        editor.set_switch_target(switch, 0, gone),
        editor.set_switch_targets(gone, [ret]),
        editor.set_switch_targets(switch, [ret, gone]),
        editor.insert_switch_before(gone, [ret]).map(drop),
        editor.insert_switch_before(ret, [gone]).map(drop),
        editor.insert_switch_after(gone, [ret]).map(drop),
        editor.insert_switch_after(ret, [gone]).map(drop),
        editor.retarget(gone, ret).map(drop),
        editor.retarget(ret, gone).map(drop),
        editor.replace_with_branch(gone, Opcode::BR_S, ret),
        editor.replace_with_branch(pop, Opcode::BR_S, gone),
        editor.remove_with(gone, Incoming::Redirect),
        editor.remove_with(gone, Incoming::Keep),
    ] {
        assert_eq!(failure(result), unknown);
    }
    // Nothing goes to what a prefix qualifies or comes between the two, and neither of
    // the two is replaced or removed.
    for result in [
        editor.set_branch_target(branch, qualified),
        editor.set_switch_target(switch, 0, qualified),
        editor.set_switch_targets(switch, [ret, qualified]),
        editor.insert_switch_before(ret, [qualified]).map(drop),
        editor.insert_switch_before(qualified, [ret]).map(drop),
        editor.insert_switch_after(prefix, [ret]).map(drop),
        editor.retarget(prefix, qualified).map(drop),
        editor.replace_with_branch(pop, Opcode::BR_S, qualified),
        editor.replace_with_branch(prefix, Opcode::BR_S, ret),
        editor.replace_with_branch(qualified, Opcode::BR_S, ret),
        editor.remove_with(prefix, Incoming::Redirect),
        editor.remove_with(qualified, Incoming::Redirect),
    ] {
        assert_eq!(failure(result), split);
    }
    // A branch is made with the opcode of a branch.
    for opcode in [Opcode::NOP, Opcode::SWITCH, Opcode::RET] {
        assert_eq!(failure(editor.set_branch_opcode(branch, opcode)), invalid);
        assert_eq!(
            failure(editor.replace_with_branch(pop, opcode, ret)),
            invalid
        );
    }
    // Nothing changed.
    assert_eq!(editor.emit().unwrap(), body);

    // What goes to the last instruction has nowhere else to go.
    editor.set_branch_target(branch, ret).unwrap();
    assert_eq!(
        failure(editor.remove_with(ret, Incoming::Redirect)),
        referenced
    );
    assert_eq!(failure(editor.remove_with(ret, Incoming::Keep)), referenced);
    // The only instruction of a block stays, and so does the only one of a body.
    // try { leave.s } catch { pop; leave.s } ret
    let guarded = guarded(
        &[0xde, 3, 0x26, 0xde, 0, 0x2a],
        [0, 0, 0, 0, 2, 2, 0, 3, 1, 0, 0, 1],
    );
    let mut editor = MethodEditor::parse(&guarded).unwrap();
    let first = editor.labels().next().unwrap();
    assert_eq!(
        failure(editor.remove_with(first, Incoming::Redirect)),
        referenced
    );
    assert_eq!(editor.emit().unwrap()[..18], guarded[..18]);
    let mut editor = MethodEditor::parse(&[0x06, 0x2a]).unwrap();
    let only = editor.labels().next().unwrap();
    assert_eq!(
        failure(editor.remove_with(only, Incoming::Redirect)),
        invalid
    );
}

#[test]
fn a_rejected_region_says_what_was_wrong() {
    let unknown_region = (ErrorKind::UnknownRegion, None);
    let unknown_label = (ErrorKind::UnknownLabel, None);
    let invalid = (ErrorKind::InvalidRegion, None);
    let overlapping = (ErrorKind::OverlappingRegion, None);
    let split = (ErrorKind::SplitPrefix, None);

    // Twelve nops and a ret, with a catch region that protects instructions 2 to 5 and
    // handles in 6 to 8.
    let mut code = vec![Instruction::nop(); 12];
    code.push(Instruction::ret());
    let mut editor = MethodEditor::new(code).unwrap();
    let at: Vec<Label> = editor.labels().collect();
    let catch = RegionKind::Catch(Token::from_raw(0x0100_0002));
    let first = editor
        .add_region(catch, at[2]..=at[5], at[6]..=at[8])
        .unwrap();
    let gone = editor.insert_after(at[12], [Instruction::nop()]).unwrap()[0];
    editor.remove(gone).unwrap();
    let removed = editor
        .add_region(catch, at[10]..=at[10], at[11]..=at[11])
        .unwrap();
    editor.remove_region(removed).unwrap();
    let before: Vec<ExceptionRegion> = editor.regions().collect();

    // Blocks that make no region by themselves.
    for result in [
        editor.add_region(catch, at[10]..=at[9], at[11]..=at[11]),
        editor.add_region(catch, at[9]..=at[10], at[11]..=at[10]),
        editor.add_region(catch, at[9]..=at[10], at[10]..=at[11]),
        editor.add_region(catch, at[9]..=at[11], at[10]..=at[10]),
        // A filter that starts at its handler, after it, and in the protected block.
        editor.add_region(RegionKind::Filter(at[11]), at[9]..=at[9], at[11]..=at[11]),
        editor.add_region(RegionKind::Filter(at[12]), at[9]..=at[9], at[11]..=at[11]),
        editor.add_region(RegionKind::Filter(at[9]), at[9]..=at[9], at[11]..=at[11]),
    ] {
        assert_eq!(failure(result), invalid);
    }
    for result in [
        editor.set_region_bounds(first, at[2]..=at[6], at[6]..=at[8]),
        editor.set_region_bounds(first, at[5]..=at[2], at[6]..=at[8]),
        editor.set_region_kind(first, RegionKind::Filter(at[7])),
        editor.set_region_kind(first, RegionKind::Filter(at[3])),
    ] {
        assert_eq!(failure(result), invalid);
    }
    // Blocks that do not lie with those of the region that is there.
    for result in [
        editor.add_region(catch, at[4]..=at[6], at[9]..=at[10]),
        editor.add_region(catch, at[3]..=at[4], at[9]..=at[10]),
        editor.add_region(catch, at[0]..=at[1], at[6]..=at[8]),
        editor.add_region(RegionKind::Finally, at[2]..=at[5], at[9]..=at[10]),
        editor.add_region(RegionKind::Filter(at[1]), at[0]..=at[0], at[9]..=at[10]),
    ] {
        assert_eq!(failure(result), overlapping);
    }
    let second = editor
        .add_region(catch, at[2]..=at[5], at[9]..=at[10])
        .unwrap();
    for result in [
        editor.set_region_kind(second, RegionKind::Fault),
        editor.set_region_bounds(second, at[2]..=at[5], at[7]..=at[10]),
    ] {
        assert_eq!(failure(result), overlapping);
    }
    editor.remove_region(second).unwrap();
    // A name that names no region, and a label that names no instruction.
    for result in [
        editor.remove_region(removed),
        editor.set_region_bounds(removed, at[10]..=at[10], at[11]..=at[11]),
        editor.set_region_kind(removed, RegionKind::Finally),
    ] {
        assert_eq!(failure(result), unknown_region);
    }
    assert_eq!(editor.region(removed), None);
    for result in [
        editor.add_region(catch, gone..=at[10], at[11]..=at[11]),
        editor.add_region(catch, at[10]..=gone, at[11]..=at[11]),
        editor.add_region(catch, at[10]..=at[10], gone..=at[11]),
        editor.add_region(catch, at[10]..=at[10], at[11]..=gone),
        editor.add_region(RegionKind::Filter(gone), at[11]..=at[11], at[10]..=at[10]),
    ] {
        assert_eq!(failure(result), unknown_label);
    }
    for result in [
        editor.set_region_bounds(first, gone..=at[5], at[6]..=at[8]),
        editor.set_region_kind(first, RegionKind::Filter(gone)),
    ] {
        assert_eq!(failure(result), unknown_label);
    }
    // Nothing changed.
    assert_eq!(editor.regions().collect::<Vec<_>>(), before);

    // 0 nop; 1 volatile.; 2 ldsfld; 3 pop; 4 ret: no block starts between the prefix and
    // its instruction or ends there, and no filter starts there.
    // The tiny header is for ten bytes of code.
    let prefixed = [0x2a, 0x00, 0xfe, 0x13, 0x7e, 1, 0, 0, 4, 0x26, 0x2a];
    let mut editor = MethodEditor::parse(&prefixed).unwrap();
    let at: Vec<Label> = editor.labels().collect();
    for result in [
        editor.add_region(catch, at[2]..=at[2], at[3]..=at[3]),
        editor.add_region(catch, at[0]..=at[1], at[3]..=at[3]),
        editor.add_region(catch, at[3]..=at[3], at[2]..=at[2]),
        editor.add_region(catch, at[3]..=at[3], at[0]..=at[1]),
        editor.add_region(RegionKind::Filter(at[2]), at[4]..=at[4], at[3]..=at[3]),
    ] {
        assert_eq!(failure(result), split);
    }
    let whole = editor
        .add_region(catch, at[1]..=at[2], at[3]..=at[3])
        .unwrap();
    assert_eq!(
        failure(editor.set_region_bounds(whole, at[2]..=at[2], at[3]..=at[3])),
        split
    );
    assert_eq!(editor.regions().count(), 1);
}

#[test]
fn each_kind_of_rejected_edit_has_its_own_message() {
    let messages: Vec<String> = [
        ErrorKind::InvalidCil,
        ErrorKind::UnknownLabel,
        ErrorKind::SplitPrefix,
        ErrorKind::ReferencedLabel,
        ErrorKind::NotBranch,
        ErrorKind::UnknownRegion,
        ErrorKind::InvalidRegion,
        ErrorKind::OverlappingRegion,
        ErrorKind::Unwrappable,
        ErrorKind::StackDepth,
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    assert_eq!(
        messages[1],
        "label of another editor or of a removed instruction"
    );
    assert_eq!(
        messages[2],
        "edit of a prefix and the instruction it qualifies"
    );
    assert_eq!(messages[3], "removal of an instruction that is referred to");
    assert_eq!(
        messages[4],
        "not a branch, not a switch or not a case of the switch"
    );
    assert_eq!(
        messages[5],
        "name of a removed exception region or of another editor's"
    );
    assert_eq!(
        messages[6],
        "exception region whose blocks are empty or share instructions"
    );
    assert_eq!(
        messages[7],
        "exception region that overlaps another or is nested in it in part"
    );
    assert_eq!(
        messages[8],
        "body with a jmp, a tail call or a return inside an exception region"
    );
    for (index, message) in messages.iter().enumerate() {
        assert!(!messages[..index].contains(message), "{message}");
    }
}

#[test]
fn a_body_that_cannot_be_wrapped_says_why_and_stays_as_it_was() {
    let unwrappable = (ErrorKind::Unwrappable, None);
    let probe = Probe::builder().build().unwrap();
    let method = Token::from_raw(0x0a00_0001);

    // jmp, which leaves for another method.
    let mut code = Instruction::jmp(method).to_bytes();
    let mut editor = MethodEditor::parse(&fat_body(false, &code)).unwrap();
    assert_eq!(
        failure(editor.wrap_in_try_finally(None, &probe)),
        unwrappable
    );
    assert_eq!(failure(editor.wrap_in_try_fault(None, &probe)), unwrappable);
    // tail. call; ret, which returns from the method that it calls.
    code = [
        Instruction::tailcall(),
        Instruction::call(method),
        Instruction::ret(),
    ]
    .iter()
    .flat_map(Instruction::to_bytes)
    .collect();
    let mut editor = MethodEditor::parse(&fat_body(false, &code)).unwrap();
    assert_eq!(
        failure(editor.wrap_in_try_fault(Some(0), &probe)),
        unwrappable
    );

    // A `ret` in a block: nop; ret; pop; leave.s to the last ret; ret, where a catch
    // region protects the first two instructions and handles in the next two.
    let code = [0x00, 0x2a, 0x26, 0xde, 0x00, 0x2a];
    let mut body = fat_body(true, &code);
    body.extend([0x01, 0x10, 0x00, 0x00]);
    body.extend([0, 0, 0, 0, 2, 2, 0, 3, 1, 0, 0, 1]);
    let mut editor = MethodEditor::parse(&body).unwrap();
    let before = editor.emit().unwrap();
    assert_eq!(
        failure(editor.wrap_in_try_finally(None, &probe)),
        unwrappable
    );
    assert_eq!(editor.emit().unwrap(), before);
    assert_eq!(editor.regions().count(), 1);

    // A region that the parser took whose protected block is the whole body, handler
    // included, leaves no block for the body to be put in.
    let mut body = fat_body(true, &code);
    body.extend([0x01, 0x10, 0x00, 0x00]);
    body.extend([0, 0, 0, 0, 6, 2, 0, 3, 1, 0, 0, 1]);
    let mut editor = MethodEditor::parse(&body).unwrap();
    let labels: Vec<Label> = editor.labels().collect();
    let before = editor.emit().unwrap();
    // Its first `ret` is in that block, and without it the two blocks are one.
    assert_eq!(
        failure(editor.wrap_in_try_finally(None, &probe)),
        unwrappable
    );
    editor.replace(labels[1], Instruction::nop()).unwrap();
    editor.replace(labels[4], Instruction::nop()).unwrap();
    let replaced = editor.emit().unwrap();
    assert_eq!(
        failure(editor.wrap_in_try_finally(None, &probe)),
        (ErrorKind::OverlappingRegion, None)
    );
    assert_eq!(editor.emit().unwrap(), replaced);
    assert_ne!(replaced, before);
    assert!(editor.labels().eq(labels));
}

#[test]
fn the_editor_rejects_the_reserved_opcodes_that_the_decoder_keeps() {
    // The runtime's table reserves 0x24 and names it `unused`. The decoder keeps the
    // entry, because it describes the table and not what a method may contain.
    assert_eq!(Opcode::from_byte(0x24), Opcode::UNUSED49);
    assert!(Opcode::UNUSED49.is_reserved());
    assert!(!Opcode::NOP.is_reserved());
    // A tiny header for two bytes of code: the reserved opcode, then ret.
    let body = [0x0a, 0x24, 0x2a];
    assert_eq!(Method::parse(&body).unwrap().instructions.len(), 2);
    assert_eq!(
        failure(MethodEditor::parse(&body)),
        (ErrorKind::InvalidCilOpcode, Some(1))
    );
    // Found by fuzzing: ldloca.s 0x11, then 0xfe 0x19. ECMA-335 gives that encoding to
    // the `no.` prefix, which the runtime does not implement and reserves.
    assert_eq!(
        failure(MethodEditor::parse(&[0x12, 0x12, 0x11, 0xfe, 0x19])),
        (ErrorKind::InvalidCilOpcode, Some(3))
    );
    // Every reserved entry of the table is rejected, wherever it is in the body.
    let mut reserved = 0;
    let single = (0..=0xff)
        .filter(|byte| *byte != 0xfe)
        .map(Opcode::from_byte);
    let double = (0..=0xff).filter_map(|byte| Opcode::from_byte_pair((0xfe, byte)).ok());
    for opcode in single.chain(double).filter(Opcode::is_reserved) {
        reserved += 1;
        assert_eq!(opcode.name, "unused");
        assert_eq!(opcode.operand_params, OperandParams::InlineNone);
        let instruction = Instruction {
            opcode,
            operand: Operand::InlineNone,
        };
        // nop; the reserved opcode; ret.
        let mut code = vec![0x00];
        code.extend(instruction.to_bytes());
        code.push(0x2a);
        let mut body = vec![(code.len() as u8) << 2 | 2];
        body.extend(code);
        assert_eq!(
            failure(MethodEditor::parse(&body)),
            (ErrorKind::InvalidCilOpcode, Some(2)),
            "{:02x} {:02x}",
            opcode.byte_1,
            opcode.byte_2
        );
        // An edit cannot bring one in either, and a rejected edit changes nothing.
        let mut editor = MethodEditor::parse(&[0x0a, 0x00, 0x2a]).unwrap();
        let first = editor.labels().next().unwrap();
        for result in [
            editor.insert_before(first, [instruction.clone()]).map(drop),
            editor
                .insert_after(first, [Instruction::nop(), instruction.clone()])
                .map(drop),
            editor.replace(first, instruction),
        ] {
            assert_eq!(failure(result), (ErrorKind::InvalidCilOpcode, None));
        }
        assert_eq!(editor.emit().unwrap(), [0x0a, 0x00, 0x2a]);
    }
    // The pinned table has 65 entries named `unused`.
    assert_eq!(reserved, 65);
}

/// A small exception clause: flags, try offset and length, handler offset and length,
/// then a class token or filter offset.
fn small_clause(flags: u8, try_range: (u16, u8), handler: (u16, u8), extra: u32) -> Vec<u8> {
    SmallSectionClause {
        flag: CorExceptionFlag::from_bits(flags).unwrap(),
        try_offset: try_range.0,
        try_length: try_range.1,
        handler_offset: handler.0,
        handler_length: handler.1,
        class_token_or_filter_offset: extra,
    }
    .to_bytes()
}

/// The same clause in the fat encoding.
fn fat_clause(flags: u8, try_range: (u32, u32), handler: (u32, u32), extra: u32) -> Vec<u8> {
    FatSectionClause {
        flag: CorExceptionFlag::from_bits(flags).unwrap(),
        try_offset: try_range.0,
        try_length: try_range.1,
        handler_offset: handler.0,
        handler_length: handler.1,
        class_token_or_filter_offset: extra,
    }
    .to_bytes()
}

/// ldc.i4 0; pop; ret. Instructions start at code offsets 0, 5 and 6, and the code ends at 7.
const REGION_CODE: [u8; 7] = [0x20, 0, 0, 0, 0, 0x26, 0x2a];
/// Where the first clause of the first section starts: a twelve-byte header, the code padded
/// to eight bytes, and a four-byte section header.
const FIRST_CLAUSE: usize = 24;

/// `REGION_CODE` behind a fat header, followed by one small exception section.
fn small_section_body(clauses: &[Vec<u8>]) -> Vec<u8> {
    let mut body = fat_body(true, &REGION_CODE);
    body.extend([0x01, 4 + 12 * clauses.len() as u8, 0, 0]);
    body.extend(clauses.concat());
    body
}

/// `REGION_CODE` behind a fat header, followed by one fat exception section.
fn fat_section_body(clauses: &[Vec<u8>]) -> Vec<u8> {
    let mut body = fat_body(true, &REGION_CODE);
    body.extend([0x41, 4 + 24 * clauses.len() as u8, 0, 0]);
    body.extend(clauses.concat());
    body
}

#[test]
fn an_exception_region_off_an_instruction_boundary_is_reported_at_its_clause() {
    // The region starts inside the operand of ldc.i4.
    let body = small_section_body(&[small_clause(0, (1, 4), (5, 1), 0)]);
    // The parser does not relate clauses to instructions; the editor has to.
    assert!(Method::parse(&body).is_ok());
    assert_eq!(
        failure(MethodEditor::parse(&body)),
        (ErrorKind::InvalidSectionHeader, Some(FIRST_CLAUSE))
    );
    // The same region moved to cover the whole of ldc.i4 can be edited.
    let valid = small_clause(0, (0, 5), (5, 1), 0);
    assert!(MethodEditor::parse(&small_section_body(std::slice::from_ref(&valid))).is_ok());
    // Each boundary is checked: the end of the try block, then both ends of the handler.
    for clause in [
        small_clause(0, (0, 4), (5, 1), 0),
        small_clause(0, (0, 5), (4, 2), 0),
        small_clause(0, (0, 5), (5, 3), 0),
    ] {
        assert_eq!(
            failure(MethodEditor::parse(&small_section_body(&[clause]))),
            (ErrorKind::InvalidSectionHeader, Some(FIRST_CLAUSE))
        );
    }
    // A later clause is reported at its own offset, twelve bytes on in a small section.
    let body = small_section_body(&[valid, small_clause(0, (0, 5), (5, 3), 0)]);
    assert_eq!(
        failure(MethodEditor::parse(&body)),
        (ErrorKind::InvalidSectionHeader, Some(FIRST_CLAUSE + 12))
    );
}

#[test]
fn a_malformed_exception_clause_is_reported_at_its_clause() {
    // A try block and a handler have to cover at least one byte.
    for clause in [
        small_clause(0, (0, 0), (5, 1), 0),
        small_clause(0, (0, 5), (5, 0), 0),
    ] {
        assert_eq!(
            failure(MethodEditor::parse(&small_section_body(&[clause]))),
            (ErrorKind::InvalidSectionHeader, Some(FIRST_CLAUSE))
        );
    }
    // A filter has to start on an instruction as well; this one starts inside ldc.i4.
    let filter = small_clause(1, (0, 5), (6, 1), 2);
    assert_eq!(
        failure(MethodEditor::parse(&small_section_body(&[filter]))),
        (ErrorKind::InvalidSectionHeader, Some(FIRST_CLAUSE))
    );
    assert!(
        MethodEditor::parse(&small_section_body(&[small_clause(1, (0, 5), (6, 1), 5)])).is_ok()
    );
    // The end of the code is where a block may end, and a filter has to start on an
    // instruction.
    let filter = small_clause(1, (0, 5), (6, 1), 7);
    assert_eq!(
        failure(MethodEditor::parse(&small_section_body(&[filter]))),
        (ErrorKind::InvalidSectionHeader, Some(FIRST_CLAUSE))
    );
    // A fat clause whose offset plus length does not fit 32 bits, for either block.
    let valid = fat_clause(0, (0, 5), (5, 1), 0);
    assert!(MethodEditor::parse(&fat_section_body(std::slice::from_ref(&valid))).is_ok());
    for clause in [
        fat_clause(0, (u32::MAX, 2), (5, 1), 0),
        fat_clause(0, (0, 5), (u32::MAX - 1, 5), 0),
    ] {
        // The second clause of a fat section starts twenty-four bytes after the first.
        let body = fat_section_body(&[valid.clone(), clause]);
        assert!(Method::parse(&body).is_ok());
        assert_eq!(
            failure(MethodEditor::parse(&body)),
            (ErrorKind::InvalidSectionHeader, Some(FIRST_CLAUSE + 24))
        );
    }
}

#[test]
fn a_clause_in_a_later_section_is_reported_at_its_own_offset() {
    // A small section that promises another one, which holds the clause that is wrong.
    let mut body = fat_body(true, &REGION_CODE);
    body.extend([0x81, 16, 0, 0]);
    body.extend(small_clause(0, (0, 5), (5, 1), 0));
    let second = body.len();
    assert_eq!(second, FIRST_CLAUSE + 12);
    body.extend([0x41, 28, 0, 0]);
    body.extend(fat_clause(0, (0, 5), (5, 3), 0));
    assert_eq!(Method::parse(&body).unwrap().sections.len(), 2);
    assert_eq!(
        failure(MethodEditor::parse(&body)),
        (ErrorKind::InvalidSectionHeader, Some(second + 4))
    );
}

#[test]
fn a_split_prefix_group_is_reported_at_the_prefix() {
    // volatile. without the instruction it qualifies, behind a tiny header.
    assert_eq!(
        failure(MethodEditor::parse(&[0x0a, 0xfe, 0x13])),
        (ErrorKind::InvalidCil, Some(1))
    );
    // br.s over the prefix; volatile. ldsfld; pop; ret. The branch lands between the
    // prefix and its instruction, and the prefix is what is reported.
    let code = [0x2b, 0x02, 0xfe, 0x13, 0x7e, 1, 0, 0, 4, 0x26, 0x2a];
    let mut body = vec![(code.len() as u8) << 2 | 2];
    body.extend(code);
    assert!(Method::parse(&body).is_ok());
    assert_eq!(
        failure(MethodEditor::parse(&body)),
        (ErrorKind::InvalidCil, Some(3))
    );
    // A switch target between the two, behind a fat header: ldc.i4.0; switch; then the group.
    let code = [
        0x16, 0x45, 1, 0, 0, 0, 2, 0, 0, 0, 0xfe, 0x13, 0x7e, 1, 0, 0, 4, 0x26, 0x2a,
    ];
    assert_eq!(
        failure(MethodEditor::parse(&fat_body(false, &code))),
        (ErrorKind::InvalidCil, Some(12 + 10))
    );
    // An exception region that starts between them.
    let code = [0xfe, 0x13, 0x7e, 1, 0, 0, 4, 0x26, 0x2a];
    let mut body = fat_body(true, &code);
    body.extend([0x01, 16, 0, 0]);
    body.extend(small_clause(0, (2, 5), (7, 1), 0));
    assert_eq!(
        failure(MethodEditor::parse(&body)),
        (ErrorKind::InvalidCil, Some(12))
    );
    // br.s over unaligned. 1 and volatile. to the ldsfld they qualify. Of two prefixes in
    // a row, the one just before the target is reported.
    let code = [
        0x2b, 0x05, 0xfe, 0x12, 1, 0xfe, 0x13, 0x7e, 1, 0, 0, 4, 0x26, 0x2a,
    ];
    let mut body = vec![(code.len() as u8) << 2 | 2];
    body.extend(code);
    assert_eq!(
        failure(MethodEditor::parse(&body)),
        (ErrorKind::InvalidCil, Some(6))
    );
}

/// A small deterministic generator, so the sweep below needs no dependency.
fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn every_editor_parse_failure_but_a_malformed_header_has_a_position_in_the_input() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/managed");
    let manifest = include_str!("fixtures/managed/manifest.txt");
    let mut state = 0x9e37_79b9_7f4a_7c15;
    // Miri interprets every parse, so it gets a sample of the sweep.
    let rounds = if cfg!(miri) { 20 } else { 400 };
    let (mut failures, mut kinds) = (0, std::collections::HashSet::new());
    for line in manifest.lines().filter(|line| !line.starts_with('#')) {
        let name = line.split_whitespace().next().unwrap();
        let original = std::fs::read(directory.join(format!("{name}.bin"))).unwrap();
        for _ in 0..rounds {
            // Corrupt one to three bytes, and sometimes cut the body short.
            let mut body = original.clone();
            for _ in 0..1 + next(&mut state) % 3 {
                let index = next(&mut state) as usize % body.len();
                body[index] = next(&mut state) as u8;
            }
            if next(&mut state).is_multiple_of(8) {
                body.truncate(next(&mut state) as usize % body.len());
            }
            let Err(error) = MethodEditor::parse(&body) else {
                continue;
            };
            failures += 1;
            kinds.insert(error.kind());
            if error.kind() == ErrorKind::InvalidMethodHeader {
                assert_eq!(error.offset(), None, "{name}: {error}");
            } else {
                let offset = error.offset();
                assert!(
                    offset.is_some_and(|offset| offset <= body.len()),
                    "{name}: {error} for {body:02x?}"
                );
            }
        }
    }
    // The sweep is only evidence if it reaches the failures it is about.
    assert!(
        failures > rounds,
        "{failures} corrupted bodies failed to parse"
    );
    for kind in [
        ErrorKind::InvalidCil,
        ErrorKind::InvalidCilOpcode,
        ErrorKind::InvalidSectionHeader,
    ] {
        assert!(
            kinds.contains(&kind),
            "no corrupted body failed with {kind}"
        );
    }
}

#[test]
fn signature_failures_report_where_decoding_stopped() {
    assert_eq!(
        failure(Signature::parse(&[])),
        (ErrorKind::InvalidSignature, Some(0))
    );
    // A field signature without its type.
    assert_eq!(
        failure(Signature::parse(&[6])),
        (ErrorKind::InvalidSignature, Some(1))
    );
    // A byte after a complete field signature.
    assert_eq!(
        failure(Signature::parse(&[6, 8, 0])),
        (ErrorKind::InvalidSignature, Some(2))
    );
    // An unknown element type is reported just after its tag.
    assert_eq!(
        failure(Signature::parse(&[6, 0x7f])),
        (ErrorKind::InvalidSignature, Some(2))
    );
    // A method signature that declares two parameters and encodes one.
    assert_eq!(
        failure(Signature::parse(&[0, 2, 1, 8])),
        (ErrorKind::InvalidSignature, Some(4))
    );
}

#[test]
fn messages_name_the_failure_and_its_position() {
    assert_eq!(
        Method::parse(&[0x0e, 0x00, 0xfe, 0xff])
            .unwrap_err()
            .to_string(),
        "unknown or unsupported opcode at byte offset 2"
    );
    assert_eq!(
        Method::parse(&[]).unwrap_err().to_string(),
        "truncated, malformed or unsupported method header"
    );
    assert_eq!(
        Signature::parse(&[6]).unwrap_err().to_string(),
        "truncated, malformed or unsupported signature at byte offset 1"
    );
    // An error is a plain value: it can be compared, copied and boxed as a source.
    let error = Method::parse(&[]).unwrap_err();
    assert_eq!(error, Error::from(ErrorKind::InvalidMethodHeader));
    let boxed: Box<dyn std::error::Error + Send + Sync> = Box::new(error);
    assert_eq!(boxed.to_string(), error.to_string());
}
