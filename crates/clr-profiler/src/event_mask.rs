// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! The profiling event selection passed to `ProfilerContext::set_event_mask`.

use crate::sys::{COR_PRF_HIGH_MONITOR, COR_PRF_MONITOR};

/// Position of the `COR_PRF_HIGH_MONITOR` word within [`EventMask::bits`].
const HIGH_SHIFT: u32 = 32;

const fn low(flag: COR_PRF_MONITOR) -> u64 {
    // Lossless widening; `u64::from` is not callable in a constant.
    flag.bits() as u64
}
const fn high(flag: COR_PRF_HIGH_MONITOR) -> u64 {
    // Lossless widening; `u64::from` is not callable in a constant.
    (flag.bits() as u64) << HIGH_SHIFT
}

bitflags::bitflags! {
    /// Profiling events and runtime capabilities to request from the CLR.
    ///
    /// Enabling events can itself introduce runtime overhead, so select only what the
    /// profiler uses. The CLR validates the combination: a flag having a constant here
    /// does not mean a particular runtime supports it.
    ///
    /// Each constant is the native flag of the same name without its `COR_PRF_`,
    /// `COR_PRF_MONITOR_`, `COR_PRF_HIGH_` or `COR_PRF_HIGH_MONITOR_` prefix. Native flags
    /// that `corprof.idl` marks as deprecated, and the native composite masks, have no
    /// constant; convert those, or any other native bit, from [`COR_PRF_MONITOR`] or
    /// [`COR_PRF_HIGH_MONITOR`]. Bits without a constant are retained and passed to the
    /// CLR unchanged.
    ///
    /// This is a [`bitflags`] type, so the usual set operations and operators apply:
    ///
    /// ```
    /// use clr_profiler::EventMask;
    ///
    /// let mut mask = EventMask::JIT_COMPILATION | EventMask::MODULE_LOADS;
    /// mask |= EventMask::DISABLE_INLINING;
    /// assert!(mask.contains(EventMask::JIT_COMPILATION));
    /// assert!(!mask.intersects(EventMask::GC | EventMask::THREADS));
    ///
    /// mask.remove(EventMask::MODULE_LOADS);
    /// assert_eq!(mask, EventMask::JIT_COMPILATION | EventMask::DISABLE_INLINING);
    /// assert!(EventMask::empty().is_empty());
    /// ```
    ///
    /// [`EventMask::bits`] packs the `COR_PRF_HIGH_MONITOR` word into the upper 32 bits;
    /// use [`EventMask::low`] and [`EventMask::high`] for the native words.
    /// [`EventMask::all`] is every constant below, not a configuration to request.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct EventMask: u64 {
        /// Receive `FunctionUnloadStarted` notifications.
        const FUNCTION_UNLOADS = low(COR_PRF_MONITOR::COR_PRF_MONITOR_FUNCTION_UNLOADS);
        /// Receive class load and unload notifications.
        const CLASS_LOADS = low(COR_PRF_MONITOR::COR_PRF_MONITOR_CLASS_LOADS);
        /// Receive module load, unload and `ModuleAttachedToAssembly` notifications.
        const MODULE_LOADS = low(COR_PRF_MONITOR::COR_PRF_MONITOR_MODULE_LOADS);
        /// Receive assembly load and unload notifications.
        const ASSEMBLY_LOADS = low(COR_PRF_MONITOR::COR_PRF_MONITOR_ASSEMBLY_LOADS);
        /// Receive application domain creation and shutdown notifications.
        const APPDOMAIN_LOADS = low(COR_PRF_MONITOR::COR_PRF_MONITOR_APPDOMAIN_LOADS);
        /// Receive JIT compilation, `JITFunctionPitched` and `JITInlining` notifications.
        const JIT_COMPILATION = low(COR_PRF_MONITOR::COR_PRF_MONITOR_JIT_COMPILATION);
        /// Receive exception thrown, search, unwind and catcher notifications.
        const EXCEPTIONS = low(COR_PRF_MONITOR::COR_PRF_MONITOR_EXCEPTIONS);
        /// Receive garbage collection notifications, including the moved, surviving and
        /// root reference, handle and finalization callbacks.
        const GC = low(COR_PRF_MONITOR::COR_PRF_MONITOR_GC);
        /// Receive allocation callbacks; also select [`Self::ENABLE_OBJECT_ALLOCATED`] at startup.
        const OBJECT_ALLOCATED = low(COR_PRF_MONITOR::COR_PRF_MONITOR_OBJECT_ALLOCATED);
        /// Receive managed thread creation, destruction, OS thread assignment and name
        /// change notifications.
        const THREADS = low(COR_PRF_MONITOR::COR_PRF_MONITOR_THREADS);
        /// Receive managed-to-unmanaged and unmanaged-to-managed transition notifications.
        const CODE_TRANSITIONS = low(COR_PRF_MONITOR::COR_PRF_MONITOR_CODE_TRANSITIONS);
        /// Have compiled code call the function enter, leave and tail call hooks that
        /// [`ProfilerContext::set_enter_leave_hooks`](crate::ProfilerContext::set_enter_leave_hooks)
        /// sets, at startup.
        const ENTERLEAVE = low(COR_PRF_MONITOR::COR_PRF_MONITOR_ENTERLEAVE);
        /// Receive `COMClassicVTable*` notifications for COM callable wrappers.
        const CCW = low(COR_PRF_MONITOR::COR_PRF_MONITOR_CCW);
        /// Receive runtime and thread suspension and resumption notifications.
        const SUSPENDS = low(COR_PRF_MONITOR::COR_PRF_MONITOR_SUSPENDS);
        /// Receive `JITCachedFunctionSearch*` notifications.
        const CACHE_SEARCHES = low(COR_PRF_MONITOR::COR_PRF_MONITOR_CACHE_SEARCHES);
        /// Enable ReJIT at startup. Availability can be checked with
        /// [`Capabilities::rejit`](crate::Capabilities::rejit).
        const ENABLE_REJIT = low(COR_PRF_MONITOR::COR_PRF_ENABLE_REJIT);
        /// Prevent method inlining, changing application optimization and potentially
        /// increasing overhead.
        const DISABLE_INLINING = low(COR_PRF_MONITOR::COR_PRF_DISABLE_INLINING);
        /// Disable all code optimizations, changing application performance.
        const DISABLE_OPTIMIZATIONS = low(COR_PRF_MONITOR::COR_PRF_DISABLE_OPTIMIZATIONS);
        /// Enable allocation tracking at startup, required by [`Self::OBJECT_ALLOCATED`].
        const ENABLE_OBJECT_ALLOCATED = low(COR_PRF_MONITOR::COR_PRF_ENABLE_OBJECT_ALLOCATED);
        /// Receive `ExceptionCLRCatcher*` notifications.
        const CLR_EXCEPTIONS = low(COR_PRF_MONITOR::COR_PRF_MONITOR_CLR_EXCEPTIONS);
        /// Enable argument tracing in function enter hooks at startup.
        const ENABLE_FUNCTION_ARGS = low(COR_PRF_MONITOR::COR_PRF_ENABLE_FUNCTION_ARGS);
        /// Enable return value tracing in function leave hooks at startup.
        const ENABLE_FUNCTION_RETVAL = low(COR_PRF_MONITOR::COR_PRF_ENABLE_FUNCTION_RETVAL);
        /// Enable retrieval of exact class identifiers for generic functions from the
        /// frame information of a function enter hook, at startup.
        const ENABLE_FRAME_INFO = low(COR_PRF_MONITOR::COR_PRF_ENABLE_FRAME_INFO);
        /// Enable stack snapshots for
        /// [`ObjectContext::stack_snapshot`](crate::ObjectContext::stack_snapshot).
        const ENABLE_STACK_SNAPSHOT = low(COR_PRF_MONITOR::COR_PRF_ENABLE_STACK_SNAPSHOT);
        /// Make the native image search look for profiler-enhanced images at startup;
        /// assemblies without one are JIT compiled.
        const USE_PROFILE_IMAGES = low(COR_PRF_MONITOR::COR_PRF_USE_PROFILE_IMAGES);
        /// Disable the security transparency checks normally made for full trust
        /// assemblies during JIT compilation and class loading, at startup.
        const DISABLE_TRANSPARENCY_CHECKS_UNDER_FULL_TRUST =
            low(COR_PRF_MONITOR::COR_PRF_DISABLE_TRANSPARENCY_CHECKS_UNDER_FULL_TRUST);
        /// Prevent all precompiled native images from loading at startup.
        const DISABLE_ALL_NGEN_IMAGES = low(COR_PRF_MONITOR::COR_PRF_DISABLE_ALL_NGEN_IMAGES);

        /// Receive `ModuleInMemorySymbolsUpdated` notifications.
        const IN_MEMORY_SYMBOLS_UPDATED =
            high(COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_IN_MEMORY_SYMBOLS_UPDATED);
        /// Receive `DynamicMethodUnloaded` notifications.
        const DYNAMIC_FUNCTION_UNLOADS =
            high(COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_MONITOR_DYNAMIC_FUNCTION_UNLOADS);
        /// Disable tiered compilation at startup.
        const DISABLE_TIERED_COMPILATION =
            high(COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_DISABLE_TIERED_COMPILATION);
        /// Receive a subset of the [`Self::GC`] notifications without the restrictions
        /// that flag places on the garbage collector.
        const BASIC_GC = high(COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_BASIC_GC);
        /// Receive the moved reference notifications, for compacting collections only.
        const GC_MOVED_OBJECTS =
            high(COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_MONITOR_GC_MOVED_OBJECTS);
        /// Receive allocation callbacks for objects above the large object heap threshold.
        const LARGEOBJECT_ALLOCATED =
            high(COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_MONITOR_LARGEOBJECT_ALLOCATED);
        /// Receive EventPipe provider and event notifications.
        const EVENT_PIPE = high(COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_MONITOR_EVENT_PIPE);
        /// Receive allocation callbacks for objects on the pinned object heap.
        const PINNEDOBJECT_ALLOCATED =
            high(COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_MONITOR_PINNEDOBJECT_ALLOCATED);
        /// Skip the `ObjectsAllocatedByClass` notification while [`Self::GC`] is selected;
        /// it can be very expensive with server garbage collection.
        const GC_SKIP_ALLOCATED_BY_CLASS_STATISTIC = high(
            COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_MONITOR_GC_SKIP_ALLOCATED_BY_CLASS_STATISTIC,
        );
    }
}

