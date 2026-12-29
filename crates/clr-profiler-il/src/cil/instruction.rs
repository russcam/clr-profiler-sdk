// SPDX-License-Identifier: Apache-2.0 AND MIT
// Copyright Russ Cam and contributors.
//
// Portions derived from the Elastic APM .NET agent (https://github.com/elastic/apm-agent-dotnet).
// Original notice:
//
//   Licensed to Elasticsearch B.V under
//   one or more agreements.
//   Elasticsearch B.V licenses this file to you under the Apache 2.0 License.
//   See the LICENSE file in the project root for more information
//
// Portions derived from clr-profiler (https://github.com/camdenreslink/clr-profiler).
// Original notice:
//
//   Copyright 2019 Camden Reslink
//   MIT License
//   https://github.com/camdenreslink/clr-profiler
//
//   Permission is hereby granted, free of charge, to any person obtaining a copy of this software
//   and associated documentation files (the "Software"), to deal in the Software without restriction,
//   including without limitation the rights to use, copy, modify, merge, publish, distribute,
//   sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
//   furnished to do so, subject to the following conditions:
//
//   The above copyright notice and this permission notice shall be included in all copies or
//   substantial portions of the Software.
//
//   THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING
//   BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
//   NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
//   DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//   OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

use crate::{
    Token,
    cil::{OperandParams, il_f32, il_f64, il_i8, il_i32, il_i64, il_u8, il_u16, il_u32, opcode::*},
    error::{Error, ErrorKind},
};
use std::{
    fmt::{Display, Formatter},
    hash::{Hash, Hasher},
};

/// A signed or unsigned 8-bit integer type
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum SingleByte {
    /// A signed immediate, as used by `ldc.i4.s`.
    Signed(i8),
    /// An unsigned immediate, as used by `unaligned.`.
    Unsigned(u8),
}

impl SingleByte {
    /// Return the memory representation of this integer as a byte array in little-endian byte order.
    pub fn to_le_bytes(self) -> [u8; 1] {
        match self {
            SingleByte::Signed(val) => val.to_le_bytes(),
            SingleByte::Unsigned(val) => val.to_le_bytes(),
        }
    }
}

impl Display for SingleByte {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            SingleByte::Signed(i) => i.fmt(f),
            SingleByte::Unsigned(u) => u.fmt(f),
        }
    }
}

#[derive(Debug, Clone)]
/// An owned CIL operand. Tokens and displacements are not resolved or validated.
/// For `InlineSwitch`, the stored count must equal the vector length before encoding.
///
/// Operands compare and hash field by field, except that floating-point operands use
/// their bit patterns: a NaN equals itself and `0.0` differs from `-0.0`, as the encoded
/// instructions do.
pub enum Operand {
    /// No operand bytes.
    InlineNone,
    /// An unsigned 8-bit argument or local-variable index.
    ShortInlineVar(u8),
    /// An unsigned 16-bit argument or local-variable index.
    InlineVar(u16),
    /// An 8-bit integer; signedness depends on the opcode.
    ShortInlineI(SingleByte),
    /// A signed 32-bit integer.
    InlineI(i32),
    /// A signed 64-bit integer.
    InlineI8(i64),
    /// An IEEE 754 32-bit floating-point value.
    ShortInlineR(f32),
    /// An IEEE 754 64-bit floating-point value.
    InlineR(f64),
    /// A module-scoped method metadata token.
    InlineMethod(Token),
    /// A module-scoped StandAloneSig token for a call-site signature.
    InlineSig(Token),
    /// A signed 8-bit byte displacement from the end of the instruction.
    ShortInlineBrTarget(i8),
    /// A signed 32-bit byte displacement from the end of the instruction.
    InlineBrTarget(i32),
    /// A target count followed by signed 32-bit displacements from the end of the entire switch table.
    InlineSwitch(u32, Vec<i32>),
    /// A module-scoped type metadata token.
    InlineType(Token),
    /// A module-scoped user-string metadata token.
    InlineString(Token),
    /// A module-scoped field metadata token.
    InlineField(Token),
    /// A module-scoped type, method or field metadata token.
    InlineTok(Token),
}

#[allow(clippy::len_without_is_empty)]
impl Operand {
    /// Return the encoded operand length in bytes, using the vector length for switches.
    pub fn len(&self) -> usize {
        match self {
            Self::InlineNone => 0,
            Self::ShortInlineVar(_) => 1,
            Self::InlineVar(_) => 2,
            Self::ShortInlineI(_) => 1,
            Self::InlineI(_) => 4,
            Self::InlineI8(_) => 8,
            Self::ShortInlineR(_) => 4,
            Self::InlineR(_) => 8,
            Self::InlineMethod(_) => 4,
            Self::InlineSig(_) => 4,
            Self::ShortInlineBrTarget(_) => 1,
            Self::InlineBrTarget(_) => 4,
            Self::InlineSwitch(_, targets) => (targets.len() + 1) * 4,
            Self::InlineType(_) => 4,
            Self::InlineString(_) => 4,
            Self::InlineField(_) => 4,
            Self::InlineTok(_) => 4,
        }
    }
}
impl PartialEq for Operand {
    fn eq(&self, other: &Self) -> bool {
        // Matching on `self` without a wildcard makes a new variant a compile error here.
        match self {
            Self::InlineNone => matches!(other, Self::InlineNone),
            Self::ShortInlineVar(a) => matches!(other, Self::ShortInlineVar(b) if a == b),
            Self::InlineVar(a) => matches!(other, Self::InlineVar(b) if a == b),
            Self::ShortInlineI(a) => matches!(other, Self::ShortInlineI(b) if a == b),
            Self::InlineI(a) => matches!(other, Self::InlineI(b) if a == b),
            Self::InlineI8(a) => matches!(other, Self::InlineI8(b) if a == b),
            Self::ShortInlineR(a) => {
                matches!(other, Self::ShortInlineR(b) if a.to_bits() == b.to_bits())
            }
            Self::InlineR(a) => matches!(other, Self::InlineR(b) if a.to_bits() == b.to_bits()),
            Self::InlineMethod(a) => matches!(other, Self::InlineMethod(b) if a == b),
            Self::InlineSig(a) => matches!(other, Self::InlineSig(b) if a == b),
            Self::ShortInlineBrTarget(a) => {
                matches!(other, Self::ShortInlineBrTarget(b) if a == b)
            }
            Self::InlineBrTarget(a) => matches!(other, Self::InlineBrTarget(b) if a == b),
            Self::InlineSwitch(a, x) => {
                matches!(other, Self::InlineSwitch(b, y) if a == b && x == y)
            }
            Self::InlineType(a) => matches!(other, Self::InlineType(b) if a == b),
            Self::InlineString(a) => matches!(other, Self::InlineString(b) if a == b),
            Self::InlineField(a) => matches!(other, Self::InlineField(b) if a == b),
            Self::InlineTok(a) => matches!(other, Self::InlineTok(b) if a == b),
        }
    }
}

impl Eq for Operand {}

