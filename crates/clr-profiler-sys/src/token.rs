// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! A metadata token as a distinct type, so it cannot be confused with other integers.
use crate::ffi::mdToken;
use core::fmt;

/// A metadata token: a table identifier in the high byte and a row identifier in the low 24 bits.
///
/// A token is only meaningful in the metadata scope (module) that issued it.
/// Wrapping a value does not check that the row exists, and holding a token does
/// not keep its module loaded. Operations that accept a token either validate it
/// or state the caller's obligations.
///
/// ```
/// use clr_profiler_sys::Token;
/// let method = Token::from_raw(0x0600_0001);
/// assert_eq!((method.table(), method.rid()), (0x06, 1));
/// assert_eq!(method.to_string(), "0x06000001");
/// assert!(Token::NIL.is_nil());
/// ```
#[repr(transparent)]
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Token(mdToken);

impl Token {
    /// The nil token, `mdTokenNil`: table zero and no row.
    pub const NIL: Self = Self(0);

    /// Wrap a native `mdToken` value without validating it.
    pub const fn from_raw(raw: mdToken) -> Self {
        Self(raw)
    }

    /// Return the native `mdToken` value.
    pub const fn as_raw(self) -> mdToken {
        self.0
    }

    /// Return the metadata table identifier in the high byte, for example `0x06` for MethodDef.
    pub const fn table(self) -> u8 {
        (self.0 >> 24) as u8
    }

    /// Return the one-based row identifier (RID) in the low 24 bits.
    pub const fn rid(self) -> u32 {
        self.0 & 0x00ff_ffff
    }

    /// Whether the row identifier is zero, as in `mdTypeDefNil`; such a token identifies no row.
    pub const fn is_nil(self) -> bool {
        self.rid() == 0
    }
}

impl From<Token> for mdToken {
    fn from(token: Token) -> Self {
        token.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Token({:#010x})", self.0)
    }
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#010x}", self.0)
    }
}

impl fmt::LowerHex for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::LowerHex::fmt(&self.0, f)
    }
}

impl fmt::UpperHex for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::UpperHex::fmt(&self.0, f)
    }
}

#[cfg(test)]
mod tests {
    use super::Token;

    #[test]
    fn token_splits_into_table_and_row() {
        let token = Token::from_raw(0x0a00_0123);
        assert_eq!(token.table(), 0x0a);
        assert_eq!(token.rid(), 0x123);
        assert!(!token.is_nil());
        assert_eq!(u32::from(token), 0x0a00_0123);
        assert_eq!(token.as_raw(), 0x0a00_0123);
    }

    #[test]
    fn nil_tokens_have_no_row_in_any_table() {
        assert!(Token::NIL.is_nil());
        assert!(Token::default().is_nil());
        assert!(Token::from_raw(0x0200_0000).is_nil());
        assert_eq!(Token::from_raw(0x0200_0000).table(), 0x02);
    }

    #[test]
    fn formatting_keeps_the_conventional_hexadecimal_form() {
        let token = Token::from_raw(0x0600_00ab);
        assert_eq!(format!("{token}"), "0x060000ab");
        assert_eq!(format!("{token:?}"), "Token(0x060000ab)");
        assert_eq!(format!("{token:x}"), "60000ab");
        assert_eq!(format!("{token:08X}"), "060000AB");
        assert_eq!(format!("{token:#010x}"), "0x060000ab");
    }
}
