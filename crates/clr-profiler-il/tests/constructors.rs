// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Every instruction constructor: the opcode it is named after, and an encoding that
//! decodes to the instruction it built.
use clr_profiler_il::*;

/// The mnemonic that a constructor is named after. Underscores stand for dots, a prefix
/// has no trailing dot in its name, and `break_` and `box_` avoid Rust keywords.
fn mnemonic(constructor: &str) -> String {
    match constructor {
        "tailcall" => "tail.".into(),
        "volatile" | "unaligned" | "constrained" | "readonly" => format!("{constructor}."),
        name => name.trim_end_matches('_').replace('_', "."),
    }
}

/// One instruction from each constructor that is named after an opcode.
fn constructed() -> Vec<(&'static str, Instruction)> {
    let token = Token::from_raw(0x0a00_0001);
    vec![
        ("nop", Instruction::nop()),
        ("break_", Instruction::break_()),
        ("ldarg_0", Instruction::ldarg_0()),
        ("ldarg_1", Instruction::ldarg_1()),
        ("ldarg_2", Instruction::ldarg_2()),
        ("ldarg_3", Instruction::ldarg_3()),
        ("ldloc_0", Instruction::ldloc_0()),
        ("ldloc_1", Instruction::ldloc_1()),
        ("ldloc_2", Instruction::ldloc_2()),
        ("ldloc_3", Instruction::ldloc_3()),
        ("stloc_0", Instruction::stloc_0()),
        ("stloc_1", Instruction::stloc_1()),
        ("stloc_2", Instruction::stloc_2()),
        ("stloc_3", Instruction::stloc_3()),
        ("ldarg_s", Instruction::ldarg_s(200)),
        ("ldarga_s", Instruction::ldarga_s(200)),
        ("starg_s", Instruction::starg_s(200)),
        ("ldloc_s", Instruction::ldloc_s(200)),
        ("ldloca_s", Instruction::ldloca_s(200)),
        ("stloc_s", Instruction::stloc_s(200)),
        ("ldnull", Instruction::ldnull()),
        ("ldc_i4_m1", Instruction::ldc_i4_m1()),
        ("ldc_i4_0", Instruction::ldc_i4_0()),
        ("ldc_i4_1", Instruction::ldc_i4_1()),
        ("ldc_i4_2", Instruction::ldc_i4_2()),
        ("ldc_i4_3", Instruction::ldc_i4_3()),
        ("ldc_i4_4", Instruction::ldc_i4_4()),
        ("ldc_i4_5", Instruction::ldc_i4_5()),
        ("ldc_i4_6", Instruction::ldc_i4_6()),
        ("ldc_i4_7", Instruction::ldc_i4_7()),
        ("ldc_i4_8", Instruction::ldc_i4_8()),
        ("ldc_i4_s", Instruction::ldc_i4_s(-3)),
        ("ldc_i4", Instruction::ldc_i4(-0x1234_5678)),
        ("ldc_i8", Instruction::ldc_i8(i64::MIN + 1)),
        ("ldc_r4", Instruction::ldc_r4(-2.5)),
        ("ldc_r8", Instruction::ldc_r8(1.5)),
        ("dup", Instruction::dup()),
        ("pop", Instruction::pop()),
        ("jmp", Instruction::jmp(token)),
        ("call", Instruction::call(token)),
        ("calli", Instruction::calli(token)),
        ("ret", Instruction::ret()),
        ("br_s", Instruction::br_s(-3)),
        ("brfalse_s", Instruction::brfalse_s(-3)),
        ("brtrue_s", Instruction::brtrue_s(-3)),
        ("beq_s", Instruction::beq_s(-3)),
        ("bge_s", Instruction::bge_s(-3)),
        ("bgt_s", Instruction::bgt_s(-3)),
        ("ble_s", Instruction::ble_s(-3)),
        ("blt_s", Instruction::blt_s(-3)),
        ("bne_un_s", Instruction::bne_un_s(-3)),
        ("bge_un_s", Instruction::bge_un_s(-3)),
        ("bgt_un_s", Instruction::bgt_un_s(-3)),
        ("ble_un_s", Instruction::ble_un_s(-3)),
        ("blt_un_s", Instruction::blt_un_s(-3)),
        ("br", Instruction::br(-0x1234_5678)),
        ("brfalse", Instruction::brfalse(-0x1234_5678)),
        ("brtrue", Instruction::brtrue(-0x1234_5678)),
        ("beq", Instruction::beq(-0x1234_5678)),
        ("bge", Instruction::bge(-0x1234_5678)),
        ("bgt", Instruction::bgt(-0x1234_5678)),
        ("ble", Instruction::ble(-0x1234_5678)),
        ("blt", Instruction::blt(-0x1234_5678)),
        ("bne_un", Instruction::bne_un(-0x1234_5678)),
        ("bge_un", Instruction::bge_un(-0x1234_5678)),
        ("bgt_un", Instruction::bgt_un(-0x1234_5678)),
        ("ble_un", Instruction::ble_un(-0x1234_5678)),
        ("blt_un", Instruction::blt_un(-0x1234_5678)),
        ("switch", Instruction::switch(2, vec![1, -1])),
        ("ldind_i1", Instruction::ldind_i1()),
        ("ldind_u1", Instruction::ldind_u1()),
        ("ldind_i2", Instruction::ldind_i2()),
        ("ldind_u2", Instruction::ldind_u2()),
        ("ldind_i4", Instruction::ldind_i4()),
        ("ldind_u4", Instruction::ldind_u4()),
        ("ldind_i8", Instruction::ldind_i8()),
        ("ldind_i", Instruction::ldind_i()),
        ("ldind_r4", Instruction::ldind_r4()),
        ("ldind_r8", Instruction::ldind_r8()),
        ("ldind_ref", Instruction::ldind_ref()),
        ("stind_ref", Instruction::stind_ref()),
        ("stind_i1", Instruction::stind_i1()),
        ("stind_i2", Instruction::stind_i2()),
        ("stind_i4", Instruction::stind_i4()),
        ("stind_i8", Instruction::stind_i8()),
        ("stind_r4", Instruction::stind_r4()),
        ("stind_r8", Instruction::stind_r8()),
        ("add", Instruction::add()),
        ("sub", Instruction::sub()),
        ("mul", Instruction::mul()),
        ("div", Instruction::div()),
        ("div_un", Instruction::div_un()),
        ("rem", Instruction::rem()),
        ("rem_un", Instruction::rem_un()),
        ("and", Instruction::and()),
        ("or", Instruction::or()),
        ("xor", Instruction::xor()),
        ("shl", Instruction::shl()),
        ("shr", Instruction::shr()),
        ("shr_un", Instruction::shr_un()),
        ("neg", Instruction::neg()),
        ("not", Instruction::not()),
        ("conv_i1", Instruction::conv_i1()),
        ("conv_i2", Instruction::conv_i2()),
        ("conv_i4", Instruction::conv_i4()),
        ("conv_i8", Instruction::conv_i8()),
        ("conv_r4", Instruction::conv_r4()),
        ("conv_r8", Instruction::conv_r8()),
        ("conv_u4", Instruction::conv_u4()),
        ("conv_u8", Instruction::conv_u8()),
        ("callvirt", Instruction::callvirt(token)),
        ("cpobj", Instruction::cpobj(token)),
        ("ldobj", Instruction::ldobj(token)),
        ("ldstr", Instruction::ldstr(token)),
        ("newobj", Instruction::newobj(token)),
        ("castclass", Instruction::castclass(token)),
        ("isinst", Instruction::isinst(token)),
        ("conv_r_un", Instruction::conv_r_un()),
        ("unbox", Instruction::unbox(token)),
        ("throw", Instruction::throw()),
        ("ldfld", Instruction::ldfld(token)),
        ("ldflda", Instruction::ldflda(token)),
        ("stfld", Instruction::stfld(token)),
        ("ldsfld", Instruction::ldsfld(token)),
        ("ldsflda", Instruction::ldsflda(token)),
        ("stsfld", Instruction::stsfld(token)),
        ("stobj", Instruction::stobj(token)),
        ("conv_ovf_i1_un", Instruction::conv_ovf_i1_un()),
        ("conv_ovf_i2_un", Instruction::conv_ovf_i2_un()),
        ("conv_ovf_i4_un", Instruction::conv_ovf_i4_un()),
        ("conv_ovf_i8_un", Instruction::conv_ovf_i8_un()),
        ("conv_ovf_u1_un", Instruction::conv_ovf_u1_un()),
        ("conv_ovf_u2_un", Instruction::conv_ovf_u2_un()),
        ("conv_ovf_u4_un", Instruction::conv_ovf_u4_un()),
        ("conv_ovf_u8_un", Instruction::conv_ovf_u8_un()),
        ("conv_ovf_i_un", Instruction::conv_ovf_i_un()),
        ("conv_ovf_u_un", Instruction::conv_ovf_u_un()),
        ("box_", Instruction::box_(token)),
        ("newarr", Instruction::newarr(token)),
        ("ldlen", Instruction::ldlen()),
        ("ldelema", Instruction::ldelema(token)),
        ("ldelem_i1", Instruction::ldelem_i1()),
        ("ldelem_u1", Instruction::ldelem_u1()),
        ("ldelem_i2", Instruction::ldelem_i2()),
        ("ldelem_u2", Instruction::ldelem_u2()),
        ("ldelem_i4", Instruction::ldelem_i4()),
        ("ldelem_u4", Instruction::ldelem_u4()),
        ("ldelem_i8", Instruction::ldelem_i8()),
        ("ldelem_i", Instruction::ldelem_i()),
        ("ldelem_r4", Instruction::ldelem_r4()),
        ("ldelem_r8", Instruction::ldelem_r8()),
        ("ldelem_ref", Instruction::ldelem_ref()),
        ("stelem_i", Instruction::stelem_i()),
        ("stelem_i1", Instruction::stelem_i1()),
        ("stelem_i2", Instruction::stelem_i2()),
        ("stelem_i4", Instruction::stelem_i4()),
        ("stelem_i8", Instruction::stelem_i8()),
        ("stelem_r4", Instruction::stelem_r4()),
        ("stelem_r8", Instruction::stelem_r8()),
        ("stelem_ref", Instruction::stelem_ref()),
        ("ldelem", Instruction::ldelem(token)),
        ("stelem", Instruction::stelem(token)),
        ("unbox_any", Instruction::unbox_any(token)),
        ("conv_ovf_i1", Instruction::conv_ovf_i1()),
        ("conv_ovf_u1", Instruction::conv_ovf_u1()),
        ("conv_ovf_i2", Instruction::conv_ovf_i2()),
        ("conv_ovf_u2", Instruction::conv_ovf_u2()),
        ("conv_ovf_i4", Instruction::conv_ovf_i4()),
        ("conv_ovf_u4", Instruction::conv_ovf_u4()),
        ("conv_ovf_i8", Instruction::conv_ovf_i8()),
        ("conv_ovf_u8", Instruction::conv_ovf_u8()),
        ("refanyval", Instruction::refanyval(token)),
        ("ckfinite", Instruction::ckfinite()),
        ("mkrefany", Instruction::mkrefany(token)),
        ("ldtoken", Instruction::ldtoken(token)),
        ("conv_u2", Instruction::conv_u2()),
        ("conv_u1", Instruction::conv_u1()),
        ("conv_i", Instruction::conv_i()),
        ("conv_ovf_i", Instruction::conv_ovf_i()),
        ("conv_ovf_u", Instruction::conv_ovf_u()),
        ("add_ovf", Instruction::add_ovf()),
        ("add_ovf_un", Instruction::add_ovf_un()),
        ("mul_ovf", Instruction::mul_ovf()),
        ("mul_ovf_un", Instruction::mul_ovf_un()),
        ("sub_ovf", Instruction::sub_ovf()),
        ("sub_ovf_un", Instruction::sub_ovf_un()),
        ("endfinally", Instruction::endfinally()),
        ("leave", Instruction::leave(-0x1234_5678)),
        ("leave_s", Instruction::leave_s(-3)),
        ("stind_i", Instruction::stind_i()),
        ("conv_u", Instruction::conv_u()),
        ("arglist", Instruction::arglist()),
        ("ceq", Instruction::ceq()),
        ("cgt", Instruction::cgt()),
        ("cgt_un", Instruction::cgt_un()),
        ("clt", Instruction::clt()),
        ("clt_un", Instruction::clt_un()),
        ("ldftn", Instruction::ldftn(token)),
        ("ldvirtftn", Instruction::ldvirtftn(token)),
        ("ldarg", Instruction::ldarg(0x1234)),
        ("ldarga", Instruction::ldarga(0x1234)),
        ("starg", Instruction::starg(0x1234)),
        ("ldloc", Instruction::ldloc(0x1234)),
        ("ldloca", Instruction::ldloca(0x1234)),
        ("stloc", Instruction::stloc(0x1234)),
        ("localloc", Instruction::localloc()),
        ("endfilter", Instruction::endfilter()),
        ("unaligned", Instruction::unaligned(200)),
        ("volatile", Instruction::volatile()),
        ("tailcall", Instruction::tailcall()),
        ("initobj", Instruction::initobj(token)),
        ("constrained", Instruction::constrained(token)),
        ("cpblk", Instruction::cpblk()),
        ("initblk", Instruction::initblk()),
        ("rethrow", Instruction::rethrow()),
        ("sizeof", Instruction::sizeof(token)),
        ("refanytype", Instruction::refanytype()),
        ("readonly", Instruction::readonly()),
    ]
}

