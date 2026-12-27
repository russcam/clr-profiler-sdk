// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Native integer openness, bitflags and token conversion regressions.
use clr_profiler_sys::*;
#[test]
fn native_values_accept_unknown_flags_and_future_enum_values() {
    assert_eq!(CorElementType::from(u32::MAX).0, u32::MAX);
    assert_eq!(COR_PRF_GC_GENERATION::COR_PRF_GC_PINNED_OBJECT_HEAP.0, 4);
    // GC root flags are combinable; the original Rust enum could not represent 3.
    assert_eq!(COR_PRF_GC_ROOT_FLAGS(3).0, 3);
    assert_eq!(COR_PRF_GC_REASON(0x1000).0, 0x1000);
}

#[test]
fn flag_types_preserve_native_layout_and_public_value_traits() {
    fn check<T: Copy + Eq + Ord + std::hash::Hash + std::fmt::Debug, Bits>() {
        assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<Bits>());
        assert_eq!(std::mem::align_of::<T>(), std::mem::align_of::<Bits>());
    }
    check::<COR_PRF_MONITOR, DWORD>();
    check::<COR_PRF_HIGH_MONITOR, DWORD>();
    check::<CorOpenFlags, DWORD>();
    check::<COR_PRF_MODULE_FLAGS, DWORD>();
    check::<COR_PRF_REJIT_FLAGS, DWORD>();
    check::<COR_PRF_CODEGEN_FLAGS, DWORD>();
    check::<COR_PRF_FINALIZER_FLAGS, DWORD>();
    check::<CorFieldAttr, DWORD>();
    check::<CorMethodAttr, DWORD>();
    check::<CorMethodImpl, DWORD>();
    check::<CorPinvokeMap, DWORD>();
    check::<CorAssemblyFlags, DWORD>();
    check::<CorTypeAttr, DWORD>();
    check::<CorTokenType, DWORD>();
    check::<CorCallingConvention, COR_SIGNATURE>();
}

#[test]
fn flag_values_keep_native_bits_and_explicit_unknown_bit_handling() {
    let monitor = COR_PRF_MONITOR::COR_PRF_MONITOR_JIT_COMPILATION
        | COR_PRF_MONITOR::COR_PRF_MONITOR_GC
        | COR_PRF_MONITOR::COR_PRF_DISABLE_ALL_NGEN_IMAGES;
    assert_eq!(monitor.bits(), 0x8000_00a0);
    assert_eq!(COR_PRF_MONITOR::from_bits(monitor.bits()), Some(monitor));
    assert_eq!(CorTokenType::mdtMethodDef.bits(), 0x0600_0000);
    assert_eq!(
        (CorMethodAttr::mdPublic | CorMethodAttr::mdStatic).bits(),
        0x0016
    );

    // Strict validation still rejects undeclared bits. Advanced native callers
    // can explicitly retain future runtime values without unchecked construction.
    let future = 0x8000_0000;
    assert!(COR_PRF_MODULE_FLAGS::from_bits(future).is_none());
    let flags = COR_PRF_MODULE_FLAGS::from_bits_retain(future)
        | COR_PRF_MODULE_FLAGS::COR_PRF_MODULE_COLLECTIBLE;
    assert_eq!(flags.bits(), future | 0x8);
}

#[test]
fn aggregate_masks_match_the_pinned_profiling_idl() {
    // Values computed by corprof.idl at the pinned runtime revision.
    assert_eq!(
        COR_PRF_MONITOR::COR_PRF_ALLOWABLE_AFTER_ATTACH.bits(),
        0x1065_02fe
    );
    assert_eq!(
        COR_PRF_MONITOR::COR_PRF_MONITOR_IMMUTABLE.bits(),
        0xee98_cc00
    );
    assert_eq!(
        COR_PRF_MONITOR::COR_PRF_ALLOWABLE_NOTIFICATION_PROFILER.bits(),
        0xb1e3_2b7f
    );
    assert_eq!(
        COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_ALLOWABLE_AFTER_ATTACH.bits(),
        0xf6
    );
    assert_eq!(
        COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_ALLOWABLE_NOTIFICATION_PROFILER.bits(),
        0xfe
    );
    // Initialization-only flags must not include the attach-compatible JIT controls.
    assert!(!COR_PRF_MONITOR::COR_PRF_MONITOR_IMMUTABLE.intersects(
        COR_PRF_MONITOR::COR_PRF_DISABLE_INLINING | COR_PRF_MONITOR::COR_PRF_DISABLE_OPTIMIZATIONS
    ));
    assert_eq!(CorDebugIlToNativeMappingTypes::EPILOG.0, -3);
    assert_eq!(COR_PRF_MISC::PROFILER_PARENT_UNKNOWN.0, 0xffff_fffd);
}
