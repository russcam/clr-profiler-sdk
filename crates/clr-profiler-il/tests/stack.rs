// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! The stack effects in the opcode table, probes, and the stack bound that the editor
//! keeps as a body is edited.
use clr_profiler_il::*;

#[path = "support/effects.rs"]
mod effects;
use effects::stack_effect;

/// `static void ()`.
const STATIC_VOID: &[u8] = &[0x00, 0x00, 0x01];
/// `static void (int32)`.
const STATIC_VOID_OF_INT: &[u8] = &[0x00, 0x01, 0x01, 0x08];
/// `instance int32 (int32, int32)`.
const INSTANCE_INT_OF_TWO: &[u8] = &[0x20, 0x02, 0x08, 0x08, 0x08];
/// `instance void (int32)`, as a constructor has.
const CONSTRUCTOR_OF_INT: &[u8] = &[0x20, 0x01, 0x01, 0x08];

/// The kind and offset of the error that `result` holds.
fn failure<T: std::fmt::Debug>(result: Result<T, Error>) -> (ErrorKind, Option<usize>) {
    let error = result.unwrap_err();
    (error.kind(), error.offset())
}

fn signature(blob: &[u8]) -> MethodSignature {
    match Signature::parse(blob).unwrap() {
        Signature::Method(method) => method,
        other => panic!("{other:?} is not a method signature"),
    }
}

fn token() -> Token {
    Token::from_raw(0x0a00_0001)
}

/// `ldc.i4.0; pop`, which has one value on the stack.
fn shallow() -> Probe {
    Probe::builder()
        .instructions([Instruction::ldc_i4_0(), Instruction::pop()])
        .unwrap()
        .build()
        .unwrap()
}

/// A probe that has `depth` values on the stack at once.
fn deep(depth: usize) -> Probe {
    Probe::builder()
        .instructions(vec![Instruction::ldnull(); depth])
        .unwrap()
        .instructions(vec![Instruction::pop(); depth])
        .unwrap()
        .build()
        .unwrap()
}

/// A body with a fat header that states `max_stack`: ldc.i4.1; ldc.i4.2; call; pop; ret
fn body(max_stack: u16) -> Vec<u8> {
    let code: Vec<u8> = [
        Instruction::ldc_i4_1(),
        Instruction::ldc_i4_2(),
        Instruction::call(token()),
        Instruction::pop(),
        Instruction::ret(),
    ]
    .iter()
    .flat_map(Instruction::to_bytes)
    .collect();
    let mut body =
        MethodHeader::fat(false, false, max_stack, code.len() as u32, Token::NIL).to_bytes();
    body.extend(code);
    body
}

/// The bound that the editor holds, which has to be the one it emits.
fn bound(editor: &MethodEditor) -> u16 {
    let emitted = MethodHeader::parse(&editor.emit().unwrap()).unwrap();
    // A tiny header states no bound and allows eight values.
    assert!(emitted.max_stack() == editor.max_stack() || editor.max_stack() < 8);
    assert!(emitted.max_stack() >= editor.max_stack());
    editor.max_stack()
}

#[test]
fn the_opcode_table_counts_stack_values_as_ecma_335_does() {
    let single = (0..=0xff)
        .filter(|byte| *byte != 0xfe)
        .map(|byte| (vec![byte], Opcode::from_byte(byte)));
    let double = (0..=0xff).filter_map(|byte| {
        let opcode = Opcode::from_byte_pair((0xfe, byte)).ok()?;
        Some((vec![0xfe, byte], opcode))
    });
    let mut executable = 0;
    for (bytes, opcode) in single.chain(double) {
        let expected = stack_effect(&bytes);
        if opcode.is_reserved() || opcode.opcode_kind == OpcodeKind::Internal {
            assert_eq!(expected, None, "{}", opcode.name);
            continue;
        }
        executable += 1;
        let table = (
            opcode.stack_behavior_pop.size(),
            opcode.stack_behavior_push.size(),
        );
        assert_eq!(Some(table), expected, "{}", opcode.name);
    }
    assert_eq!(executable, 218);
    // A count that depends on a signature is one that a probe needs a signature for.
    assert_eq!(Instruction::call(token()).stack_size(), 1);
    assert_eq!(Instruction::dup().stack_size(), 2);
}

