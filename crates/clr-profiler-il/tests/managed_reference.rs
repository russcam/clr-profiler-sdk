// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Round trips against managed compiler-produced method-body fixtures.
use clr_profiler_il::{Method, MethodEditor, Section, decode_instructions};
use std::path::Path;

#[test]
fn compare_managed_headers_il_and_eh_with_dotnet_metadata_reader() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/managed");
    let manifest = include_str!("fixtures/managed/manifest.txt");
    let mut count = 0;
    for line in manifest.lines().filter(|line| !line.starts_with('#')) {
        let columns: Vec<_> = line.split_whitespace().collect();
        let name = columns[0];
        let code_size: usize = columns[1].parse().unwrap();
        let max_stack: u16 = columns[2].parse().unwrap();
        let regions: usize = columns[3].parse().unwrap();
        let bytes = std::fs::read(directory.join(format!("{name}.bin"))).unwrap();
        let expected_il = std::fs::read(directory.join(format!("{name}.il"))).unwrap();
        let method = Method::new(&bytes).unwrap();
        let il: Vec<u8> = method
            .instructions
            .iter()
            .flat_map(|i| i.into_bytes())
            .collect();
        assert_eq!(il.len(), code_size, "{name}");
        assert_eq!(il, expected_il, "{name}");
        let mut end = 0;
        for decoded in decode_instructions(&bytes).unwrap() {
            let start = decoded.offset as usize;
            assert_eq!(start, end, "{name}");
            let instruction_bytes = decoded.instruction.into_bytes();
            end = start + instruction_bytes.len();
            assert_eq!(&expected_il[start..end], instruction_bytes, "{name}");
        }
        assert_eq!(end, code_size, "{name}");
        let count_regions = |method: &Method| {
            method
                .sections
                .iter()
                .map(|section| match section {
                    Section::SmallSection(_, clauses) => clauses.len(),
                    Section::FatSection(_, clauses) => clauses.len(),
                })
                .sum::<usize>()
        };
        assert_eq!(count_regions(&method), regions, "{name}");
        let editor = MethodEditor::parse(&bytes).unwrap();
        assert_eq!(editor.max_stack(), max_stack, "{name}");
        let normalized = editor.emit(max_stack).unwrap();
        let reparsed = Method::new(&normalized).unwrap();
        assert_eq!(count_regions(&reparsed), regions, "{name}");
        assert_eq!(
            reparsed
                .instructions
                .iter()
                .flat_map(|i| i.into_bytes())
                .collect::<Vec<_>>(),
            expected_il,
            "{name}"
        );
        assert_eq!(
            MethodEditor::parse(&normalized)
                .unwrap()
                .emit(max_stack)
                .unwrap(),
            normalized,
            "{name}"
        );
        count += 1;
    }
    assert!(
        count >= 10,
        "fixture must cover multiple compiler-generated methods"
    );
}
