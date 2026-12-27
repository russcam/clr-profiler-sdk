// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! COM ownership and ABI support. No COM apartment is initialized by this module.
use core::{ffi::c_void, ptr::NonNull};

/// Native signed 32-bit status: negative values indicate failure, nonnegative values success.
pub type HRESULT = i32;
/// COM interface identifier used by `QueryInterface`.
pub type IID = GUID;
/// COM class identifier used to select a profiler class factory.
pub type CLSID = GUID;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
/// A 128-bit GUID in the native COM field layout. Use [`Self::parse`] for canonical text.
pub struct GUID {
    /// First eight hexadecimal digits, stored as a native-endian 32-bit integer.
    pub data1: u32,
    /// Second group of four hexadecimal digits, stored as a native-endian integer.
    pub data2: u16,
    /// Third group of four hexadecimal digits, stored as a native-endian integer.
    pub data3: u16,
    /// Final two hexadecimal groups as eight bytes in textual order.
    pub data4: [u8; 8],
}
impl core::fmt::Debug for GUID {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-",
            self.data1, self.data2, self.data3, self.data4[0], self.data4[1]
        )?;
        for b in &self.data4[2..] {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}
impl GUID {
    /// Parse canonical `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx` GUID text at compile time or runtime.
    ///
    /// # Panics
    /// Panics if the string is not 36 bytes, separators are misplaced, or a digit is not hexadecimal.
    /// Braces are not accepted.
    ///
    /// ```
    /// use clr_profiler_sys::GUID;
    /// const ID: GUID = GUID::parse("B74E3B42-182D-4E43-89C0-37E954B81820");
    /// assert_eq!(ID.data1, 0xB74E3B42);
    /// ```
    pub const fn parse(text: &str) -> Self {
        let bytes = text.as_bytes();
        assert!(bytes.len() == 36, "GUID must have 36 characters");
        let mut raw = [0u8; 16];
        let (mut i, mut n) = (0, 0);
        while i < bytes.len() {
            if i == 8 || i == 13 || i == 18 || i == 23 {
                assert!(bytes[i] == b'-', "invalid GUID separator");
                i += 1;
            } else {
                raw[n] = (hex(bytes[i]) << 4) | hex(bytes[i + 1]);
                n += 1;
                i += 2;
            }
        }
        Self {
            data1: u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]),
            data2: u16::from_be_bytes([raw[4], raw[5]]),
            data3: u16::from_be_bytes([raw[6], raw[7]]),
            data4: [
                raw[8], raw[9], raw[10], raw[11], raw[12], raw[13], raw[14], raw[15],
            ],
        }
    }
}
const fn hex(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => panic!("invalid GUID digit"),
    }
}

/// Types whose native representation has identical size, alignment and validity.
/// # Safety
/// `Self` and `Abi` must have identical layout. `get_abi` returns a borrowed value;
/// `from_abi` consumes any native ownership obligation. `Abi` must be plain data.
pub unsafe trait AbiTransferable: Sized {
    /// Plain native value with the same layout as `Self`; copying it does not acquire ownership.
    type Abi: Copy;
    /// Borrow the native representation without transferring or incrementing ownership.
    fn get_abi(&self) -> Self::Abi;
    /// Adopt a native value, including its ownership obligations.
    /// # Safety
    /// The value must be valid for Self. For COM pointers this transfers one live,
    /// owned reference; the vtable, object, apartment and runtime must remain valid.
    ///
    /// ```compile_fail
    /// use clr_profiler_sys::{IUnknown, IUnknownVTable, AbiTransferable};
    /// let raw = std::ptr::NonNull::<std::ptr::NonNull<IUnknownVTable>>::dangling();
    /// let owned = IUnknown::from_abi(raw); // Ownership conversion requires unsafe.
    /// ```
    unsafe fn from_abi(value: Self::Abi) -> Self {
        // SAFETY: identical layout is the implementation contract; validity is the caller's obligation.
        unsafe { core::mem::transmute_copy(&value) }
    }
}
macro_rules! values {
    ($($t:ty),*) => { $(
        // SAFETY: identity representation for plain native values.
        unsafe impl AbiTransferable for $t {
            type Abi = Self;
            fn get_abi(&self) -> Self { *self }
        }
    )* };
}
values!(
    (),
    i8,
    u8,
    i16,
    u16,
    i32,
    u32,
    i64,
    u64,
    isize,
    usize,
    f32,
    f64,
    GUID
);
macro_rules! callbacks {
    ($($arg:ident),*) => {
        // SAFETY: native callback addresses are function pointers, not pointers to
        // storage containing a function pointer. Option represents a nullable hook.
        unsafe impl<R, $($arg,)*> AbiTransferable for Option<unsafe extern "system" fn($($arg),*) -> R> {
            type Abi = Self;
            fn get_abi(&self) -> Self { *self }
        }
        // SAFETY: identity representation of a non-null native callback address.
        unsafe impl<R, $($arg,)*> AbiTransferable for unsafe extern "system" fn($($arg),*) -> R {
            type Abi = Self;
            fn get_abi(&self) -> Self { *self }
        }
    };
}
callbacks!();
callbacks!(A);
callbacks!(A, B);
callbacks!(A, B, C);
callbacks!(A, B, C, D);
callbacks!(A, B, C, D, E);
callbacks!(A, B, C, D, E, F);
callbacks!(A, B, C, D, E, F, G);
// SAFETY: raw pointers are plain ABI values; dereferencing them remains unsafe.
unsafe impl<T> AbiTransferable for *const T {
    type Abi = Self;
    fn get_abi(&self) -> Self {
        *self
    }
}
// SAFETY: same identity representation as the const-pointer implementation.
unsafe impl<T> AbiTransferable for *mut T {
    type Abi = Self;
    fn get_abi(&self) -> Self {
        *self
    }
}

