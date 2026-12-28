// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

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
/// assert_eq!(describe(Error::InvalidState), "another SDK error");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// IL or a signature could not be parsed, edited or encoded; the original error is retained.
    ///
    /// [`crate::il::Error`] converts into this variant, so `?` propagates IL errors from
    /// a callback that returns [`Result`].
    #[cfg(feature = "il")]
    InvalidIl(crate::il::Error),
    /// A failing native HRESULT, preserved verbatim for diagnosis.
    HResult(i32),
    /// The runtime or SDK does not provide the named capability.
    Unsupported(&'static str),
    /// An input fails the SDK checks described by this message.
    InvalidInput(&'static str),
    /// The operation is unavailable in this callback or lifecycle state, or native output is inconsistent.
    InvalidState,
}
/// The result of an SDK operation or user callback, defaulting to an empty success value.
pub type Result<T = ()> = std::result::Result<T, Error>;
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            #[cfg(feature = "il")]
            Self::InvalidIl(error) => write!(f, "invalid IL: {error}"),
            Self::HResult(hr) => write!(f, "CLR error 0x{:08x}", *hr as u32),
            Self::Unsupported(capability) => write!(f, "unsupported CLR capability: {capability}"),
            Self::InvalidInput(reason) => write!(f, "invalid input: {reason}"),
            Self::InvalidState => f.write_str("operation is not valid in this runtime state"),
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
pub(crate) fn check(hr: i32) -> Result {
    if hr < 0 {
        Err(Error::HResult(hr))
    } else {
        Ok(())
    }
}
impl Error {
    pub(crate) fn hresult(self) -> i32 {
        match self {
            Self::HResult(hr) if hr < 0 => hr,
            _ => 0x80004005u32 as i32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn positive_hresult_is_success() {
        assert!(check(1).is_ok());
        assert_eq!(check(-1), Err(Error::HResult(-1)));
    }
    #[test]
    #[cfg(feature = "il")]
    fn decoding_error_keeps_its_source_and_returns_failure_to_clr() {
        use std::error::Error as _;
        let error = Error::InvalidIl(crate::il::Error::InvalidCilOpcode);
        assert_eq!(
            error.source().unwrap().downcast_ref::<crate::il::Error>(),
            Some(&crate::il::Error::InvalidCilOpcode)
        );
        assert!(error.hresult() < 0);
    }
    #[test]
    #[cfg(feature = "il")]
    fn il_errors_propagate_with_the_question_mark_operator() {
        fn parse(body: &[u8]) -> Result<crate::il::Method> {
            Ok(crate::il::Method::new(body)?)
        }
        assert_eq!(
            parse(&[]).unwrap_err(),
            Error::InvalidIl(crate::il::Error::InvalidMethodHeader)
        );
        assert_eq!(
            Error::from(crate::il::Error::CodeSize).to_string(),
            format!("invalid IL: {}", crate::il::Error::CodeSize)
        );
    }
}
