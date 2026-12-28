// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.
//
// Portions derived from the Elastic APM .NET agent (https://github.com/elastic/apm-agent-dotnet).
// Original notice:
//
//   Licensed to Elasticsearch B.V under
//   one or more agreements.
//   Elasticsearch B.V licenses this file to you under the Apache 2.0 License.
//   See the LICENSE file in the project root for more information

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
/// A failure to decode, represent or edit CIL or associated metadata.
///
/// Successful parsing does not imply CLR type safety or verifiability.
pub enum Error {
    /// The method header is truncated, malformed or uses an unsupported format.
    InvalidMethodHeader,
    /// An extra method section or exception region is malformed or unsupported.
    InvalidSectionHeader,
    /// Instruction, operand, signature or editing structure is invalid.
    InvalidCil,
    /// The byte sequence does not identify a supported instruction opcode.
    InvalidCilOpcode,
    /// An encoded size, instruction index or displacement cannot be represented.
    CodeSize,
    /// A stack-size calculation cannot be represented.
    StackSize,
    /// A version value cannot be parsed or represented.
    InvalidVersion,
    /// An assembly reference cannot be parsed or represented.
    InvalidAssemblyReference,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid CIL: {self:?}")
    }
}
impl std::error::Error for Error {}