#[test]
fn a_probe_counts_the_arguments_and_the_result_of_each_call_form() {
    let call = Instruction::call(token());
    let callvirt = Instruction::callvirt(token());
    let newobj = Instruction::newobj(token());
    let calli = Instruction::calli(Token::from_raw(0x1100_0001));
    // The call, the signature, the values it takes and the values it puts.
    let cases: [(&Instruction, &[u8], usize, usize); 13] = [
        (&call, STATIC_VOID, 0, 0),
        (&call, STATIC_VOID_OF_INT, 1, 0),
        // `this` is an argument of an instance method.
        (&call, INSTANCE_INT_OF_TWO, 3, 1),
        (&callvirt, INSTANCE_INT_OF_TWO, 3, 1),
        // A constructor's `this` is the object that newobj makes and pushes.
        (&newobj, CONSTRUCTOR_OF_INT, 1, 1),
        // calli also takes the function pointer.
        (&calli, STATIC_VOID_OF_INT, 2, 0),
        (&calli, INSTANCE_INT_OF_TWO, 4, 1),
        // An unmanaged int32 (int32).
        (&calli, &[0x09, 0x01, 0x08, 0x08], 2, 1),
        // An explicit `this` is the first parameter: instance explicit void (class).
        (&call, &[0x60, 0x01, 0x01, 0x12, 0x05], 1, 0),
        // The type parameters of a generic method are not arguments: void <T>(!!0).
        (&call, &[0x10, 0x01, 0x01, 0x01, 0x1e, 0x00], 1, 0),
        // A modifier on void, as an init-only setter has: void modreq(type) (int32).
        (&call, &[0x20, 0x01, 0x1f, 0x05, 0x01, 0x08], 2, 0),
        // A modifier on a result.
        (&call, &[0x00, 0x00, 0x20, 0x05, 0x08], 0, 1),
        // A result that is a function pointer to a method that returns void.
        (&call, &[0x00, 0x00, 0x1b, 0x00, 0x00, 0x01], 0, 1),
    ];
    for (instruction, blob, taken, put) in cases {
        let signature = signature(blob);
        let name = format!("{} {blob:02x?}", instruction.opcode.name);
        let arguments = |count: usize| {
            Probe::builder()
                .instructions(vec![Instruction::ldnull(); count])
                .unwrap()
        };
        let probe = arguments(taken)
            .call(instruction.clone(), &signature)
            .unwrap()
            .instructions(vec![Instruction::pop(); put])
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(usize::from(probe.max_stack()), taken.max(put), "{name}");
        assert_eq!(probe.instructions().len(), taken + 1 + put, "{name}");
        assert_eq!(probe.instructions()[taken], *instruction, "{name}");
        // With an argument missing, the call would take a value of the method's.
        if taken > 0 {
            assert_eq!(
                failure(arguments(taken - 1).call(instruction.clone(), &signature)),
                (ErrorKind::StackDepth, None),
                "{name}"
            );
        }
        // A result that is not popped is left behind.
        if put > 0 {
            let unbalanced = arguments(taken)
                .call(instruction.clone(), &signature)
                .unwrap();
            assert_eq!(
                failure(unbalanced.build()),
                (ErrorKind::StackDepth, None),
                "{name}"
            );
        }
    }
}

#[test]
fn a_probe_rejects_signatures_that_do_not_fix_the_arguments() {
    let call = Instruction::call(token());
    let newobj = Instruction::newobj(token());
    let invalid = (ErrorKind::InvalidSignature, None);
    let arguments = || {
        Probe::builder()
            .instructions(vec![Instruction::ldnull(); 4])
            .unwrap()
    };
    for (instruction, blob) in [
        // A vararg method, and a call site of one with its sentinel.
        (&call, &[0x05, 0x01, 0x01, 0x08][..]),
        (&call, &[0x05, 0x02, 0x01, 0x08, 0x41, 0x08][..]),
        // A property, which has a signature and is not called.
        (&call, &[0x28, 0x00, 0x08][..]),
        // newobj takes a constructor: an instance method that returns void.
        (&newobj, STATIC_VOID_OF_INT),
        (&newobj, INSTANCE_INT_OF_TWO),
        (&newobj, &[0x60, 0x01, 0x01, 0x12, 0x05][..]),
    ] {
        assert_eq!(
            failure(arguments().call(instruction.clone(), &signature(blob))),
            invalid,
            "{} {blob:02x?}",
            instruction.opcode.name
        );
    }
}