impl Hash for Operand {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::InlineNone => {}
            Self::ShortInlineVar(value) => value.hash(state),
            Self::InlineVar(value) => value.hash(state),
            Self::ShortInlineI(value) => value.hash(state),
            Self::InlineI(value) => value.hash(state),
            Self::InlineI8(value) => value.hash(state),
            Self::ShortInlineR(value) => value.to_bits().hash(state),
            Self::InlineR(value) => value.to_bits().hash(state),
            Self::ShortInlineBrTarget(value) => value.hash(state),
            Self::InlineBrTarget(value) => value.hash(state),
            Self::InlineSwitch(count, targets) => {
                count.hash(state);
                targets.hash(state);
            }
            Self::InlineMethod(token)
            | Self::InlineSig(token)
            | Self::InlineType(token)
            | Self::InlineString(token)
            | Self::InlineField(token)
            | Self::InlineTok(token) => token.hash(state),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
/// An opcode and its owned operand, without metadata resolution or semantic verification.
///
/// Two instructions are equal when their opcodes and operands are equal; see [`Operand`]
/// for how floating-point operands compare.
///
/// Constructors encode the requested instruction without checking stack types, token
/// existence or prefix legality. Prefer [`crate::MethodEditor`] to relocate branches
/// and exception regions after edits.
pub struct Instruction {
    /// Instruction descriptor; its operand encoding must match `operand`.
    pub opcode: Opcode,
    /// Operand bytes represented as a value; branches remain relative displacements.
    pub operand: Operand,
}

#[allow(clippy::len_without_is_empty)]
impl Instruction {
    /// Attempts to parse the first instruction at the beginning
    /// of the given byte array. Array must be at a valid instruction
    /// boundary.
    pub fn parse(il: &[u8]) -> Result<Self, Error> {
        let byte_1 = il_u8(il, 0)?;
        let opcode = if byte_1 == 0xFE {
            // In this case, we have a multibyte opcode
            let byte_2 = il_u8(il, 1)?;
            Opcode::from_byte_pair((byte_1, byte_2))
        } else {
            Ok(Opcode::from_byte(byte_1))
        }?;
        let operand_index = opcode.len as usize;
        let operand = match &opcode.operand_params {
            OperandParams::InlineNone => Operand::InlineNone,
            OperandParams::ShortInlineVar => {
                let val = il_u8(il, operand_index)?;
                Operand::ShortInlineVar(val)
            }
            OperandParams::InlineVar => {
                let val = il_u16(il, operand_index)?;
                Operand::InlineVar(val)
            }
            OperandParams::ShortInlineI => {
                match opcode {
                    Opcode::LDC_I4_S => {
                        let val = il_i8(il, operand_index)?;
                        Operand::ShortInlineI(SingleByte::Signed(val))
                    }
                    Opcode::UNALIGNED => {
                        let val = il_u8(il, operand_index)?;
                        Operand::ShortInlineI(SingleByte::Unsigned(val))
                    }
                    _ => {
                        // Handle other future instructions, in the future...
                        return Err(ErrorKind::InvalidCil.into());
                    }
                }
            }
            OperandParams::InlineI => {
                let val = il_i32(il, operand_index)?;
                Operand::InlineI(val)
            }
            OperandParams::InlineI8 => {
                let val = il_i64(il, operand_index)?;
                Operand::InlineI8(val)
            }
            OperandParams::ShortInlineR => {
                let val = il_f32(il, operand_index)?;
                Operand::ShortInlineR(val)
            }
            OperandParams::InlineR => {
                let val = il_f64(il, operand_index)?;
                Operand::InlineR(val)
            }
            OperandParams::InlineMethod => {
                let val = il_u32(il, operand_index)?;
                Operand::InlineMethod(Token::from_raw(val))
            }
            OperandParams::InlineSig => {
                let val = il_u32(il, operand_index)?;
                Operand::InlineSig(Token::from_raw(val))
            }
            OperandParams::ShortInlineBrTarget => {
                let val = il_i8(il, operand_index)?;
                Operand::ShortInlineBrTarget(val)
            }
            OperandParams::InlineBrTarget => {
                let val = il_i32(il, operand_index)?;
                Operand::InlineBrTarget(val)
            }
            OperandParams::InlineSwitch => {
                let length = il_u32(il, operand_index)?;
                if length as usize > il.len().saturating_sub(operand_index + 4) / 4 {
                    return Err(ErrorKind::InvalidCil.into());
                }
                let mut val: Vec<i32> = Vec::with_capacity(length as usize);
                for i in 1..=length {
                    let target_index = operand_index + ((i * 4) as usize);
                    let target = il_i32(il, target_index)?;
                    val.push(target);
                }
                Operand::InlineSwitch(length, val)
            }
            OperandParams::InlineType => {
                let val = il_u32(il, operand_index)?;
                Operand::InlineType(Token::from_raw(val))
            }
            OperandParams::InlineString => {
                let val = il_u32(il, operand_index)?;
                Operand::InlineString(Token::from_raw(val))
            }
            OperandParams::InlineField => {
                let val = il_u32(il, operand_index)?;
                Operand::InlineField(Token::from_raw(val))
            }
            OperandParams::InlineTok => {
                let val = il_u32(il, operand_index)?;
                Operand::InlineTok(Token::from_raw(val))
            }
        };
        Ok(Instruction { opcode, operand })
    }
    /// Encode this instruction without validating opcode/operand compatibility or token validity.
    /// Switch counts and relative displacements must already be correct.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        if self.opcode.len == 1 {
            bytes.push(self.opcode.byte_2);
        } else if self.opcode.len == 2 {
            bytes.push(self.opcode.byte_1);
            bytes.push(self.opcode.byte_2);
        }
        match &self.operand {
            Operand::InlineNone => (),
            Operand::ShortInlineVar(val) => bytes.extend_from_slice(&val.to_le_bytes()),
            Operand::InlineVar(val) => bytes.extend_from_slice(&val.to_le_bytes()),
            Operand::ShortInlineI(val) => bytes.extend_from_slice(&val.to_le_bytes()),
            Operand::InlineI(val) => bytes.extend_from_slice(&val.to_le_bytes()),
            Operand::InlineI8(val) => bytes.extend_from_slice(&val.to_le_bytes()),
            Operand::ShortInlineR(val) => bytes.extend_from_slice(&val.to_le_bytes()),
            Operand::InlineR(val) => bytes.extend_from_slice(&val.to_le_bytes()),
            Operand::InlineMethod(val) => bytes.extend_from_slice(&val.as_raw().to_le_bytes()),
            Operand::InlineSig(val) => bytes.extend_from_slice(&val.as_raw().to_le_bytes()),
            Operand::ShortInlineBrTarget(val) => bytes.extend_from_slice(&val.to_le_bytes()),
            Operand::InlineBrTarget(val) => bytes.extend_from_slice(&val.to_le_bytes()),
            Operand::InlineSwitch(length, val) => {
                bytes.extend_from_slice(&length.to_le_bytes());
                let mut target_bytes: Vec<u8> =
                    val.iter().flat_map(|s| s.to_le_bytes().to_vec()).collect();
                bytes.append(&mut target_bytes);
            }
            Operand::InlineType(val) => bytes.extend_from_slice(&val.as_raw().to_le_bytes()),
            Operand::InlineString(val) => bytes.extend_from_slice(&val.as_raw().to_le_bytes()),
            Operand::InlineField(val) => bytes.extend_from_slice(&val.as_raw().to_le_bytes()),
            Operand::InlineTok(val) => bytes.extend_from_slice(&val.as_raw().to_le_bytes()),
        }