/// An owning COM reference. No interface is Send or Sync by default.
/// # Safety
/// Implementors must be transparent wrappers of a live, owned interface pointer.
/// The vtable must use native system calling conventions and start with IUnknown.
/// The declared parent must be its actual zero-offset ABI prefix.
pub unsafe trait Interface: Sized + 'static {
    /// Native function-pointer table, including the inherited slots at offset zero.
    type VTable;
    /// Immediate base interface; `IUnknown` uses itself as the root.
    type Super: Interface;
    /// Identifier used to request this exact interface through `QueryInterface`.
    const IID: GUID;
    /// Test the declared interface and its ancestors, without calling native `QueryInterface`.
    fn is_iid_in_inheritance_chain(iid: &GUID) -> bool {
        *iid == Self::IID
            || (Self::IID != IUnknown::IID && Self::Super::is_iid_in_inheritance_chain(iid))
    }
    /// Borrow the object pointer without `AddRef`. It must not outlive this owned reference or the CLR.
    fn as_raw(&self) -> NonNull<NonNull<Self::VTable>> {
        // SAFETY: transparent pointer representation is required by this trait.
        unsafe { core::mem::transmute_copy(self) }
    }
    /// Borrow the zero-offset `IUnknown` prefix without changing the reference count.
    fn as_iunknown(&self) -> &IUnknown {
        // SAFETY: every COM vtable starts with IUnknown; borrow does not change ownership.
        unsafe { &*(self as *const Self).cast() }
    }
    /// Query another interface and own the reference returned on success.
    ///
    /// Returns the native failure HRESULT, or `E_POINTER` if success supplies a null
    /// result. The returned owner still must not outlive the runtime or its thread contract.
    fn query_interface<I: Interface>(&self) -> Result<I, HRESULT> {
        let mut result = core::ptr::null_mut();
        // SAFETY: owning self keeps the interface live; GUID and output are valid.
        let hr = unsafe { self.as_iunknown().QueryInterface(&I::IID, &mut result) };
        if hr < 0 {
            return Err(hr);
        }
        let value = NonNull::new(result).ok_or(0x80004003u32 as i32)?;
        // SAFETY: successful QI supplies exactly one owned reference to I.
        Ok(unsafe { core::mem::transmute_copy(&value) })
    }
}
// SAFETY: Interface requires a transparent, non-null COM pointer representation.
unsafe impl<T: Interface> AbiTransferable for T {
    type Abi = NonNull<NonNull<T::VTable>>;
    fn get_abi(&self) -> Self::Abi {
        self.as_raw()
    }
}