#[test]
fn a_probe_holds_only_instructions_that_fall_through() {
    let invalid = (ErrorKind::InvalidCil, None);
    // Each has what it takes on the stack, so only its kind is at fault.
    let stocked = || {
        Probe::builder()
            .instructions(vec![Instruction::ldnull(); 3])
            .unwrap()
    };
    for instruction in [
        Instruction::ret(),
        Instruction::throw(),
        Instruction::rethrow(),
        Instruction::endfinally(),
        Instruction::endfilter(),
        Instruction::jmp(token()),
        Instruction::localloc(),
        Instruction::br_s(0),
        Instruction::brtrue(0),
        Instruction::leave_s(0),
        Instruction::switch(0, vec![]),
        Instruction::volatile(),
        Instruction::tailcall(),
        Instruction::constrained(token()),
        // A call has to come with its signature.
        Instruction::call(token()),
        Instruction::callvirt(token()),
        Instruction::newobj(token()),
        Instruction::calli(token()),
        // An operand that the opcode does not take.
        Instruction {
            opcode: Opcode::NOP,
            operand: Operand::InlineI(1),
        },
    ] {
        let name = instruction.opcode.name;
        assert_eq!(
            failure(stocked().instruction(instruction)),
            invalid,
            "{name}"
        );
    }
    // A signature does not make a call of something else, nor a call fall through.
    let void = signature(STATIC_VOID);
    for instruction in [
        Instruction::nop(),
        Instruction::jmp(token()),
        Instruction::ldftn(token()),
    ] {
        let name = instruction.opcode.name;
        assert_eq!(
            failure(stocked().call(instruction, &void)),
            invalid,
            "{name}"
        );
    }
    // An internal or reserved opcode is no instruction at all.
    let reserved = Instruction {
        opcode: Opcode::from_byte(0x24),
        operand: Operand::InlineNone,
    };
    assert_eq!(
        failure(stocked().instruction(reserved.clone())),
        (ErrorKind::InvalidCilOpcode, None)
    );
    assert_eq!(
        failure(stocked().call(reserved, &void)),
        (ErrorKind::InvalidCilOpcode, None)
    );
    // The debugger's break falls through.
    let probe = Probe::builder()
        .instruction(Instruction::break_())
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(probe.max_stack(), 0);
}

#[test]
fn a_probe_uses_and_leaves_only_its_own_values() {
    let unbalanced = (ErrorKind::StackDepth, None);
    // Nothing to pop, to duplicate or to add.
    for instruction in [
        Instruction::pop(),
        Instruction::dup(),
        Instruction::stloc_0(),
    ] {
        let name = instruction.opcode.name;
        assert_eq!(
            failure(Probe::builder().instruction(instruction)),
            unbalanced,
            "{name}"
        );
    }
    let one = Probe::builder().instruction(Instruction::ldnull()).unwrap();
    assert_eq!(
        failure(one.clone().instruction(Instruction::add())),
        unbalanced
    );
    // One value left behind.
    assert_eq!(failure(one.clone().build()), unbalanced);
    // dup takes one value and puts two.
    let probe = one
        .instructions([Instruction::dup(), Instruction::pop(), Instruction::pop()])
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(probe.max_stack(), 2);
    // A probe without instructions is balanced, and inserting it changes nothing.
    let empty = Probe::builder().build().unwrap();
    assert_eq!((empty.max_stack(), empty.instructions().len()), (0, 0));
    let mut editor = MethodEditor::parse(&body(2)).unwrap();
    let unchanged = editor.emit().unwrap();
    let first = editor.labels().next().unwrap();
    editor.insert_probe_before(first, &empty).unwrap();
    assert_eq!(editor.emit().unwrap(), unchanged);
    assert_eq!(editor.labels().count(), 5);
    // A header cannot state more than 65,535 values, and neither can a probe.
    if cfg!(miri) {
        // Miri takes minutes to interpret a probe of that many instructions.
        return;
    }
    let full = Probe::builder()
        .instructions(vec![Instruction::ldnull(); usize::from(u16::MAX)])
        .unwrap();
    assert_eq!(
        failure(full.clone().instruction(Instruction::ldnull())),
        unbalanced
    );
    assert!(full.instruction(Instruction::pop()).is_ok());
}

