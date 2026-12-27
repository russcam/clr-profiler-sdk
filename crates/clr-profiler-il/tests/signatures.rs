// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Signature decoding and malformed-input regressions.
use clr_profiler_il::*;
#[test]
fn generic_method_locals_modifiers_function_pointers_and_arrays() {
    let Signature::Method(method) =
        Signature::parse(&[0x10, 1, 1, 0x1e, 0, 0x1d, 0x13, 0]).unwrap()
    else {
        panic!()
    };
    assert_eq!(method.generic_parameters, 1);
    assert_eq!(
        method.return_type,
        TypeSignature::GenericParameter {
            method: true,
            index: 0
        }
    );
    assert!(Signature::parse(&[7, 2, 0x45, 0x10, 8, 0x15, 0x12, 5, 1, 8]).is_ok());
    assert!(Signature::parse(&[6, 0x1b, 0, 0, 1]).is_ok());
    assert!(Signature::parse(&[0, 0, 0x1f, 5, 1]).is_ok());
    let Signature::Field(TypeSignature::Array {
        rank, lower_bounds, ..
    }) = Signature::parse(&[6, 0x14, 8, 1, 0, 1, 0x7b]).unwrap()
    else {
        panic!()
    };
    assert_eq!(rank, 1);
    assert_eq!(lower_bounds, [-3]);
}
#[test]
fn truncation_excessive_nesting_invalid_tokens_and_trailing_data_fail() {
    for bytes in [
        &[][..],
        &[0, 1, 1][..],
        &[6, 0x12, 7][..],
        &[0, 0, 1, 0][..],
        &[7, 0xff][..],
        &[0, 1, 1, 0x41, 8][..],
    ] {
        assert!(Signature::parse(bytes).is_err(), "{bytes:?}");
    }
    let mut deep = vec![6];
    deep.extend(vec![0x1d; 100]);
    deep.push(8);
    assert!(Signature::parse(&deep).is_err());
    let mut seed = 335u32;
    for len in 0..256 {
        let bytes: Vec<_> = (0..len)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            })
            .collect();
        let _ = Signature::parse(&bytes);
    }
}
