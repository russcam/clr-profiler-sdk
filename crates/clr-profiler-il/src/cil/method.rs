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
    cil::{
        FatSectionClause, FatSectionHeader, Instruction, Section, SmallSectionClause, check_flag,
        il_u32, nearest_multiple,
    },
    error::{Error, ErrorKind},
};
use std::{
    fmt::{Display, Formatter},
    ops::Range,
};

use bitflags::bitflags;

bitflags! {
    /// Method header flags
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct CorILMethodFlags: u8 {
        /// Native CIL header/exception encoding constant `CorILMethod_FatFormat`.
        const CorILMethod_FatFormat = 0x3;
        /// Native CIL header/exception encoding constant `CorILMethod_TinyFormat`.
        const CorILMethod_TinyFormat = 0x2;
        /// Native CIL header/exception encoding constant `CorILMethod_MoreSects`.
        const CorILMethod_MoreSects = 0x8;
        /// Native CIL header/exception encoding constant `CorILMethod_InitLocals`.
        const CorILMethod_InitLocals = 0x10;
        /// Native CIL header/exception encoding constant `CorILMethod_FormatShift`.
        const CorILMethod_FormatShift = 3;
        /// Native CIL header/exception encoding constant `CorILMethod_FormatMask`.
        const CorILMethod_FormatMask = ((1 << CorILMethodFlags::CorILMethod_FormatShift.bits()) - 1);
        /// Native CIL header/exception encoding constant `CorILMethod_SmallFormat`.
        const CorILMethod_SmallFormat = 0x0000;
        /// Native CIL header/exception encoding constant `CorILMethod_TinyFormat1`.
        const CorILMethod_TinyFormat1 = 0x0006;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
/// A fat method header with explicit code size, stack bound, locals and section flags.
pub struct FatMethodHeader {
    more_sects: bool,
    init_locals: bool,
    max_stack: u16,
    code_size: u32,
    local_var_sig_tok: Token,
}

impl FatMethodHeader {
    /// Encoded size of the supported three-DWORD fat header, in bytes.
    pub const SIZE: u8 = 12;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
/// A one-byte header for a method with at most 63 code bytes and no locals or extra sections.
pub struct TinyMethodHeader {
    code_size: u8,
}

impl TinyMethodHeader {
    /// Implicit maximum stack depth of a tiny method body.
    pub const MAX_STACK: u8 = 8;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
/// A decoded tiny or fat method header. Constructors do not verify the corresponding IL.
pub enum MethodHeader {
    /// Fat header carrying explicit stack and local-signature information.
    Fat(FatMethodHeader),
    /// Compact header with an implicit stack bound of eight.
    Tiny(TinyMethodHeader),
}

impl MethodHeader {
    /// creates a tiny method header
    pub fn tiny(code_size: u8) -> MethodHeader {
        MethodHeader::Tiny(TinyMethodHeader { code_size })
    }

    /// creates a fat method header
    pub fn fat(
        more_sects: bool,
        init_locals: bool,
        max_stack: u16,
        code_size: u32,
        local_var_sig_tok: Token,
    ) -> Self {
        MethodHeader::Fat(FatMethodHeader {
            more_sects,
            init_locals,
            max_stack,
            code_size,
            local_var_sig_tok,
        })
    }

    /// Decode a header from the start of a method body, rejecting unsupported or truncated headers.
    pub fn parse(method_il: &[u8]) -> Result<Self, Error> {
        let header_flags = *method_il.first().ok_or(ErrorKind::InvalidMethodHeader)?;
        if Self::is_tiny(header_flags) {
            let code_size = method_il[0] >> (CorILMethodFlags::CorILMethod_FormatShift.bits() - 1);
            Ok(MethodHeader::Tiny(TinyMethodHeader { code_size }))
        } else if Self::is_fat(header_flags) {
            if method_il.len() < 12 || method_il[1] >> 4 != 3 {
                return Err(ErrorKind::InvalidMethodHeader.into());
            }
            let more_sects = Self::more_sects(header_flags);
            let init_locals = Self::init_locals(header_flags);
            let max_stack = u16::from_le_bytes([method_il[2], method_il[3]]);
            let code_size = il_u32(method_il, 4)?;
            let local_var_sig_tok = Token::from_raw(il_u32(method_il, 8)?);
            Ok(MethodHeader::Fat(FatMethodHeader {
                more_sects,
                init_locals,
                max_stack,
                code_size,
                local_var_sig_tok,
            }))
        } else {
            Err(ErrorKind::InvalidMethodHeader.into())
        }
    }

    /// Encode the stored representation. Fields, instructions and section sizes must already be consistent.
    pub fn to_bytes(&self) -> Vec<u8> {
        match &self {
            MethodHeader::Fat(header) => {
                let mut bytes = Vec::with_capacity(FatMethodHeader::SIZE as usize);
                let mut flags = CorILMethodFlags::CorILMethod_FatFormat.bits();
                if header.more_sects {
                    flags |= CorILMethodFlags::CorILMethod_MoreSects.bits();
                }
                if header.init_locals {
                    flags |= CorILMethodFlags::CorILMethod_InitLocals.bits();
                }
                bytes.push(flags);
                bytes.push(FatMethodHeader::SIZE.reverse_bits());
                bytes.extend_from_slice(&header.max_stack.to_le_bytes());
                bytes.extend_from_slice(&header.code_size.to_le_bytes());
                bytes.extend_from_slice(&header.local_var_sig_tok.as_raw().to_le_bytes());
                bytes
            }
            MethodHeader::Tiny(header) => {
                let byte = header.code_size << 2 | CorILMethodFlags::CorILMethod_TinyFormat.bits();
                vec![byte]
            }
        }
    }

    /// The byte range of the instruction stream within a method body that starts with
    /// this header.
    ///
    /// The range starts after the header and is [`Self::code_size`] bytes long, so it
    /// indexes the body directly. It is not checked against the length of any body.
    ///
    /// # Examples
    /// ```
    /// use clr_profiler_il::MethodHeader;
    ///
    /// // A tiny header for two bytes of code: ldc.i4.0; ret
    /// let body = [0x0a, 0x16, 0x2a];
    /// let header = MethodHeader::parse(&body)?;
    /// assert_eq!(header.instructions(), 1..3);
    /// assert_eq!(body[header.instructions()], [0x16, 0x2a]);
    /// # Ok::<(), clr_profiler_il::Error>(())
    /// ```
    pub fn instructions(&self) -> Range<usize> {
        let start = match self {
            MethodHeader::Fat(_) => FatMethodHeader::SIZE as usize,
            MethodHeader::Tiny(_) => 1,
        };
        start..start.saturating_add(self.code_size() as usize)
    }

    /// Return the module-scoped local-variable StandAloneSig token, or [`Token::NIL`] for a tiny header.
    pub fn local_var_sig_tok(&self) -> Token {
        match self {
            MethodHeader::Fat(header) => header.local_var_sig_tok,
            MethodHeader::Tiny(_) => Token::NIL,
        }
    }

    /// Set the local-variable signature on a fat header; a tiny header is left unchanged.
    /// The token must belong to the destination module when installing the emitted IL.
    pub fn set_local_var_sig_tok(&mut self, token: Token) {
        match self {
            MethodHeader::Fat(header) => header.local_var_sig_tok = token,
            MethodHeader::Tiny(_) => (),
        }
    }

    /// Return the declared stack bound, or eight for a tiny header; no control-flow analysis is performed.
    pub fn max_stack(&self) -> u16 {
        match self {
            MethodHeader::Fat(header) => header.max_stack,
            MethodHeader::Tiny(_) => TinyMethodHeader::MAX_STACK as u16,
        }
    }

    /// Return the stored instruction byte count, excluding the header and extra sections.
    pub fn code_size(&self) -> u32 {
        match self {
            MethodHeader::Fat(header) => header.code_size,
            MethodHeader::Tiny(header) => header.code_size as u32,
        }
    }

    fn more_sects(method_header_flags: u8) -> bool {
        check_flag(
            method_header_flags,
            CorILMethodFlags::CorILMethod_MoreSects.bits(),
        )
    }
    fn init_locals(method_header_flags: u8) -> bool {
        check_flag(
            method_header_flags,
            CorILMethodFlags::CorILMethod_InitLocals.bits(),
        )
    }

    fn is_tiny(method_header_flags: u8) -> bool {
        // Check only the 2 least significant bits
        (method_header_flags & 0b00000011) == CorILMethodFlags::CorILMethod_TinyFormat.bits()
    }

    fn is_fat(method_header_flags: u8) -> bool {
        // Check only the 2 least significant bits
        (method_header_flags & 0b00000011) == CorILMethodFlags::CorILMethod_FatFormat.bits()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
/// Decoded method header, instructions and extra sections.
///
/// `Method` is a structural view for inspection and encoding. Use [`crate::MethodEditor`]
/// for transformations: it relocates branches, switch targets and exception regions.
/// Public fields can be made inconsistent; encoding does not verify CLR semantics.
pub struct Method {
    /// Header describing the stored instruction stream.
    pub header: MethodHeader,
    /// Instructions in bytecode order; branch operands are relative byte offsets.
    pub instructions: Vec<Instruction>,
    /// Extra sections following the aligned instruction stream, including exception clauses.
    pub sections: Vec<Section>,
}

impl Method {
    /// Creates a tiny method with the given instructions.
    ///
    /// # Errors
    /// Returns [`ErrorKind::CodeSize`] if the instructions encode to more than 63 bytes,
    /// the most a tiny header can describe.
    pub fn tiny(instructions: Vec<Instruction>) -> Result<Self, Error> {
        let code_size: usize = instructions.iter().map(|i| i.len()).sum();
        if code_size > 63 {
            Err(ErrorKind::CodeSize.into())
        } else {
            Ok(Method {
                header: MethodHeader::tiny(code_size as u8),
                instructions,
                sections: vec![],
            })
        }
    }

    /// Decode a method body from its header through its instructions and extra sections.
    ///
    /// Rejects truncation and malformed encodings. This is not stack, type or token
    /// verification; use [`crate::MethodEditor::parse`] for label-boundary validation.
    ///
    /// [`Self::to_bytes`] is the inverse: a parsed body encodes back to the same bytes.
    ///
    /// # Examples
    /// ```
    /// use clr_profiler_il::Method;
    ///
    /// // A tiny header for two bytes of code: ldc.i4.0; ret
    /// let body = [0x0a, 0x16, 0x2a];
    /// let method = Method::parse(&body)?;
    /// assert_eq!(method.instructions.len(), 2);
    /// assert_eq!(method.to_bytes(), body);
    /// # Ok::<(), clr_profiler_il::Error>(())
    /// ```
    pub fn parse(body: &[u8]) -> Result<Self, Error> {
        let header = MethodHeader::parse(body)?;
        let code = header.instructions();
        if code.is_empty() {
            return Err(ErrorKind::InvalidCil.at(code.start));
        }
        // A body shorter than its header declares ends where the missing code would start.
        let instruction_bytes = body
            .get(code.clone())
            .ok_or(ErrorKind::InvalidCil.at(body.len()))?;
        let instructions = Self::parse_instructions(instruction_bytes, code.start)?;
        let sections = match &header {
            MethodHeader::Fat(header) if header.more_sects => {
                // Sections are DWORD aligned
                let sections_start = nearest_multiple(4, code.end);
                let sections_bytes = body
                    .get(sections_start..)
                    .ok_or(ErrorKind::InvalidSectionHeader.at(body.len()))?;
                Self::parse_sections(sections_bytes, sections_start)?
            }
            _ => vec![], // only fat headers with the more sections flag set have additional sections
        };
        Ok(Method {
            header,
            instructions,
            sections,
        })
    }

    /// The byte offset of every exception clause from the start of the method body, in
    /// section order and then clause order.
    ///
    /// These follow the layout that [`Self::parse`] decoded: sections start on the
    /// four-byte boundary after the code, each has a four-byte header, and a section that
    /// promises another is followed by one on the next four-byte boundary.
    pub(crate) fn clause_offsets(&self) -> Vec<usize> {
        let mut offsets = Vec::new();
        let mut start = nearest_multiple(4, self.header.instructions().end);
        for section in &self.sections {
            let (count, length) = match section {
                Section::FatSection(_, clauses) => (clauses.len(), FatSectionClause::LENGTH),
                Section::SmallSection(_, clauses) => (clauses.len(), SmallSectionClause::LENGTH),
            };
            offsets
                .extend((0..count).map(|index| start + FatSectionHeader::LENGTH + index * length));
            start = nearest_multiple(4, start + section.data_size());
        }
        offsets
    }

    /// Promote small exception sections to fat sections so offsets cannot truncate.
    pub(crate) fn expand_small_sections_to_fat(&mut self) {
        match &mut self.header {
            MethodHeader::Fat(header) if header.more_sects => {
                for section in &mut self.sections {
                    if let Section::SmallSection(section_header, clauses) = section {
                        let fat_section_header = FatSectionHeader {
                            is_eh_table: section_header.is_eh_table,
                            more_sects: section_header.more_sects,
                            data_size: (FatSectionHeader::LENGTH
                                + (FatSectionClause::LENGTH * clauses.len()))
                                as u32,
                        };

                        let fat_section_clauses: Vec<FatSectionClause> = clauses
                            .iter()
                            .map(|c| FatSectionClause {
                                flag: c.flag,
                                try_offset: c.try_offset as u32,
                                try_length: c.try_length as u32,
                                handler_offset: c.handler_offset as u32,
                                handler_length: c.handler_length as u32,
                                class_token_or_filter_offset: c.class_token_or_filter_offset,
                            })
                            .collect();
                        *section = Section::FatSection(fat_section_header, fat_section_clauses);
                    }
                }
            }
            _ => (),
        }
    }

    /// Encode the stored representation. Fields, instructions and section sizes must already be consistent.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut header_bytes = self.header.to_bytes();
        bytes.append(&mut header_bytes);
        let mut instructions = self.instructions_to_bytes();
        let instructions_len = instructions.len();
        bytes.append(&mut instructions);
        let mut section_bytes = self.sections_to_bytes(instructions_len);
        bytes.append(&mut section_bytes);
        bytes
    }

    /// Decode the instruction stream `il`, which starts `base` bytes into the method body.
    /// A failure is reported at the first byte of the instruction that could not be decoded.
    fn parse_instructions(il: &[u8], base: usize) -> Result<Vec<Instruction>, Error> {
        let mut index = 0;
        let mut instructions = Vec::new();
        while index < il.len() {
            let instruction =
                Instruction::parse(&il[index..]).map_err(|error| error.at(base + index))?;
            index += instruction.len();
            instructions.push(instruction);
        }
        Ok(instructions)
    }

    /// Decode the extra sections `il`, which start `base` bytes into the method body.
    /// A failure is reported at the first byte of the section that could not be decoded.
    fn parse_sections(il: &[u8], base: usize) -> Result<Vec<Section>, Error> {
        if il.is_empty() {
            return Err(ErrorKind::InvalidSectionHeader.at(base));
        }
        let mut index = 0;
        let mut sections = Vec::new();
        while index < il.len() {
            let section = Section::parse(&il[index..]).map_err(|error| error.at(base + index))?;
            let more = match &section {
                Section::FatSection(h, _) => h.more_sects,
                Section::SmallSection(h, _) => h.more_sects,
            };
            index += section.data_size();
            sections.push(section);
            if !more {
                break;
            }
            index = nearest_multiple(4, index);
            if index >= il.len() {
                return Err(ErrorKind::InvalidSectionHeader.at(base + il.len()));
            }
        }
        Ok(sections)
    }

    fn instructions_to_bytes(&self) -> Vec<u8> {
        self.instructions
            .iter()
            .flat_map(|i| i.to_bytes())
            .collect()
    }

    fn sections_to_bytes(&self, instruction_len: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        match &self.header {
            MethodHeader::Fat(header) if header.more_sects => {
                // Sections must be DWORD aligned. Add zero padding at the end of instructions to achieve alignment.
                let padding_byte_size = nearest_multiple(4, instruction_len) - instruction_len;
                bytes.resize(padding_byte_size, 0);
                let mut section_bytes = self.sections.iter().flat_map(|s| s.to_bytes()).collect();
                bytes.append(&mut section_bytes);
            }
            _ => (),
        }
        bytes
    }
}

impl Display for Method {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let mut d = f.debug_struct("Method");
        let instructions = self.instructions_to_bytes();
        d.field("header", &self.header.to_bytes())
            .field("instructions", &instructions);

        match &self.header {
            MethodHeader::Fat(header) if header.more_sects => {
                let padding_byte_size =
                    nearest_multiple(4, instructions.len()) - instructions.len();
                if padding_byte_size > 0 {
                    d.field("alignment", &vec![0; padding_byte_size]);
                }
            }
            _ => (),
        };

        if !self.sections.is_empty() {
            d.field(
                "sections",
                &self
                    .sections
                    .iter()
                    .map(|s| s.to_bytes())
                    .collect::<Vec<_>>(),
            );
        }

        d.finish()
    }
}
