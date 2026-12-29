// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Opaque CLR identifiers as distinct types, so they cannot be confused with each other.
use std::fmt;

macro_rules! id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        ///
        /// The value is an opaque address-sized number chosen by the CLR. It is not a
        /// pointer the profiler may dereference, a GC root or a lifetime lease: holding
        /// it does not keep what it identifies alive, and the CLR can reuse the number.
        #[repr(transparent)]
        #[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(usize);

        impl $name {
            /// Wrap a native identifier without validating it.
            pub const fn from_raw(raw: usize) -> Self {
                Self(raw)
            }

            /// Return the native identifier value.
            pub const fn as_raw(self) -> usize {
                self.0
            }

            /// Whether the identifier is zero, which the CLR uses where there is nothing to identify.
            pub const fn is_null(self) -> bool {
                self.0 == 0
            }
        }

        impl From<$name> for usize {
            fn from(id: $name) -> Self {
                id.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({:#x})"), self.0)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{:#x}", self.0)
            }
        }

        impl fmt::LowerHex for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::LowerHex::fmt(&self.0, f)
            }
        }

        impl fmt::UpperHex for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::UpperHex::fmt(&self.0, f)
            }
        }
    };
}

id! {
    /// A CLR `AssemblyID`, identifying a loaded assembly.
    AssemblyId
}
id! {
    /// A CLR `ClassID`, identifying a loaded type.
    ClassId
}
id! {
    /// A CLR `EVENTPIPE_PROVIDER`, identifying an EventPipe provider.
    EventPipeProviderId
}
id! {
    /// A CLR `FunctionID`, identifying a loaded method.
    FunctionId
}
id! {
    /// A CLR `ModuleID`, identifying a loaded module.
    ModuleId
}
id! {
    /// A CLR `ThreadID`, identifying a thread that the runtime knows.
    ThreadId
}
id! {
    /// A CLR `ObjectID`, identifying a managed object only for the duration of the callback that delivered it.
    ///
    /// Objects move during garbage collection, so the value is stale once the callback returns.
    ObjectId
}
id! {
    /// A CLR `ReJITID`, identifying one recompilation of a method.
    RejitId
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_round_trip_and_format_as_hexadecimal() {
        let module = ModuleId::from_raw(0x7ff8_1234);
        assert_eq!(module.as_raw(), 0x7ff8_1234);
        assert_eq!(usize::from(module), 0x7ff8_1234);
        assert_eq!(format!("{module}"), "0x7ff81234");
        assert_eq!(format!("{module:?}"), "ModuleId(0x7ff81234)");
        assert_eq!(format!("{module:x}"), "7ff81234");
        assert_eq!(format!("{module:X}"), "7FF81234");
    }

    #[test]
    fn zero_is_the_null_identifier() {
        assert!(FunctionId::default().is_null());
        assert!(FunctionId::from_raw(0).is_null());
        assert!(!FunctionId::from_raw(1).is_null());
    }
}
