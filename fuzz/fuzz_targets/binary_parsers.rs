// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Fuzz binary decoders and structural IL editing with arbitrary input bytes.
#![no_main]
use clr_profiler_il::{Error, ErrorKind, Instruction, Method, MethodEditor, Section, Signature};

/// Return the parsed value, checking that a failure names a position inside the input
/// or at its end.
fn checked<T>(result: Result<T, Error>, input: &[u8]) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            assert!(
                error.offset().is_none_or(|offset| offset <= input.len()),
                "{error} is outside {} bytes of input",
                input.len()
            );
            None
        }
    }
}

libfuzzer_sys::fuzz_target!(|bytes: &[u8]| {
    checked(Instruction::parse(bytes), bytes);
    checked(Section::parse(bytes), bytes);
    checked(Method::parse(bytes), bytes);
    checked(Signature::parse(bytes), bytes);
    let editor = MethodEditor::parse(bytes);
    if let Err(error) = &editor {
        // The header is the whole of what failed; every other failure has a position.
        assert!(
            error.kind() == ErrorKind::InvalidMethodHeader || error.offset().is_some(),
            "{error} has no position"
        );
    }
    if let Some(mut editor) = checked(editor, bytes) {
        if let Ok(emitted) = editor.emit() {
            let reparsed = MethodEditor::parse(&emitted).expect("emission must parse");
            assert_eq!(reparsed.emit().unwrap(), emitted);
        }
        let first = editor.labels().next();
        if let Some(label) = first {
            let _ = editor.insert_before(label, [Instruction::nop()]);
            let _ = editor.remove(label);
            if let Ok(emitted) = editor.emit() {
                let reparsed = MethodEditor::parse(&emitted).expect("edited emission must parse");
                assert_eq!(reparsed.emit().unwrap(), emitted);
            }
        }
    }
});