        bytes
    }

    /// Return the table's push count, treating signature-dependent pushes as one.
    /// This does not subtract popped values or compute a method's maximum stack depth.
    pub fn stack_size(&self) -> usize {
        // A call pushes its result or nothing.
        self.opcode.stack_behavior_push.size().unwrap_or(1)
    }

    /// Return the encoded length in bytes, including opcode and operand.
    pub fn len(&self) -> usize {
        self.opcode.len as usize + self.operand.len()
    }

    /// Construct the `nop` instruction (see [`Opcode::NOP`]).
    pub fn nop() -> Self {
        Self {
            opcode: Opcode::NOP,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `break` instruction (see [`Opcode::BREAK`]).
    pub fn break_() -> Self {
        Self {
            opcode: Opcode::BREAK,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldarg.0` instruction (see [`Opcode::LDARG_0`]).
    pub fn ldarg_0() -> Self {
        Self {
            opcode: Opcode::LDARG_0,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldarg.1` instruction (see [`Opcode::LDARG_1`]).
    pub fn ldarg_1() -> Self {
        Self {
            opcode: Opcode::LDARG_1,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldarg.2` instruction (see [`Opcode::LDARG_2`]).
    pub fn ldarg_2() -> Self {
        Self {
            opcode: Opcode::LDARG_2,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldarg.3` instruction (see [`Opcode::LDARG_3`]).
    pub fn ldarg_3() -> Self {
        Self {
            opcode: Opcode::LDARG_3,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldloc.0` instruction (see [`Opcode::LDLOC_0`]).
    pub fn ldloc_0() -> Self {
        Self {
            opcode: Opcode::LDLOC_0,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldloc.1` instruction (see [`Opcode::LDLOC_1`]).
    pub fn ldloc_1() -> Self {
        Self {
            opcode: Opcode::LDLOC_1,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldloc.2` instruction (see [`Opcode::LDLOC_2`]).
    pub fn ldloc_2() -> Self {
        Self {
            opcode: Opcode::LDLOC_2,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldloc.3` instruction (see [`Opcode::LDLOC_3`]).
    pub fn ldloc_3() -> Self {
        Self {
            opcode: Opcode::LDLOC_3,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stloc.0` instruction (see [`Opcode::STLOC_0`]).
    pub fn stloc_0() -> Self {
        Self {
            opcode: Opcode::STLOC_0,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stloc.1` instruction (see [`Opcode::STLOC_1`]).
    pub fn stloc_1() -> Self {
        Self {
            opcode: Opcode::STLOC_1,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stloc.2` instruction (see [`Opcode::STLOC_2`]).
    pub fn stloc_2() -> Self {
        Self {
            opcode: Opcode::STLOC_2,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stloc.3` instruction (see [`Opcode::STLOC_3`]).
    pub fn stloc_3() -> Self {
        Self {
            opcode: Opcode::STLOC_3,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldarg.s` instruction (see [`Opcode::LDARG_S`]).
    /// An unsigned 8-bit argument or local-variable index.
    pub fn ldarg_s(val: u8) -> Self {
        Self {
            opcode: Opcode::LDARG_S,
            operand: Operand::ShortInlineVar(val),
        }
    }
    /// Construct the `ldarga.s` instruction (see [`Opcode::LDARGA_S`]).
    /// An unsigned 8-bit argument or local-variable index.
    pub fn ldarga_s(val: u8) -> Self {
        Self {
            opcode: Opcode::LDARGA_S,
            operand: Operand::ShortInlineVar(val),
        }
    }
    /// Construct the `starg.s` instruction (see [`Opcode::STARG_S`]).
    /// An unsigned 8-bit argument or local-variable index.
    pub fn starg_s(val: u8) -> Self {
        Self {
            opcode: Opcode::STARG_S,
            operand: Operand::ShortInlineVar(val),
        }
    }
    /// Loads the local variable at a specific index onto the evaluation stack, short form.
    /// Construct the `ldloc.s` instruction (see [`Opcode::LDLOC_S`]).
    /// An unsigned 8-bit argument or local-variable index.
    pub fn ldloc_s(val: u8) -> Self {
        Self {
            opcode: Opcode::LDLOC_S,
            operand: Operand::ShortInlineVar(val),
        }
    }
    /// Loads the address of the local variable at a specific index onto the evaluation stack, short form.
    /// Construct the `ldloca.s` instruction (see [`Opcode::LDLOCA_S`]).
    /// An unsigned 8-bit argument or local-variable index.
    pub fn ldloca_s(val: u8) -> Self {
        Self {
            opcode: Opcode::LDLOCA_S,
            operand: Operand::ShortInlineVar(val),
        }
    }
    /// Construct the `stloc.s` instruction (see [`Opcode::STLOC_S`]).
    /// An unsigned 8-bit argument or local-variable index.
    pub fn stloc_s(val: u8) -> Self {
        Self {
            opcode: Opcode::STLOC_S,
            operand: Operand::ShortInlineVar(val),
        }
    }
    /// Pushes a null reference (type O) onto the evaluation stack.
    /// Construct the `ldnull` instruction (see [`Opcode::LDNULL`]).
    pub fn ldnull() -> Self {
        Self {
            opcode: Opcode::LDNULL,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldc.i4.m1` instruction (see [`Opcode::LDC_I4_M1`]).
    pub fn ldc_i4_m1() -> Self {
        Self {
            opcode: Opcode::LDC_I4_M1,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldc.i4.0` instruction (see [`Opcode::LDC_I4_0`]).
    pub fn ldc_i4_0() -> Self {
        Self {
            opcode: Opcode::LDC_I4_0,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldc.i4.1` instruction (see [`Opcode::LDC_I4_1`]).
    pub fn ldc_i4_1() -> Self {
        Self {
            opcode: Opcode::LDC_I4_1,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldc.i4.2` instruction (see [`Opcode::LDC_I4_2`]).
    pub fn ldc_i4_2() -> Self {
        Self {
            opcode: Opcode::LDC_I4_2,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldc.i4.3` instruction (see [`Opcode::LDC_I4_3`]).
    pub fn ldc_i4_3() -> Self {
        Self {
            opcode: Opcode::LDC_I4_3,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldc.i4.4` instruction (see [`Opcode::LDC_I4_4`]).
    pub fn ldc_i4_4() -> Self {
        Self {
            opcode: Opcode::LDC_I4_4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldc.i4.5` instruction (see [`Opcode::LDC_I4_5`]).
    pub fn ldc_i4_5() -> Self {
        Self {
            opcode: Opcode::LDC_I4_5,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldc.i4.6` instruction (see [`Opcode::LDC_I4_6`]).
    pub fn ldc_i4_6() -> Self {
        Self {
            opcode: Opcode::LDC_I4_6,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldc.i4.7` instruction (see [`Opcode::LDC_I4_7`]).
    pub fn ldc_i4_7() -> Self {
        Self {
            opcode: Opcode::LDC_I4_7,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldc.i4.8` instruction (see [`Opcode::LDC_I4_8`]).
    pub fn ldc_i4_8() -> Self {
        Self {
            opcode: Opcode::LDC_I4_8,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldc.i4.s` instruction (see [`Opcode::LDC_I4_S`]).
    /// An 8-bit integer; signedness depends on the opcode.
    pub fn ldc_i4_s(val: i8) -> Self {
        Self {
            opcode: Opcode::LDC_I4_S,
            operand: Operand::ShortInlineI(SingleByte::Signed(val)),
        }
    }
    /// Construct the `ldc.i4` instruction (see [`Opcode::LDC_I4`]).
    /// A signed 32-bit integer.
    pub fn ldc_i4(val: i32) -> Self {
        Self {
            opcode: Opcode::LDC_I4,
            operand: Operand::InlineI(val),
        }
    }
    /// Construct the `ldc.i8` instruction (see [`Opcode::LDC_I8`]).
    /// A signed 64-bit integer.
    pub fn ldc_i8(val: i64) -> Self {
        Self {
            opcode: Opcode::LDC_I8,
            operand: Operand::InlineI8(val),
        }
    }
    /// Construct the `ldc.r4` instruction (see [`Opcode::LDC_R4`]).
    /// An IEEE 754 32-bit floating-point value.
    pub fn ldc_r4(val: f32) -> Self {
        Self {
            opcode: Opcode::LDC_R4,
            operand: Operand::ShortInlineR(val),
        }
    }
    /// Construct the `ldc.r8` instruction (see [`Opcode::LDC_R8`]).
    /// An IEEE 754 64-bit floating-point value.
    pub fn ldc_r8(val: f64) -> Self {
        Self {
            opcode: Opcode::LDC_R8,
            operand: Operand::InlineR(val),
        }
    }
    /// Construct the `dup` instruction (see [`Opcode::DUP`]).
    pub fn dup() -> Self {
        Self {
            opcode: Opcode::DUP,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `pop` instruction (see [`Opcode::POP`]).
    pub fn pop() -> Self {
        Self {
            opcode: Opcode::POP,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `jmp` instruction (see [`Opcode::JMP`]).
    /// A module-scoped method metadata token.
    pub fn jmp(token: Token) -> Self {
        Self {
            opcode: Opcode::JMP,
            operand: Operand::InlineMethod(token),
        }
    }
    /// Construct the `call` instruction (see [`Opcode::CALL`]).
    /// A module-scoped method metadata token.
    pub fn call(token: Token) -> Self {
        Self {
            opcode: Opcode::CALL,
            operand: Operand::InlineMethod(token),
        }
    }
    /// Construct the `calli` instruction (see [`Opcode::CALLI`]).
    /// A module-scoped StandAloneSig token for a call-site signature.
    pub fn calli(token: Token) -> Self {
        Self {
            opcode: Opcode::CALLI,
            operand: Operand::InlineSig(token),
        }
    }
    /// Construct the `ret` instruction (see [`Opcode::RET`]).
    pub fn ret() -> Self {
        Self {
            opcode: Opcode::RET,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `br.s` instruction (see [`Opcode::BR_S`]).
    /// A signed 8-bit byte displacement from the end of the instruction.
    pub fn br_s(val: i8) -> Self {
        Self {
            opcode: Opcode::BR_S,
            operand: Operand::ShortInlineBrTarget(val),
        }
    }
    /// Construct the `brfalse.s` instruction (see [`Opcode::BRFALSE_S`]).
    /// A signed 8-bit byte displacement from the end of the instruction.
    pub fn brfalse_s(val: i8) -> Self {
        Self {
            opcode: Opcode::BRFALSE_S,
            operand: Operand::ShortInlineBrTarget(val),
        }
    }
    /// Construct the `brtrue.s` instruction (see [`Opcode::BRTRUE_S`]).
    /// A signed 8-bit byte displacement from the end of the instruction.
    pub fn brtrue_s(val: i8) -> Self {
        Self {
            opcode: Opcode::BRTRUE_S,
            operand: Operand::ShortInlineBrTarget(val),
        }
    }
    /// Construct the `beq.s` instruction (see [`Opcode::BEQ_S`]).
    /// A signed 8-bit byte displacement from the end of the instruction.
    pub fn beq_s(val: i8) -> Self {
        Self {
            opcode: Opcode::BEQ_S,
            operand: Operand::ShortInlineBrTarget(val),
        }
    }
    /// Construct the `bge.s` instruction (see [`Opcode::BGE_S`]).
    /// A signed 8-bit byte displacement from the end of the instruction.
    pub fn bge_s(val: i8) -> Self {
        Self {
            opcode: Opcode::BGE_S,
            operand: Operand::ShortInlineBrTarget(val),
        }
    }
    /// Construct the `bgt.s` instruction (see [`Opcode::BGT_S`]).
    /// A signed 8-bit byte displacement from the end of the instruction.
    pub fn bgt_s(val: i8) -> Self {
        Self {
            opcode: Opcode::BGT_S,
            operand: Operand::ShortInlineBrTarget(val),
        }
    }
    /// Construct the `ble.s` instruction (see [`Opcode::BLE_S`]).
    /// A signed 8-bit byte displacement from the end of the instruction.
    pub fn ble_s(val: i8) -> Self {
        Self {
            opcode: Opcode::BLE_S,
            operand: Operand::ShortInlineBrTarget(val),
        }
    }
    /// Construct the `blt.s` instruction (see [`Opcode::BLT_S`]).
    /// A signed 8-bit byte displacement from the end of the instruction.
    pub fn blt_s(val: i8) -> Self {
        Self {
            opcode: Opcode::BLT_S,
            operand: Operand::ShortInlineBrTarget(val),
        }
    }
    /// Construct the `bne.un.s` instruction (see [`Opcode::BNE_UN_S`]).
    /// A signed 8-bit byte displacement from the end of the instruction.
    pub fn bne_un_s(val: i8) -> Self {
        Self {
            opcode: Opcode::BNE_UN_S,
            operand: Operand::ShortInlineBrTarget(val),
        }
    }
    /// Construct the `bge.un.s` instruction (see [`Opcode::BGE_UN_S`]).
    /// A signed 8-bit byte displacement from the end of the instruction.
    pub fn bge_un_s(val: i8) -> Self {
        Self {
            opcode: Opcode::BGE_UN_S,
            operand: Operand::ShortInlineBrTarget(val),
        }
    }
    /// Construct the `bgt.un.s` instruction (see [`Opcode::BGT_UN_S`]).
    /// A signed 8-bit byte displacement from the end of the instruction.
    pub fn bgt_un_s(val: i8) -> Self {
        Self {
            opcode: Opcode::BGT_UN_S,
            operand: Operand::ShortInlineBrTarget(val),
        }
    }
    /// Construct the `ble.un.s` instruction (see [`Opcode::BLE_UN_S`]).
    /// A signed 8-bit byte displacement from the end of the instruction.
    pub fn ble_un_s(val: i8) -> Self {
        Self {
            opcode: Opcode::BLE_UN_S,
            operand: Operand::ShortInlineBrTarget(val),
        }
    }
    /// Construct the `blt.un.s` instruction (see [`Opcode::BLT_UN_S`]).
    /// A signed 8-bit byte displacement from the end of the instruction.
    pub fn blt_un_s(val: i8) -> Self {
        Self {
            opcode: Opcode::BLT_UN_S,
            operand: Operand::ShortInlineBrTarget(val),
        }
    }
    /// Construct the `br` instruction (see [`Opcode::BR`]).
    /// A signed 32-bit byte displacement from the end of the instruction.
    pub fn br(val: i32) -> Self {
        Self {
            opcode: Opcode::BR,
            operand: Operand::InlineBrTarget(val),
        }
    }
    /// Construct the `brfalse` instruction (see [`Opcode::BRFALSE`]).
    /// A signed 32-bit byte displacement from the end of the instruction.
    pub fn brfalse(val: i32) -> Self {
        Self {
            opcode: Opcode::BRFALSE,
            operand: Operand::InlineBrTarget(val),
        }
    }
    /// Construct the `brtrue` instruction (see [`Opcode::BRTRUE`]).
    /// A signed 32-bit byte displacement from the end of the instruction.
    pub fn brtrue(val: i32) -> Self {
        Self {
            opcode: Opcode::BRTRUE,
            operand: Operand::InlineBrTarget(val),
        }
    }
    /// Construct the `beq` instruction (see [`Opcode::BEQ`]).
    /// A signed 32-bit byte displacement from the end of the instruction.
    pub fn beq(val: i32) -> Self {
        Self {
            opcode: Opcode::BEQ,
            operand: Operand::InlineBrTarget(val),
        }
    }
    /// Construct the `bge` instruction (see [`Opcode::BGE`]).
    /// A signed 32-bit byte displacement from the end of the instruction.
    pub fn bge(val: i32) -> Self {
        Self {
            opcode: Opcode::BGE,
            operand: Operand::InlineBrTarget(val),
        }
    }
    /// Construct the `bgt` instruction (see [`Opcode::BGT`]).
    /// A signed 32-bit byte displacement from the end of the instruction.
    pub fn bgt(val: i32) -> Self {
        Self {
            opcode: Opcode::BGT,
            operand: Operand::InlineBrTarget(val),
        }
    }
    /// Construct the `ble` instruction (see [`Opcode::BLE`]).
    /// A signed 32-bit byte displacement from the end of the instruction.
    pub fn ble(val: i32) -> Self {
        Self {
            opcode: Opcode::BLE,
            operand: Operand::InlineBrTarget(val),
        }
    }
    /// Construct the `blt` instruction (see [`Opcode::BLT`]).
    /// A signed 32-bit byte displacement from the end of the instruction.
    pub fn blt(val: i32) -> Self {
        Self {
            opcode: Opcode::BLT,
            operand: Operand::InlineBrTarget(val),
        }
    }
    /// Construct the `bne.un` instruction (see [`Opcode::BNE_UN`]).
    /// A signed 32-bit byte displacement from the end of the instruction.
    pub fn bne_un(val: i32) -> Self {
        Self {
            opcode: Opcode::BNE_UN,
            operand: Operand::InlineBrTarget(val),
        }
    }
    /// Construct the `bge.un` instruction (see [`Opcode::BGE_UN`]).
    /// A signed 32-bit byte displacement from the end of the instruction.
    pub fn bge_un(val: i32) -> Self {
        Self {
            opcode: Opcode::BGE_UN,
            operand: Operand::InlineBrTarget(val),
        }
    }
    /// Construct the `bgt.un` instruction (see [`Opcode::BGT_UN`]).
    /// A signed 32-bit byte displacement from the end of the instruction.
    pub fn bgt_un(val: i32) -> Self {
        Self {
            opcode: Opcode::BGT_UN,
            operand: Operand::InlineBrTarget(val),
        }
    }
    /// Construct the `ble.un` instruction (see [`Opcode::BLE_UN`]).
    /// A signed 32-bit byte displacement from the end of the instruction.
    pub fn ble_un(val: i32) -> Self {
        Self {
            opcode: Opcode::BLE_UN,
            operand: Operand::InlineBrTarget(val),
        }
    }
    /// Construct the `blt.un` instruction (see [`Opcode::BLT_UN`]).
    /// A signed 32-bit byte displacement from the end of the instruction.
    pub fn blt_un(val: i32) -> Self {
        Self {
            opcode: Opcode::BLT_UN,
            operand: Operand::InlineBrTarget(val),
        }
    }
    /// Construct the `switch` instruction (see [`Opcode::SWITCH`]).
    /// A target count followed by signed 32-bit displacements from the end of the entire switch table.
    pub fn switch(length: u32, targets: Vec<i32>) -> Self {
        Self {
            opcode: Opcode::SWITCH,
            operand: Operand::InlineSwitch(length, targets),
        }
    }
    /// Construct the `ldind.i1` instruction (see [`Opcode::LDIND_I1`]).
    pub fn ldind_i1() -> Self {
        Self {
            opcode: Opcode::LDIND_I1,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldind.u1` instruction (see [`Opcode::LDIND_U1`]).
    pub fn ldind_u1() -> Self {
        Self {
            opcode: Opcode::LDIND_U1,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldind.i2` instruction (see [`Opcode::LDIND_I2`]).
    pub fn ldind_i2() -> Self {
        Self {
            opcode: Opcode::LDIND_I2,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldind.u2` instruction (see [`Opcode::LDIND_U2`]).
    pub fn ldind_u2() -> Self {
        Self {
            opcode: Opcode::LDIND_U2,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldind.i4` instruction (see [`Opcode::LDIND_I4`]).
    pub fn ldind_i4() -> Self {
        Self {
            opcode: Opcode::LDIND_I4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldind.u4` instruction (see [`Opcode::LDIND_U4`]).
    pub fn ldind_u4() -> Self {
        Self {
            opcode: Opcode::LDIND_U4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldind.i8` instruction (see [`Opcode::LDIND_I8`]).
    pub fn ldind_i8() -> Self {
        Self {
            opcode: Opcode::LDIND_I8,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldind.i` instruction (see [`Opcode::LDIND_I`]).
    pub fn ldind_i() -> Self {
        Self {
            opcode: Opcode::LDIND_I,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldind.r4` instruction (see [`Opcode::LDIND_R4`]).
    pub fn ldind_r4() -> Self {
        Self {
            opcode: Opcode::LDIND_R4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldind.r8` instruction (see [`Opcode::LDIND_R8`]).
    pub fn ldind_r8() -> Self {
        Self {
            opcode: Opcode::LDIND_R8,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldind.ref` instruction (see [`Opcode::LDIND_REF`]).
    pub fn ldind_ref() -> Self {
        Self {
            opcode: Opcode::LDIND_REF,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stind.ref` instruction (see [`Opcode::STIND_REF`]).
    pub fn stind_ref() -> Self {
        Self {
            opcode: Opcode::STIND_REF,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stind.i1` instruction (see [`Opcode::STIND_I1`]).
    pub fn stind_i1() -> Self {
        Self {
            opcode: Opcode::STIND_I1,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stind.i2` instruction (see [`Opcode::STIND_I2`]).
    pub fn stind_i2() -> Self {
        Self {
            opcode: Opcode::STIND_I2,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stind.i4` instruction (see [`Opcode::STIND_I4`]).
    pub fn stind_i4() -> Self {
        Self {
            opcode: Opcode::STIND_I4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stind.i8` instruction (see [`Opcode::STIND_I8`]).
    pub fn stind_i8() -> Self {
        Self {
            opcode: Opcode::STIND_I8,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stind.r4` instruction (see [`Opcode::STIND_R4`]).
    pub fn stind_r4() -> Self {
        Self {
            opcode: Opcode::STIND_R4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stind.r8` instruction (see [`Opcode::STIND_R8`]).
    pub fn stind_r8() -> Self {
        Self {
            opcode: Opcode::STIND_R8,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `add` instruction (see [`Opcode::ADD`]).
    pub fn add() -> Self {
        Self {
            opcode: Opcode::ADD,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `sub` instruction (see [`Opcode::SUB`]).
    pub fn sub() -> Self {
        Self {
            opcode: Opcode::SUB,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `mul` instruction (see [`Opcode::MUL`]).
    pub fn mul() -> Self {
        Self {
            opcode: Opcode::MUL,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `div` instruction (see [`Opcode::DIV`]).
    pub fn div() -> Self {
        Self {
            opcode: Opcode::DIV,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `div.un` instruction (see [`Opcode::DIV_UN`]).
    pub fn div_un() -> Self {
        Self {
            opcode: Opcode::DIV_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `rem` instruction (see [`Opcode::REM`]).
    pub fn rem() -> Self {
        Self {
            opcode: Opcode::REM,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `rem.un` instruction (see [`Opcode::REM_UN`]).
    pub fn rem_un() -> Self {
        Self {
            opcode: Opcode::REM_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `and` instruction (see [`Opcode::AND`]).
    pub fn and() -> Self {
        Self {
            opcode: Opcode::AND,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `or` instruction (see [`Opcode::OR`]).
    pub fn or() -> Self {
        Self {
            opcode: Opcode::OR,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `xor` instruction (see [`Opcode::XOR`]).
    pub fn xor() -> Self {
        Self {
            opcode: Opcode::XOR,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `shl` instruction (see [`Opcode::SHL`]).
    pub fn shl() -> Self {
        Self {
            opcode: Opcode::SHL,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `shr` instruction (see [`Opcode::SHR`]).
    pub fn shr() -> Self {
        Self {
            opcode: Opcode::SHR,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `shr.un` instruction (see [`Opcode::SHR_UN`]).
    pub fn shr_un() -> Self {
        Self {
            opcode: Opcode::SHR_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `neg` instruction (see [`Opcode::NEG`]).
    pub fn neg() -> Self {
        Self {
            opcode: Opcode::NEG,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `not` instruction (see [`Opcode::NOT`]).
    pub fn not() -> Self {
        Self {
            opcode: Opcode::NOT,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.i1` instruction (see [`Opcode::CONV_I1`]).
    pub fn conv_i1() -> Self {
        Self {
            opcode: Opcode::CONV_I1,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.i2` instruction (see [`Opcode::CONV_I2`]).
    pub fn conv_i2() -> Self {
        Self {
            opcode: Opcode::CONV_I2,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.i4` instruction (see [`Opcode::CONV_I4`]).
    pub fn conv_i4() -> Self {
        Self {
            opcode: Opcode::CONV_I4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.i8` instruction (see [`Opcode::CONV_I8`]).
    pub fn conv_i8() -> Self {
        Self {
            opcode: Opcode::CONV_I8,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.r4` instruction (see [`Opcode::CONV_R4`]).
    pub fn conv_r4() -> Self {
        Self {
            opcode: Opcode::CONV_R4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.r8` instruction (see [`Opcode::CONV_R8`]).
    pub fn conv_r8() -> Self {
        Self {
            opcode: Opcode::CONV_R8,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.u4` instruction (see [`Opcode::CONV_U4`]).
    pub fn conv_u4() -> Self {
        Self {
            opcode: Opcode::CONV_U4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.u8` instruction (see [`Opcode::CONV_U8`]).
    pub fn conv_u8() -> Self {
        Self {
            opcode: Opcode::CONV_U8,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `callvirt` instruction (see [`Opcode::CALLVIRT`]).
    /// A module-scoped method metadata token.
    pub fn callvirt(token: Token) -> Self {
        Self {
            opcode: Opcode::CALLVIRT,
            operand: Operand::InlineMethod(token),
        }
    }
    /// Construct the `cpobj` instruction (see [`Opcode::CPOBJ`]).
    /// A module-scoped type metadata token.
    pub fn cpobj(token: Token) -> Self {
        Self {
            opcode: Opcode::CPOBJ,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `ldobj` instruction (see [`Opcode::LDOBJ`]).
    /// A module-scoped type metadata token.
    pub fn ldobj(token: Token) -> Self {
        Self {
            opcode: Opcode::LDOBJ,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `ldstr` instruction (see [`Opcode::LDSTR`]).
    /// A module-scoped user-string metadata token.
    pub fn ldstr(token: Token) -> Self {
        Self {
            opcode: Opcode::LDSTR,
            operand: Operand::InlineString(token),
        }
    }
    /// Construct the `newobj` instruction (see [`Opcode::NEWOBJ`]).
    /// A module-scoped method metadata token.
    pub fn newobj(token: Token) -> Self {
        Self {
            opcode: Opcode::NEWOBJ,
            operand: Operand::InlineMethod(token),
        }
    }
    /// Construct the `castclass` instruction (see [`Opcode::CASTCLASS`]).
    /// A module-scoped type metadata token.
    pub fn castclass(token: Token) -> Self {
        Self {
            opcode: Opcode::CASTCLASS,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `isinst` instruction (see [`Opcode::ISINST`]).
    /// A module-scoped type metadata token.
    pub fn isinst(token: Token) -> Self {
        Self {
            opcode: Opcode::ISINST,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `conv.r.un` instruction (see [`Opcode::CONV_R_UN`]).
    pub fn conv_r_un() -> Self {
        Self {
            opcode: Opcode::CONV_R_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `unbox` instruction (see [`Opcode::UNBOX`]).
    /// A module-scoped type metadata token.
    pub fn unbox(token: Token) -> Self {
        Self {
            opcode: Opcode::UNBOX,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `throw` instruction (see [`Opcode::THROW`]).
    pub fn throw() -> Self {
        Self {
            opcode: Opcode::THROW,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldfld` instruction (see [`Opcode::LDFLD`]).
    /// A module-scoped field metadata token.
    pub fn ldfld(token: Token) -> Self {
        Self {
            opcode: Opcode::LDFLD,
            operand: Operand::InlineField(token),
        }
    }
    /// Construct the `ldflda` instruction (see [`Opcode::LDFLDA`]).
    /// A module-scoped field metadata token.
    pub fn ldflda(token: Token) -> Self {
        Self {
            opcode: Opcode::LDFLDA,
            operand: Operand::InlineField(token),
        }
    }
    /// Construct the `stfld` instruction (see [`Opcode::STFLD`]).
    /// A module-scoped field metadata token.
    pub fn stfld(token: Token) -> Self {
        Self {
            opcode: Opcode::STFLD,
            operand: Operand::InlineField(token),
        }
    }
    /// Construct the `ldsfld` instruction (see [`Opcode::LDSFLD`]).
    /// A module-scoped field metadata token.
    pub fn ldsfld(token: Token) -> Self {
        Self {
            opcode: Opcode::LDSFLD,
            operand: Operand::InlineField(token),
        }
    }
    /// Construct the `ldsflda` instruction (see [`Opcode::LDSFLDA`]).
    /// A module-scoped field metadata token.
    pub fn ldsflda(token: Token) -> Self {
        Self {
            opcode: Opcode::LDSFLDA,
            operand: Operand::InlineField(token),
        }
    }
    /// Construct the `stsfld` instruction (see [`Opcode::STSFLD`]).
    /// A module-scoped field metadata token.
    pub fn stsfld(token: Token) -> Self {
        Self {
            opcode: Opcode::STSFLD,
            operand: Operand::InlineField(token),
        }
    }
    /// Construct the `stobj` instruction (see [`Opcode::STOBJ`]).
    /// A module-scoped type metadata token.
    pub fn stobj(token: Token) -> Self {
        Self {
            opcode: Opcode::STOBJ,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `conv.ovf.i1.un` instruction (see [`Opcode::CONV_OVF_I1_UN`]).
    pub fn conv_ovf_i1_un() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_I1_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.i2.un` instruction (see [`Opcode::CONV_OVF_I2_UN`]).
    pub fn conv_ovf_i2_un() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_I2_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.i4.un` instruction (see [`Opcode::CONV_OVF_I4_UN`]).
    pub fn conv_ovf_i4_un() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_I4_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.i8.un` instruction (see [`Opcode::CONV_OVF_I8_UN`]).
    pub fn conv_ovf_i8_un() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_I8_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.u1.un` instruction (see [`Opcode::CONV_OVF_U1_UN`]).
    pub fn conv_ovf_u1_un() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_U1_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.u2.un` instruction (see [`Opcode::CONV_OVF_U2_UN`]).
    pub fn conv_ovf_u2_un() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_U2_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.u4.un` instruction (see [`Opcode::CONV_OVF_U4_UN`]).
    pub fn conv_ovf_u4_un() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_U4_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.u8.un` instruction (see [`Opcode::CONV_OVF_U8_UN`]).
    pub fn conv_ovf_u8_un() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_U8_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.i.un` instruction (see [`Opcode::CONV_OVF_I_UN`]).
    pub fn conv_ovf_i_un() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_I_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.u.un` instruction (see [`Opcode::CONV_OVF_U_UN`]).
    pub fn conv_ovf_u_un() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_U_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `box` instruction (see [`Opcode::BOX`]).
    /// A module-scoped type metadata token.
    pub fn box_(token: Token) -> Self {
        Self {
            opcode: Opcode::BOX,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `newarr` instruction (see [`Opcode::NEWARR`]).
    /// A module-scoped type metadata token.
    pub fn newarr(token: Token) -> Self {
        Self {
            opcode: Opcode::NEWARR,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `ldlen` instruction (see [`Opcode::LDLEN`]).
    pub fn ldlen() -> Self {
        Self {
            opcode: Opcode::LDLEN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldelema` instruction (see [`Opcode::LDELEMA`]).
    /// A module-scoped type metadata token.
    pub fn ldelema(token: Token) -> Self {
        Self {
            opcode: Opcode::LDELEMA,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `ldelem.i1` instruction (see [`Opcode::LDELEM_I1`]).
    pub fn ldelem_i1() -> Self {
        Self {
            opcode: Opcode::LDELEM_I1,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldelem.u1` instruction (see [`Opcode::LDELEM_U1`]).
    pub fn ldelem_u1() -> Self {
        Self {
            opcode: Opcode::LDELEM_U1,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldelem.i2` instruction (see [`Opcode::LDELEM_I2`]).
    pub fn ldelem_i2() -> Self {
        Self {
            opcode: Opcode::LDELEM_I2,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldelem.u2` instruction (see [`Opcode::LDELEM_U2`]).
    pub fn ldelem_u2() -> Self {
        Self {
            opcode: Opcode::LDELEM_U2,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldelem.i4` instruction (see [`Opcode::LDELEM_I4`]).
    pub fn ldelem_i4() -> Self {
        Self {
            opcode: Opcode::LDELEM_I4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldelem.u4` instruction (see [`Opcode::LDELEM_U4`]).
    pub fn ldelem_u4() -> Self {
        Self {
            opcode: Opcode::LDELEM_U4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldelem.i8` instruction (see [`Opcode::LDELEM_I8`]).
    pub fn ldelem_i8() -> Self {
        Self {
            opcode: Opcode::LDELEM_I8,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldelem.i` instruction (see [`Opcode::LDELEM_I`]).
    pub fn ldelem_i() -> Self {
        Self {
            opcode: Opcode::LDELEM_I,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldelem.r4` instruction (see [`Opcode::LDELEM_R4`]).
    pub fn ldelem_r4() -> Self {
        Self {
            opcode: Opcode::LDELEM_R4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldelem.r8` instruction (see [`Opcode::LDELEM_R8`]).
    pub fn ldelem_r8() -> Self {
        Self {
            opcode: Opcode::LDELEM_R8,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldelem.ref` instruction (see [`Opcode::LDELEM_REF`]).
    pub fn ldelem_ref() -> Self {
        Self {
            opcode: Opcode::LDELEM_REF,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stelem.i` instruction (see [`Opcode::STELEM_I`]).
    pub fn stelem_i() -> Self {
        Self {
            opcode: Opcode::STELEM_I,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stelem.i1` instruction (see [`Opcode::STELEM_I1`]).
    pub fn stelem_i1() -> Self {
        Self {
            opcode: Opcode::STELEM_I1,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stelem.i2` instruction (see [`Opcode::STELEM_I2`]).
    pub fn stelem_i2() -> Self {
        Self {
            opcode: Opcode::STELEM_I2,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stelem.i4` instruction (see [`Opcode::STELEM_I4`]).
    pub fn stelem_i4() -> Self {
        Self {
            opcode: Opcode::STELEM_I4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stelem.i8` instruction (see [`Opcode::STELEM_I8`]).
    pub fn stelem_i8() -> Self {
        Self {
            opcode: Opcode::STELEM_I8,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stelem.r4` instruction (see [`Opcode::STELEM_R4`]).
    pub fn stelem_r4() -> Self {
        Self {
            opcode: Opcode::STELEM_R4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stelem.r8` instruction (see [`Opcode::STELEM_R8`]).
    pub fn stelem_r8() -> Self {
        Self {
            opcode: Opcode::STELEM_R8,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `stelem.ref` instruction (see [`Opcode::STELEM_REF`]).
    pub fn stelem_ref() -> Self {
        Self {
            opcode: Opcode::STELEM_REF,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldelem` instruction (see [`Opcode::LDELEM`]).
    /// A module-scoped type metadata token.
    pub fn ldelem(token: Token) -> Self {
        Self {
            opcode: Opcode::LDELEM,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `stelem` instruction (see [`Opcode::STELEM`]).
    /// A module-scoped type metadata token.
    pub fn stelem(token: Token) -> Self {
        Self {
            opcode: Opcode::STELEM,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `unbox.any` instruction (see [`Opcode::UNBOX_ANY`]).
    /// A module-scoped type metadata token.
    pub fn unbox_any(token: Token) -> Self {
        Self {
            opcode: Opcode::UNBOX_ANY,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `conv.ovf.i1` instruction (see [`Opcode::CONV_OVF_I1`]).
    pub fn conv_ovf_i1() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_I1,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.u1` instruction (see [`Opcode::CONV_OVF_U1`]).
    pub fn conv_ovf_u1() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_U1,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.i2` instruction (see [`Opcode::CONV_OVF_I2`]).
    pub fn conv_ovf_i2() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_I2,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.u2` instruction (see [`Opcode::CONV_OVF_U2`]).
    pub fn conv_ovf_u2() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_U2,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.i4` instruction (see [`Opcode::CONV_OVF_I4`]).
    pub fn conv_ovf_i4() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_I4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.u4` instruction (see [`Opcode::CONV_OVF_U4`]).
    pub fn conv_ovf_u4() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_U4,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.i8` instruction (see [`Opcode::CONV_OVF_I8`]).
    pub fn conv_ovf_i8() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_I8,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.u8` instruction (see [`Opcode::CONV_OVF_U8`]).
    pub fn conv_ovf_u8() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_U8,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `refanyval` instruction (see [`Opcode::REFANYVAL`]).
    /// A module-scoped type metadata token.
    pub fn refanyval(token: Token) -> Self {
        Self {
            opcode: Opcode::REFANYVAL,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `ckfinite` instruction (see [`Opcode::CKFINITE`]).
    pub fn ckfinite() -> Self {
        Self {
            opcode: Opcode::CKFINITE,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `mkrefany` instruction (see [`Opcode::MKREFANY`]).
    /// A module-scoped type metadata token.
    pub fn mkrefany(token: Token) -> Self {
        Self {
            opcode: Opcode::MKREFANY,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `ldtoken` instruction (see [`Opcode::LDTOKEN`]).
    /// A module-scoped type, method or field metadata token.
    pub fn ldtoken(token: Token) -> Self {
        Self {
            opcode: Opcode::LDTOKEN,
            operand: Operand::InlineTok(token),
        }
    }
    /// Construct the `conv.u2` instruction (see [`Opcode::CONV_U2`]).
    pub fn conv_u2() -> Self {
        Self {
            opcode: Opcode::CONV_U2,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.u1` instruction (see [`Opcode::CONV_U1`]).
    pub fn conv_u1() -> Self {
        Self {
            opcode: Opcode::CONV_U1,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.i` instruction (see [`Opcode::CONV_I`]).
    pub fn conv_i() -> Self {
        Self {
            opcode: Opcode::CONV_I,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.i` instruction (see [`Opcode::CONV_OVF_I`]).
    pub fn conv_ovf_i() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_I,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.ovf.u` instruction (see [`Opcode::CONV_OVF_U`]).
    pub fn conv_ovf_u() -> Self {
        Self {
            opcode: Opcode::CONV_OVF_U,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `add.ovf` instruction (see [`Opcode::ADD_OVF`]).
    pub fn add_ovf() -> Self {
        Self {
            opcode: Opcode::ADD_OVF,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `add.ovf.un` instruction (see [`Opcode::ADD_OVF_UN`]).
    pub fn add_ovf_un() -> Self {
        Self {
            opcode: Opcode::ADD_OVF_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `mul.ovf` instruction (see [`Opcode::MUL_OVF`]).
    pub fn mul_ovf() -> Self {
        Self {
            opcode: Opcode::MUL_OVF,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `mul.ovf.un` instruction (see [`Opcode::MUL_OVF_UN`]).
    pub fn mul_ovf_un() -> Self {
        Self {
            opcode: Opcode::MUL_OVF_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `sub.ovf` instruction (see [`Opcode::SUB_OVF`]).
    pub fn sub_ovf() -> Self {
        Self {
            opcode: Opcode::SUB_OVF,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `sub.ovf.un` instruction (see [`Opcode::SUB_OVF_UN`]).
    pub fn sub_ovf_un() -> Self {
        Self {
            opcode: Opcode::SUB_OVF_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `endfinally` instruction (see [`Opcode::ENDFINALLY`]).
    pub fn endfinally() -> Self {
        Self {
            opcode: Opcode::ENDFINALLY,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `leave` instruction (see [`Opcode::LEAVE`]).
    /// A signed 32-bit byte displacement from the end of the instruction.
    pub fn leave(val: i32) -> Self {
        Self {
            opcode: Opcode::LEAVE,
            operand: Operand::InlineBrTarget(val),
        }
    }
    /// Construct the `leave.s` instruction (see [`Opcode::LEAVE_S`]).
    /// A signed 8-bit byte displacement from the end of the instruction.
    pub fn leave_s(val: i8) -> Self {
        Self {
            opcode: Opcode::LEAVE_S,
            operand: Operand::ShortInlineBrTarget(val),
        }
    }
    /// Construct the `stind.i` instruction (see [`Opcode::STIND_I`]).
    pub fn stind_i() -> Self {
        Self {
            opcode: Opcode::STIND_I,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `conv.u` instruction (see [`Opcode::CONV_U`]).
    pub fn conv_u() -> Self {
        Self {
            opcode: Opcode::CONV_U,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `arglist` instruction (see [`Opcode::ARGLIST`]).
    pub fn arglist() -> Self {
        Self {
            opcode: Opcode::ARGLIST,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ceq` instruction (see [`Opcode::CEQ`]).
    pub fn ceq() -> Self {
        Self {
            opcode: Opcode::CEQ,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `cgt` instruction (see [`Opcode::CGT`]).
    pub fn cgt() -> Self {
        Self {
            opcode: Opcode::CGT,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `cgt.un` instruction (see [`Opcode::CGT_UN`]).
    pub fn cgt_un() -> Self {
        Self {
            opcode: Opcode::CGT_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `clt` instruction (see [`Opcode::CLT`]).
    pub fn clt() -> Self {
        Self {
            opcode: Opcode::CLT,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `clt.un` instruction (see [`Opcode::CLT_UN`]).
    pub fn clt_un() -> Self {
        Self {
            opcode: Opcode::CLT_UN,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `ldftn` instruction (see [`Opcode::LDFTN`]).
    /// A module-scoped method metadata token.
    pub fn ldftn(token: Token) -> Self {
        Self {
            opcode: Opcode::LDFTN,
            operand: Operand::InlineMethod(token),
        }
    }
    /// Construct the `ldvirtftn` instruction (see [`Opcode::LDVIRTFTN`]).
    /// A module-scoped method metadata token.
    pub fn ldvirtftn(token: Token) -> Self {
        Self {
            opcode: Opcode::LDVIRTFTN,
            operand: Operand::InlineMethod(token),
        }
    }
    /// Construct the `ldarg` instruction (see [`Opcode::LDARG`]).
    /// An unsigned 16-bit argument or local-variable index.
    pub fn ldarg(val: u16) -> Self {
        Self {
            opcode: Opcode::LDARG,
            operand: Operand::InlineVar(val),
        }
    }
    /// Construct the `ldarga` instruction (see [`Opcode::LDARGA`]).
    /// An unsigned 16-bit argument or local-variable index.
    pub fn ldarga(val: u16) -> Self {
        Self {
            opcode: Opcode::LDARGA,
            operand: Operand::InlineVar(val),
        }
    }
    /// Construct the `starg` instruction (see [`Opcode::STARG`]).
    /// An unsigned 16-bit argument or local-variable index.
    pub fn starg(val: u16) -> Self {
        Self {
            opcode: Opcode::STARG,
            operand: Operand::InlineVar(val),
        }
    }
    /// Construct the `ldloc` instruction (see [`Opcode::LDLOC`]).
    /// An unsigned 16-bit argument or local-variable index.
    pub fn ldloc(val: u16) -> Self {
        Self {
            opcode: Opcode::LDLOC,
            operand: Operand::InlineVar(val),
        }
    }
    /// Construct the `ldloca` instruction (see [`Opcode::LDLOCA`]).
    /// An unsigned 16-bit argument or local-variable index.
    pub fn ldloca(val: u16) -> Self {
        Self {
            opcode: Opcode::LDLOCA,
            operand: Operand::InlineVar(val),
        }
    }
    /// Construct the `stloc` instruction (see [`Opcode::STLOC`]).
    /// An unsigned 16-bit argument or local-variable index.
    pub fn stloc(val: u16) -> Self {
        Self {
            opcode: Opcode::STLOC,
            operand: Operand::InlineVar(val),
        }
    }
    /// Construct the `localloc` instruction (see [`Opcode::LOCALLOC`]).
    pub fn localloc() -> Self {
        Self {
            opcode: Opcode::LOCALLOC,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `endfilter` instruction (see [`Opcode::ENDFILTER`]).
    pub fn endfilter() -> Self {
        Self {
            opcode: Opcode::ENDFILTER,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `unaligned.` instruction (see [`Opcode::UNALIGNED`]).
    /// An 8-bit integer; signedness depends on the opcode.
    pub fn unaligned(val: u8) -> Self {
        Self {
            opcode: Opcode::UNALIGNED,
            operand: Operand::ShortInlineI(SingleByte::Unsigned(val)),
        }
    }
    /// Construct the `volatile.` instruction (see [`Opcode::VOLATILE`]).
    pub fn volatile() -> Self {
        Self {
            opcode: Opcode::VOLATILE,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `tail.` instruction (see [`Opcode::TAILCALL`]).
    pub fn tailcall() -> Self {
        Self {
            opcode: Opcode::TAILCALL,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `initobj` instruction (see [`Opcode::INITOBJ`]).
    /// A module-scoped type metadata token.
    pub fn initobj(token: Token) -> Self {
        Self {
            opcode: Opcode::INITOBJ,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `constrained.` instruction (see [`Opcode::CONSTRAINED`]).
    /// A module-scoped type metadata token.
    pub fn constrained(token: Token) -> Self {
        Self {
            opcode: Opcode::CONSTRAINED,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `cpblk` instruction (see [`Opcode::CPBLK`]).
    pub fn cpblk() -> Self {
        Self {
            opcode: Opcode::CPBLK,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `initblk` instruction (see [`Opcode::INITBLK`]).
    pub fn initblk() -> Self {
        Self {
            opcode: Opcode::INITBLK,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `rethrow` instruction (see [`Opcode::RETHROW`]).
    pub fn rethrow() -> Self {
        Self {
            opcode: Opcode::RETHROW,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `sizeof` instruction (see [`Opcode::SIZEOF`]).
    /// A module-scoped type metadata token.
    pub fn sizeof(token: Token) -> Self {
        Self {
            opcode: Opcode::SIZEOF,
            operand: Operand::InlineType(token),
        }
    }
    /// Construct the `refanytype` instruction (see [`Opcode::REFANYTYPE`]).
    pub fn refanytype() -> Self {
        Self {
            opcode: Opcode::REFANYTYPE,
            operand: Operand::InlineNone,
        }
    }
    /// Construct the `readonly.` instruction (see [`Opcode::READONLY`]).
    pub fn readonly() -> Self {
        Self {
            opcode: Opcode::READONLY,
            operand: Operand::InlineNone,
        }
    }

    // Convenience methods

    /// Load an Int32 constant using the shortest available encoding.
    pub fn load_int32(val: i32) -> Self {
        match val {
            -1 => Self::ldc_i4_m1(),
            0 => Self::ldc_i4_0(),
            1 => Self::ldc_i4_1(),
            2 => Self::ldc_i4_2(),
            3 => Self::ldc_i4_3(),
            4 => Self::ldc_i4_4(),
            5 => Self::ldc_i4_5(),
            6 => Self::ldc_i4_6(),
            7 => Self::ldc_i4_7(),
            8 => Self::ldc_i4_8(),
            i if i8::MIN as i32 <= i && i <= i8::MAX as i32 => Self::ldc_i4_s(i as i8),
            i => Self::ldc_i4(i),
        }
    }

    /// Load argument slot `val` using the shortest supported index encoding.
    /// An instance method's implicit `this` occupies slot zero; the signature is not checked.
    pub fn load_argument(val: u16) -> Self {
        match val {
            0 => Self::ldarg_0(),
            1 => Self::ldarg_1(),
            2 => Self::ldarg_2(),
            3 => Self::ldarg_3(),
            i if i <= u8::MAX as u16 => Self::ldarg_s(i as u8),
            i => Self::ldarg(i),
        }
    }

    /// Store into local slot `val` using the shortest supported index encoding.
    /// The existence and type of the local are not checked.
    pub fn store_local(val: u16) -> Self {
        match val {
            0 => Self::stloc_0(),
            1 => Self::stloc_1(),
            2 => Self::stloc_2(),
            3 => Self::stloc_3(),
            i if i <= u8::MAX as u16 => Self::stloc_s(i as u8),
            i => Self::stloc(i),
        }
    }

    /// Load local slot `val` using the shortest supported index encoding.
    /// The existence and type of the local are not checked.
    pub fn load_local(val: u16) -> Self {
        match val {
            0 => Self::ldloc_0(),
            1 => Self::ldloc_1(),
            2 => Self::ldloc_2(),
            3 => Self::ldloc_3(),
            i if i <= u8::MAX as u16 => Self::ldloc_s(i as u8),
            i => Self::ldloc(i),
        }
    }

    /// Load the managed address of local slot `val`, choosing a short index when possible.
    /// The existence and type of the local are not checked.
    pub fn load_local_address(val: u16) -> Self {
        if val <= u8::MAX as u16 {
            Self::ldloca_s(val as u8)
        } else {
            Self::ldloca(val)
        }
    }
}
