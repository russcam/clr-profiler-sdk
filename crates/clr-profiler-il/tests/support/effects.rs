// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! How many values each instruction takes from the evaluation stack and puts on it,
//! written out from the stack transition diagrams of ECMA-335 partition III.
//!
//! Nothing here comes from the crate under test, whose opcode table is generated from
//! the runtime's `opcode.def`.

/// A digit is a count, `v` a count that depends on a signature, and `-` an encoding that
/// is not an instruction. One row for every sixteen one-byte opcodes.
const TAKEN: [&[u8; 16]; 16] = [
    b"0000000000111100", // nop, break, ldarg.0-3, ldloc.0-3, stloc.0-3, ldarg.s, ldarga.s
    b"1001000000000000", // starg.s, ldloc.s, ldloca.s, stloc.s, ldnull, ldc.i4.m1-8, ldc.i4.s
    b"0000-110vvv01122", // ldc.i4, i8, r4, r8, -, dup, pop, jmp, call, calli, ret, br.s, ...
    b"2222222201122222", // bgt.s to blt.un.s, br, brfalse, brtrue, beq to blt
    b"2222211111111111", // bne.un to blt.un, switch, ldind.i1 to ldind.r8
    b"1222222222222222", // ldind.ref, stind.ref, stind.i1 to stind.r8, add to and
    b"222221111111111v", // or to shr.un, neg, not, conv.i1 to conv.u8, callvirt
    b"210v111--1111200", // cpobj, ldobj, ldstr, newobj, castclass, isinst, conv.r.un, ...
    b"1211111111111112", // stsfld, stobj, conv.ovf.*.un, box, newarr, ldlen, ldelema
    b"2222222222233333", // ldelem.i1 to ldelem.ref, stelem.i to stelem.i8
    b"333231----------", // stelem.r4, r8, ref, ldelem, stelem, unbox.any
    b"---11111111-----", // conv.ovf.i1 to conv.ovf.u8
    b"--11--1---------", // refanyval, ckfinite, mkrefany
    b"0111112222220002", // ldtoken, conv.u2 to conv.ovf.u, add.ovf to sub.ovf.un, endfinally, ...
    b"1---------------", // conv.u
    b"----------------",
];
const PUT: [&[u8; 16]; 16] = [
    b"0011111111000011",
    b"0110111111111111",
    b"1111-200vv000000",
    b"0000000000000000",
    b"0000001111111111",
    b"1000000011111111",
    b"111111111111111v",
    b"0111111--1011011",
    b"0011111111111111",
    b"1111111111100000",
    b"000101----------",
    b"---11111111-----",
    b"--11--1---------",
    b"1111111111110000",
    b"1---------------",
    b"----------------",
];
/// The opcodes whose first byte is `0xFE`, by their second byte: arglist, ceq to clt.un,
/// ldftn, ldvirtftn, -, ldarg, ldarga, starg, ldloc, ldloca, stloc, localloc, -, endfilter,
/// unaligned., volatile., tail., initobj, constrained., cpblk, initblk, -, rethrow, -,
/// sizeof, refanytype, readonly.
const TAKEN_AFTER_FE: &[u8; 31] = b"02222201-0010011-10001033-0-010";
const PUT_AFTER_FE: &[u8; 31] = b"11111111-1101101-00000000-0-110";

fn count(entry: u8) -> Option<Option<usize>> {
    match entry {
        b'-' => None,
        b'v' => Some(None),
        digit => Some(Some(usize::from(digit - b'0'))),
    }
}

/// How many values the instruction encoded in `bytes` takes from the stack and how many
/// it puts there, each `None` when that depends on a signature. `None` when the bytes do
/// not start with the opcode of an instruction.
pub fn stack_effect(bytes: &[u8]) -> Option<(Option<usize>, Option<usize>)> {
    let (taken, put) = match bytes {
        [0xfe, second, ..] => {
            let second = usize::from(*second);
            (*TAKEN_AFTER_FE.get(second)?, *PUT_AFTER_FE.get(second)?)
        }
        [first, ..] => {
            let (row, column) = (usize::from(first >> 4), usize::from(first & 15));
            (TAKEN[row][column], PUT[row][column])
        }
        [] => return None,
    };
    Some((count(taken)?, count(put)?))
}
