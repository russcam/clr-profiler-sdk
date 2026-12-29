// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Signature decoding and encoding, local-variable signatures and malformed-input
//! regressions.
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

/// Signatures as compilers write them, with every number in its shortest form.
const BLOBS: [&[u8]; 14] = [
    // static void ()
    &[0x00, 0x00, 0x01],
    // instance int32 (int32, string)
    &[0x20, 0x02, 0x08, 0x08, 0x0e],
    // A generic method of one parameter that returns it from an array of the type's.
    &[0x10, 1, 1, 0x1e, 0, 0x1d, 0x13, 0],
    // vararg void (int32, ..., int64)
    &[0x05, 0x02, 0x01, 0x08, 0x41, 0x0a],
    // Locals: a pinned by-reference int32 and a generic instance over int32.
    &[7, 2, 0x45, 0x10, 8, 0x15, 0x12, 5, 1, 8],
    // A field that is a function pointer to static void ().
    &[6, 0x1b, 0, 0, 1],
    // A method that returns void behind a required modifier.
    &[0, 0, 0x1f, 5, 1],
    // An array of rank one with a lower bound of -3, and of rank three with sizes and
    // bounds that need two and four bytes: 100, -65 and 8192, and 16384 with -8193.
    &[6, 0x14, 8, 1, 0, 1, 0x7b],
    &[6, 0x14, 8, 3, 1, 100, 2, 0x80, 0x83, 0xc0, 0x00, 0x40, 0x00],
    &[
        6, 0x14, 8, 2, 1, 0xc0, 0x00, 0x40, 0x00, 1, 0xdf, 0xff, 0xbf, 0xff,
    ],
    // A method instantiation over a value type whose TypeRef row needs two bytes.
    &[10, 2, 0x11, 0x84, 0x01, 0x0f, 0x01],
    // A TypeSpec, an optional modifier and typedbyref among locals.
    &[7, 3, 0x12, 0x0a, 0x20, 0x09, 0x08, 0x16],
    // The least and the greatest lower bound of each width.
    &[6, 0x14, 8, 4, 0, 4, 0x01, 0x7e, 0x80, 0x01, 0xbf, 0xfe],
    &[
        6, 0x14, 8, 2, 0, 2, 0xc0, 0x00, 0x00, 0x01, 0xdf, 0xff, 0xff, 0xfe,
    ],
];

#[test]
fn a_signature_is_encoded_as_the_blob_it_was_parsed_from() {
    for blob in BLOBS {
        let signature = Signature::parse(blob).unwrap();
        assert_eq!(signature.to_bytes().unwrap(), blob, "{signature:?}");
    }
    let Signature::Field(TypeSignature::Array { lower_bounds, .. }) =
        Signature::parse(BLOBS[12]).unwrap()
    else {
        panic!()
    };
    assert_eq!(lower_bounds, [-64, 63, -8192, 8191]);
    let Signature::Field(TypeSignature::Array { lower_bounds, .. }) =
        Signature::parse(BLOBS[13]).unwrap()
    else {
        panic!()
    };
    assert_eq!(lower_bounds, [-0x1000_0000, 0x0fff_ffff]);
    // A number that was written with more bytes than it needs is written with fewer,
    // and is the same number: a parameter count of one in two bytes and in four.
    for long in [&[0, 0x80, 1, 1, 8][..], &[0, 0xc0, 0, 0, 1, 1, 8][..]] {
        let signature = Signature::parse(long).unwrap();
        let short = signature.to_bytes().unwrap();
        assert_eq!(short, [0, 1, 1, 8]);
        assert_eq!(Signature::parse(&short).unwrap(), signature);
    }
}

