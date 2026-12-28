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
fn an_exception_region_off_an_instruction_boundary_is_a_section_failure() {
    // ldc.i4 0; pop; ret, with a region that starts inside the operand of ldc.i4.
    let mut body = fat_body(true, &[0x20, 0, 0, 0, 0, 0x26, 0x2a]);
    body.extend([0x01, 16, 0, 0]);
    let clause = body.len();
    // Flags, try offset and length, handler offset and length, class token.
    body.extend([0, 0, 1, 0, 4, 5, 0, 1, 0, 0, 0, 0]);
    // The parser does not relate clauses to instructions; the editor has to.
    assert!(Method::parse(&body).is_ok());
    assert_eq!(
        failure(MethodEditor::parse(&body)),
        (ErrorKind::InvalidSectionHeader, None)
    );
    // The same region moved to cover the whole of ldc.i4 can be edited.
    body[clause + 2] = 0;
    body[clause + 4] = 5;
    assert!(MethodEditor::parse(&body).is_ok());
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
