// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Offsets are measured in code bytes, independently of headers and EH alignment.
use clr_profiler_il::*;

#[test]
fn tiny_and_fat_headers_have_the_same_instruction_offsets_and_owned_operands() {
    // ldarg 300; ldc.i4 1234; br.s ret; ret
    let code = [
        0xfe, 0x09, 0x2c, 0x01, 0x20, 0xd2, 0x04, 0x00, 0x00, 0x2b, 0x00, 0x2a,
    ];
    let mut tiny = vec![((code.len() as u8) << 2) | 2];
    tiny.extend(code);
    let mut fat = MethodHeader::fat(false, false, 2, code.len() as u32, Token::NIL).to_bytes();
    fat.extend(code);
    for mut bytes in [tiny, fat] {
        let decoded = decode_instructions(&bytes).unwrap();
        bytes.fill(0); // Snapshots neither borrow the input nor retain its address.
        assert_eq!(
            decoded.iter().map(|i| i.offset).collect::<Vec<_>>(),
            [0, 4, 9, 11]
        );
        assert_eq!(decoded[0].instruction, Instruction::ldarg(300));
        assert_eq!(decoded[1].instruction, Instruction::ldc_i4(1234));
        assert_eq!(
            decoded
                .iter()
                .flat_map(|i| i.instruction.to_bytes())
                .collect::<Vec<_>>(),
            code
        );
    }
}

#[test]
fn switch_and_prefix_lengths_are_included_in_offsets() {
    // volatile.; ldsfld token; switch(two relative displacements); ret
    let mut body = vec![
        ((21u8) << 2) | 2,
        0xfe,
        0x13,
        0x7e,
        1,
        0,
        0,
        4,
        0x45,
        2,
        0,
        0,
        0,
    ];
    body.extend(0i32.to_le_bytes());
    body.extend((-13i32).to_le_bytes());
    body.push(0x2a);
    let decoded = decode_instructions(&body).unwrap();
    assert_eq!(
        decoded.iter().map(|i| i.offset).collect::<Vec<_>>(),
        [0, 2, 7, 20]
    );
    assert_eq!(decoded[0].instruction.opcode, Opcode::VOLATILE);
    assert!(
        matches!(&decoded[2].instruction.operand, Operand::InlineSwitch(2, targets) if targets == &[0, -13])
    );
    // The decoder reports operand data even when this particular instruction
    // sequence would not be verifiable IL; it is not a stack/type verifier.
}

#[test]
fn malformed_method_headers_operands_and_sections_keep_parser_errors() {
    let header = decode_instructions(&[]).unwrap_err();
    assert_eq!(header.kind(), ErrorKind::InvalidMethodHeader);
    assert_eq!(header.offset(), None);
    // The instruction that lacks its operand starts after the one-byte tiny header.
    let operand = decode_instructions(&[6, 0x20]).unwrap_err();
    assert_eq!(operand.kind(), ErrorKind::InvalidCil);
    assert_eq!(operand.offset(), Some(1));
    let mut truncated_section = MethodHeader::fat(true, false, 1, 1, Token::NIL).to_bytes();
    truncated_section.extend([0x2a, 0, 0, 0]);
    // The section would start at the next four-byte boundary, which is the end of the body.
    let section = decode_instructions(&truncated_section).unwrap_err();
    assert_eq!(section.kind(), ErrorKind::InvalidSectionHeader);
    assert_eq!(section.offset(), Some(16));
}