#[test]
fn a_value_that_is_no_signature_is_not_encoded() {
    let int = TypeSignature::Primitive(0x08);
    let method = |return_type: TypeSignature, parameters: Vec<TypeSignature>| MethodSignature {
        calling_convention: 0,
        generic_parameters: 0,
        return_type,
        parameters,
        sentinel: None,
    };
    let class = |raw: u32| TypeSignature::Class {
        value_type: false,
        token: Token::from_raw(raw),
    };
    let array = |rank: u32, sizes: Vec<u32>, lower_bounds: Vec<i32>| TypeSignature::Array {
        element: Box::new(int.clone()),
        rank,
        sizes,
        lower_bounds,
    };
    let mut deep = int.clone();
    for _ in 0..100 {
        deep = TypeSignature::Vector(Box::new(deep));
    }
    let rejected = [
        // A tag that is no primitive, and void where a value is needed.
        Signature::Field(TypeSignature::Primitive(0x45)),
        Signature::Field(TypeSignature::Primitive(0x01)),
        Signature::Method(method(int.clone(), vec![TypeSignature::Primitive(0x01)])),
        // A token of a table that a signature does not name, and one of no row.
        Signature::Field(class(0x0600_0001)),
        Signature::Field(class(0x0200_0000)),
        // A pinned type outside a local-variable signature.
        Signature::Field(TypeSignature::Pinned(Box::new(int.clone()))),
        // A generic parameter count that the calling convention does not announce, a
        // sentinel in a method that takes a fixed list, and one after the last parameter.
        Signature::Method(MethodSignature {
            generic_parameters: 1,
            ..method(int.clone(), vec![])
        }),
        Signature::Method(MethodSignature {
            sentinel: Some(0),
            ..method(int.clone(), vec![int.clone()])
        }),
        Signature::Method(MethodSignature {
            calling_convention: 5,
            sentinel: Some(1),
            ..method(int.clone(), vec![int.clone()])
        }),
        // An array without a dimension, with more sizes than dimensions, and with a
        // size and a lower bound that the encoding has no room for.
        Signature::Field(array(0, vec![], vec![])),
        Signature::Field(array(1, vec![1, 2], vec![])),
        Signature::Field(array(1, vec![0x2000_0000], vec![])),
        Signature::Field(array(1, vec![], vec![0x1000_0000])),
        Signature::Field(array(1, vec![], vec![-0x1000_0001])),
        // Types nested more deeply than the parser reads.
        Signature::Field(deep),
    ];
    for signature in rejected {
        let error = signature.to_bytes().unwrap_err();
        assert_eq!(
            (error.kind(), error.offset()),
            (ErrorKind::InvalidSignature, None),
            "{signature:?}"
        );
    }
    // The deepest nesting that the parser reads is encoded.
    let mut deepest = int.clone();
    for _ in 0..64 {
        deepest = TypeSignature::Vector(Box::new(deepest));
    }
    let blob = Signature::Field(deepest.clone()).to_bytes().unwrap();
    assert_eq!(Signature::parse(&blob).unwrap(), Signature::Field(deepest));
}

#[test]
fn locals_are_added_after_the_locals_of_a_body() {
    // A body without locals gets its first ones.
    let mut locals = LocalSignature::new();
    assert!(locals.is_empty());
    assert_eq!(locals.to_bytes(), [7, 0]);
    assert_eq!(locals.push(&TypeSignature::Primitive(0x08)).unwrap(), 0);
    let pinned = TypeSignature::Pinned(Box::new(TypeSignature::ByRef(Box::new(
        TypeSignature::Primitive(0x05),
    ))));
    assert_eq!(locals.push(&pinned).unwrap(), 1);
    assert_eq!((locals.len(), locals.is_empty()), (2, false));
    assert_eq!(locals.to_bytes(), [7, 2, 0x08, 0x45, 0x10, 0x05]);

    // The locals that a body has are kept byte for byte, also where a number has more
    // bytes than it needs: here the count, and the token of the generic instance.
    let blob = [7, 0x80, 2, 0x45, 0x10, 8, 0x15, 0x12, 0x80, 5, 1, 8];
    let mut locals = LocalSignature::parse(&blob).unwrap();
    assert_eq!(locals.len(), 2);
    assert_eq!(locals.push(&TypeSignature::Primitive(0x0e)).unwrap(), 2);
    let pushed = locals.to_bytes();
    assert_eq!(pushed[..2], [7, 3]);
    assert_eq!(
        pushed[2..],
        [0x45, 0x10, 8, 0x15, 0x12, 0x80, 5, 1, 8, 0x0e]
    );
    let Signature::Locals(read) = Signature::parse(&pushed).unwrap() else {
        panic!()
    };
    assert_eq!(read.len(), 3);
    assert_eq!(LocalSignature::parse(&pushed).unwrap(), locals);
}