impl EventMask {
    /// The flags that a profiler may ask for when it is attached to a process that is
    /// already running: `COR_PRF_ALLOWABLE_AFTER_ATTACH` and
    /// `COR_PRF_HIGH_ALLOWABLE_AFTER_ATTACH`.
    ///
    /// The runtime cannot turn the others on once code has been compiled and objects
    /// have been allocated without them. Among those are the allocation callbacks,
    /// the enter and leave hooks and the IL of the methods that are already compiled.
    ///
    /// ```
    /// use clr_profiler::EventMask;
    ///
    /// assert!(EventMask::ALLOWED_AFTER_ATTACH.contains(EventMask::EXCEPTIONS | EventMask::GC));
    /// assert!(EventMask::ALLOWED_AFTER_ATTACH.contains(EventMask::EVENT_PIPE));
    /// assert!(!EventMask::ALLOWED_AFTER_ATTACH.contains(EventMask::OBJECT_ALLOCATED));
    /// ```
    pub const ALLOWED_AFTER_ATTACH: Self = Self::from_native(
        COR_PRF_MONITOR::COR_PRF_ALLOWABLE_AFTER_ATTACH,
        COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_ALLOWABLE_AFTER_ATTACH,
    );

    /// Combine the native low and high words, retaining bits that have no constant.
    pub const fn from_native(low_word: COR_PRF_MONITOR, high_word: COR_PRF_HIGH_MONITOR) -> Self {
        Self::from_bits_retain(low(low_word) | high(high_word))
    }