#[repr(transparent)]
/// One owned COM `IUnknown` reference. Clone calls `AddRef`; drop calls `Release`.
/// Ownership does not keep the CLR or native library loaded.
pub struct IUnknown(NonNull<NonNull<IUnknownVTable>>);
#[repr(C)]
/// The three native `IUnknown` slots, in COM ABI order.
pub struct IUnknownVTable {
    /// Query an interface IID; success transfers one owned reference through the output pointer.
    ///
    /// Arguments, in order: the live `this` object pointer, a readable IID pointer,
    /// and a writable output pointer slot. Release a successfully returned reference.
    pub QueryInterface: unsafe extern "system" fn(
        NonNull<NonNull<IUnknownVTable>>,
        *const GUID,
        *mut *mut c_void,
    ) -> HRESULT,
    /// Acquire an additional native reference; its returned count is diagnostic only.
    /// The sole argument is the live `this` interface object pointer.
    pub AddRef: unsafe extern "system" fn(NonNull<NonNull<IUnknownVTable>>) -> u32,
    /// Release one native reference, potentially destroying the object.
    /// The sole argument is a live `this` pointer for which the caller owns a reference.
    pub Release: unsafe extern "system" fn(NonNull<NonNull<IUnknownVTable>>) -> u32,
}
// SAFETY: transparent pointer wrapper with the three official IUnknown slots.
unsafe impl Interface for IUnknown {
    type VTable = IUnknownVTable;
    type Super = Self;
    const IID: GUID = GUID::parse("00000000-0000-0000-C000-000000000046");
}
impl IUnknown {
    /// Query an IID and transfer one owned reference into `output` on success.
    ///
    /// # Parameters
    ///
    /// - `iid`: Borrowed identifier of the requested interface.
    /// - `output`: Writable pointer slot receiving one owned COM reference on success.
    ///   Release the returned reference when finished; a failed query returns a null slot
    ///   according to the COM contract.
    ///
    /// # Safety
    /// `iid` must be readable and `output` writable. Own/release a successful output.
    pub unsafe fn QueryInterface(&self, iid: *const GUID, output: *mut *mut c_void) -> HRESULT {
        // SAFETY: self owns a live interface and the caller supplies valid buffers.
        unsafe { (self.0.as_ref().as_ref().QueryInterface)(self.0, iid, output) }
    }
    /// Acquire an additional native reference. Prefer cloning the owning wrapper.
    /// # Safety
    /// Balance this additional native reference with Release.
    pub unsafe fn AddRef(&self) -> u32 {
        // SAFETY: self owns a live interface.
        unsafe { (self.0.as_ref().as_ref().AddRef)(self.0) }
    }
    /// Release an additional reference without consuming this wrapper's ownership.
    /// # Safety
    /// Release only an additional owned reference; do not consume self's reference.
    pub unsafe fn Release(&self) -> u32 {
        // SAFETY: caller guarantees a live, additional owned native reference.
        unsafe { (self.0.as_ref().as_ref().Release)(self.0) }
    }
}
impl Clone for IUnknown {
    fn clone(&self) -> Self {
        // SAFETY: AddRef creates the reference owned by the returned wrapper.
        unsafe {
            self.AddRef();
        }
        Self(self.0)
    }
}
impl Drop for IUnknown {
    fn drop(&mut self) {
        // SAFETY: dropping consumes exactly the reference owned by this wrapper.
        unsafe {
            self.Release();
        }
    }
}

#[doc(hidden)]
#[macro_export]
macro_rules! native_interface {
    ($(#[$interface_doc:meta])* $name:ident, $vtable:ident, $parent:ty, $iid:literal, { $($(#[$method_doc:meta])* fn $method:ident($($arg:ident: $ty:ty),* $(,)?) -> $ret:ty;)* }) => {
        $(#[$interface_doc])*
        #[repr(transparent)]
        pub struct $name(core::ptr::NonNull<core::ptr::NonNull<$vtable>>);
        #[doc = concat!("Native vtable layout for [`", stringify!($name), "`], including its inherited prefix.")]
        #[repr(C)]
        pub struct $vtable {
            /// Inherited interface slots at offset zero, in native ABI order.
            pub parent: <$parent as $crate::Interface>::VTable,
            $($(#[$method_doc])*
              ///
              /// The first ABI argument is the live interface object pointer (`this`).
              /// Remaining arguments follow the documented native parameter order.
              pub $method: unsafe extern "system" fn(core::ptr::NonNull<core::ptr::NonNull<$vtable>>, $(<$ty as $crate::AbiTransferable>::Abi),*) -> <$ret as $crate::AbiTransferable>::Abi,)*
        }
        // SAFETY: generated declarations preserve native inheritance, layout and IID.
        unsafe impl $crate::Interface for $name {
            type VTable = $vtable;
            type Super = $parent;
            const IID: $crate::GUID = $crate::GUID::parse($iid);
        }
        impl core::ops::Deref for $name {
            type Target = $parent;
            fn deref(&self) -> &Self::Target {
                // SAFETY: the parent vtable is the first field, and wrappers are transparent.
                unsafe { &*(self as *const Self).cast() }
            }
        }
        impl Clone for $name {
            fn clone(&self) -> Self {
                // SAFETY: this new wrapper owns the additional native reference.
                unsafe { $crate::Interface::as_iunknown(self).AddRef(); }
                Self(self.0)
            }
        }
        impl Drop for $name {
            fn drop(&mut self) {
                // SAFETY: each wrapper releases exactly its own reference.
                unsafe { $crate::Interface::as_iunknown(self).Release(); }
            }
        }
        impl $name { $(
            $(#[$method_doc])*
            ///
            /// # Safety
            /// The interface and any runtime state used by this operation must remain
            /// live. Obey the linked native contract's
            /// callback, thread and GC restrictions. All input pointers must be valid for
            /// their declared lengths; output pointers must reference writable storage.
            /// Respect method-specific nullability, identifier lifetimes and ownership
            /// of returned buffers and COM references. This wrapper does not validate them.
            #[allow(clippy::too_many_arguments)] // Native CLR contract fixes the arity.
            pub unsafe fn $method(&self, $($arg: $ty),*) -> $ret {
                // SAFETY: self owns the interface; the caller upholds method-specific contracts.
                unsafe { <$ret as $crate::AbiTransferable>::from_abi((self.0.as_ref().as_ref().$method)(self.0, $($crate::AbiTransferable::get_abi(&$arg)),*)) }
            }
        )* }
    };
}