#[test]
fn probes_raise_the_bound_by_the_deepest_of_them() {
    let mut editor = MethodEditor::parse(&body(2)).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    assert_eq!(bound(&editor), 2);
    // A call of a static void () needs no room.
    let void = Probe::builder()
        .call(Instruction::call(token()), &signature(STATIC_VOID))
        .unwrap()
        .build()
        .unwrap();
    editor.insert_probe_before(labels[0], &void).unwrap();
    assert_eq!(bound(&editor), 2);
    editor.insert_probe_before(labels[2], &shallow()).unwrap();
    assert_eq!(bound(&editor), 3);
    // Probes do not run inside one another, so their depths do not add up.
    editor.insert_probe_after(labels[2], &shallow()).unwrap();
    editor.insert_probe_after(labels[4], &shallow()).unwrap();
    assert_eq!(bound(&editor), 3);
    editor.insert_probe_before(labels[4], &deep(5)).unwrap();
    assert_eq!(bound(&editor), 7);
    editor.insert_probe_before(labels[1], &deep(3)).unwrap();
    assert_eq!(bound(&editor), 7);
    // The instructions are where they were put.
    let emitted = Method::parse(&editor.emit().unwrap()).unwrap();
    let names: Vec<_> = emitted
        .instructions
        .iter()
        .map(|instruction| instruction.opcode.name)
        .collect();
    assert_eq!(names[..2], ["call", "ldc.i4.1"]);
    assert_eq!(
        names[2..8],
        ["ldnull", "ldnull", "ldnull", "pop", "pop", "pop"]
    );
    assert_eq!(names[8..12], ["ldc.i4.2", "ldc.i4.0", "pop", "call"]);
    assert_eq!(names[names.len() - 3..], ["ret", "ldc.i4.0", "pop"]);
    // A probe cannot come between a prefix and its instruction, or go to another editor.
    let mut other = MethodEditor::parse(&[38, 0xfe, 0x13, 0x7e, 1, 0, 0, 4, 0x26, 0x2a]).unwrap();
    let qualified = other.labels().nth(1).unwrap();
    assert_eq!(
        failure(other.insert_probe_before(qualified, &shallow())),
        (ErrorKind::SplitPrefix, None)
    );
    let prefix = other.labels().next().unwrap();
    assert_eq!(
        failure(other.insert_probe_after(prefix, &shallow())),
        (ErrorKind::SplitPrefix, None)
    );
    let inserted = editor.labels().last().unwrap();
    assert_eq!(
        failure(other.insert_probe_before(inserted, &shallow())),
        (ErrorKind::UnknownLabel, None)
    );
    assert_eq!(other.max_stack(), 8);
}

#[test]
fn a_probe_makes_a_tiny_header_fat_only_when_it_needs_room() {
    // A tiny header allows eight values whatever the body needs: ldc.i4.1; pop; ret
    let tiny = [0x0e, 0x17, 0x26, 0x2a];
    let void = Probe::builder()
        .call(Instruction::call(token()), &signature(STATIC_VOID))
        .unwrap()
        .build()
        .unwrap();
    let mut editor = MethodEditor::parse(&tiny).unwrap();
    let first = editor.labels().next().unwrap();
    editor.insert_probe_before(first, &void).unwrap();
    let emitted = editor.emit().unwrap();
    assert!(matches!(
        MethodHeader::parse(&emitted).unwrap(),
        MethodHeader::Tiny(_)
    ));
    assert_eq!(emitted.len(), tiny.len() + 5);
    // One more value than the eight needs a fat header that says so.
    editor.insert_probe_before(first, &shallow()).unwrap();
    let emitted = MethodHeader::parse(&editor.emit().unwrap()).unwrap();
    assert!(matches!(emitted, MethodHeader::Fat(_)));
    assert_eq!(emitted.max_stack(), 9);
}