#[test]
fn a_local_for_what_a_method_returns_has_the_return_type() {
    let method = |blob: &[u8]| {
        let Signature::Method(method) = Signature::parse(blob).unwrap() else {
            panic!()
        };
        method
    };
    let mut locals = LocalSignature::parse(&[7, 1, 8]).unwrap();
    // Nothing for void, with and without a modifier in front of it.
    assert_eq!(locals.push_result(&method(&[0, 0, 1])).unwrap(), None);
    assert_eq!(
        locals.push_result(&method(&[0, 0, 0x1f, 5, 1])).unwrap(),
        None
    );
    assert!(method(&[0, 0, 0x20, 5, 0x1f, 9, 1]).returns_void());
    assert_eq!(locals.to_bytes(), [7, 1, 8]);
    // A string, a by-reference return behind a modifier, and a generic parameter of the
    // method, each as its return type is written.
    assert_eq!(locals.push_result(&method(&[0, 0, 0x0e])).unwrap(), Some(1));
    let by_reference = method(&[0x20, 1, 0x1f, 9, 0x10, 0x08, 0x08]);
    assert!(!by_reference.returns_void());
    assert_eq!(locals.push_result(&by_reference).unwrap(), Some(2));
    let generic = method(&[0x10, 1, 0, 0x1e, 0]);
    assert_eq!(locals.push_result(&generic).unwrap(), Some(3));
    assert_eq!(
        locals.to_bytes(),
        [7, 4, 8, 0x0e, 0x1f, 9, 0x10, 0x08, 0x1e, 0]
    );
}

#[test]
fn a_local_signature_takes_what_a_local_can_be_and_no_more_than_fit() {
    let invalid = |result: Result<u16, Error>| {
        let error = result.unwrap_err();
        assert_eq!(
            (error.kind(), error.offset()),
            (ErrorKind::InvalidSignature, None)
        );
    };
    let mut locals = LocalSignature::new();
    // void, a tag that is no type, and a token of another table.
    invalid(locals.push(&TypeSignature::Primitive(0x01)));
    invalid(locals.push(&TypeSignature::Primitive(0x41)));
    invalid(locals.push(&TypeSignature::Class {
        value_type: true,
        token: Token::from_raw(0x0400_0001),
    }));
    assert!(locals.is_empty());

    // Signatures of other kinds, and blobs that are none: one that counts more locals
    // than it has bytes for, and one whose second local is missing.
    for (blob, offset) in [
        (&[6, 8][..], 0),
        (&[0, 0, 1][..], 0),
        (&[7, 2, 8][..], 2),
        (&[7, 2, 8, 0x10][..], 4),
    ] {
        let error = LocalSignature::parse(blob).unwrap_err();
        assert_eq!(
            (error.kind(), error.offset()),
            (ErrorKind::InvalidSignature, Some(offset)),
            "{blob:?}"
        );
    }

    // 0xfffe locals are the most, so the last index is 0xfffd. Miri would take minutes
    // to interpret the parsing of that many in a crate that has no unsafe code.
    if cfg!(miri) {
        return;
    }
    let full = 0xfffe_usize;
    let mut blob = vec![7, 0xc0, 0x00, 0xff, 0xfe];
    blob.resize(5 + full, 8);
    let mut locals = LocalSignature::parse(&blob).unwrap();
    assert_eq!(locals.len(), full);
    invalid(locals.push(&TypeSignature::Primitive(0x08)));
    let mut blob = vec![7, 0xc0, 0x00, 0xff, 0xfd];
    blob.resize(5 + full - 1, 8);
    let mut locals = LocalSignature::parse(&blob).unwrap();
    assert_eq!(
        locals.push(&TypeSignature::Primitive(0x08)).unwrap(),
        0xfffd
    );
    assert_eq!(locals.to_bytes()[..5], [7, 0xc0, 0x00, 0xff, 0xfe]);
    let mut blob = vec![7, 0xc0, 0x00, 0xff, 0xff];
    blob.resize(5 + full + 1, 8);
    let error = LocalSignature::parse(&blob).unwrap_err();
    assert_eq!(
        (error.kind(), error.offset()),
        (ErrorKind::InvalidSignature, Some(1))
    );
}
