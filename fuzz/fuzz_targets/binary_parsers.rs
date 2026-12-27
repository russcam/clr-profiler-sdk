// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Fuzz binary decoders and structural IL editing with arbitrary input bytes.
#![no_main]
use clr_profiler_il::{Instruction, Method, MethodEditor, Section, Signature};
libfuzzer_sys::fuzz_target!(|bytes: &[u8]| {
    let _ = Instruction::from_bytes(bytes);
    let _ = Section::from_bytes(bytes);
    let _ = Method::new(bytes);
    let _ = Signature::parse(bytes);
    if let Ok(mut editor) = MethodEditor::parse(bytes) {
        if let Ok(emitted) = editor.emit(editor.max_stack()) {
            let reparsed = MethodEditor::parse(&emitted).expect("emission must parse");
            assert_eq!(reparsed.emit(reparsed.max_stack()).unwrap(), emitted);
        }
        let first = editor.labels().next();
        if let Some(label) = first {
            let _ = editor.insert_before(label, [Instruction::nop()]);
            let _ = editor.remove(label);
            if let Ok(emitted) = editor.emit(editor.max_stack()) {
                let reparsed = MethodEditor::parse(&emitted).expect("edited emission must parse");
                assert_eq!(reparsed.emit(reparsed.max_stack()).unwrap(), emitted);
            }
        }
    }
});
