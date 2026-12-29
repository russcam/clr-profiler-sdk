// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! A profiling interface for unit tests, of which a test implements the functions it calls.
use super::{Capabilities, Runtime, RuntimeInfo};
use crate::sys;
use std::{
    ffi::c_void,
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

/// The table of the newest interface that a test hands out.
pub(crate) type Table = sys::ICorProfilerInfo13VTable;
/// The object pointer that every function of the table receives.
pub(crate) type This = NonNull<NonNull<Table>>;

/// The start of a fake object: its table and its reference count.
///
/// A fake is a `repr(C)` structure with this as its first field, so a pointer to the
/// fake is a pointer to an interface.
#[repr(C)]
pub(crate) struct Object {
    table: NonNull<Table>,
    references: AtomicU32,
}

unsafe extern "system" fn add(this: NonNull<NonNull<sys::IUnknownVTable>>) -> u32 {
    // SAFETY: a test keeps its fake alive while a reference to it exists, and the
    // object is the first field of the fake.
    let object = unsafe { this.cast::<Object>().as_ref() };
    object.references.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn release(this: NonNull<NonNull<sys::IUnknownVTable>>) -> u32 {
    // SAFETY: as for `add`.
    let object = unsafe { this.cast::<Object>().as_ref() };
    object.references.fetch_sub(1, Ordering::Relaxed) - 1
}

/// Every interface that is asked for is the fake itself, with one more reference.
unsafe extern "system" fn query(
    this: NonNull<NonNull<sys::IUnknownVTable>>,
    _: *const sys::GUID,
    output: *mut *mut c_void,
) -> sys::HRESULT {
    // SAFETY: as for `add`, and the caller supplies writable storage for the pointer.
    unsafe {
        add(this);
        output.write(this.as_ptr().cast());
    }
    0
}

/// Stands in every slot that no test calls.
unsafe extern "system" fn uncalled() {
    unreachable!("a function of the fake that no test calls");
}

/// A table that counts references and answers every query for an interface with the
/// fake itself, in which `fill` sets the functions that a test implements and every
/// other function must not be called.
///
/// # Safety
/// `fill` writes functions of the signatures of their slots, and nothing else.
pub(crate) unsafe fn table(fill: impl FnOnce(*mut Table)) -> Box<Table> {
    let mut table = Box::<Table>::new_uninit();
    let slots = size_of::<Table>() / size_of::<unsafe extern "system" fn()>();
    // SAFETY: the table is repr(C) and made of function pointers only, so it is as many
    // pointer-sized slots as its size says, and a function pointer of any signature is
    // a valid value of each as long as it is not called. The slots that are called get
    // functions of their own signatures, here and from the caller.
    unsafe {
        let first = table.as_mut_ptr().cast::<unsafe extern "system" fn()>();
        for slot in 0..slots {
            first.add(slot).write(uncalled);
        }
        let unknown = table.as_mut_ptr().cast::<sys::IUnknownVTable>();
        (&raw mut (*unknown).QueryInterface).write(query);
        (&raw mut (*unknown).AddRef).write(add);
        (&raw mut (*unknown).Release).write(release);
        fill(table.as_mut_ptr());
        table.assume_init()
    }
}

impl Object {
    pub(crate) fn new(table: &'static Table) -> Self {
        Self {
            table: NonNull::from(table),
            references: AtomicU32::new(0),
        }
    }

    /// How many references to the fake there are.
    pub(crate) fn references(&self) -> u32 {
        self.references.load(Ordering::Relaxed)
    }

    /// One more reference to `fake`, as an interface of type `I`.
    ///
    /// The pointer of the interface is made from the whole fake and not from the object
    /// that it starts with, so that the functions of the table, which get that pointer
    /// back, may read all of the fake through it.
    ///
    /// # Safety
    /// `fake` is a `repr(C)` structure that starts with an [`Object`], and it outlives
    /// the reference.
    pub(crate) unsafe fn interface<F, I: sys::Interface>(fake: &F) -> I {
        let pointer = NonNull::from(fake);
        // SAFETY: the caller says that the fake starts with an object.
        let object = unsafe { pointer.cast::<Self>().as_ref() };
        object.references.fetch_add(1, Ordering::Relaxed);
        let pointer = pointer.cast::<c_void>();
        // SAFETY: every interface wrapper is a transparent pointer to an object that
        // starts with a table pointer, the table has the layout of the newest interface
        // that the tests use, and the reference is counted above.
        unsafe { std::mem::transmute_copy(&pointer) }
    }

    /// A runtime that reaches `fake`, with or without the newer interfaces.
    ///
    /// # Safety
    /// As for [`Self::interface`], for as long as the runtime and what it makes live.
    pub(crate) unsafe fn runtime<F>(fake: &F, newer: bool) -> Runtime {
        // SAFETY: the caller keeps the fake alive.
        unsafe {
            Runtime {
                operations: Arc::default(),
                detaching: Arc::default(),
                info: Self::interface(fake),
                info2: Self::interface(fake),
                info3: Self::interface(fake),
                info4: None,
                info5: None,
                info12: newer.then(|| Self::interface(fake)),
                info13: newer.then(|| Self::interface(fake)),
                description: RuntimeInfo::default(),
                capabilities: Capabilities::default(),
                attached: false,
                hooks: None,
            }
        }
    }
}

/// The fake behind an interface pointer.
///
/// # Safety
/// `this` is the pointer of a live `F`, which starts with an [`Object`]. It is typed as
/// the interface whose table the calling function is a slot of.
pub(crate) unsafe fn fake<'a, F, T>(this: NonNull<NonNull<T>>) -> &'a F {
    // SAFETY: the caller says so.
    unsafe { this.cast::<F>().as_ref() }
}