#[test]
fn plain_edits_raise_the_bound_by_what_they_can_leave_on_the_stack() {
    let mut editor = MethodEditor::parse(&body(2)).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    // Instructions that push nothing add nothing.
    editor
        .insert_before(labels[0], [Instruction::nop(), Instruction::break_()])
        .unwrap();
    editor
        .insert_branch_before(labels[4], Opcode::BR_S, labels[4])
        .unwrap();
    assert_eq!(bound(&editor), 2);
    // What an instruction takes is not known to be there, so only what it puts counts:
    // one for ldnull, two for dup, nothing for pop.
    editor
        .insert_after(
            labels[0],
            [
                Instruction::ldnull(),
                Instruction::dup(),
                Instruction::pop(),
                Instruction::pop(),
            ],
        )
        .unwrap();
    assert_eq!(bound(&editor), 5);
    // A call may push a result, and newobj pushes an object.
    editor
        .insert_before(
            labels[4],
            [Instruction::call(token()), Instruction::newobj(token())],
        )
        .unwrap();
    assert_eq!(bound(&editor), 7);

    // Replacing an instruction of the parsed body leaves what it took: one value for
    // pop, and the new instruction adds what it puts.
    let mut editor = MethodEditor::parse(&body(2)).unwrap();
    editor.replace(labels[3], Instruction::nop()).unwrap();
    assert_eq!(bound(&editor), 3);
    // The bound already has what a replacement puts, and it took nothing that counted.
    editor.replace(labels[3], Instruction::ldnull()).unwrap();
    assert_eq!(bound(&editor), 4);
    editor.replace(labels[3], Instruction::nop()).unwrap();
    assert_eq!(bound(&editor), 4);
    editor.remove(labels[3]).unwrap();
    assert_eq!(bound(&editor), 4);
    // A call took arguments that the editor cannot count: at most what the stack held.
    editor.remove(labels[2]).unwrap();
    assert_eq!(bound(&editor), 6);
    // ldc.i4.2 took nothing.
    editor.remove(labels[1]).unwrap();
    assert_eq!(bound(&editor), 6);
    // ret takes the value it returns, if there is one.
    editor.replace(labels[4], Instruction::throw()).unwrap();
    assert_eq!(bound(&editor), 7);

    // A removed call of the parsed body counts the same when it is replaced.
    let mut editor = MethodEditor::parse(&body(5)).unwrap();
    editor
        .replace(labels[2], Instruction::call(Token::from_raw(0x0a00_0002)))
        .unwrap();
    assert_eq!(bound(&editor), 11);
}

#[test]
fn an_edited_probe_is_counted_by_what_its_instructions_took() {
    let mut editor = MethodEditor::parse(&body(2)).unwrap();
    let first = editor.labels().next().unwrap();
    // ldnull; ldnull; ldnull; pop; pop; pop before the first instruction.
    editor.insert_probe_before(first, &deep(3)).unwrap();
    assert_eq!(bound(&editor), 5);
    let probe: Vec<_> = editor.labels().take(6).collect();
    // Without one of its pops the probe leaves a value behind for the rest of the body.
    editor.remove(probe[5]).unwrap();
    assert_eq!(bound(&editor), 6);
    // Without one of its pushes it leaves less, and the bound stays.
    editor.remove(probe[0]).unwrap();
    assert_eq!(bound(&editor), 6);
    // A replaced pop leaves its value, and the replacement adds one of its own.
    editor.replace(probe[4], Instruction::ldnull()).unwrap();
    assert_eq!(bound(&editor), 8);
    // The replacement is an added instruction now.
    editor.remove(probe[4]).unwrap();
    assert_eq!(bound(&editor), 8);
}

