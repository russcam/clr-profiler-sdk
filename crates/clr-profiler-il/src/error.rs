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

use std::fmt;

/// What failed while decoding, representing or editing CIL or associated metadata.
///
/// Later versions may add kinds, so match with a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The method header is truncated, malformed or uses an unsupported format.
    InvalidMethodHeader,
    /// An extra method section, exception clause or exception region is malformed or
    /// unsupported.
    InvalidSectionHeader,
    /// An instruction or operand is truncated or malformed, a branch target is not an
    /// instruction, or an edit was given an instruction that it cannot take or would
    /// leave no instruction.
    InvalidCil,
    /// The byte sequence does not identify an opcode, or the opcode is an internal or
    /// reserved entry of the runtime's table that no method body may contain.
    InvalidCilOpcode,
    /// A signature blob is truncated, malformed or uses an unsupported encoding.
    InvalidSignature,
    /// An encoded size, instruction index or displacement cannot be represented.
    CodeSize,
    /// A probe takes a value from the evaluation stack that it did not push or leaves one
    /// behind, or an edit takes the stack bound past what a method header can state.
    StackDepth,
    /// A label does not name an instruction of the editor, as when its instruction was
    /// removed. A label of another editor is only detected when it names nothing here.
    UnknownLabel,
    /// An edit would come between a prefix and the instruction that it qualifies, or
    /// would replace or remove one of the two.
    SplitPrefix,
    /// An instruction cannot be removed while a branch, a switch or an exception region
    /// refers to it and the reference cannot move to the instruction after it.
    ReferencedLabel,
    /// An edit of a branch was given the label of an instruction that is not a branch,
    /// or an edit of a switch the label of one that is not a switch or the number of a
    /// case that the switch does not have.
    NotBranch,
    /// A name does not name an exception region of the editor, as when the region was
    /// removed.
    UnknownRegion,
    /// The blocks of an exception region do not make a region: one ends before it
    /// starts, the handler shares an instruction with the protected block, or a filter
    /// does not lie before its handler and apart from the protected block.
    InvalidRegion,
    /// The blocks of an exception region do not lie with those of another region as the
    /// runtime requires: two blocks have some instructions in common and not all, a
    /// block holds part of another region, or two regions share a block that they
    /// cannot share.
    OverlappingRegion,
    /// A body cannot be put in a protected block as it is: it has a `jmp` or a `tail.`
    /// call, which leave the method without returning to it, or a `ret` inside an
    /// exception region.
    Unwrappable,
}

impl ErrorKind {
    /// This kind of failure at a byte offset in the input being parsed.
    pub(crate) const fn at(self, offset: usize) -> Error {
        Error {
            kind: self,
            offset: Some(offset),
        }
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidMethodHeader => "truncated, malformed or unsupported method header",
            Self::InvalidSectionHeader => {
                "malformed or unsupported method data section or exception clause"
            }
            Self::InvalidCil => "invalid instruction, operand or edit",
            Self::UnknownLabel => "label of another editor or of a removed instruction",
            Self::SplitPrefix => "edit of a prefix and the instruction it qualifies",
            Self::ReferencedLabel => "removal of an instruction that is referred to",
            Self::NotBranch => "not a branch, not a switch or not a case of the switch",
            Self::UnknownRegion => "name of a removed exception region or of another editor's",
            Self::InvalidRegion => "exception region whose blocks are empty or share instructions",
            Self::OverlappingRegion => {
                "exception region that overlaps another or is nested in it in part"
            }
            Self::Unwrappable => {
                "body with a jmp, a tail call or a return inside an exception region"
            }
            Self::InvalidCilOpcode => "unknown or unsupported opcode",
            Self::InvalidSignature => "truncated, malformed or unsupported signature",
            Self::CodeSize => "size, instruction index or displacement out of range",
            Self::StackDepth => "unbalanced probe or stack bound out of range",
        })
    }
}

