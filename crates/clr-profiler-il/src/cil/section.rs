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
    cil::{check_flag, il_u8, il_u16, il_u32},
    error::{Error, ErrorKind},
};

use bitflags::bitflags;

bitflags! {
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// Bits describing a method data section's kind, encoding and continuation.
    pub struct SectionHeaderFlags: u8 {
        /// Native CIL header/exception encoding constant `CorILMethod_Sect_EHTable`.
        const CorILMethod_Sect_EHTable = 0x1;
        /// Native CIL header/exception encoding constant `CorILMethod_Sect_OptILTable`.
        const CorILMethod_Sect_OptILTable = 0x2;
        /// Native CIL header/exception encoding constant `CorILMethod_Sect_FatFormat`.
        const CorILMethod_Sect_FatFormat = 0x40;
        /// Native CIL header/exception encoding constant `CorILMethod_Sect_MoreSects`.
        const CorILMethod_Sect_MoreSects = 0x80;
    }
}
bitflags! {
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// Exception clause kind bits; typed catch is represented by zero.
    pub struct CorExceptionFlag: u8 {
        /// Native CIL header/exception encoding constant `COR_ILEXCEPTION_CLAUSE_NONE`.
        const COR_ILEXCEPTION_CLAUSE_NONE = 0x0;
        /// Native CIL header/exception encoding constant `COR_ILEXCEPTION_CLAUSE_FILTER`.
        const COR_ILEXCEPTION_CLAUSE_FILTER = 0x1;
        /// Native CIL header/exception encoding constant `COR_ILEXCEPTION_CLAUSE_FINALLY`.
        const COR_ILEXCEPTION_CLAUSE_FINALLY = 0x2;
        /// Native CIL header/exception encoding constant `COR_ILEXCEPTION_CLAUSE_FAULT`.
        const COR_ILEXCEPTION_CLAUSE_FAULT = 0x4;
        /// Native CIL header/exception encoding constant `COR_ILEXCEPTION_CLAUSE_DUPLICATED`.
        const COR_ILEXCEPTION_CLAUSE_DUPLICATED = 0x8;
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
/// Four-byte section header with a 24-bit encoded data size.
pub struct FatSectionHeader {
    /// Whether this section contains exception handling clauses.
    pub is_eh_table: bool,
    /// Whether another aligned data section follows this one.
    pub more_sects: bool,
    /// Note that this really should be u24, but no such type exists.
    /// Must take care when converting back to CIL bytes.
    pub data_size: u32,
}

impl FatSectionHeader {
    /// Encoded section header length in bytes.
    pub const LENGTH: usize = 4;
    /// Encode stored fields as little-endian section data without validating exception-region semantics.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(4);
        let mut flags = SectionHeaderFlags::CorILMethod_Sect_FatFormat.bits();
        if self.is_eh_table {
            flags |= SectionHeaderFlags::CorILMethod_Sect_EHTable.bits();
        }
        if self.more_sects {
            flags |= SectionHeaderFlags::CorILMethod_Sect_MoreSects.bits();
        }
        bytes.push(flags);
        bytes.extend_from_slice(&self.data_size.to_le_bytes()[0..3]);
        bytes
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
/// An exception clause with 32-bit code offsets and lengths, encoded in 24 bytes.
pub struct FatSectionClause {
    /// Clause kind: typed catch, filter, finally or fault.
    pub flag: CorExceptionFlag,
    /// Start of the protected region, in bytes from the method's instruction stream.
    pub try_offset: u32,
    /// Protected-region length in bytes; its end is exclusive.
    pub try_length: u32,
    /// Handler start, in bytes from the method's instruction stream.
    pub handler_offset: u32,
    /// Handler length in bytes; its end is exclusive.
    pub handler_length: u32,
    /// Catch type token, filter start byte offset, or unused value for finally/fault clauses.
    pub class_token_or_filter_offset: u32,
}
impl FatSectionClause {
    pub(crate) const LENGTH: usize = 24;
    /// Decode section data at the start of `il`, rejecting truncation and unsupported flags.
    /// Offsets are retained as numbers; this does not check their instruction boundaries.
    pub fn parse(il: &[u8]) -> Result<Self, Error> {
        if il.len() < Self::LENGTH {
            return Err(ErrorKind::InvalidSectionHeader.into());
        }
        let flag = CorExceptionFlag::from_bits(
            u8::try_from(il_u32(il, 0)?).map_err(|_| ErrorKind::InvalidSectionHeader)?,
        )
        .ok_or(ErrorKind::InvalidSectionHeader)?;
        let try_offset = il_u32(il, 4)?;
        let try_length = il_u32(il, 8)?;
        let handler_offset = il_u32(il, 12)?;
        let handler_length = il_u32(il, 16)?;
        let class_token_or_filter_offset = il_u32(il, 20)?;
        Ok(FatSectionClause {
            flag,
            try_offset,
            try_length,
            handler_offset,
            handler_length,
            class_token_or_filter_offset,
        })
    }

    /// Encode stored fields as little-endian section data without validating exception-region semantics.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(Self::LENGTH);
        let flags = self.flag.bits() as u32;
        bytes.extend_from_slice(&flags.to_le_bytes());
        bytes.extend_from_slice(&self.try_offset.to_le_bytes());
        bytes.extend_from_slice(&self.try_length.to_le_bytes());
        bytes.extend_from_slice(&self.handler_offset.to_le_bytes());
        bytes.extend_from_slice(&self.handler_length.to_le_bytes());
        bytes.extend_from_slice(&self.class_token_or_filter_offset.to_le_bytes());
        bytes
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
/// Four-byte section header with an 8-bit data size and two padding bytes.
pub struct SmallSectionHeader {
    /// Whether this section contains exception handling clauses.
    pub is_eh_table: bool,
    /// Whether another aligned data section follows this one.
    pub more_sects: bool,
    /// Total encoded section size, including its four-byte header.
    pub data_size: u8,
}

impl SmallSectionHeader {
    /// Encode stored fields as little-endian section data without validating exception-region semantics.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(4);
        let mut flags = 0u8;
        if self.is_eh_table {
            flags |= SectionHeaderFlags::CorILMethod_Sect_EHTable.bits();
        }
        if self.more_sects {
            flags |= SectionHeaderFlags::CorILMethod_Sect_MoreSects.bits();
        }
        bytes.push(flags);
        bytes.push(self.data_size);
        bytes.push(0u8); // Padding for DWORD alignment
        bytes.push(0u8); // Padding for DWORD alignment
        bytes
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
/// An exception clause with 16-bit offsets and 8-bit lengths, encoded in 12 bytes.
pub struct SmallSectionClause {
    /// Clause kind: typed catch, filter, finally or fault.
    pub flag: CorExceptionFlag,
    /// Start of the protected region, in bytes from the method's instruction stream.
    pub try_offset: u16,
    /// Protected-region length in bytes; its end is exclusive.
    pub try_length: u8,
    /// Handler start, in bytes from the method's instruction stream.
    pub handler_offset: u16,
    /// Handler length in bytes; its end is exclusive.
    pub handler_length: u8,
    /// Catch type token, filter start byte offset, or unused value for finally/fault clauses.
    pub class_token_or_filter_offset: u32,
}
impl SmallSectionClause {
    pub(crate) const LENGTH: usize = 12;
    /// Decode section data at the start of `il`, rejecting truncation and unsupported flags.
    /// Offsets are retained as numbers; this does not check their instruction boundaries.
    pub fn parse(il: &[u8]) -> Result<Self, Error> {
        if il.len() < Self::LENGTH {
            return Err(ErrorKind::InvalidSectionHeader.into());
        }
        let flag = CorExceptionFlag::from_bits(
            u8::try_from(il_u16(il, 0)?).map_err(|_| ErrorKind::InvalidSectionHeader)?,
        )
        .ok_or(ErrorKind::InvalidSectionHeader)?;
        let try_offset = il_u16(il, 2)?;
        let try_length = il_u8(il, 4)?;
        let handler_offset = il_u16(il, 5)?;
        let handler_length = il_u8(il, 7)?;
        let class_token_or_filter_offset = il_u32(il, 8)?;
        Ok(SmallSectionClause {
            flag,
            try_offset,
            try_length,
            handler_offset,
            handler_length,
            class_token_or_filter_offset,
        })
    }

    /// Encode stored fields as little-endian section data without validating exception-region semantics.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(Self::LENGTH);
        let flags = self.flag.bits() as u16;
        bytes.extend_from_slice(&flags.to_le_bytes());
        bytes.extend_from_slice(&self.try_offset.to_le_bytes());
        bytes.push(self.try_length);
        bytes.extend_from_slice(&self.handler_offset.to_le_bytes());
        bytes.push(self.handler_length);
        bytes.extend_from_slice(&self.class_token_or_filter_offset.to_le_bytes());
        bytes
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
/// An exception handling data section in fat or small encoding.
pub enum Section {
    /// Fat section header and its 24-byte exception clauses.
    FatSection(FatSectionHeader, Vec<FatSectionClause>),
    /// Small section header and its 12-byte exception clauses.
    SmallSection(SmallSectionHeader, Vec<SmallSectionClause>),
}
impl Section {
    /// Decode section data at the start of `il`, rejecting truncation and unsupported flags.
    /// Offsets are retained as numbers; this does not check their instruction boundaries.
    pub fn parse(il: &[u8]) -> Result<Self, Error> {
        let header_flags = *il.first().ok_or(ErrorKind::InvalidSectionHeader)?;
        if il.len() < 4 || header_flags & 0x3f != 1 {
            return Err(ErrorKind::InvalidSectionHeader.into());
        }
        let is_eh_table = Self::is_eh_table(header_flags);
        let more_sects = Self::more_sects(header_flags);
        if Self::is_small(header_flags) {
            let data_size = il_u8(il, 1)?;
            let small_header = SmallSectionHeader {
                is_eh_table,
                more_sects,
                data_size,
            };
            let clause_bytes = il
                .get(4..(data_size as usize))
                .ok_or(ErrorKind::InvalidSectionHeader)?;
            let clauses = Self::get_small_clauses(clause_bytes)?;
            Ok(Section::SmallSection(small_header, clauses))
        } else if Self::is_fat(header_flags) {
            let byte_1 = il_u8(il, 1)?;
            let byte_2 = il_u8(il, 2)?;
            let byte_3 = il_u8(il, 3)?;
            let data_size = u32::from_le_bytes([byte_1, byte_2, byte_3, 0]);
            let fat_header = FatSectionHeader {
                is_eh_table,
                more_sects,
                data_size,
            };
            let clause_bytes = il
                .get(4..(data_size as usize))
                .ok_or(ErrorKind::InvalidSectionHeader)?;
            let clauses = Self::get_fat_clauses(clause_bytes)?;
            Ok(Section::FatSection(fat_header, clauses))
        } else {
            Err(ErrorKind::InvalidSectionHeader.into())
        }
    }

    /// Encode stored fields as little-endian section data without validating exception-region semantics.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        match &self {
            Section::FatSection(header, clauses) => {
                bytes.append(&mut header.to_bytes());
                for clause in clauses.iter() {
                    bytes.append(&mut clause.to_bytes());
                }
            }
            Section::SmallSection(header, clauses) => {
                bytes.append(&mut header.to_bytes());
                for clause in clauses.iter() {
                    bytes.append(&mut clause.to_bytes());
                }
            }
        }
        bytes
    }
    /// Return the total section size stored in its header, including the header itself.
    pub fn data_size(&self) -> usize {
        match self {
            Self::FatSection(header, _) => header.data_size as usize,
            Self::SmallSection(header, _) => header.data_size as usize,
        }
    }
    fn is_small(section_header_flags: u8) -> bool {
        !Self::is_fat(section_header_flags)
    }
    fn is_fat(section_header_flags: u8) -> bool {
        check_flag(
            section_header_flags,
            SectionHeaderFlags::CorILMethod_Sect_FatFormat.bits(),
        )
    }
    fn is_eh_table(section_header_flags: u8) -> bool {
        check_flag(
            section_header_flags,
            SectionHeaderFlags::CorILMethod_Sect_EHTable.bits(),
        )
    }
    fn more_sects(section_header_flags: u8) -> bool {
        check_flag(
            section_header_flags,
            SectionHeaderFlags::CorILMethod_Sect_MoreSects.bits(),
        )
    }
    fn get_fat_clauses(il: &[u8]) -> Result<Vec<FatSectionClause>, Error> {
        if !il.len().is_multiple_of(24) {
            return Err(ErrorKind::InvalidSectionHeader.into());
        }
        let mut index = 0;
        let mut clauses = Vec::new();
        while index < il.len() {
            let il = &il[index..];
            let clause = FatSectionClause::parse(il)?;
            index += FatSectionClause::LENGTH;
            clauses.push(clause);
        }
        Ok(clauses)
    }
    fn get_small_clauses(il: &[u8]) -> Result<Vec<SmallSectionClause>, Error> {
        if !il.len().is_multiple_of(12) {
            return Err(ErrorKind::InvalidSectionHeader.into());
        }
        let mut index = 0;
        let mut clauses = Vec::new();
        while index < il.len() {
            let il = &il[index..];
            let clause = SmallSectionClause::parse(il)?;
            index += SmallSectionClause::LENGTH;
            clauses.push(clause);
        }
        Ok(clauses)
    }
}
