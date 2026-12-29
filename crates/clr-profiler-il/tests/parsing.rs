// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Instruction and method-body parsing regressions.
use clr_profiler_il::*;

#[test]
fn tiny_and_fat_round_trip() {
    let tiny = [14, 0x1f, 41, 0x2a];
    assert_eq!(Method::parse(&tiny).unwrap().to_bytes(), tiny);
    let mut fat = vec![3, 0x30, 8, 0, 3, 0, 0, 0, 0, 0, 0, 0];
    fat.extend([0x1f, 41, 0x2a]);
    assert_eq!(Method::parse(&fat).unwrap().to_bytes(), fat);
}

#[test]
fn malformed_inputs_return_errors() {
    for input in [
        vec![],
        vec![3],
        vec![3, 0x30],
        vec![255],
        vec![14, 0x20],
        vec![2],
    ] {
        assert!(Method::parse(&input).is_err(), "{input:?}");
    }
    assert!(Instruction::parse(&[0x45, 255, 255, 255, 255]).is_err());
    assert!(Section::parse(&[1, 3, 0, 0]).is_err());
    assert!(FatSectionClause::parse(&[]).is_err());
    assert!(SmallSectionClause::parse(&[255; 12]).is_err());
}

#[test]
fn exception_clause_flags_keep_strict_validation_and_byte_round_trips() {
    fn check<T: Copy + Eq + Ord + std::hash::Hash + std::fmt::Debug>() {
        assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<u8>());
        assert_eq!(std::mem::align_of::<T>(), std::mem::align_of::<u8>());
    }
    check::<CorExceptionFlag>();
    check::<SectionHeaderFlags>();
    check::<CorILMethodFlags>();

    for bits in 0..=u8::MAX {
        let mut small = [0; 12];
        small[0] = bits;
        let mut fat = [0; 24];
        fat[0] = bits;
        if bits & !0x0f == 0 {
            assert_eq!(SmallSectionClause::parse(&small).unwrap().to_bytes(), small);
            assert_eq!(FatSectionClause::parse(&fat).unwrap().to_bytes(), fat);
        } else {
            assert!(SmallSectionClause::parse(&small).is_err());
            assert!(FatSectionClause::parse(&fat).is_err());
        }
    }
}

/// Check that a failure names a position inside the input or at its end.
fn check_position<T>(result: Result<T, Error>, input: &[u8]) {
    if let Err(error) = result {
        assert!(
            error.offset().is_none_or(|offset| offset <= input.len()),
            "{error} is outside {input:?}"
        );
    }
}

#[test]
fn bounded_random_inputs_never_panic_and_report_positions_inside_the_input() {
    let mut seed = 0x335_u64;
    // Miri interprets this loop several thousand times slower than native code, and the parsers
    // contain no unsafe code, so one input per length is enough there.
    let inputs_per_length = if cfg!(miri) { 1 } else { 64 };
    for length in 0..256 {
        for _ in 0..inputs_per_length {
            let bytes: Vec<_> = (0..length)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    seed as u8
                })
                .collect();
            check_position(Method::parse(&bytes), &bytes);
            check_position(decode_instructions(&bytes), &bytes);
            check_position(MethodEditor::parse(&bytes), &bytes);
            check_position(Instruction::parse(&bytes), &bytes);
            check_position(Section::parse(&bytes), &bytes);
            check_position(Signature::parse(&bytes), &bytes);
        }
    }
}

#[test]
fn compressed_unsigned_boundary_round_trips() {
    for value in [0, 1, 127, 128, 16383, 16384, 0x1fff_ffff] {
        let bytes = compress_data(value).unwrap();
        assert_eq!(uncompress_data(&bytes), Some((value, bytes.len())));
        for end in 0..bytes.len() {
            assert!(uncompress_data(&bytes[..end]).is_none());
        }
    }
    assert!(compress_data(0x2000_0000).is_none());
}

#[test]
fn tiny_limit_is_sixty_three_bytes_and_edits_promote() {
    assert!(Method::tiny(vec![Instruction::nop(); 64]).is_err());
    let tiny = Method::tiny(vec![Instruction::nop(); 63]).unwrap();
    assert!(matches!(tiny.header, MethodHeader::Tiny(_)));
    let mut editor = MethodEditor::parse(&tiny.to_bytes()).unwrap();
    let first = editor.labels().next().unwrap();
    editor.insert_before(first, [Instruction::nop()]).unwrap();
    let promoted = Method::parse(&editor.emit().unwrap()).unwrap();
    assert!(matches!(promoted.header, MethodHeader::Fat(_)));
    assert_eq!(promoted.instructions.len(), 64);
}