/// A failure to decode, represent or edit CIL or associated metadata.
///
/// [`Self::kind`] says what failed. [`Self::offset`] says where, when the failure belongs
/// to a position in the bytes that were being parsed.
///
/// Successful parsing does not imply CLR type safety or verifiability.
///
/// # Examples
/// ```
/// use clr_profiler_il::{ErrorKind, Method};
///
/// // A tiny header for three bytes of code, whose last instruction lacks its operand.
/// let error = Method::parse(&[0x0e, 0x00, 0x00, 0x20]).unwrap_err();
/// assert_eq!(error.kind(), ErrorKind::InvalidCil);
/// assert_eq!(error.offset(), Some(3));
/// assert_eq!(
///     error.to_string(),
///     "invalid instruction, operand or edit at byte offset 3"
/// );
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Error {
    kind: ErrorKind,
    offset: Option<usize>,
}

impl Error {
    /// What failed.
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Where the failure was found, when it belongs to a position in the input.
    ///
    /// The offset counts bytes from the start of the slice passed to the function that
    /// returned the error. For a method body it is the first byte of:
    ///
    /// - the instruction or extra section that could not be decoded;
    /// - the instruction that failed validation, such as a branch whose target is not an
    ///   instruction;
    /// - the exception clause that is malformed, or whose try block, handler or filter does
    ///   not start and end on an instruction;
    /// - the prefix that is separated from the instruction it qualifies, because a branch,
    ///   a switch or an exception region lands between them or the body ends after it.
    ///
    /// For a signature it is where decoding stopped, at or just after the element that
    /// could not be decoded.
    ///
    /// Failures without a position return `None`: a malformed method header, an edit that
    /// names an unknown label, a size that cannot be encoded. So do the functions that
    /// decode one element from the start of a slice, such as
    /// [`Instruction::parse`](crate::Instruction::parse), where the element is the input.
    ///
    /// # Examples
    /// ```
    /// use clr_profiler_il::{ErrorKind, MethodEditor};
    ///
    /// // A tiny header for two bytes of code: volatile., with nothing for it to qualify.
    /// let error = MethodEditor::parse(&[0x0a, 0xfe, 0x13]).unwrap_err();
    /// assert_eq!(error.kind(), ErrorKind::InvalidCil);
    /// assert_eq!(error.offset(), Some(1));
    /// ```
    pub const fn offset(&self) -> Option<usize> {
        self.offset
    }

    /// The same failure at a byte offset in the input being parsed.
    pub(crate) const fn at(self, offset: usize) -> Self {
        self.kind.at(offset)
    }
}

impl From<ErrorKind> for Error {
    /// A failure of this kind without a position.
    fn from(kind: ErrorKind) -> Self {
        Self { kind, offset: None }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.offset {
            Some(offset) => write!(f, "{} at byte offset {offset}", self.kind),
            None => self.kind.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_names_the_failure_and_its_position() {
        assert_eq!(
            Error::from(ErrorKind::CodeSize).to_string(),
            "size, instruction index or displacement out of range"
        );
        assert_eq!(
            ErrorKind::InvalidCilOpcode.at(12).to_string(),
            "unknown or unsupported opcode at byte offset 12"
        );
        for kind in [
            ErrorKind::InvalidMethodHeader,
            ErrorKind::InvalidSectionHeader,
            ErrorKind::InvalidCil,
            ErrorKind::InvalidCilOpcode,
            ErrorKind::InvalidSignature,
            ErrorKind::CodeSize,
        ] {
            let message = kind.to_string();
            assert!(message.starts_with(|c: char| c.is_ascii_lowercase()));
            assert!(!message.ends_with('.'));
        }
    }

    #[test]
    fn a_position_replaces_an_earlier_one_and_keeps_the_kind() {
        let error = Error::from(ErrorKind::InvalidCil);
        assert_eq!(
            (error.kind(), error.offset()),
            (ErrorKind::InvalidCil, None)
        );
        let error = error.at(4).at(9);
        assert_eq!(
            (error.kind(), error.offset()),
            (ErrorKind::InvalidCil, Some(9))
        );
    }
}
