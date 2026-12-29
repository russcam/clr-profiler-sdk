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

/// The kind and offset of the error that `result` holds.
fn failure<T: std::fmt::Debug>(result: Result<T, Error>) -> (ErrorKind, Option<usize>) {
    let error = result.unwrap_err();
    (error.kind(), error.offset())
}

#[test]
fn array_shapes_are_bounded_by_the_rank() {
    // A field of int32 arrays. An array has at least one dimension.
    assert_eq!(
        failure(Signature::parse(&[6, 0x14, 8, 0, 0, 0])),
        (ErrorKind::InvalidSignature, Some(4))
    );
    // Rank one cannot have two sizes, nor two lower bounds.
    assert_eq!(
        failure(Signature::parse(&[6, 0x14, 8, 1, 2, 3, 4, 0])),
        (ErrorKind::InvalidSignature, Some(5))
    );
    assert_eq!(
        failure(Signature::parse(&[6, 0x14, 8, 1, 0, 2, 0, 0])),
        (ErrorKind::InvalidSignature, Some(6))
    );
    // Fewer sizes and bounds than dimensions are allowed.
    let Signature::Field(TypeSignature::Array {
        rank,
        sizes,
        lower_bounds,
        ..
    }) = Signature::parse(&[6, 0x14, 8, 3, 2, 4, 5, 1, 0]).unwrap()
    else {
        panic!("expected an array field")
    };
    assert_eq!((rank, sizes, lower_bounds), (3, vec![4, 5], vec![0]));
}

#[test]
fn signed_lower_bounds_decode_in_every_width() {
    // The examples of ECMA-335 II.23.2: one, two and four bytes, each with both signs.
    let mut blob = vec![6, 0x14, 8, 8, 0, 8];
    blob.extend([0x06, 0x7b]);
    blob.extend([0x80, 0x80, 0x01]);
    blob.extend([0xbf, 0xfe, 0x80, 0x01]);
    blob.extend([0xdf, 0xff, 0xff, 0xfe, 0xc0, 0x00, 0x00, 0x01]);
    let Signature::Field(TypeSignature::Array { lower_bounds, .. }) =
        Signature::parse(&blob).unwrap()
    else {
        panic!("expected an array field")
    };
    assert_eq!(
        lower_bounds,
        [3, -3, 64, -64, 8191, -8192, 268_435_455, -268_435_456]
    );
}

#[test]
fn class_tokens_sentinels_and_void_are_validated() {
    // A class token names a row, and rows start at one.
    assert_eq!(
        failure(Signature::parse(&[6, 0x12, 0x00])),
        (ErrorKind::InvalidSignature, Some(3))
    );
    // A row number has twenty-four bits; this coded token holds 0x1000000.
    assert_eq!(
        failure(Signature::parse(&[6, 0x12, 0xc4, 0, 0, 0])),
        (ErrorKind::InvalidSignature, Some(6))
    );
    // The largest row number is accepted.
    assert_eq!(
        Signature::parse(&[6, 0x12, 0xc3, 0xff, 0xff, 0xfc]).unwrap(),
        Signature::Field(TypeSignature::Class {
            value_type: false,
            token: Token::from_raw(0x02ff_ffff),
        })
    );
    // A vararg call site marks where its optional arguments start, once.
    let Signature::Method(method) = Signature::parse(&[5, 2, 1, 8, 0x41, 8]).unwrap() else {
        panic!("expected a method")
    };
    assert_eq!(method.sentinel, Some(1));
    assert_eq!(method.parameters.len(), 2);
    assert_eq!(
        failure(Signature::parse(&[5, 2, 1, 0x41, 8, 0x41, 8])),
        (ErrorKind::InvalidSignature, Some(5))
    );
    // void is a return type and not a parameter type.
    assert!(Signature::parse(&[0, 0, 1]).is_ok());
    assert_eq!(
        failure(Signature::parse(&[0, 1, 1, 1])),
        (ErrorKind::InvalidSignature, Some(4))
    );
    // Function pointers that return function pointers are nested without limit in the
    // encoding, and to a fixed depth here.
    let mut nested = vec![6];
    for _ in 0..70 {
        nested.extend([0x1b, 0, 0]);
    }
    nested.push(8);
    assert_eq!(
        Signature::parse(&nested).unwrap_err().kind(),
        ErrorKind::InvalidSignature
    );
    let shallow = [6, 0x1b, 0, 0, 0x1b, 0, 0, 8];
    assert!(Signature::parse(&shallow).is_ok());
}
