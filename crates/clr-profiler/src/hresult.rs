// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! The native status code reported by the CLR.

use crate::{Error, Result, sys};
use std::fmt;

/// A native `HRESULT` status code.
///
/// A negative value is a failure and every other value is a success, so `S_FALSE` and
/// the other positive codes are not errors. The value is kept verbatim: codes this SDK
/// has no constant for remain representable, and [`HResult::as_raw`] returns them.
///
/// ```
/// use clr_profiler::{Error, HResult};
///
/// assert!(HResult::S_FALSE.is_ok());
/// assert!(HResult::E_FAIL.is_err());
/// assert_eq!(HResult::S_OK.ok(), Ok(()));
/// assert_eq!(HResult::E_FAIL.ok(), Err(Error::HResult(HResult::E_FAIL)));
/// assert_eq!(HResult::E_FAIL.to_string(), "0x80004005");
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct HResult(sys::HRESULT);

impl HResult {
    /// The operation succeeded.
    pub const S_OK: Self = Self(0);
    /// The operation succeeded with a negative or empty answer.
    pub const S_FALSE: Self = Self(1);
    /// An unspecified failure.
    pub const E_FAIL: Self = Self(sys::E_FAIL);

    /// Wrap a native status code without interpreting it.
    #[must_use]
    pub const fn from_raw(value: sys::HRESULT) -> Self {
        Self(value)
    }

    /// The native status code.
    #[must_use]
    pub const fn as_raw(self) -> sys::HRESULT {
        self.0
    }

    /// Whether the code reports success, like the native `SUCCEEDED` macro.
    #[must_use]
    pub const fn is_ok(self) -> bool {
        self.0 >= 0
    }

    /// Whether the code reports failure, like the native `FAILED` macro.
    #[must_use]
    pub const fn is_err(self) -> bool {
        self.0 < 0
    }

    /// Convert a failure into [`Error::HResult`], for use with `?`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HResult`] holding this code when it reports failure.
    pub const fn ok(self) -> Result {
        if self.is_err() {
            Err(Error::HResult(self))
        } else {
            Ok(())
        }
    }
}

impl From<HResult> for sys::HRESULT {
    fn from(value: HResult) -> Self {
        value.0
    }
}

impl fmt::Debug for HResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HResult({self})")
    }
}

/// Formats the code in its conventional form, eight hexadecimal digits such as `0x80004005`.
impl fmt::Display for HResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#010x}", self.0)
    }
}

impl fmt::LowerHex for HResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::LowerHex::fmt(&self.0, f)
    }
}

impl fmt::UpperHex for HResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::UpperHex::fmt(&self.0, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_negative_codes_are_failures() {
        for code in [0, 1, 2, i32::MAX] {
            let status = HResult::from_raw(code);
            assert!(status.is_ok() && !status.is_err(), "{status:?}");
            assert_eq!(status.ok(), Ok(()));
        }
        for code in [-1, sys::E_FAIL, sys::E_OUTOFMEMORY, i32::MIN] {
            let status = HResult::from_raw(code);
            assert!(status.is_err() && !status.is_ok(), "{status:?}");
            assert_eq!(status.ok(), Err(Error::HResult(status)));
        }
    }

    #[test]
    fn the_native_value_round_trips_and_formats_as_hexadecimal() {
        let status = HResult::from_raw(sys::E_OUTOFMEMORY);
        assert_eq!(status.as_raw(), sys::E_OUTOFMEMORY);
        assert_eq!(sys::HRESULT::from(status), sys::E_OUTOFMEMORY);
        assert_eq!(status.to_string(), "0x8007000e");
        assert_eq!(format!("{status:?}"), "HResult(0x8007000e)");
        assert_eq!(
            format!("{status:x} {status:X} {status:#x}"),
            "8007000e 8007000E 0x8007000e"
        );
        assert_eq!(HResult::S_OK.to_string(), "0x00000000");
        assert_eq!(HResult::S_FALSE.as_raw(), 1);
        assert_eq!(HResult::E_FAIL.as_raw(), sys::E_FAIL);
    }
}
