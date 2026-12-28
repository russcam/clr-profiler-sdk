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
