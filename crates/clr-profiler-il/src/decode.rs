// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Owned instruction snapshots with offsets in the method's code stream.
use crate::{Error, ErrorKind, Instruction, Method};

/// An owned decoded instruction and its original byte offset within the IL code.
///
/// Offsets exclude the method header and any extra sections. Editing the instruction
/// does not recalculate this offset or relocate branches; use [`crate::MethodEditor`]
/// for transformations. Metadata tokens still belong to the source module.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DecodedInstruction {
    /// Byte offset from the first opcode (the first instruction has offset zero).
    pub offset: u32,
    /// Opcode descriptor and owned operand; branch operands remain relative displacements.
    pub instruction: Instruction,
}

/// Decode a complete tiny/fat method body into owned instructions and IL offsets.
///
/// `body` must include the method header, as returned by the CLR profiling API;
/// it is not just the instruction bytes returned by managed `GetILAsByteArray`.
/// Extra sections are checked by the existing method parser but are not returned.
/// Malformed/truncated encodings return the original parser error. Decoding does
/// not resolve tokens or validate stack types, branch destinations or CLR semantics.
///
/// Short/long branches are relative to the end of their instruction. Switch
/// displacements are relative to the end of the complete switch table. Prefixes
/// are separate instructions, with their own offsets.
///
/// ```
/// use clr_profiler_il::decode_instructions;
/// // Tiny header, ldc.i4.s 41, ret. Offsets start after the header.
/// let decoded = decode_instructions(&[0x0e, 0x1f, 41, 0x2a])?;
/// assert_eq!(decoded[0].offset, 0);
/// assert_eq!(decoded[0].instruction.opcode.name, "ldc.i4.s");
/// assert_eq!(decoded[1].offset, 2);
/// # Ok::<(), clr_profiler_il::Error>(())
/// ```
pub fn decode_instructions(body: &[u8]) -> Result<Vec<DecodedInstruction>, Error> {
    let method = Method::parse(body)?;
    let mut offset = 0u32;
    method
        .instructions
        .into_iter()
        .map(|instruction| {
            let current = offset;
            let length = u32::try_from(instruction.len()).map_err(|_| ErrorKind::CodeSize)?;
            offset = offset.checked_add(length).ok_or(ErrorKind::CodeSize)?;
            Ok(DecodedInstruction {
                offset: current,
                instruction,
            })
        })
        .collect()
}