#[test]
fn every_constructor_builds_the_instruction_it_is_named_after() {
    let constructed = constructed();
    for (name, instruction) in &constructed {
        assert_eq!(instruction.opcode.name, mnemonic(name), "{name}");
        // The operand has the encoding that the opcode requires: the bytes decode to the
        // same instruction and to nothing more.
        let bytes = instruction.to_bytes();
        assert_eq!(bytes.len(), instruction.len(), "{name}");
        assert_eq!(&Instruction::parse(&bytes).unwrap(), instruction, "{name}");
        assert!(!instruction.opcode.is_reserved(), "{name}");
    }
    // No two constructors build the same opcode.
    let mut names: Vec<_> = constructed
        .iter()
        .map(|(_, instruction)| instruction.opcode.name)
        .collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), constructed.len());
}

#[test]
fn every_constructor_is_listed() {
    // A constructor added to the source without an entry above fails here. The five
    // others choose among encodings and are tested by what they choose.
    let source = include_str!("../src/cil/instruction.rs");
    let constructors = source
        .lines()
        .filter(|line| line.starts_with("    pub fn ") && line.ends_with(" -> Self {"))
        .count();
    assert_eq!(constructors, constructed().len() + 5);
}

#[test]
fn every_executable_opcode_has_a_constructor() {
    let constructed = constructed();
    let single = (0..=0xff)
        .filter(|byte| *byte != 0xfe)
        .map(Opcode::from_byte);
    let double = (0..=0xff).filter_map(|byte| Opcode::from_byte_pair((0xfe, byte)).ok());
    for opcode in single.chain(double) {
        let executable = !opcode.is_reserved() && opcode.opcode_kind != OpcodeKind::Internal;
        let built = constructed
            .iter()
            .any(|(_, instruction)| instruction.opcode == opcode);
        assert_eq!(built, executable, "{}", opcode.name);
    }
}