#[test]
fn load_int32_selects_the_shortest_encoding() {
    for (value, opcode, len) in [
        (-1, Opcode::LDC_I4_M1, 1),
        (0, Opcode::LDC_I4_0, 1),
        (8, Opcode::LDC_I4_8, 1),
        (-2, Opcode::LDC_I4_S, 2),
        (127, Opcode::LDC_I4_S, 2),
        (128, Opcode::LDC_I4, 5),
    ] {
        let instruction = Instruction::load_int32(value);
        assert_eq!(instruction.opcode, opcode, "{value}");
        assert_eq!(instruction.len(), len, "{value}");
    }
}

/// ldc.i4 0; pop; ret behind a fat header that announces sections, padded to four bytes.
fn guarded_code() -> Vec<u8> {
    let code = [0x20, 0, 0, 0, 0, 0x26, 0x2a];
    let mut body = MethodHeader::fat(true, false, 8, code.len() as u32, Token::NIL).to_bytes();
    body.extend(code);
    body.resize(body.len().next_multiple_of(4), 0);
    body
}

#[test]
fn a_section_that_announces_another_round_trips_in_both_encodings() {
    let small = SmallSectionClause {
        flag: CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE,
        try_offset: 0,
        try_length: 5,
        handler_offset: 5,
        handler_length: 1,
        class_token_or_filter_offset: 0x0100_0002,
    };
    let fat = FatSectionClause {
        flag: CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FINALLY,
        try_offset: 0,
        try_length: 5,
        handler_offset: 5,
        handler_length: 2,
        class_token_or_filter_offset: 0,
    };
    let small_header = |more_sects| SmallSectionHeader {
        is_eh_table: true,
        more_sects,
        data_size: 16,
    };
    let fat_header = |more_sects| FatSectionHeader {
        is_eh_table: true,
        more_sects,
        data_size: 28,
    };
    // A small section first, then a fat one; and the other way round.
    let mut small_first = guarded_code();
    small_first.extend(small_header(true).to_bytes());
    small_first.extend(small.to_bytes());
    small_first.extend(fat_header(false).to_bytes());
    small_first.extend(fat.to_bytes());
    let mut fat_first = guarded_code();
    fat_first.extend(fat_header(true).to_bytes());
    fat_first.extend(fat.to_bytes());
    fat_first.extend(small_header(false).to_bytes());
    fat_first.extend(small.to_bytes());
    for (body, first_is_small) in [(small_first, true), (fat_first, false)] {
        let method = Method::parse(&body).unwrap();
        assert_eq!(method.sections.len(), 2);
        assert_eq!(
            matches!(method.sections[0], Section::SmallSection(..)),
            first_is_small
        );
        assert_eq!(method.to_bytes(), body);
        // The editor gathers both into one fat section, in the same order.
        let emitted = MethodEditor::parse(&body).unwrap().emit().unwrap();
        let emitted = Method::parse(&emitted).unwrap();
        let [Section::FatSection(header, clauses)] = &emitted.sections[..] else {
            panic!("expected one fat section, not {:?}", emitted.sections);
        };
        assert_eq!((header.more_sects, header.data_size), (false, 52));
        let handlers: Vec<_> = clauses.iter().map(|clause| clause.handler_length).collect();
        assert_eq!(handlers, if first_is_small { [1, 2] } else { [2, 1] });
    }
    // The second section is missing although the first announces it.
    let mut missing = guarded_code();
    missing.extend(small_header(true).to_bytes());
    missing.extend(small.to_bytes());
    assert!(Method::parse(&missing).is_err());
}

#[test]
fn only_exception_sections_with_whole_clauses_parse() {
    // The headers can be built for other kinds of section, which the parser does not read.
    let other = FatSectionHeader {
        is_eh_table: false,
        more_sects: false,
        data_size: 4,
    };
    assert_eq!(other.to_bytes(), [0x40, 4, 0, 0]);
    assert!(Section::parse(&other.to_bytes()).is_err());
    let other = SmallSectionHeader {
        is_eh_table: false,
        more_sects: true,
        data_size: 4,
    };
    assert_eq!(other.to_bytes(), [0x80, 4, 0, 0]);
    assert!(Section::parse(&other.to_bytes()).is_err());
    // A fat section one byte short of a clause, and a small one likewise.
    let mut fat = vec![0x41, 4 + 23, 0, 0];
    fat.extend([0; 23]);
    assert!(Section::parse(&fat).is_err());
    let mut small = vec![0x01, 4 + 11, 0, 0];
    small.extend([0; 11]);
    assert!(Section::parse(&small).is_err());
    // An exception section without clauses is whole.
    assert!(Section::parse(&[0x41, 4, 0, 0]).is_ok());
}