    /// The native `COR_PRF_MONITOR` word, as passed to `SetEventMask`.
    pub const fn low(self) -> COR_PRF_MONITOR {
        // Truncation selects the low word.
        COR_PRF_MONITOR::from_bits_retain(self.bits() as u32)
    }

    /// The native `COR_PRF_HIGH_MONITOR` word. A non-empty value requires
    /// `ICorProfilerInfo5`; see [`Capabilities::high_event_mask`](crate::Capabilities::high_event_mask).
    pub const fn high(self) -> COR_PRF_HIGH_MONITOR {
        // The shift leaves only the high word, so the cast is lossless.
        COR_PRF_HIGH_MONITOR::from_bits_retain((self.bits() >> HIGH_SHIFT) as u32)
    }
}

impl From<COR_PRF_MONITOR> for EventMask {
    /// Select native low-word flags, retaining bits that have no constant.
    fn from(low_word: COR_PRF_MONITOR) -> Self {
        Self::from_native(low_word, COR_PRF_HIGH_MONITOR::empty())
    }
}

impl From<COR_PRF_HIGH_MONITOR> for EventMask {
    /// Select native high-word flags, retaining bits that have no constant.
    fn from(high_word: COR_PRF_HIGH_MONITOR) -> Self {
        Self::from_native(COR_PRF_MONITOR::empty(), high_word)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOW: &[(EventMask, COR_PRF_MONITOR, &str)] = &[
        (
            EventMask::FUNCTION_UNLOADS,
            COR_PRF_MONITOR::COR_PRF_MONITOR_FUNCTION_UNLOADS,
            "FUNCTION_UNLOADS",
        ),
        (
            EventMask::CLASS_LOADS,
            COR_PRF_MONITOR::COR_PRF_MONITOR_CLASS_LOADS,
            "CLASS_LOADS",
        ),
        (
            EventMask::MODULE_LOADS,
            COR_PRF_MONITOR::COR_PRF_MONITOR_MODULE_LOADS,
            "MODULE_LOADS",
        ),
        (
            EventMask::ASSEMBLY_LOADS,
            COR_PRF_MONITOR::COR_PRF_MONITOR_ASSEMBLY_LOADS,
            "ASSEMBLY_LOADS",
        ),
        (
            EventMask::APPDOMAIN_LOADS,
            COR_PRF_MONITOR::COR_PRF_MONITOR_APPDOMAIN_LOADS,
            "APPDOMAIN_LOADS",
        ),
        (
            EventMask::JIT_COMPILATION,
            COR_PRF_MONITOR::COR_PRF_MONITOR_JIT_COMPILATION,
            "JIT_COMPILATION",
        ),
        (
            EventMask::EXCEPTIONS,
            COR_PRF_MONITOR::COR_PRF_MONITOR_EXCEPTIONS,
            "EXCEPTIONS",
        ),
        (EventMask::GC, COR_PRF_MONITOR::COR_PRF_MONITOR_GC, "GC"),
        (
            EventMask::OBJECT_ALLOCATED,
            COR_PRF_MONITOR::COR_PRF_MONITOR_OBJECT_ALLOCATED,
            "OBJECT_ALLOCATED",
        ),
        (
            EventMask::THREADS,
            COR_PRF_MONITOR::COR_PRF_MONITOR_THREADS,
            "THREADS",
        ),
        (
            EventMask::CODE_TRANSITIONS,
            COR_PRF_MONITOR::COR_PRF_MONITOR_CODE_TRANSITIONS,
            "CODE_TRANSITIONS",
        ),
        (
            EventMask::ENTERLEAVE,
            COR_PRF_MONITOR::COR_PRF_MONITOR_ENTERLEAVE,
            "ENTERLEAVE",
        ),
        (EventMask::CCW, COR_PRF_MONITOR::COR_PRF_MONITOR_CCW, "CCW"),
        (
            EventMask::SUSPENDS,
            COR_PRF_MONITOR::COR_PRF_MONITOR_SUSPENDS,
            "SUSPENDS",
        ),
        (
            EventMask::CACHE_SEARCHES,
            COR_PRF_MONITOR::COR_PRF_MONITOR_CACHE_SEARCHES,
            "CACHE_SEARCHES",
        ),
        (
            EventMask::ENABLE_REJIT,
            COR_PRF_MONITOR::COR_PRF_ENABLE_REJIT,
            "ENABLE_REJIT",
        ),
        (
            EventMask::DISABLE_INLINING,
            COR_PRF_MONITOR::COR_PRF_DISABLE_INLINING,
            "DISABLE_INLINING",
        ),
        (
            EventMask::DISABLE_OPTIMIZATIONS,
            COR_PRF_MONITOR::COR_PRF_DISABLE_OPTIMIZATIONS,
            "DISABLE_OPTIMIZATIONS",
        ),
        (
            EventMask::ENABLE_OBJECT_ALLOCATED,
            COR_PRF_MONITOR::COR_PRF_ENABLE_OBJECT_ALLOCATED,
            "ENABLE_OBJECT_ALLOCATED",
        ),
        (
            EventMask::CLR_EXCEPTIONS,
            COR_PRF_MONITOR::COR_PRF_MONITOR_CLR_EXCEPTIONS,
            "CLR_EXCEPTIONS",
        ),
        (
            EventMask::ENABLE_FUNCTION_ARGS,
            COR_PRF_MONITOR::COR_PRF_ENABLE_FUNCTION_ARGS,
            "ENABLE_FUNCTION_ARGS",
        ),
        (
            EventMask::ENABLE_FUNCTION_RETVAL,
            COR_PRF_MONITOR::COR_PRF_ENABLE_FUNCTION_RETVAL,
            "ENABLE_FUNCTION_RETVAL",
        ),
        (
            EventMask::ENABLE_FRAME_INFO,
            COR_PRF_MONITOR::COR_PRF_ENABLE_FRAME_INFO,
            "ENABLE_FRAME_INFO",
        ),
        (
            EventMask::ENABLE_STACK_SNAPSHOT,
            COR_PRF_MONITOR::COR_PRF_ENABLE_STACK_SNAPSHOT,
            "ENABLE_STACK_SNAPSHOT",
        ),
        (
            EventMask::USE_PROFILE_IMAGES,
            COR_PRF_MONITOR::COR_PRF_USE_PROFILE_IMAGES,
            "USE_PROFILE_IMAGES",
        ),
        (
            EventMask::DISABLE_TRANSPARENCY_CHECKS_UNDER_FULL_TRUST,
            COR_PRF_MONITOR::COR_PRF_DISABLE_TRANSPARENCY_CHECKS_UNDER_FULL_TRUST,
            "DISABLE_TRANSPARENCY_CHECKS_UNDER_FULL_TRUST",
        ),
        (
            EventMask::DISABLE_ALL_NGEN_IMAGES,
            COR_PRF_MONITOR::COR_PRF_DISABLE_ALL_NGEN_IMAGES,
            "DISABLE_ALL_NGEN_IMAGES",
        ),
    ];

    const HIGH: &[(EventMask, COR_PRF_HIGH_MONITOR, &str)] = &[
        (
            EventMask::IN_MEMORY_SYMBOLS_UPDATED,
            COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_IN_MEMORY_SYMBOLS_UPDATED,
            "IN_MEMORY_SYMBOLS_UPDATED",
        ),
        (
            EventMask::DYNAMIC_FUNCTION_UNLOADS,
            COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_MONITOR_DYNAMIC_FUNCTION_UNLOADS,
            "DYNAMIC_FUNCTION_UNLOADS",
        ),
        (
            EventMask::DISABLE_TIERED_COMPILATION,
            COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_DISABLE_TIERED_COMPILATION,
            "DISABLE_TIERED_COMPILATION",
        ),
        (
            EventMask::BASIC_GC,
            COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_BASIC_GC,
            "BASIC_GC",
        ),
        (
            EventMask::GC_MOVED_OBJECTS,
            COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_MONITOR_GC_MOVED_OBJECTS,
            "GC_MOVED_OBJECTS",
        ),
        (
            EventMask::LARGEOBJECT_ALLOCATED,
            COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_MONITOR_LARGEOBJECT_ALLOCATED,
            "LARGEOBJECT_ALLOCATED",
        ),
        (
            EventMask::EVENT_PIPE,
            COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_MONITOR_EVENT_PIPE,
            "EVENT_PIPE",
        ),
        (
            EventMask::PINNEDOBJECT_ALLOCATED,
            COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_MONITOR_PINNEDOBJECT_ALLOCATED,
            "PINNEDOBJECT_ALLOCATED",
        ),
        (
            EventMask::GC_SKIP_ALLOCATED_BY_CLASS_STATISTIC,
            COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_MONITOR_GC_SKIP_ALLOCATED_BY_CLASS_STATISTIC,
            "GC_SKIP_ALLOCATED_BY_CLASS_STATISTIC",
        ),
    ];

    #[test]
    fn constants_match_their_native_flags_in_the_right_word() {
        for &(mask, native, name) in LOW {
            assert_eq!(mask.low(), native, "{name}");
            assert!(mask.high().is_empty(), "{name}");
            assert_eq!(EventMask::from(native), mask, "{name}");
            assert_eq!(native.bits().count_ones(), 1, "{name}");
        }
        for &(mask, native, name) in HIGH {
            assert_eq!(mask.high(), native, "{name}");
            assert!(mask.low().is_empty(), "{name}");
            assert_eq!(EventMask::from(native), mask, "{name}");
            assert_eq!(native.bits().count_ones(), 1, "{name}");
        }
    }

    #[test]
    fn constant_names_are_the_native_names_without_their_prefix() {
        let named: Vec<(&str, EventMask)> = EventMask::all().iter_names().collect();
        assert_eq!(named.len(), LOW.len() + HIGH.len());
        for (name, mask) in named {
            let expected = LOW
                .iter()
                .map(|&(mask, _, name)| (mask, name))
                .chain(HIGH.iter().map(|&(mask, _, name)| (mask, name)))
                .find(|&(candidate, _)| candidate == mask)
                .map(|(_, name)| name);
            assert_eq!(expected, Some(name));
        }
        for &(_, native, name) in LOW {
            let native_name = native.iter_names().next().unwrap().0;
            assert!(
                native_name == format!("COR_PRF_MONITOR_{name}")
                    || native_name == format!("COR_PRF_{name}"),
                "{native_name}"
            );
        }
        for &(_, native, name) in HIGH {
            let native_name = native.iter_names().next().unwrap().0;
            assert!(
                native_name == format!("COR_PRF_HIGH_MONITOR_{name}")
                    || native_name == format!("COR_PRF_HIGH_{name}"),
                "{native_name}"
            );
        }
    }

    #[test]
    fn set_operations_cover_both_words() {
        let mut mask = EventMask::JIT_COMPILATION | EventMask::DISABLE_TIERED_COMPILATION;
        assert_eq!(mask.low(), COR_PRF_MONITOR::COR_PRF_MONITOR_JIT_COMPILATION);
        assert_eq!(
            mask.high(),
            COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_DISABLE_TIERED_COMPILATION
        );
        assert_eq!(mask.bits(), 0x0000_0008_0000_0020);

        mask |= EventMask::MODULE_LOADS;
        assert!(mask.contains(EventMask::MODULE_LOADS | EventMask::JIT_COMPILATION));
        assert!(mask.intersects(EventMask::GC | EventMask::DISABLE_TIERED_COMPILATION));
        assert_eq!(
            mask & EventMask::DISABLE_TIERED_COMPILATION,
            EventMask::DISABLE_TIERED_COMPILATION
        );

        mask -= EventMask::DISABLE_TIERED_COMPILATION;
        assert!(mask.high().is_empty());
        mask.remove(EventMask::MODULE_LOADS | EventMask::JIT_COMPILATION);
        assert!(mask.is_empty());
        assert_eq!(mask, EventMask::default());
        assert_eq!(
            [EventMask::GC, EventMask::THREADS]
                .into_iter()
                .collect::<EventMask>(),
            EventMask::GC | EventMask::THREADS
        );
    }

    #[test]
    fn native_bits_without_a_constant_are_retained() {
        // Remoting and the composite masks have no constant.
        let remoting = COR_PRF_MONITOR::COR_PRF_MONITOR_REMOTING;
        let unknown_high = COR_PRF_HIGH_MONITOR::from_bits_retain(0x8000_0000);
        let mask = EventMask::from_native(remoting, unknown_high) | EventMask::GC;
        assert_eq!(mask.low(), remoting | COR_PRF_MONITOR::COR_PRF_MONITOR_GC);
        assert_eq!(mask.high(), unknown_high);
        assert!(mask.contains(EventMask::from(remoting)));
        assert_eq!(
            EventMask::from(COR_PRF_MONITOR::COR_PRF_ALL).low(),
            COR_PRF_MONITOR::COR_PRF_ALL
        );
        assert_eq!(
            EventMask::from(COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_ALLOWABLE_AFTER_ATTACH).high(),
            COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_ALLOWABLE_AFTER_ATTACH
        );
    }

    #[test]
    fn debug_output_names_the_selected_flags() {
        assert_eq!(
            format!("{:?}", EventMask::JIT_COMPILATION | EventMask::BASIC_GC),
            "EventMask(JIT_COMPILATION | BASIC_GC)"
        );
        assert_eq!(format!("{:?}", EventMask::empty()), "EventMask(0x0)");
    }
}
