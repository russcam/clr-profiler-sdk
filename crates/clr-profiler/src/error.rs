// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

use crate::{HResult, sys};
use std::fmt;

/// An SDK error. Native status codes are retained without assuming S_OK is the only success.
///
/// Later versions may add variants, and [`Error::InvalidIl`] exists only with the `il`
/// feature, so match with a wildcard arm:
///
/// ```
/// use clr_profiler::Error;
/// fn describe(error: Error) -> &'static str {
///     match error {
///         Error::HResult(_) => "the CLR reported a failure",
///         Error::Unsupported(_) => "the runtime lacks a capability",
///         _ => "another SDK error",
///     }
/// }
/// assert_eq!(describe(Error::Shutdown), "another SDK error");
/// ```
///
/// Three variants say why an operation could not run rather than what the CLR returned:
/// [`Error::Shutdown`] once shutdown has begun, [`Error::InvalidState`] when the current
/// callback does not allow the operation, and [`Error::InvalidNativeData`] when the CLR
/// reported success with data that breaks its own contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Error {
    /// IL or a signature could not be parsed, edited or encoded; the original error is retained.
    ///
    /// [`crate::il::Error`] converts into this variant, so `?` propagates IL errors from
    /// a callback that returns [`Result`].
    #[cfg(feature = "il")]
    InvalidIl(crate::il::Error),
    /// A failing native status code, preserved verbatim for diagnosis.
    HResult(HResult),
    /// The runtime or SDK does not provide the named capability.
    Unsupported(&'static str),
    /// An input fails the SDK checks described by this message.
    InvalidInput(&'static str),
    /// Shutdown has begun, or the runtime has accepted a request to detach the profiler,
    /// so the runtime and its metadata can no longer be used.
    ///
    /// Every runtime and metadata operation returns this once the CLR starts shutting the
    /// profiler down or detaching it, including operations in callbacks that were already
    /// running and on worker threads. It is the signal to stop work, not a fault to report.
    Shutdown,
    /// The operation is not valid in the current callback or lifecycle state, for the
    /// reason given by this message.
    ///
    /// Examples are reading metadata in a JIT callback that must not block, or for a
    /// module that failed to load. A profiler can also return it for its own state checks.
    InvalidState(&'static str),
    /// The CLR reported success, but the data it supplied breaks the native contract
    /// described by this message.
    ///
    /// Examples are a null pointer with a nonzero length, a count larger than the buffer
    /// that was offered, or a token from the wrong metadata table. The SDK refuses to use
    /// such data instead of guessing.
    InvalidNativeData(&'static str),
}
/// The result of an SDK operation or user callback, defaulting to an empty success value.
pub type Result<T = ()> = std::result::Result<T, Error>;
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            #[cfg(feature = "il")]
            Self::InvalidIl(error) => write!(f, "invalid IL: {error}"),
            Self::HResult(hr) => write!(f, "CLR error {hr}"),
            Self::Unsupported(capability) => write!(f, "unsupported CLR capability: {capability}"),
            Self::InvalidInput(reason) => write!(f, "invalid input: {reason}"),
            Self::Shutdown => f.write_str("the profiler is shutting down"),
            Self::InvalidState(reason) => write!(f, "invalid state: {reason}"),
            Self::InvalidNativeData(reason) => write!(f, "invalid native data: {reason}"),
        }
    }
}
impl std::error::Error for Error {
    #[cfg(feature = "il")]
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidIl(error) => Some(error),
            _ => None,
        }
    }
}
#[cfg(feature = "il")]
impl From<crate::il::Error> for Error {
    fn from(error: crate::il::Error) -> Self {
        Self::InvalidIl(error)
    }
}
pub(crate) fn check(hr: sys::HRESULT) -> Result {
    HResult::from_raw(hr).ok()
}
impl Error {
    /// Wrap a failing native status code.
    pub(crate) const fn native(hr: sys::HRESULT) -> Self {
        Self::HResult(HResult::from_raw(hr))
    }
    /// The failing status code to return to the CLR for this error.
    pub(crate) fn hresult(self) -> sys::HRESULT {
        match self {
            Self::HResult(hr) if hr.is_err() => hr.as_raw(),
            _ => sys::E_FAIL,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn positive_hresult_is_success() {
        assert!(check(1).is_ok());
        assert_eq!(check(-1), Err(Error::native(-1)));
    }
    #[test]
    fn only_failing_codes_are_returned_to_the_clr_verbatim() {
        assert_eq!(
            Error::native(sys::E_OUTOFMEMORY).hresult(),
            sys::E_OUTOFMEMORY
        );
        // A success code inside an error must still fail the callback.
        assert_eq!(Error::HResult(HResult::S_FALSE).hresult(), sys::E_FAIL);
        assert_eq!(Error::Shutdown.hresult(), sys::E_FAIL);
        assert_eq!(Error::InvalidState("reason").hresult(), sys::E_FAIL);
        assert_eq!(Error::InvalidNativeData("reason").hresult(), sys::E_FAIL);
        assert_eq!(
            Error::native(sys::E_OUTOFMEMORY).to_string(),
            "CLR error 0x8007000e"
        );
    }
    #[test]
    fn state_errors_say_which_state_was_wrong() {
        assert_eq!(Error::Shutdown.to_string(), "the profiler is shutting down");
        assert_eq!(
            Error::InvalidState("the module failed to load").to_string(),
            "invalid state: the module failed to load"
        );
        assert_eq!(
            Error::InvalidNativeData("metadata blob pointer is null").to_string(),
            "invalid native data: metadata blob pointer is null"
        );
        assert_ne!(
            Error::Shutdown,
            Error::InvalidState("the profiler is shutting down")
        );
    }
    #[test]
    #[cfg(feature = "il")]
    fn decoding_error_keeps_its_source_and_returns_failure_to_clr() {
        use std::error::Error as _;
        let invalid = crate::il::Error::from(crate::il::ErrorKind::InvalidCilOpcode);
        let error = Error::InvalidIl(invalid);
        assert_eq!(
            error.source().unwrap().downcast_ref::<crate::il::Error>(),
            Some(&invalid)
        );
        assert!(error.hresult() < 0);
    }
    #[test]
    #[cfg(feature = "il")]
    fn il_errors_propagate_with_the_question_mark_operator() {
        fn parse(body: &[u8]) -> Result<crate::il::Method> {
            Ok(crate::il::Method::parse(body)?)
        }
        assert_eq!(
            parse(&[]).unwrap_err(),
            Error::InvalidIl(crate::il::ErrorKind::InvalidMethodHeader.into())
        );
        // The message keeps the position the IL error carries.
        assert_eq!(
            parse(&[6, 0x20]).unwrap_err().to_string(),
            "invalid IL: invalid instruction, operand or edit at byte offset 1"
        );
    }
}