#[test]
fn slot_helpers_choose_the_shortest_encoding() {
    type Helper = fn(u16) -> Instruction;
    let helpers: [(Helper, &str); 3] = [
        (Instruction::load_argument, "ldarg"),
        (Instruction::load_local, "ldloc"),
        (Instruction::store_local, "stloc"),
    ];
    for (helper, name) in helpers {
        // Slots zero to three have their own opcodes.
        for slot in 0..4 {
            let instruction = helper(slot);
            assert_eq!(instruction.opcode.name, format!("{name}.{slot}"));
            assert_eq!(instruction.operand, Operand::InlineNone);
        }
        // Up to 255 the slot fits one byte, and beyond that it takes two.
        for slot in [4, 255] {
            let instruction = helper(slot);
            assert_eq!(instruction.opcode.name, format!("{name}.s"));
            assert_eq!(instruction.operand, Operand::ShortInlineVar(slot as u8));
        }
        for slot in [256, u16::MAX] {
            let instruction = helper(slot);
            assert_eq!(instruction.opcode.name, name);
            assert_eq!(instruction.operand, Operand::InlineVar(slot));
        }
    }
    // The address of a local has no opcodes of its own for the first slots.
    assert_eq!(Instruction::load_local_address(0), Instruction::ldloca_s(0));
    assert_eq!(
        Instruction::load_local_address(255),
        Instruction::ldloca_s(255)
    );
    assert_eq!(
        Instruction::load_local_address(256),
        Instruction::ldloca(256)
    );
}