#[test]
fn stating_the_bound_starts_the_count_again() {
    let mut editor = MethodEditor::parse(&body(2)).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    editor.insert_probe_before(labels[0], &deep(3)).unwrap();
    editor
        .insert_before(labels[0], [Instruction::ldnull(), Instruction::pop()])
        .unwrap();
    assert_eq!(bound(&editor), 6);
    // The caller knows that the body needs three.
    editor.set_max_stack(3);
    assert_eq!(bound(&editor), 3);
    // Later probes count from there, whatever was inserted before.
    editor.insert_probe_before(labels[1], &shallow()).unwrap();
    assert_eq!(bound(&editor), 4);
    editor.insert_probe_before(labels[1], &deep(2)).unwrap();
    assert_eq!(bound(&editor), 5);
    // Everything in the body when the bound was stated counts as the body's own: the
    // inserted pop took a value, and the first ldnull of the old probe took none.
    let inserted: Vec<_> = editor.labels().collect();
    assert_eq!(editor.instruction(inserted[7]), Some(&Instruction::pop()));
    editor.remove(inserted[7]).unwrap();
    assert_eq!(bound(&editor), 6);
    assert_eq!(
        editor.instruction(inserted[0]),
        Some(&Instruction::ldnull())
    );
    editor.remove(inserted[0]).unwrap();
    assert_eq!(bound(&editor), 6);
    // A removed call is bounded by the stated bound, not by the parsed one.
    editor.set_max_stack(4);
    editor.remove(labels[2]).unwrap();
    assert_eq!(bound(&editor), 8);
    // A parsed emission holds the bound as its own.
    let emitted = editor.emit().unwrap();
    assert_eq!(MethodEditor::parse(&emitted).unwrap().max_stack(), 8);
}

#[test]
fn an_edit_that_would_pass_the_largest_bound_is_rejected_whole() {
    let overflow = (ErrorKind::StackDepth, None);
    let mut editor = MethodEditor::parse(&body(u16::MAX - 2)).unwrap();
    let labels: Vec<_> = editor.labels().collect();
    editor.insert_probe_before(labels[0], &deep(2)).unwrap();
    assert_eq!(bound(&editor), u16::MAX);
    let before = editor.emit().unwrap();
    // A deeper probe, a push, a replaced pop and a removed call do not fit.
    assert_eq!(
        failure(editor.insert_probe_before(labels[0], &deep(3))),
        overflow
    );
    assert_eq!(
        failure(editor.insert_probe_after(labels[4], &deep(3))),
        overflow
    );
    assert_eq!(
        failure(editor.insert_before(labels[0], [Instruction::nop(), Instruction::ldnull()])),
        overflow
    );
    // Miri takes minutes to interpret the larger insertion.
    let many = if cfg!(miri) { 4 } else { 40_000 };
    assert_eq!(
        failure(editor.insert_after(labels[0], vec![Instruction::dup(); many])),
        overflow
    );
    assert_eq!(
        failure(editor.replace(labels[3], Instruction::nop())),
        overflow
    );
    assert_eq!(failure(editor.remove(labels[3])), overflow);
    assert_eq!(failure(editor.remove(labels[2])), overflow);
    // Nothing was inserted, replaced or removed, and labels were not used up.
    assert_eq!(editor.emit().unwrap(), before);
    assert_eq!(editor.labels().count(), 9);
    // What adds nothing still fits.
    editor.insert_probe_before(labels[0], &deep(2)).unwrap();
    editor
        .insert_before(labels[0], [Instruction::nop()])
        .unwrap();
    editor.replace(labels[1], Instruction::nop()).unwrap();
    editor.remove(labels[1]).unwrap();
    assert_eq!(bound(&editor), u16::MAX);
    // Stating a smaller bound makes room again.
    editor.set_max_stack(100);
    editor.insert_probe_before(labels[0], &deep(3)).unwrap();
    assert_eq!(bound(&editor), 103);
}
