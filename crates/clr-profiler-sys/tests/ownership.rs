// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! COM ownership and reference-count regressions.
use clr_profiler_sys::*;
use std::{
    ffi::c_void,
    ptr::NonNull,
    sync::atomic::{AtomicU32, Ordering},
};

#[repr(C)]
struct Fake {
    table: *const IUnknownVTable,
    refs: AtomicU32,
}
unsafe extern "system" fn query(
    this: NonNull<NonNull<IUnknownVTable>>,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    // SAFETY: the wrapper passes a writable output slot for this synchronous call.
    unsafe {
        *out = std::ptr::null_mut();
    }
    // SAFETY: QueryInterface passes a borrowed, initialized GUID.
    if unsafe { *iid != IUnknown::IID } {
        return 0x80004002u32 as i32;
    }
    // SAFETY: this is the live Fake object; transfer one reference into the valid output slot.
    unsafe {
        add(this);
        *out = this.as_ptr().cast();
    }
    1 // Successful nonzero HRESULT must also transfer the reference.
}
unsafe extern "system" fn add(this: NonNull<NonNull<IUnknownVTable>>) -> u32 {
    // SAFETY: the test keeps its repr(C) Fake allocation live until all wrappers are dropped.
    unsafe {
        (*this.as_ptr().cast::<Fake>())
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }
}
unsafe extern "system" fn release(this: NonNull<NonNull<IUnknownVTable>>) -> u32 {
    // SAFETY: the test keeps its repr(C) Fake allocation live until all wrappers are dropped.
    unsafe {
        (*this.as_ptr().cast::<Fake>())
            .refs
            .fetch_sub(1, Ordering::Relaxed)
            - 1
    }
}
static TABLE: IUnknownVTable = IUnknownVTable {
    QueryInterface: query,
    AddRef: add,
    Release: release,
};
#[test]
fn owned_borrowed_clone_and_query_balance_references() {
    let fake = Box::new(Fake {
        table: &TABLE,
        refs: AtomicU32::new(1),
    });
    let raw = NonNull::from(fake.as_ref()).cast();
    // SAFETY: fake owns a valid vtable/object until all wrappers are dropped.
    let unknown = unsafe { IUnknown::from_abi(raw) };
    let cloned = unknown.clone();
    let queried = unknown.query_interface::<IUnknown>().unwrap();
    assert_eq!(fake.refs.load(Ordering::Relaxed), 3);
    assert_eq!(unknown.as_raw(), cloned.as_raw());
    assert_eq!(unknown.as_raw(), queried.as_raw());
    assert!(unknown.query_interface::<ICorProfilerInfo>().is_err());
    drop(queried);
    drop(cloned);
    drop(unknown);
    assert_eq!(fake.refs.load(Ordering::Relaxed), 0);
}
