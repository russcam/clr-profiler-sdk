// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Named native values reported by the CLR.
//!
//! The CLR can report values that this SDK version has no name for, so these are open
//! types with associated constants rather than Rust enums: an unnamed value stays
//! representable, compares and hashes like any other, and gains a constant in a later
//! version without changing meaning. Match with the constants and a wildcard arm.

use crate::sys;
use std::fmt;

macro_rules! native_value {
    (
        $(#[$meta:meta])*
        $name:ident: $native:ident {
            $($(#[$constant_meta:meta])* $constant:ident = $native_constant:ident,)+
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        pub struct $name(u32);

        impl $name {
            $(
                $(#[$constant_meta])*
                pub const $constant: Self = Self(sys::$native::$native_constant.0);
            )+

            /// Wrap a native value, including one this SDK version has no constant for.
            #[must_use]
            pub const fn from_raw(value: u32) -> Self {
                Self(value)
            }

            /// The native value.
            #[must_use]
            pub const fn as_raw(self) -> u32 {
                self.0
            }
        }

        impl From<sys::$native> for $name {
            fn from(value: sys::$native) -> Self {
                Self(value.0)
            }
        }

        impl From<$name> for sys::$native {
            fn from(value: $name) -> Self {
                Self(value.0)
            }
        }

        /// Formats a named value as its constant, like an enum variant, and any other
        /// value as the type name and the number.
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match *self {
                    $(Self::$constant => f.write_str(stringify!($constant)),)+
                    Self(value) => write!(f, concat!(stringify!($name), "({})"), value),
                }
            }
        }
    };
}

native_value! {
    /// The kind of runtime hosting the profiler, from `COR_PRF_RUNTIME_TYPE`.
    ///
    /// ```
    /// use clr_profiler::RuntimeKind;
    ///
    /// fn describe(kind: RuntimeKind) -> &'static str {
    ///     match kind {
    ///         RuntimeKind::CORE_CLR => "CoreCLR",
    ///         RuntimeKind::DESKTOP_CLR => "the .NET Framework CLR",
    ///         _ => "a runtime this SDK version has no name for",
    ///     }
    /// }
    /// assert_eq!(describe(RuntimeKind::CORE_CLR), "CoreCLR");
    /// assert_eq!(format!("{:?}", RuntimeKind::from_raw(7)), "RuntimeKind(7)");
    /// ```
    RuntimeKind: COR_PRF_RUNTIME_TYPE {
        /// The .NET Framework runtime.
        DESKTOP_CLR = COR_PRF_DESKTOP_CLR,
        /// CoreCLR, the runtime of .NET Core and .NET 5 and later.
        CORE_CLR = COR_PRF_CORE_CLR,
    }
}

impl Default for RuntimeKind {
    /// An unspecified kind: the zero native value, which the CLR does not report.
    fn default() -> Self {
        Self(0)
    }
}

native_value! {
    /// Why a garbage collection started, from `COR_PRF_GC_REASON`.
    GcReason: COR_PRF_GC_REASON {
        /// The collection was requested by code, for example through `GC.Collect`.
        INDUCED = COR_PRF_GC_INDUCED,
        /// The collection started for any other reason, such as allocation pressure.
        OTHER = COR_PRF_GC_OTHER,
    }
}

native_value! {
    /// A garbage collector generation or heap, from `COR_PRF_GC_GENERATION`.
    ///
    /// The native value is also the generation's index in the flags that the CLR reports
    /// at the start of a collection; see [`CollectedGenerations`](crate::CollectedGenerations).
    GcGeneration: COR_PRF_GC_GENERATION {
        /// Generation 0, the youngest objects.
        GEN_0 = COR_PRF_GC_GEN_0,
        /// Generation 1.
        GEN_1 = COR_PRF_GC_GEN_1,
        /// Generation 2, the oldest objects.
        GEN_2 = COR_PRF_GC_GEN_2,
        /// The large object heap.
        LARGE_OBJECT_HEAP = COR_PRF_GC_LARGE_OBJECT_HEAP,
        /// The pinned object heap.
        PINNED_OBJECT_HEAP = COR_PRF_GC_PINNED_OBJECT_HEAP,
    }
}

native_value! {
    /// How severe or detailed an EventPipe event is, from `COR_PRF_EVENTPIPE_LEVEL`.
    ///
    /// The levels run from the most severe to the most detailed. A session asks for a
    /// level and is given the events at that level and at the more severe ones.
    EventLevel: COR_PRF_EVENTPIPE_LEVEL {
        /// An event that is written whatever level a session asks for.
        LOG_ALWAYS = COR_PRF_EVENTPIPE_LOGALWAYS,
        /// A failure that the process does not recover from.
        CRITICAL = COR_PRF_EVENTPIPE_CRITICAL,
        /// A failure.
        ERROR = COR_PRF_EVENTPIPE_ERROR,
        /// Something that may be, or may become, a failure.
        WARNING = COR_PRF_EVENTPIPE_WARNING,
        /// Something that happened, of interest in ordinary use.
        INFORMATIONAL = COR_PRF_EVENTPIPE_INFORMATIONAL,
        /// Detail, of interest when looking closely.
        VERBOSE = COR_PRF_EVENTPIPE_VERBOSE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_carry_their_native_values() {
        assert_eq!(RuntimeKind::DESKTOP_CLR.as_raw(), 1);
        assert_eq!(RuntimeKind::CORE_CLR.as_raw(), 2);
        assert_eq!(GcReason::OTHER.as_raw(), 0);
        assert_eq!(GcReason::INDUCED.as_raw(), 1);
        assert_eq!(
            [
                GcGeneration::GEN_0,
                GcGeneration::GEN_1,
                GcGeneration::GEN_2,
                GcGeneration::LARGE_OBJECT_HEAP,
                GcGeneration::PINNED_OBJECT_HEAP,
            ]
            .map(GcGeneration::as_raw),
            [0, 1, 2, 3, 4]
        );
        assert_eq!(
            [
                EventLevel::LOG_ALWAYS,
                EventLevel::CRITICAL,
                EventLevel::ERROR,
                EventLevel::WARNING,
                EventLevel::INFORMATIONAL,
                EventLevel::VERBOSE,
            ]
            .map(EventLevel::as_raw),
            [0, 1, 2, 3, 4, 5]
        );
    }

    #[test]
    fn unnamed_values_stay_representable_and_distinct() {
        let unnamed = GcReason::from_raw(7);
        assert_eq!(unnamed.as_raw(), 7);
        assert_ne!(unnamed, GcReason::INDUCED);
        assert_eq!(unnamed, GcReason::from_raw(7));
        assert_eq!(format!("{unnamed:?}"), "GcReason(7)");
        assert_eq!(format!("{:?}", GcReason::INDUCED), "INDUCED");
        assert_eq!(
            format!("{:?}", GcGeneration::LARGE_OBJECT_HEAP),
            "LARGE_OBJECT_HEAP"
        );
        assert_eq!(format!("{:?}", RuntimeKind::CORE_CLR), "CORE_CLR");
    }

    #[test]
    fn values_convert_to_and_from_the_native_types() {
        let native = sys::COR_PRF_GC_REASON::COR_PRF_GC_INDUCED;
        assert_eq!(GcReason::from(native), GcReason::INDUCED);
        assert_eq!(sys::COR_PRF_GC_REASON::from(GcReason::INDUCED), native);
        assert_eq!(
            RuntimeKind::from(sys::COR_PRF_RUNTIME_TYPE(9)),
            RuntimeKind::from_raw(9)
        );
        assert_eq!(
            sys::COR_PRF_GC_GENERATION::from(GcGeneration::GEN_2),
            sys::COR_PRF_GC_GENERATION::COR_PRF_GC_GEN_2
        );
    }

    #[test]
    fn constants_work_as_match_patterns() {
        let name = |generation| match generation {
            GcGeneration::GEN_0 => "gen0",
            GcGeneration::LARGE_OBJECT_HEAP => "loh",
            _ => "other",
        };
        assert_eq!(name(GcGeneration::GEN_0), "gen0");
        assert_eq!(name(GcGeneration::LARGE_OBJECT_HEAP), "loh");
        assert_eq!(name(GcGeneration::from_raw(40)), "other");
    }
}
