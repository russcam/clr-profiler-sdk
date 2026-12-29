// SPDX-License-Identifier: Apache-2.0 AND MIT
// Copyright Russ Cam and contributors.
//
// Portions derived from the Elastic APM .NET agent (https://github.com/elastic/apm-agent-dotnet).
// Original notice:
//
//   Licensed to Elasticsearch B.V under
//   one or more agreements.
//   Elasticsearch B.V licenses this file to you under the Apache 2.0 License.
//   See the LICENSE file in the project root for more information
//
// Portions derived from clr-profiler (https://github.com/camdenreslink/clr-profiler).
// Original notice:
//
//   Copyright 2019 Camden Reslink
//   MIT License
//   https://github.com/camdenreslink/clr-profiler
//
//   Permission is hereby granted, free of charge, to any person obtaining a copy of this software
//   and associated documentation files (the "Software"), to deal in the Software without restriction,
//   including without limitation the rights to use, copy, modify, merge, publish, distribute,
//   sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
//   furnished to do so, subject to the following conditions:
//
//   The above copyright notice and this permission notice shall be included in all copies or
//   substantial portions of the Software.
//
//   THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING
//   BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
//   NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
//   DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//   OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Portions ported from the .NET runtime (https://github.com/dotnet/runtime).
// Original notice:
//
//   Licensed to the .NET Foundation under one or more agreements.
//   The .NET Foundation licenses this file to you under the MIT license.
//
// LARGE_INTEGER and ULARGE_INTEGER are derived from winapi-rs
// (https://github.com/retep998/winapi-rs), licensed under the Apache License 2.0:
// https://github.com/retep998/winapi-rs/blob/0.3/LICENSE-APACHE

#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals)]
#![allow(overflowing_literals)]

use crate::{AbiTransferable, CLSID, GUID, HRESULT, IID};
use bitflags::bitflags;
use core::ffi::c_void;
use std::ptr;

// numeric types
/// CLR/PAL scalar alias represented by `i32` on every supported target.
pub type c_int = i32;
/// Signed 32-bit CLR/PAL long, including on LP64 hosts; not the host C `long`.
pub type c_long = i32;
/// CLR/PAL scalar alias represented by `u32` on every supported target.
pub type c_uint = u32;
/// Unsigned 32-bit CLR/PAL long, including on LP64 hosts; not the host C `unsigned long`.
pub type c_ulong = u32;
/// CLR/PAL scalar alias represented by `u16` on every supported target.
pub type c_ushort = u16;
/// CLR/PAL scalar alias represented by `u8` on every supported target.
pub type c_uchar = u8;
/// CLR/PAL scalar alias represented by `c_int` on every supported target.
pub type int = c_int;
/// CLR/PAL scalar alias represented by `c_long` on every supported target.
pub type LONG = c_long;
/// CLR/PAL scalar alias represented by `i64` on every supported target.
pub type LONGLONG = i64;
/// CLR/PAL scalar alias represented by `u64` on every supported target.
pub type ULONGLONG = u64;
/// Native 32-bit Boolean; zero is false and nonzero is true.
pub type BOOL = c_int;
/// CLR/PAL scalar alias represented by `c_ushort` on every supported target.
pub type USHORT = c_ushort;
/// CLR/PAL scalar alias represented by `c_uint` on every supported target.
pub type UINT = c_uint;
/// CLR/PAL scalar alias represented by `c_uint` on every supported target.
pub type ULONG32 = c_uint;
/// CLR/PAL scalar alias represented by `c_ulong` on every supported target.
pub type ULONG = c_ulong;
/// CLR/PAL scalar alias represented by `c_ulong` on every supported target.
pub type DWORD = c_ulong;
/// CLR/PAL scalar alias represented by `c_uchar` on every supported target.
pub type BYTE = c_uchar;
/// One byte of an ECMA-335 metadata signature.
pub type COR_SIGNATURE = BYTE;

#[repr(C)]
#[derive(Debug, PartialEq)]
/// Signed 64-bit COM integer storage with alternate low/high-word views.
pub struct LARGE_INTEGER([i64; 1]);
impl Copy for LARGE_INTEGER {}
impl Clone for LARGE_INTEGER {
    #[inline]
    fn clone(&self) -> LARGE_INTEGER {
        *self
    }
}
impl Default for LARGE_INTEGER {
    #[inline]
    fn default() -> LARGE_INTEGER {
        Self([0])
    }
}
impl LARGE_INTEGER {
    /// # Safety
    /// The integer storage must be initialized. The returned view aliases this
    /// value and must not be accessed concurrently through a different union view.
    #[inline]
    pub unsafe fn s(&self) -> &LARGE_INTEGER_s {
        // SAFETY: repr(C) storage is large and aligned enough for this integer view;
        // all bit patterns are valid and the shared borrow is tied to self.
        unsafe { &*(self as *const _ as *const LARGE_INTEGER_s) }
    }
    /// # Safety
    /// The integer storage must be initialized. The returned view aliases this
    /// value and must not be accessed concurrently through a different union view.
    #[inline]
    pub unsafe fn s_mut(&mut self) -> &mut LARGE_INTEGER_s {
        // SAFETY: repr(C) storage is large and aligned enough for this integer view;
        // all bit patterns are valid and the exclusive borrow is tied to self.
        unsafe { &mut *(self as *mut _ as *mut LARGE_INTEGER_s) }
    }
    /// # Safety
    /// The integer storage must be initialized. The returned view aliases this
    /// value and must not be accessed concurrently through a different union view.
    #[inline]
    pub unsafe fn u(&self) -> &LARGE_INTEGER_u {
        // SAFETY: repr(C) storage is large and aligned enough for this integer view;
        // all bit patterns are valid and the shared borrow is tied to self.
        unsafe { &*(self as *const _ as *const LARGE_INTEGER_u) }
    }
    /// # Safety
    /// The integer storage must be initialized. The returned view aliases this
    /// value and must not be accessed concurrently through a different union view.
    #[inline]
    pub unsafe fn u_mut(&mut self) -> &mut LARGE_INTEGER_u {
        // SAFETY: repr(C) storage is large and aligned enough for this integer view;
        // all bit patterns are valid and the exclusive borrow is tied to self.
        unsafe { &mut *(self as *mut _ as *mut LARGE_INTEGER_u) }
    }
    /// # Safety
    /// The integer storage must be initialized. The returned view aliases this
    /// value and must not be accessed concurrently through a different union view.
    #[inline]
    pub unsafe fn QuadPart(&self) -> &LONGLONG {
        // SAFETY: repr(C) storage is large and aligned enough for this integer view;
        // all bit patterns are valid and the shared borrow is tied to self.
        unsafe { &*(self as *const _ as *const LONGLONG) }
    }
    /// # Safety
    /// The integer storage must be initialized. The returned view aliases this
    /// value and must not be accessed concurrently through a different union view.
    #[inline]
    pub unsafe fn QuadPart_mut(&mut self) -> &mut LONGLONG {
        // SAFETY: repr(C) storage is large and aligned enough for this integer view;
        // all bit patterns are valid and the exclusive borrow is tied to self.
        unsafe { &mut *(self as *mut _ as *mut LONGLONG) }
    }
}

#[repr(C)]
#[derive(Copy)]
/// Low/high-word view of a signed COM large integer.
pub struct LARGE_INTEGER_s {
    LowPart: ULONG,
    HighPart: LONG,
}
impl Clone for LARGE_INTEGER_s {
    #[inline]
    fn clone(&self) -> LARGE_INTEGER_s {
        *self
    }
}
impl Default for LARGE_INTEGER_s {
    #[inline]
    fn default() -> LARGE_INTEGER_s {
        Self {
            LowPart: 0,
            HighPart: 0,
        }
    }
}

#[repr(C)]
#[derive(Copy)]
/// Alternate named low/high-word view of a signed COM large integer.
pub struct LARGE_INTEGER_u {
    LowPart: ULONG,
    HighPart: LONG,
}
impl Clone for LARGE_INTEGER_u {
    #[inline]
    fn clone(&self) -> LARGE_INTEGER_u {
        *self
    }
}
impl Default for LARGE_INTEGER_u {
    #[inline]
    fn default() -> LARGE_INTEGER_u {
        Self {
            LowPart: 0,
            HighPart: 0,
        }
    }
}

#[repr(C)]
#[derive(Debug, PartialEq)]
/// Unsigned 64-bit COM integer storage with alternate low/high-word views.
pub struct ULARGE_INTEGER([u64; 1]);
impl Copy for ULARGE_INTEGER {}
impl Clone for ULARGE_INTEGER {
    #[inline]
    fn clone(&self) -> ULARGE_INTEGER {
        *self
    }
}
impl Default for ULARGE_INTEGER {
    #[inline]
    fn default() -> ULARGE_INTEGER {
        Self([0])
    }
}
impl ULARGE_INTEGER {
    /// # Safety
    /// The integer storage must be initialized. The returned view aliases this
    /// value and must not be accessed concurrently through a different union view.
    #[inline]
    pub unsafe fn s(&self) -> &ULARGE_INTEGER_s {
        // SAFETY: repr(C) storage is large and aligned enough for this integer view;
        // all bit patterns are valid and the shared borrow is tied to self.
        unsafe { &*(self as *const _ as *const ULARGE_INTEGER_s) }
    }
    /// # Safety
    /// The integer storage must be initialized. The returned view aliases this
    /// value and must not be accessed concurrently through a different union view.
    #[inline]
    pub unsafe fn s_mut(&mut self) -> &mut ULARGE_INTEGER_s {
        // SAFETY: repr(C) storage is large and aligned enough for this integer view;
        // all bit patterns are valid and the exclusive borrow is tied to self.
        unsafe { &mut *(self as *mut _ as *mut ULARGE_INTEGER_s) }
    }
    /// # Safety
    /// The integer storage must be initialized. The returned view aliases this
    /// value and must not be accessed concurrently through a different union view.
    #[inline]
    pub unsafe fn u(&self) -> &ULARGE_INTEGER_s {
        // SAFETY: repr(C) storage is large and aligned enough for this integer view;
        // all bit patterns are valid and the shared borrow is tied to self.
        unsafe { &*(self as *const _ as *const ULARGE_INTEGER_s) }
    }
    /// # Safety
    /// The integer storage must be initialized. The returned view aliases this
    /// value and must not be accessed concurrently through a different union view.
    #[inline]
    pub unsafe fn u_mut(&mut self) -> &mut ULARGE_INTEGER_s {
        // SAFETY: repr(C) storage is large and aligned enough for this integer view;
        // all bit patterns are valid and the exclusive borrow is tied to self.
        unsafe { &mut *(self as *mut _ as *mut ULARGE_INTEGER_s) }
    }
    /// # Safety
    /// The integer storage must be initialized. The returned view aliases this
    /// value and must not be accessed concurrently through a different union view.
    #[inline]
    pub unsafe fn QuadPart(&self) -> &ULONGLONG {
        // SAFETY: repr(C) storage is large and aligned enough for this integer view;
        // all bit patterns are valid and the shared borrow is tied to self.
        unsafe { &*(self as *const _ as *const ULONGLONG) }
    }
    /// # Safety
    /// The integer storage must be initialized. The returned view aliases this
    /// value and must not be accessed concurrently through a different union view.
    #[inline]
    pub unsafe fn QuadPart_mut(&mut self) -> &mut ULONGLONG {
        // SAFETY: repr(C) storage is large and aligned enough for this integer view;
        // all bit patterns are valid and the exclusive borrow is tied to self.
        unsafe { &mut *(self as *mut _ as *mut ULONGLONG) }
    }
}
#[repr(C)]
#[derive(Copy)]
/// Low/high-word view of an unsigned COM large integer.
pub struct ULARGE_INTEGER_s {
    LowPart: ULONG,
    HighPart: ULONG,
}
impl Clone for ULARGE_INTEGER_s {
    #[inline]
    fn clone(&self) -> ULARGE_INTEGER_s {
        *self
    }
}
impl Default for ULARGE_INTEGER_s {
    #[inline]
    fn default() -> ULARGE_INTEGER_s {
        Self {
            LowPart: 0,
            HighPart: 0,
        }
    }
}

#[repr(C)]
#[derive(Copy)]
/// Alternate named low/high-word view of an unsigned COM large integer.
pub struct ULARGE_INTEGER_u {
    LowPart: ULONG,
    HighPart: ULONG,
}
impl Clone for ULARGE_INTEGER_u {
    #[inline]
    fn clone(&self) -> ULARGE_INTEGER_u {
        *self
    }
}
impl Default for ULARGE_INTEGER_u {
    #[inline]
    fn default() -> ULARGE_INTEGER_u {
        Self {
            LowPart: 0,
            HighPart: 0,
        }
    }
}

// char types
/// One UTF-16 code unit in the CLR/PAL ABI, including on non-Windows hosts.
pub type wchar_t = u16;
/// One native UTF-16 code unit; not a Rust Unicode scalar value.
pub type WCHAR = wchar_t;
/// Borrowed pointer to native UTF-16 text; length/termination is specified by the receiving API.
pub type LPCWSTR = *const WCHAR;
/// Borrowed pointer to NUL-terminated UTF-8 metadata text.
pub type MDUTF8CSTR = *const c_uchar;
/// COM string pointer alias. Buffer ownership and termination follow the receiving API.
pub type LPOLESTR = LPCWSTR;

// pointer types
/// CLR/PAL scalar alias represented by `usize` on every supported target.
pub type UINT_PTR = usize;
/// CLR/PAL scalar alias represented by `usize` on every supported target.
pub type ULONG_PTR = usize;
/// Borrowed byte-buffer pointer; the receiving API supplies its length and lifetime.
pub type LPCBYTE = *const BYTE;
/// CLR/PAL scalar alias represented by `ULONG_PTR` on every supported target.
pub type SIZE_T = ULONG_PTR;
/// Untyped mutable native pointer; it does not own or validate its pointee.
pub type LPVOID = *mut c_void;
/// Opaque native handle; ownership and closing rules depend on the API that returned it.
pub type HANDLE = *mut c_void;
/// Borrowed untyped metadata constant value; its element type determines the pointed-to layout.
pub type UVCP_CONSTANT = *const c_void;
/// Borrowed untyped native input pointer.
pub type LPCVOID = *const c_void;

// guid types
/// Borrowed pointer to a native GUID.
pub type REFGUID = *const GUID;
/// Borrowed pointer to a COM class identifier.
pub type REFCLSID = *const IID;
/// Borrowed pointer to a COM interface identifier.
pub type REFIID = *const IID;

// profiler-specific pointers
/// Opaque pointer-sized CLR `AppDomainID`. Its native validity window is API-specific; copying it does not keep the runtime entity alive.
pub type AppDomainID = UINT_PTR;
/// Opaque pointer-sized CLR `AssemblyID`. Its native validity window is API-specific; copying it does not keep the runtime entity alive.
pub type AssemblyID = UINT_PTR;
/// Opaque pointer-sized CLR `ClassID`. Its native validity window is API-specific; copying it does not keep the runtime entity alive.
pub type ClassID = UINT_PTR;
/// Opaque pointer-sized CLR `ContextID`. Its native validity window is API-specific; copying it does not keep the runtime entity alive.
pub type ContextID = UINT_PTR;
/// Opaque enter/leave/tail-call context valid only during its associated hook.
pub type COR_PRF_ELT_INFO = UINT_PTR;
/// Opaque frame information valid only within the native callback that supplies it.
pub type COR_PRF_FRAME_INFO = UINT_PTR;
/// Opaque pointer-sized CLR `FunctionID`. Its native validity window is API-specific; copying it does not keep the runtime entity alive.
pub type FunctionID = UINT_PTR;
/// Opaque pointer-sized CLR `GCHandleID`. Its native validity window is API-specific; copying it does not keep the runtime entity alive.
pub type GCHandleID = UINT_PTR;
/// Opaque pointer-sized CLR `ModuleID`. Its native validity window is API-specific; copying it does not keep the runtime entity alive.
pub type ModuleID = UINT_PTR;
/// Opaque object address observed by the CLR. It is not a GC root and can move or become invalid.
pub type ObjectID = UINT_PTR;
/// Mutable native metadata signature buffer; length and ownership are supplied separately.
pub type PCOR_SIGNATURE = *mut COR_SIGNATURE;
/// Borrowed native metadata signature bytes; length and lifetime are supplied separately.
pub type PCCOR_SIGNATURE = *const COR_SIGNATURE;
/// Opaque pointer-sized CLR `ProcessID`. Its native validity window is API-specific; copying it does not keep the runtime entity alive.
pub type ProcessID = UINT_PTR;
/// Opaque pointer-sized CLR `ReJITID`. Its native validity window is API-specific; copying it does not keep the runtime entity alive.
pub type ReJITID = UINT_PTR;
/// Opaque pointer-sized CLR `ThreadID`. Its native validity window is API-specific; copying it does not keep the runtime entity alive.
pub type ThreadID = UINT_PTR;
/// 16-bit runtime instance identifier reported by `GetRuntimeInformation`.
pub type ClrInstanceID = USHORT;
/// Opaque metadata enumeration handle; close it with the creating import interface's `CloseEnum`.
pub type HCORENUM = *const c_void;
/// Row identifier in a metadata table, excluding the token's table tag.
pub type RID = ULONG;

#[repr(C)]
/// Union passed to enter/leave hooks containing either a CLR function ID or the profiler's mapped client ID.
/// The hook configuration determines which member is meaningful.
pub union FunctionIDOrClientID {
    /// The function, when the profiler has no function mapper or its mapper returned zero.
    pub functionID: FunctionID,
    /// The value that the function mapper of the profiler returned for the function.
    pub clientID: UINT_PTR,
}

// token types
/// 32-bit metadata token: an 8-bit table/heap tag and a 24-bit row/heap index.
/// Tokens are scoped to a module and do not keep it loaded.
pub type mdToken = ULONG32;
/// Metadata token alias for `Module` records, scoped to the owning module.
pub type mdModule = mdToken;
/// Metadata token alias for `TypeRef` records, scoped to the owning module.
pub type mdTypeRef = mdToken;
/// Metadata token alias for `TypeDef` records, scoped to the owning module.
pub type mdTypeDef = mdToken;
/// Metadata token alias for `FieldDef` records, scoped to the owning module.
pub type mdFieldDef = mdToken;
/// Metadata token alias for `MethodDef` records, scoped to the owning module.
pub type mdMethodDef = mdToken;
/// Metadata token alias for `ParamDef` records, scoped to the owning module.
pub type mdParamDef = mdToken;
/// Metadata token alias for `InterfaceImpl` records, scoped to the owning module.
pub type mdInterfaceImpl = mdToken;
/// Metadata token alias for `MemberRef` records, scoped to the owning module.
pub type mdMemberRef = mdToken;
/// Metadata token alias for `CustomAttribute` records, scoped to the owning module.
pub type mdCustomAttribute = mdToken;
/// Metadata token alias for `Permission` records, scoped to the owning module.
pub type mdPermission = mdToken;
/// Metadata token alias for `Signature` records, scoped to the owning module.
pub type mdSignature = mdToken;
/// Metadata token alias for `Event` records, scoped to the owning module.
pub type mdEvent = mdToken;
/// Metadata token alias for `Property` records, scoped to the owning module.
pub type mdProperty = mdToken;
/// Metadata token alias for `ModuleRef` records, scoped to the owning module.
pub type mdModuleRef = mdToken;
/// Metadata token alias for `Assembly` records, scoped to the owning module.
pub type mdAssembly = mdToken;
/// Metadata token alias for `AssemblyRef` records, scoped to the owning module.
pub type mdAssemblyRef = mdToken;
/// Metadata token alias for `File` records, scoped to the owning module.
pub type mdFile = mdToken;
/// Metadata token alias for `ExportedType` records, scoped to the owning module.
pub type mdExportedType = mdToken;
/// Metadata token alias for `ManifestResource` records, scoped to the owning module.
pub type mdManifestResource = mdToken;
/// Metadata token alias for `TypeSpec` records, scoped to the owning module.
pub type mdTypeSpec = mdToken;
/// Metadata token alias for `GenericParam` records, scoped to the owning module.
pub type mdGenericParam = mdToken;
/// Metadata token alias for `MethodSpec` records, scoped to the owning module.
pub type mdMethodSpec = mdToken;
/// Metadata token alias for `GenericParamConstraint` records, scoped to the owning module.
pub type mdGenericParamConstraint = mdToken;
/// Metadata token alias for `String` records, scoped to the owning module.
pub type mdString = mdToken;
/// Metadata token alias for `CPToken` records, scoped to the owning module.
pub type mdCPToken = mdToken;

// nil tokens
/// Nil `mdToken` token (row/index zero, retaining its table tag where applicable).
pub const mdTokenNil: mdToken = 0;
/// Nil `mdModule` token (row/index zero, retaining its table tag where applicable).
pub const mdModuleNil: mdModule = CorTokenType::mdtModule.bits();
/// Nil `mdTypeRef` token (row/index zero, retaining its table tag where applicable).
pub const mdTypeRefNil: mdTypeRef = CorTokenType::mdtTypeRef.bits();
/// Nil `mdTypeDef` token (row/index zero, retaining its table tag where applicable).
pub const mdTypeDefNil: mdTypeDef = CorTokenType::mdtTypeDef.bits();
/// Nil `mdFieldDef` token (row/index zero, retaining its table tag where applicable).
pub const mdFieldDefNil: mdFieldDef = CorTokenType::mdtFieldDef.bits();
/// Nil `mdMethodDef` token (row/index zero, retaining its table tag where applicable).
pub const mdMethodDefNil: mdMethodDef = CorTokenType::mdtMethodDef.bits();
/// Nil `mdParamDef` token (row/index zero, retaining its table tag where applicable).
pub const mdParamDefNil: mdParamDef = CorTokenType::mdtParamDef.bits();
/// Nil `mdInterfaceImpl` token (row/index zero, retaining its table tag where applicable).
pub const mdInterfaceImplNil: mdInterfaceImpl = CorTokenType::mdtInterfaceImpl.bits();
/// Nil `mdMemberRef` token (row/index zero, retaining its table tag where applicable).
pub const mdMemberRefNil: mdMemberRef = CorTokenType::mdtMemberRef.bits();
/// Nil `mdCustomAttribute` token (row/index zero, retaining its table tag where applicable).
pub const mdCustomAttributeNil: mdCustomAttribute = CorTokenType::mdtCustomAttribute.bits();
/// Nil `mdPermission` token (row/index zero, retaining its table tag where applicable).
pub const mdPermissionNil: mdPermission = CorTokenType::mdtPermission.bits();
/// Nil `mdSignature` token (row/index zero, retaining its table tag where applicable).
pub const mdSignatureNil: mdSignature = CorTokenType::mdtSignature.bits();
/// Nil `mdEvent` token (row/index zero, retaining its table tag where applicable).
pub const mdEventNil: mdEvent = CorTokenType::mdtEvent.bits();
/// Nil `mdProperty` token (row/index zero, retaining its table tag where applicable).
pub const mdPropertyNil: mdProperty = CorTokenType::mdtProperty.bits();
/// Nil `mdModuleRef` token (row/index zero, retaining its table tag where applicable).
pub const mdModuleRefNil: mdModuleRef = CorTokenType::mdtModuleRef.bits();
/// Nil `mdTypeSpec` token (row/index zero, retaining its table tag where applicable).
pub const mdTypeSpecNil: mdTypeSpec = CorTokenType::mdtTypeSpec.bits();
/// Nil `mdAssembly` token (row/index zero, retaining its table tag where applicable).
pub const mdAssemblyNil: mdAssembly = CorTokenType::mdtAssembly.bits();
/// Nil `mdAssemblyRef` token (row/index zero, retaining its table tag where applicable).
pub const mdAssemblyRefNil: mdAssemblyRef = CorTokenType::mdtAssemblyRef.bits();
/// Nil `mdFile` token (row/index zero, retaining its table tag where applicable).
pub const mdFileNil: mdFile = CorTokenType::mdtFile.bits();
/// Nil `mdExportedType` token (row/index zero, retaining its table tag where applicable).
pub const mdExportedTypeNil: mdExportedType = CorTokenType::mdtExportedType.bits();
/// Nil `mdManifestResource` token (row/index zero, retaining its table tag where applicable).
pub const mdManifestResourceNil: mdManifestResource = CorTokenType::mdtManifestResource.bits();
/// Nil `mdGenericParam` token (row/index zero, retaining its table tag where applicable).
pub const mdGenericParamNil: mdGenericParam = CorTokenType::mdtGenericParam.bits();
/// Nil `mdGenericParamConstraint` token (row/index zero, retaining its table tag where applicable).
pub const mdGenericParamConstraintNil: mdGenericParamConstraint =
    CorTokenType::mdtGenericParamConstraint.bits();
/// Nil `mdMethodSpec` token (row/index zero, retaining its table tag where applicable).
pub const mdMethodSpecNil: mdMethodSpec = CorTokenType::mdtMethodSpec.bits();
/// Nil `mdString` token (row/index zero, retaining its table tag where applicable).
pub const mdStringNil: mdString = CorTokenType::mdtString.bits();

// function pointer types
/// Native `FunctionEnter` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type FunctionEnter = unsafe extern "system" fn(funcID: FunctionID) -> ();
/// Native `FunctionLeave` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type FunctionLeave = unsafe extern "system" fn(funcID: FunctionID) -> ();
/// Native `FunctionTailcall` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type FunctionTailcall = unsafe extern "system" fn(funcID: FunctionID) -> ();
/// Native `FunctionIDMapper` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type FunctionIDMapper =
    unsafe extern "system" fn(funcId: FunctionID, pbHookFunction: *mut BOOL) -> UINT_PTR;
/// Native `FunctionEnter2` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type FunctionEnter2 = unsafe extern "system" fn(
    funcId: FunctionID,
    clientData: UINT_PTR,
    func: COR_PRF_FRAME_INFO,
    argumentInfo: *const COR_PRF_FUNCTION_ARGUMENT_INFO,
) -> ();
/// Native `FunctionLeave2` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type FunctionLeave2 = unsafe extern "system" fn(
    funcId: FunctionID,
    clientData: UINT_PTR,
    func: COR_PRF_FRAME_INFO,
    retvalRange: *const COR_PRF_FUNCTION_ARGUMENT_RANGE,
) -> ();
/// Native `FunctionTailcall2` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type FunctionTailcall2 = unsafe extern "system" fn(
    funcId: FunctionID,
    clientData: UINT_PTR,
    func: COR_PRF_FRAME_INFO,
) -> ();
/// Native `FunctionIDMapper2` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type FunctionIDMapper2 = unsafe extern "system" fn(
    funcId: FunctionID,
    clientData: *const c_void,
    pbHookFunction: *mut BOOL,
) -> UINT_PTR;
/// Native `FunctionEnter3` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type FunctionEnter3 =
    unsafe extern "system" fn(functionIDOrClientID: FunctionIDOrClientID) -> ();
/// Native `FunctionLeave3` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type FunctionLeave3 =
    unsafe extern "system" fn(functionIDOrClientID: FunctionIDOrClientID) -> ();

/// Native `FunctionTailcall3` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type FunctionTailcall3 =
    unsafe extern "system" fn(functionIDOrClientID: FunctionIDOrClientID) -> ();

/// Native `FunctionEnter3WithInfo` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type FunctionEnter3WithInfo = unsafe extern "system" fn(
    functionIDOrClientID: FunctionIDOrClientID,
    eltInfo: COR_PRF_ELT_INFO,
) -> ();

/// Native `FunctionLeave3WithInfo` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type FunctionLeave3WithInfo = unsafe extern "system" fn(
    functionIDOrClientID: FunctionIDOrClientID,
    eltInfo: COR_PRF_ELT_INFO,
) -> ();

/// Native `FunctionTailcall3WithInfo` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type FunctionTailcall3WithInfo = unsafe extern "system" fn(
    functionIDOrClientID: FunctionIDOrClientID,
    eltInfo: COR_PRF_ELT_INFO,
) -> ();
/// Native `StackSnapshotCallback` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type StackSnapshotCallback = unsafe extern "system" fn(
    funcId: FunctionID,
    ip: UINT_PTR,
    frameInfo: COR_PRF_FRAME_INFO,
    contextSize: ULONG32,
    context: *const BYTE,
    clientData: *const c_void,
) -> HRESULT;
/// Native `ObjectReferenceCallback` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type ObjectReferenceCallback = unsafe extern "system" fn(
    root: ObjectID,
    reference: *const ObjectID,
    clientData: *const c_void,
) -> BOOL;

// profiler types
// Modified: open native integer values avoid invalid Rust enum discriminants.
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Result of a cached native-code lookup.
/// Unknown integer values are representable; callers must check values before interpreting them.
pub struct COR_PRF_JIT_CACHE(pub u32);
impl COR_PRF_JIT_CACHE {
    /// Native symbolic value `COR_PRF_CACHED_FUNCTION_FOUND`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_CACHED_FUNCTION_FOUND: Self = Self(0);
    /// Native symbolic value `COR_PRF_CACHED_FUNCTION_NOT_FOUND`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_CACHED_FUNCTION_NOT_FOUND: Self = Self(1);
}

// Modified: open native integer values avoid invalid Rust enum discriminants.
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Direction of a managed/unmanaged transition: call or return.
/// Unknown integer values are representable; callers must check values before interpreting them.
pub struct COR_PRF_TRANSITION_REASON(pub u32);
impl COR_PRF_TRANSITION_REASON {
    /// Native symbolic value `COR_PRF_TRANSITION_CALL`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_TRANSITION_CALL: Self = Self(0);
    /// Native symbolic value `COR_PRF_TRANSITION_RETURN`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_TRANSITION_RETURN: Self = Self(1);
}

// Modified: open native integer values avoid invalid Rust enum discriminants.
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Reason the CLR reports for suspending runtime execution.
/// Unknown integer values are representable; callers must check values before interpreting them.
pub struct COR_PRF_SUSPEND_REASON(pub u32);
impl COR_PRF_SUSPEND_REASON {
    /// Native symbolic value `COR_PRF_SUSPEND_OTHER`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_SUSPEND_OTHER: Self = Self(0);
    /// Native symbolic value `COR_PRF_SUSPEND_FOR_GC`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_SUSPEND_FOR_GC: Self = Self(1);
    /// Native symbolic value `COR_PRF_SUSPEND_FOR_APPDOMAIN_SHUTDOWN`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_SUSPEND_FOR_APPDOMAIN_SHUTDOWN: Self = Self(2);
    /// Native symbolic value `COR_PRF_SUSPEND_FOR_CODE_PITCHING`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_SUSPEND_FOR_CODE_PITCHING: Self = Self(3);
    /// Native symbolic value `COR_PRF_SUSPEND_FOR_SHUTDOWN`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_SUSPEND_FOR_SHUTDOWN: Self = Self(4);
    /// Native symbolic value `COR_PRF_SUSPEND_FOR_INPROC_DEBUGGER`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_SUSPEND_FOR_INPROC_DEBUGGER: Self = Self(6);
    /// Native symbolic value `COR_PRF_SUSPEND_FOR_GC_PREP`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_SUSPEND_FOR_GC_PREP: Self = Self(7);
    /// Native symbolic value `COR_PRF_SUSPEND_FOR_REJIT`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_SUSPEND_FOR_REJIT: Self = Self(8);
    /// Native symbolic value `COR_PRF_SUSPEND_FOR_PROFILER`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_SUSPEND_FOR_PROFILER: Self = Self(9);
}

#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Special identifier values defined by the native `COR_PRF_MISC` enumeration.
///
/// The native enumeration is 32 bits wide, whereas the identifiers it describes
/// are pointer-sized. Widen deliberately when comparing with an ID returned by the
/// runtime, and treat these values as markers rather than valid identifiers.
pub struct COR_PRF_MISC(pub u32);
impl COR_PRF_MISC {
    /// Native symbolic value `PROFILER_PARENT_UNKNOWN`: the AssemblyID reported for a module not yet attached to an assembly.
    pub const PROFILER_PARENT_UNKNOWN: Self = Self(0xFFFFFFFD);
    /// Native symbolic value `PROFILER_GLOBAL_CLASS`: the ClassID used for globals that belong to no class.
    pub const PROFILER_GLOBAL_CLASS: Self = Self(0xFFFFFFFE);
    /// Native symbolic value `PROFILER_GLOBAL_MODULE`: the ModuleID used for globals that belong to no module.
    pub const PROFILER_GLOBAL_MODULE: Self = Self(0xFFFFFFFF);
}

#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Special `COR_DEBUG_IL_TO_NATIVE_MAP::ilOffset` markers for native regions without an IL offset.
///
/// The native enumeration is a signed 32-bit value; reinterpret `ilOffset` as `i32`
/// before comparing it with these markers.
pub struct CorDebugIlToNativeMappingTypes(pub i32);
impl CorDebugIlToNativeMappingTypes {
    /// Native symbolic value `NO_MAPPING`: the native range has no corresponding IL.
    pub const NO_MAPPING: Self = Self(-1);
    /// Native symbolic value `PROLOG`: the native range is the method prolog.
    pub const PROLOG: Self = Self(-2);
    /// Native symbolic value `EPILOG`: the native range is a method epilog.
    pub const EPILOG: Self = Self(-3);
}
// Modified: open native integer values avoid invalid Rust enum discriminants.
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Reason reported for a garbage collection.
/// Unknown integer values are representable; callers must check values before interpreting them.
pub struct COR_PRF_GC_REASON(pub u32);
impl COR_PRF_GC_REASON {
    /// Native symbolic value `COR_PRF_GC_INDUCED`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_GC_INDUCED: Self = Self(1);
    /// Native symbolic value `COR_PRF_GC_OTHER`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_GC_OTHER: Self = Self(0);
}
// Modified: open native integer values avoid invalid Rust enum discriminants.
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Location category of a garbage-collection root.
/// Unknown integer values are representable; callers must check values before interpreting them.
pub struct COR_PRF_GC_ROOT_KIND(pub u32);
impl COR_PRF_GC_ROOT_KIND {
    /// Native symbolic value `COR_PRF_GC_ROOT_STACK`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_GC_ROOT_STACK: Self = Self(1);
    /// Native symbolic value `COR_PRF_GC_ROOT_FINALIZER`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_GC_ROOT_FINALIZER: Self = Self(2);
    /// Native symbolic value `COR_PRF_GC_ROOT_HANDLE`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_GC_ROOT_HANDLE: Self = Self(3);
    /// Native symbolic value `COR_PRF_GC_ROOT_OTHER`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_GC_ROOT_OTHER: Self = Self(0);
}
// Modified: open native integer values avoid invalid Rust enum discriminants.
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Native flags describing a GC root's pinning, weakness, interior or reference-counted status.
/// Unknown integer values are representable; callers must check values before interpreting them.
pub struct COR_PRF_GC_ROOT_FLAGS(pub u32);
impl COR_PRF_GC_ROOT_FLAGS {
    /// Native symbolic value `COR_PRF_GC_ROOT_PINNING`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_GC_ROOT_PINNING: Self = Self(1);
    /// Native symbolic value `COR_PRF_GC_ROOT_WEAKREF`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_GC_ROOT_WEAKREF: Self = Self(2);
    /// Native symbolic value `COR_PRF_GC_ROOT_INTERIOR`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_GC_ROOT_INTERIOR: Self = Self(4);
    /// Native symbolic value `COR_PRF_GC_ROOT_REFCOUNTED`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_GC_ROOT_REFCOUNTED: Self = Self(8);
}
#[repr(C)]
#[derive(Debug, PartialEq)]
/// One mapping from an original IL byte offset to an instrumented IL byte offset.
pub struct COR_IL_MAP {
    /// Original byte offset in the method's instruction stream.
    pub oldOffset: ULONG32,
    /// Corresponding byte offset after instrumentation.
    pub newOffset: ULONG32,
    /// Nonzero if the offset mapping is accurate rather than approximate.
    pub fAccurate: BOOL,
}
#[repr(C)]
#[derive(Debug, PartialEq)]
/// Mapping of an IL offset to a half-open native-code offset range.
pub struct COR_DEBUG_IL_TO_NATIVE_MAP {
    /// IL byte offset, or a native special mapping value such as a prolog/epilog marker.
    pub ilOffset: ULONG32,
    /// Inclusive start offset relative to the native code region.
    pub nativeStartOffset: ULONG32,
    /// Exclusive end offset relative to the native code region.
    pub nativeEndOffset: ULONG32,
}
#[repr(C)]
#[derive(Debug, PartialEq)]
/// Field definition token and byte offset returned by a native class layout query.
pub struct COR_FIELD_OFFSET {
    /// Field definition token associated with this layout entry.
    pub ridOfField: mdFieldDef,
    /// Field byte offset within the native layout reported by the CLR.
    pub ulOffset: ULONG,
}
#[repr(C)]
#[derive(Debug, PartialEq)]
/// Start address and byte length of a contiguous native-code region.
pub struct COR_PRF_CODE_INFO {
    /// Start address of the native memory range; this numeric value does not keep memory alive.
    pub startAddress: UINT_PTR,
    /// Length of this memory range or event buffer in bytes.
    pub size: SIZE_T,
}
// Modified: open native integer values avoid invalid Rust enum discriminants.
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Storage category flags reported for a static field.
/// Unknown integer values are representable; callers must check values before interpreting them.
pub struct COR_PRF_STATIC_TYPE(pub u32);
impl COR_PRF_STATIC_TYPE {
    /// Native symbolic value `COR_PRF_FIELD_NOT_A_STATIC`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_FIELD_NOT_A_STATIC: Self = Self(0);
    /// Native symbolic value `COR_PRF_FIELD_APP_DOMAIN_STATIC`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_FIELD_APP_DOMAIN_STATIC: Self = Self(1);
    /// Native symbolic value `COR_PRF_FIELD_THREAD_STATIC`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_FIELD_THREAD_STATIC: Self = Self(2);
    /// Native symbolic value `COR_PRF_FIELD_CONTEXT_STATIC`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_FIELD_CONTEXT_STATIC: Self = Self(4);
    /// Native symbolic value `COR_PRF_FIELD_RVA_STATIC`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_FIELD_RVA_STATIC: Self = Self(8);
}
// Modified: open native integer values avoid invalid Rust enum discriminants.
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Generation or specialized heap identifier reported by the GC.
/// Unknown integer values are representable; callers must check values before interpreting them.
pub struct COR_PRF_GC_GENERATION(pub u32);
impl COR_PRF_GC_GENERATION {
    /// Native symbolic value `COR_PRF_GC_GEN_0`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_GC_GEN_0: Self = Self(0);
    /// Native symbolic value `COR_PRF_GC_GEN_1`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_GC_GEN_1: Self = Self(1);
    /// Native symbolic value `COR_PRF_GC_GEN_2`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_GC_GEN_2: Self = Self(2);
    /// Native symbolic value `COR_PRF_GC_LARGE_OBJECT_HEAP`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_GC_LARGE_OBJECT_HEAP: Self = Self(3);
    /// Native symbolic value `COR_PRF_GC_PINNED_OBJECT_HEAP`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_GC_PINNED_OBJECT_HEAP: Self = Self(4);
}
#[repr(C)]
#[derive(Debug, PartialEq)]
/// Address range occupied and reserved by a GC generation or specialized heap.
pub struct COR_PRF_GC_GENERATION_RANGE {
    /// Generation or specialized heap containing the range.
    pub generation: COR_PRF_GC_GENERATION,
    /// Start address of the range. This value is not a GC root.
    pub rangeStart: ObjectID,
    /// Length of the used portion of the range, in bytes.
    pub rangeLength: UINT_PTR,
    /// Length of the reserved range, in bytes.
    pub rangeLengthReserved: UINT_PTR,
}
// Modified: open native integer values avoid invalid Rust enum discriminants.
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Kind of exception-handling clause currently being executed.
/// Unknown integer values are representable; callers must check values before interpreting them.
pub struct COR_PRF_CLAUSE_TYPE(pub u32);
impl COR_PRF_CLAUSE_TYPE {
    /// Native symbolic value `COR_PRF_CLAUSE_NONE`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_CLAUSE_NONE: Self = Self(0);
    /// Native symbolic value `COR_PRF_CLAUSE_FILTER`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_CLAUSE_FILTER: Self = Self(1);
    /// Native symbolic value `COR_PRF_CLAUSE_CATCH`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_CLAUSE_CATCH: Self = Self(2);
    /// Native symbolic value `COR_PRF_CLAUSE_FINALLY`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_CLAUSE_FINALLY: Self = Self(3);
}
#[repr(C)]
#[derive(Debug, PartialEq)]
/// Native execution location of an exception-handling clause.
pub struct COR_PRF_EX_CLAUSE_INFO {
    /// Kind of the executing exception clause.
    pub clauseType: COR_PRF_CLAUSE_TYPE,
    /// Observed instruction pointer in the executing clause.
    pub programCounter: UINT_PTR,
    /// Observed native frame pointer.
    pub framePointer: UINT_PTR,
    /// Observed shadow stack pointer, where supplied by the runtime.
    pub shadowStackPointer: UINT_PTR,
}
#[repr(C)]
#[derive(Debug, PartialEq)]
/// One contiguous byte range containing argument or return-value storage.
pub struct COR_PRF_FUNCTION_ARGUMENT_RANGE {
    /// Start address of the native memory range; this numeric value does not keep memory alive.
    pub startAddress: UINT_PTR,
    /// Length of the argument storage range in bytes.
    pub length: ULONG,
}
#[repr(C)]
#[derive(Debug, PartialEq)]
/// Header of a variable-length argument-range record.
/// The trailing array has one placeholder entry; use the native buffer size and
/// `numRanges` before accessing additional entries through raw pointers.
pub struct COR_PRF_FUNCTION_ARGUMENT_INFO {
    /// Number of entries in the native trailing range array.
    pub numRanges: ULONG,
    /// Total argument storage size in bytes.
    pub totalArgumentSize: ULONG,
    /// First element of a variable-length native range array; Rust indexing only covers this placeholder.
    pub ranges: [COR_PRF_FUNCTION_ARGUMENT_RANGE; 1],
}
// Modified: open native integer values avoid invalid Rust enum discriminants.
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Runtime family reported by `GetRuntimeInformation`.
/// Unknown integer values are representable; callers must check values before interpreting them.
pub struct COR_PRF_RUNTIME_TYPE(pub u32);
impl COR_PRF_RUNTIME_TYPE {
    /// Native symbolic value `COR_PRF_DESKTOP_CLR`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_DESKTOP_CLR: Self = Self(1);
    /// Native symbolic value `COR_PRF_CORE_CLR`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_CORE_CLR: Self = Self(2);
}
// Modified: open native integer values avoid invalid Rust enum discriminants.
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Native element-type tag used by metadata and profiling APIs.
/// Signature blobs encode these tags as bytes even though this native API type is 32-bit.
/// Unknown integer values are representable; callers must check values before interpreting them.
pub struct CorElementType(pub u32);
impl CorElementType {
    /// Native symbolic value `ELEMENT_TYPE_END`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_END: Self = Self(0x00);
    /// Native symbolic value `ELEMENT_TYPE_VOID`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_VOID: Self = Self(0x01);
    /// Native symbolic value `ELEMENT_TYPE_BOOLEAN`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_BOOLEAN: Self = Self(0x02);
    /// Native symbolic value `ELEMENT_TYPE_CHAR`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_CHAR: Self = Self(0x03);
    /// Native symbolic value `ELEMENT_TYPE_I1`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_I1: Self = Self(0x04);
    /// Native symbolic value `ELEMENT_TYPE_U1`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_U1: Self = Self(0x05);
    /// Native symbolic value `ELEMENT_TYPE_I2`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_I2: Self = Self(0x06);
    /// Native symbolic value `ELEMENT_TYPE_U2`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_U2: Self = Self(0x07);
    /// Native symbolic value `ELEMENT_TYPE_I4`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_I4: Self = Self(0x08);
    /// Native symbolic value `ELEMENT_TYPE_U4`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_U4: Self = Self(0x09);
    /// Native symbolic value `ELEMENT_TYPE_I8`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_I8: Self = Self(0x0a);
    /// Native symbolic value `ELEMENT_TYPE_U8`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_U8: Self = Self(0x0b);
    /// Native symbolic value `ELEMENT_TYPE_R4`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_R4: Self = Self(0x0c);
    /// Native symbolic value `ELEMENT_TYPE_R8`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_R8: Self = Self(0x0d);
    /// Native symbolic value `ELEMENT_TYPE_STRING`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_STRING: Self = Self(0x0e);

    // every type above PTR will be simple type
    /// PTR `<type>`
    pub const ELEMENT_TYPE_PTR: Self = Self(0x0f); // PTR <type>
    /// BYREF `<type>`
    pub const ELEMENT_TYPE_BYREF: Self = Self(0x10); // BYREF <type>

    // Please use ELEMENT_TYPE_VALUETYPE. ELEMENT_TYPE_VALUECLASS is deprecated.
    /// VALUETYPE `<class Token>`
    pub const ELEMENT_TYPE_VALUETYPE: Self = Self(0x11); // VALUETYPE <class Token>
    /// CLASS `<class Token>`
    pub const ELEMENT_TYPE_CLASS: Self = Self(0x12); // CLASS <class Token>
    /// a class type variable VAR `<number>`
    pub const ELEMENT_TYPE_VAR: Self = Self(0x13); // a class type variable VAR <number>
    /// MDARRAY `<type>` `<rank>` `<bcount>` `<bound1>` ... `<lbcount>` `<lb1>` ...
    pub const ELEMENT_TYPE_ARRAY: Self = Self(0x14); // MDARRAY <type> <rank> <bcount> <bound1> ... <lbcount> <lb1> ...
    /// GENERICINST `<generic type>` `<argCnt>` `<arg1>` ... `<argn>`
    pub const ELEMENT_TYPE_GENERICINST: Self = Self(0x15); // GENERICINST <generic type> <argCnt> <arg1> ... <argn>
    /// TYPEDREF  (it takes no args) a typed referece to some other type
    pub const ELEMENT_TYPE_TYPEDBYREF: Self = Self(0x16); // TYPEDREF  (it takes no args) a typed referece to some other type

    /// native integer size
    pub const ELEMENT_TYPE_I: Self = Self(0x18); // native integer size
    /// native unsigned integer size
    pub const ELEMENT_TYPE_U: Self = Self(0x19); // native unsigned integer size
    /// FNPTR `<complete sig for the function including calling convention>`
    pub const ELEMENT_TYPE_FNPTR: Self = Self(0x1b); // FNPTR <complete sig for the function including calling convention>
    /// Shortcut for System.Object
    pub const ELEMENT_TYPE_OBJECT: Self = Self(0x1c); // Shortcut for System.Object
    /// Shortcut for single dimension zero lower bound array
    pub const ELEMENT_TYPE_SZARRAY: Self = Self(0x1d); // Shortcut for single dimension zero lower bound array
    // SZARRAY <type>
    /// a method type variable MVAR `<number>`
    pub const ELEMENT_TYPE_MVAR: Self = Self(0x1e); // a method type variable MVAR <number>

    // This is only for binding
    /// required C modifier : E_T_CMOD_REQD `<mdTypeRef/mdTypeDef>`
    pub const ELEMENT_TYPE_CMOD_REQD: Self = Self(0x1f); // required C modifier : E_T_CMOD_REQD <mdTypeRef/mdTypeDef>
    /// optional C modifier : E_T_CMOD_OPT `<mdTypeRef/mdTypeDef>`
    pub const ELEMENT_TYPE_CMOD_OPT: Self = Self(0x20); // optional C modifier : E_T_CMOD_OPT <mdTypeRef/mdTypeDef>

    // This is for signatures generated internally (which will not be persisted in any way).
    /// INTERNAL `<typehandle>`
    pub const ELEMENT_TYPE_INTERNAL: Self = Self(0x21); // INTERNAL <typehandle>

    // Note that this is the max of base type excluding modifiers
    /// first invalid element type
    pub const ELEMENT_TYPE_MAX: Self = Self(0x22); // first invalid element type

    /// Native symbolic value `ELEMENT_TYPE_MODIFIER`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_MODIFIER: Self = Self(0x40);
    /// sentinel for varargs
    pub const ELEMENT_TYPE_SENTINEL: Self = Self(0x01 | CorElementType::ELEMENT_TYPE_MODIFIER.0); // sentinel for varargs
    /// Native symbolic value `ELEMENT_TYPE_PINNED`; interpret it according to the enclosing flags or API contract.
    pub const ELEMENT_TYPE_PINNED: Self = Self(0x05 | CorElementType::ELEMENT_TYPE_MODIFIER.0);
}
impl From<DWORD> for CorElementType {
    fn from(d: DWORD) -> Self {
        Self(d)
    }
}
#[repr(C)]
#[derive(Debug, PartialEq, Default)]
/// Operating-system platform and version record in assembly metadata.
pub struct OSINFO {
    dwOSPlatformId: DWORD,   // Operating system platform.
    dwOSMajorVersion: DWORD, // OS Major version.
    dwOSMinorVersion: DWORD, // OS Minor version.
}
/// Non-owning native assembly metadata and caller-supplied string/array buffers.
/// `Default` initializes version/count fields to zero and pointers to null; it
/// allocates nothing. Import methods fill scalar outputs and report required
/// buffer lengths. To retrieve a culture, allocate UTF-16 storage, set `szLocale`
/// and `cbLocale` to its address/capacity, then query again while storage is live.
/// Cloning copies pointers, not their contents or ownership.
#[repr(C)]
#[derive(Clone, Debug, PartialEq)]
pub struct ASSEMBLYMETADATA {
    /// Major version
    pub usMajorVersion: USHORT,
    /// Minor version
    pub usMinorVersion: USHORT,
    /// Build number
    pub usBuildNumber: USHORT,
    /// Revision number
    pub usRevisionNumber: USHORT,
    /// Caller-owned UTF-16 locale buffer; null when no buffer is supplied.
    pub szLocale: *mut WCHAR,
    /// Input locale capacity and output length, in UTF-16 code units.
    pub cbLocale: ULONG,
    /// Processor ID array
    pub rProcessor: *mut DWORD,
    /// Processor ID array size
    pub ulProcessor: ULONG,
    /// OS info array
    pub rOS: *mut OSINFO,
    /// OS info array size
    pub ulOS: ULONG,
}
impl Default for ASSEMBLYMETADATA {
    fn default() -> Self {
        Self {
            usMajorVersion: 0,
            usMinorVersion: 0,
            usBuildNumber: 0,
            usRevisionNumber: 0,
            szLocale: ptr::null_mut(),
            cbLocale: 0,
            rProcessor: ptr::null_mut(),
            ulProcessor: 0,
            rOS: ptr::null_mut(),
            ulOS: 0,
        }
    }
}

#[repr(C)]
#[derive(Debug, PartialEq)]
/// COM timestamp stored as low/high halves of a 64-bit count of 100-nanosecond intervals since 1601-01-01 UTC.
pub struct FILETIME {
    dwLowDateTime: DWORD,
    dwHighDateTime: DWORD,
}
#[repr(C)]
#[derive(Debug, PartialEq)]
/// Native COM storage statistics record used by `IStream::Stat`.
pub struct STATSTG {
    pwcsName: LPOLESTR,
    r#type: DWORD,
    cbSize: ULARGE_INTEGER,
    mtime: FILETIME,
    ctime: FILETIME,
    atime: FILETIME,
    grfMode: DWORD,
    grfLocksSupported: DWORD,
    clsid: CLSID,
    grfStateBits: DWORD,
    reserved: DWORD,
}

#[repr(C)]
#[derive(Debug, PartialEq)]
/// Borrowed assembly-reference data supplied to the CLR assembly reference provider.
/// All pointer fields must remain valid for the native call; this record owns no buffers.
pub struct COR_PRF_ASSEMBLY_REFERENCE_INFO {
    /// Borrowed public-key or public-key-token bytes.
    pub pbPublicKeyOrToken: *const c_void,
    /// Length of the public key or token in bytes.
    pub cbPublicKeyOrToken: ULONG,
    /// Borrowed NUL-terminated UTF-16 assembly name.
    pub szName: LPCWSTR,
    /// Borrowed assembly version, locale and platform information.
    pub pMetaData: *const ASSEMBLYMETADATA,
    /// Borrowed assembly hash bytes, where supplied.
    pub pbHashValue: *const c_void,
    /// Length of the assembly hash in bytes.
    pub cbHashValue: ULONG,
    /// Native assembly-reference flags, including the public-key interpretation.
    pub dwAssemblyRefFlags: DWORD,
}
#[repr(C)]
#[derive(Debug, PartialEq)]
/// Function and ReJIT identifiers returned by native function enumeration.
pub struct COR_PRF_FUNCTION {
    functionId: FunctionID,
    reJitId: ReJITID,
}
bitflags! {
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// Low-word profiling event and capability flags. Configure immutable bits during initialization.
    /// A flag being defined does not guarantee that a particular runtime supports it.
    pub struct COR_PRF_MONITOR: DWORD {
        /// Native symbolic value `COR_PRF_MONITOR_NONE`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_NONE = 0;
        /// Native symbolic value `COR_PRF_MONITOR_FUNCTION_UNLOADS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_FUNCTION_UNLOADS = 0x1;
        /// Native symbolic value `COR_PRF_MONITOR_CLASS_LOADS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_CLASS_LOADS = 0x2;
        /// Native symbolic value `COR_PRF_MONITOR_MODULE_LOADS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_MODULE_LOADS = 0x4;
        /// Native symbolic value `COR_PRF_MONITOR_ASSEMBLY_LOADS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_ASSEMBLY_LOADS = 0x8;
        /// Native symbolic value `COR_PRF_MONITOR_APPDOMAIN_LOADS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_APPDOMAIN_LOADS = 0x10;
        /// Native symbolic value `COR_PRF_MONITOR_JIT_COMPILATION`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_JIT_COMPILATION = 0x20;
        /// Native symbolic value `COR_PRF_MONITOR_EXCEPTIONS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_EXCEPTIONS = 0x40;
        /// Native symbolic value `COR_PRF_MONITOR_GC`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_GC = 0x80;
        /// Native symbolic value `COR_PRF_MONITOR_OBJECT_ALLOCATED`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_OBJECT_ALLOCATED = 0x100;
        /// Native symbolic value `COR_PRF_MONITOR_THREADS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_THREADS = 0x200;
        /// Native symbolic value `COR_PRF_MONITOR_REMOTING`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_REMOTING = 0x400;
        /// Native symbolic value `COR_PRF_MONITOR_CODE_TRANSITIONS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_CODE_TRANSITIONS = 0x800;
        /// Native symbolic value `COR_PRF_MONITOR_ENTERLEAVE`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_ENTERLEAVE = 0x1000;
        /// Native symbolic value `COR_PRF_MONITOR_CCW`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_CCW = 0x2000;
        /// Native symbolic value `COR_PRF_MONITOR_REMOTING_COOKIE`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_REMOTING_COOKIE = 0x4000 | Self::COR_PRF_MONITOR_REMOTING.bits();
        /// Native symbolic value `COR_PRF_MONITOR_REMOTING_ASYNC`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_REMOTING_ASYNC = 0x8000 | Self::COR_PRF_MONITOR_REMOTING.bits();
        /// Native symbolic value `COR_PRF_MONITOR_SUSPENDS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_SUSPENDS = 0x10000;
        /// Native symbolic value `COR_PRF_MONITOR_CACHE_SEARCHES`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_CACHE_SEARCHES = 0x20000;
        /// Native symbolic value `COR_PRF_ENABLE_REJIT`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_ENABLE_REJIT = 0x40000;
        /// Native symbolic value `COR_PRF_ENABLE_INPROC_DEBUGGING`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_ENABLE_INPROC_DEBUGGING = 0x80000;
        /// Native symbolic value `COR_PRF_ENABLE_JIT_MAPS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_ENABLE_JIT_MAPS = 0x100000;
        /// Native symbolic value `COR_PRF_DISABLE_INLINING`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_DISABLE_INLINING = 0x200000;
        /// Native symbolic value `COR_PRF_DISABLE_OPTIMIZATIONS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_DISABLE_OPTIMIZATIONS = 0x400000;
        /// Native symbolic value `COR_PRF_ENABLE_OBJECT_ALLOCATED`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_ENABLE_OBJECT_ALLOCATED = 0x800000;
        /// Native symbolic value `COR_PRF_MONITOR_CLR_EXCEPTIONS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_CLR_EXCEPTIONS = 0x1000000;
        /// Native symbolic value `COR_PRF_MONITOR_ALL`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MONITOR_ALL = 0x107ffff;
        /// Native symbolic value `COR_PRF_ENABLE_FUNCTION_ARGS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_ENABLE_FUNCTION_ARGS = 0x2000000;
        /// Native symbolic value `COR_PRF_ENABLE_FUNCTION_RETVAL`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_ENABLE_FUNCTION_RETVAL = 0x4000000;
        /// Native symbolic value `COR_PRF_ENABLE_FRAME_INFO`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_ENABLE_FRAME_INFO = 0x8000000;
        /// Native symbolic value `COR_PRF_ENABLE_STACK_SNAPSHOT`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_ENABLE_STACK_SNAPSHOT = 0x10000000;
        /// Native symbolic value `COR_PRF_USE_PROFILE_IMAGES`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_USE_PROFILE_IMAGES = 0x20000000;
        /// Native symbolic value `COR_PRF_DISABLE_TRANSPARENCY_CHECKS_UNDER_FULL_TRUST`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_DISABLE_TRANSPARENCY_CHECKS_UNDER_FULL_TRUST = 0x40000000;
        /// Native symbolic value `COR_PRF_DISABLE_ALL_NGEN_IMAGES`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_DISABLE_ALL_NGEN_IMAGES = 0x80000000;
        /// Native symbolic value `COR_PRF_ALL`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_ALL = 0x8fffffff;
        /// Native symbolic value `COR_PRF_REQUIRE_PROFILE_IMAGE`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_REQUIRE_PROFILE_IMAGE = Self::COR_PRF_USE_PROFILE_IMAGES.bits()
            | Self::COR_PRF_MONITOR_CODE_TRANSITIONS.bits()
            | Self::COR_PRF_MONITOR_ENTERLEAVE.bits();
        /// Native symbolic value `COR_PRF_ALLOWABLE_AFTER_ATTACH`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_ALLOWABLE_AFTER_ATTACH = Self::COR_PRF_MONITOR_THREADS.bits()
            | Self::COR_PRF_MONITOR_MODULE_LOADS.bits()
            | Self::COR_PRF_MONITOR_ASSEMBLY_LOADS.bits()
            | Self::COR_PRF_MONITOR_APPDOMAIN_LOADS.bits()
            | Self::COR_PRF_ENABLE_STACK_SNAPSHOT.bits()
            | Self::COR_PRF_MONITOR_GC.bits()
            | Self::COR_PRF_MONITOR_SUSPENDS.bits()
            | Self::COR_PRF_MONITOR_CLASS_LOADS.bits()
            | Self::COR_PRF_MONITOR_EXCEPTIONS.bits()
            | Self::COR_PRF_MONITOR_JIT_COMPILATION.bits()
            | Self::COR_PRF_DISABLE_INLINING.bits()
            | Self::COR_PRF_DISABLE_OPTIMIZATIONS.bits()
            | Self::COR_PRF_ENABLE_REJIT.bits();
        /// Native symbolic value `COR_PRF_ALLOWABLE_NOTIFICATION_PROFILER`: flags a notification-only profiler may set.
        const COR_PRF_ALLOWABLE_NOTIFICATION_PROFILER = Self::COR_PRF_MONITOR_FUNCTION_UNLOADS.bits()
            | Self::COR_PRF_MONITOR_CLASS_LOADS.bits()
            | Self::COR_PRF_MONITOR_MODULE_LOADS.bits()
            | Self::COR_PRF_MONITOR_ASSEMBLY_LOADS.bits()
            | Self::COR_PRF_MONITOR_APPDOMAIN_LOADS.bits()
            | Self::COR_PRF_MONITOR_JIT_COMPILATION.bits()
            | Self::COR_PRF_MONITOR_EXCEPTIONS.bits()
            | Self::COR_PRF_MONITOR_OBJECT_ALLOCATED.bits()
            | Self::COR_PRF_MONITOR_THREADS.bits()
            | Self::COR_PRF_MONITOR_CODE_TRANSITIONS.bits()
            | Self::COR_PRF_MONITOR_CCW.bits()
            | Self::COR_PRF_MONITOR_SUSPENDS.bits()
            | Self::COR_PRF_MONITOR_CACHE_SEARCHES.bits()
            | Self::COR_PRF_DISABLE_INLINING.bits()
            | Self::COR_PRF_DISABLE_OPTIMIZATIONS.bits()
            | Self::COR_PRF_ENABLE_OBJECT_ALLOCATED.bits()
            | Self::COR_PRF_MONITOR_CLR_EXCEPTIONS.bits()
            | Self::COR_PRF_ENABLE_STACK_SNAPSHOT.bits()
            | Self::COR_PRF_USE_PROFILE_IMAGES.bits()
            | Self::COR_PRF_DISABLE_ALL_NGEN_IMAGES.bits();
        /// Native symbolic value `COR_PRF_MONITOR_IMMUTABLE`: flags that may only be set during initialization.
        const COR_PRF_MONITOR_IMMUTABLE = Self::COR_PRF_MONITOR_CODE_TRANSITIONS.bits()
            | Self::COR_PRF_MONITOR_REMOTING.bits()
            | Self::COR_PRF_MONITOR_REMOTING_COOKIE.bits()
            | Self::COR_PRF_MONITOR_REMOTING_ASYNC.bits()
            | Self::COR_PRF_ENABLE_INPROC_DEBUGGING.bits()
            | Self::COR_PRF_ENABLE_JIT_MAPS.bits()
            | Self::COR_PRF_ENABLE_OBJECT_ALLOCATED.bits()
            | Self::COR_PRF_ENABLE_FUNCTION_ARGS.bits()
            | Self::COR_PRF_ENABLE_FUNCTION_RETVAL.bits()
            | Self::COR_PRF_ENABLE_FRAME_INFO.bits()
            | Self::COR_PRF_USE_PROFILE_IMAGES.bits()
            | Self::COR_PRF_DISABLE_TRANSPARENCY_CHECKS_UNDER_FULL_TRUST.bits()
            | Self::COR_PRF_DISABLE_ALL_NGEN_IMAGES.bits();
    }
}

bitflags! {
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// High-word profiling flags for `ICorProfilerInfo5::SetEventMask2` and later.
    /// A flag being defined does not guarantee that a particular runtime supports it.
    pub struct COR_PRF_HIGH_MONITOR: DWORD {
        /// Native symbolic value `COR_PRF_HIGH_MONITOR_NONE`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_HIGH_MONITOR_NONE = 0;
        /// Native symbolic value `COR_PRF_HIGH_ADD_ASSEMBLY_REFERENCES`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_HIGH_ADD_ASSEMBLY_REFERENCES = 0x1;
        /// Native symbolic value `COR_PRF_HIGH_IN_MEMORY_SYMBOLS_UPDATED`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_HIGH_IN_MEMORY_SYMBOLS_UPDATED = 0x2;
        /// Native symbolic value `COR_PRF_HIGH_MONITOR_DYNAMIC_FUNCTION_UNLOADS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_HIGH_MONITOR_DYNAMIC_FUNCTION_UNLOADS = 0x4;
        /// Native symbolic value `COR_PRF_HIGH_DISABLE_TIERED_COMPILATION`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_HIGH_DISABLE_TIERED_COMPILATION = 0x8;
        /// Native symbolic value `COR_PRF_HIGH_BASIC_GC`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_HIGH_BASIC_GC = 0x10;
        /// Native symbolic value `COR_PRF_HIGH_MONITOR_GC_MOVED_OBJECTS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_HIGH_MONITOR_GC_MOVED_OBJECTS = 0x20;
        /// Native symbolic value `COR_PRF_HIGH_REQUIRE_PROFILE_IMAGE`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_HIGH_REQUIRE_PROFILE_IMAGE = 0;
        /// Native symbolic value `COR_PRF_HIGH_MONITOR_LARGEOBJECT_ALLOCATED`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_HIGH_MONITOR_LARGEOBJECT_ALLOCATED = 0x40;
        /// Native symbolic value `COR_PRF_HIGH_MONITOR_EVENT_PIPE`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_HIGH_MONITOR_EVENT_PIPE = 0x80;
        /// Native symbolic value `COR_PRF_HIGH_MONITOR_PINNEDOBJECT_ALLOCATED`: enables pinned object allocation monitoring.
        const COR_PRF_HIGH_MONITOR_PINNEDOBJECT_ALLOCATED = 0x100;
        /// Native symbolic value `COR_PRF_HIGH_MONITOR_GC_SKIP_ALLOCATED_BY_CLASS_STATISTIC`:
        /// disables `ObjectsAllocatedByClass` while `COR_PRF_MONITOR_GC` is enabled.
        const COR_PRF_HIGH_MONITOR_GC_SKIP_ALLOCATED_BY_CLASS_STATISTIC = 0x200;
        /// Native symbolic value `COR_PRF_HIGH_ALLOWABLE_AFTER_ATTACH`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_HIGH_ALLOWABLE_AFTER_ATTACH = Self::COR_PRF_HIGH_IN_MEMORY_SYMBOLS_UPDATED.bits()
            | Self::COR_PRF_HIGH_MONITOR_DYNAMIC_FUNCTION_UNLOADS.bits()
            | Self::COR_PRF_HIGH_BASIC_GC.bits()
            | Self::COR_PRF_HIGH_MONITOR_GC_MOVED_OBJECTS.bits()
            | Self::COR_PRF_HIGH_MONITOR_LARGEOBJECT_ALLOCATED.bits()
            | Self::COR_PRF_HIGH_MONITOR_EVENT_PIPE.bits();
        /// Native symbolic value `COR_PRF_HIGH_ALLOWABLE_NOTIFICATION_PROFILER`: high flags a notification-only profiler may set.
        const COR_PRF_HIGH_ALLOWABLE_NOTIFICATION_PROFILER = Self::COR_PRF_HIGH_IN_MEMORY_SYMBOLS_UPDATED.bits()
            | Self::COR_PRF_HIGH_MONITOR_DYNAMIC_FUNCTION_UNLOADS.bits()
            | Self::COR_PRF_HIGH_DISABLE_TIERED_COMPILATION.bits()
            | Self::COR_PRF_HIGH_BASIC_GC.bits()
            | Self::COR_PRF_HIGH_MONITOR_GC_MOVED_OBJECTS.bits()
            | Self::COR_PRF_HIGH_MONITOR_LARGEOBJECT_ALLOCATED.bits()
            | Self::COR_PRF_HIGH_MONITOR_EVENT_PIPE.bits();
        /// Native symbolic value `COR_PRF_HIGH_MONITOR_IMMUTABLE`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_HIGH_MONITOR_IMMUTABLE = COR_PRF_HIGH_MONITOR::COR_PRF_HIGH_DISABLE_TIERED_COMPILATION.bits();
    }
}

#[repr(C)]
#[derive(Debug, PartialEq)]
/// Module and MethodDef identifiers returned by native method enumeration.
pub struct COR_PRF_METHOD {
    moduleId: ModuleID,
    methodId: mdMethodDef,
}
bitflags! {
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// Metadata open-mode flags controlling access, copying and ownership.
    pub struct CorOpenFlags: DWORD {
        /// Native symbolic value `ofRead`; interpret it according to the enclosing flags or API contract.
        const ofRead = 0x00000000;
        /// Native symbolic value `ofWrite`; interpret it according to the enclosing flags or API contract.
        const ofWrite = 0x00000001;
        /// Native symbolic value `ofReadWriteMask`; interpret it according to the enclosing flags or API contract.
        const ofReadWriteMask = 0x00000001;
        /// Native symbolic value `ofCopyMemory`; interpret it according to the enclosing flags or API contract.
        const ofCopyMemory = 0x00000002;
        /// Native symbolic value `ofCacheImage`; interpret it according to the enclosing flags or API contract.
        const ofCacheImage = 0x00000004;
        /// Native symbolic value `ofManifestMetadata`; interpret it according to the enclosing flags or API contract.
        const ofManifestMetadata = 0x00000008;
        /// Native symbolic value `ofReadOnly`; interpret it according to the enclosing flags or API contract.
        const ofReadOnly = 0x00000010;
        /// Native symbolic value `ofTakeOwnership`; interpret it according to the enclosing flags or API contract.
        const ofTakeOwnership = 0x00000020;
        /// Native symbolic value `ofNoTypeLib`; interpret it according to the enclosing flags or API contract.
        const ofNoTypeLib = 0x00000080;
        /// Native symbolic value `ofNoTransform`; interpret it according to the enclosing flags or API contract.
        const ofNoTransform = 0x00001000;
        /// Native symbolic value `ofReserved1`; interpret it according to the enclosing flags or API contract.
        const ofReserved1 = 0x00000100;
        /// Native symbolic value `ofReserved2`; interpret it according to the enclosing flags or API contract.
        const ofReserved2 = 0x00000200;
        /// Native symbolic value `ofReserved`; interpret it according to the enclosing flags or API contract.
        const ofReserved = 0xffffff40;
    }
}

// Modified: open native integer values avoid invalid Rust enum discriminants.
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Native stack-snapshot options for register context and architecture-specific walking.
/// Unknown integer values are representable; callers must check values before interpreting them.
pub struct COR_PRF_SNAPSHOT_INFO(pub u32);
impl COR_PRF_SNAPSHOT_INFO {
    /// Native symbolic value `COR_PRF_SNAPSHOT_DEFAULT`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_SNAPSHOT_DEFAULT: Self = Self(0x0);
    /// Native symbolic value `COR_PRF_SNAPSHOT_REGISTER_CONTEXT`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_SNAPSHOT_REGISTER_CONTEXT: Self = Self(0x1);
    /// Native symbolic value `COR_PRF_SNAPSHOT_X86_OPTIMIZED`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_SNAPSHOT_X86_OPTIMIZED: Self = Self(0x2);
}
bitflags! {
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// Properties of a loaded module reported by the runtime.
    pub struct COR_PRF_MODULE_FLAGS: DWORD {
        /// Native symbolic value `COR_PRF_MODULE_DISK`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MODULE_DISK = 0x1;
        /// Native symbolic value `COR_PRF_MODULE_NGEN`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MODULE_NGEN = 0x2;
        /// Native symbolic value `COR_PRF_MODULE_DYNAMIC`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MODULE_DYNAMIC = 0x4;
        /// Native symbolic value `COR_PRF_MODULE_COLLECTIBLE`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MODULE_COLLECTIBLE = 0x8;
        /// Native symbolic value `COR_PRF_MODULE_RESOURCE`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MODULE_RESOURCE = 0x10;
        /// Native symbolic value `COR_PRF_MODULE_FLAT_LAYOUT`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MODULE_FLAT_LAYOUT = 0x20;
        /// Native symbolic value `COR_PRF_MODULE_WINDOWS_RUNTIME`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_MODULE_WINDOWS_RUNTIME = 0x40;
    }
}
bitflags! {
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// Native ReJIT request options controlling inlining behavior.
    pub struct COR_PRF_REJIT_FLAGS: DWORD {
        /// Native symbolic value `COR_PRF_REJIT_BLOCK_INLINING`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_REJIT_BLOCK_INLINING = 0x1;
        /// Native symbolic value `COR_PRF_REJIT_INLINING_CALLBACKS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_REJIT_INLINING_CALLBACKS = 0x2;
    }
}
bitflags! {
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// Code generation options for `ICorProfilerFunctionControl::SetCodegenFlags` during ReJIT.
    pub struct COR_PRF_CODEGEN_FLAGS: DWORD {
        /// Native symbolic value `COR_PRF_CODEGEN_DISABLE_INLINING`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_CODEGEN_DISABLE_INLINING = 0x1;
        /// Native symbolic value `COR_PRF_CODEGEN_DISABLE_ALL_OPTIMIZATIONS`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_CODEGEN_DISABLE_ALL_OPTIMIZATIONS = 0x2;
        /// Native symbolic value `COR_PRF_CODEGEN_DEBUG_INFO`; the native value combines both other flags.
        const COR_PRF_CODEGEN_DEBUG_INFO = 0x3;
    }
}
bitflags! {
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// Properties of an object being queued for finalization.
    pub struct COR_PRF_FINALIZER_FLAGS: DWORD {
        /// Native symbolic value `COR_PRF_FINALIZER_CRITICAL`; interpret it according to the enclosing flags or API contract.
        const COR_PRF_FINALIZER_CRITICAL = 0x1;
    }
}
// Modified: open native integer values avoid invalid Rust enum discriminants.
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Options selecting exact or estimated metadata serialization size.
/// Unknown integer values are representable; callers must check values before interpreting them.
pub struct CorSaveSize(pub u32);
impl CorSaveSize {
    /// Find exact save size, accurate but slower.
    pub const cssAccurate: Self = Self(0x0000); // Find exact save size, accurate but slower.
    /// Estimate save size, may pad estimate, but faster.
    pub const cssQuick: Self = Self(0x0001); // Estimate save size, may pad estimate, but faster.
    /// remove all of the CAs of discardable types
    pub const cssDiscardTransientCAs: Self = Self(0x0002); // remove all of the CAs of discardable types
}
#[repr(C)]
#[derive(Debug, PartialEq)]
/// Borrowed constructor token and custom-attribute blob for a declarative security attribute.
pub struct COR_SECATTR {
    tkCtor: mdMemberRef,             // Ref to constructor of security attribute.
    pCustomAttribute: *const c_void, // Blob describing ctor args and field/property values.
    cbCustomAttribute: ULONG,        // Length of the above blob.
}
bitflags! {
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// Field definition attributes, including access and storage modifiers.
    pub struct CorFieldAttr: DWORD {
        // member access mask - Use this mask to retrieve accessibility information.
        /// Native symbolic value `fdFieldAccessMask`; interpret it according to the enclosing flags or API contract.
        const fdFieldAccessMask           =   0x0007;
        /// Member not referenceable.
        const fdPrivateScope              =   0x0000;     // Member not referenceable.
        /// Accessible only by the parent type.
        const fdPrivate                   =   0x0001;     // Accessible only by the parent type.
        /// Accessible by sub-types only in this Assembly.
        const fdFamANDAssem               =   0x0002;     // Accessible by sub-types only in this Assembly.
        /// Accessibly by anyone in the Assembly.
        const fdAssembly                  =   0x0003;     // Accessibly by anyone in the Assembly.
        /// Accessible only by type and sub-types.
        const fdFamily                    =   0x0004;     // Accessible only by type and sub-types.
        /// Accessibly by sub-types anywhere, plus anyone in assembly.
        const fdFamORAssem                =   0x0005;     // Accessibly by sub-types anywhere, plus anyone in assembly.
        /// Accessibly by anyone who has visibility to this scope.
        const fdPublic                    =   0x0006;     // Accessibly by anyone who has visibility to this scope.
        // end member access mask

        // field contract attributes.
        /// Defined on type, else per instance.
        const fdStatic                    =   0x0010;     // Defined on type, else per instance.
        /// Field may only be initialized, not written to after init.
        const fdInitOnly                  =   0x0020;     // Field may only be initialized, not written to after init.
        /// Value is compile time constant.
        const fdLiteral                   =   0x0040;     // Value is compile time constant.
        /// Field does not have to be serialized when type is remoted.
        const fdNotSerialized             =   0x0080;     // Field does not have to be serialized when type is remoted.

        /// field is special.  Name describes how.
        const fdSpecialName               =   0x0200;     // field is special.  Name describes how.

        // interop attributes
        /// Implementation is forwarded through pinvoke.
        const fdPinvokeImpl               =   0x2000;     // Implementation is forwarded through pinvoke.

        // Reserved flags for runtime use only.
        /// Native symbolic value `fdReservedMask`; interpret it according to the enclosing flags or API contract.
        const fdReservedMask              =   0x9500;
        /// Runtime(metadata internal APIs) should check name encoding.
        const fdRTSpecialName             =   0x0400;     // Runtime(metadata internal APIs) should check name encoding.
        /// Field has marshalling information.
        const fdHasFieldMarshal           =   0x1000;     // Field has marshalling information.
        /// Field has default.
        const fdHasDefault                =   0x8000;     // Field has default.
        /// Field has RVA.
        const fdHasFieldRVA               =   0x0100;     // Field has RVA.
    }
}
bitflags! {
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// Method definition attributes, including access, dispatch and implementation modifiers.
    pub struct CorMethodAttr: DWORD {
        // member access mask - Use this mask to retrieve accessibility information.
        /// Native symbolic value `mdMemberAccessMask`; interpret it according to the enclosing flags or API contract.
        const mdMemberAccessMask          =   0x0007;
        /// Member not referenceable.
        const mdPrivateScope              =   0x0000;     // Member not referenceable.
        /// Accessible only by the parent type.
        const mdPrivate                   =   0x0001;     // Accessible only by the parent type.
        /// Accessible by sub-types only in this Assembly.
        const mdFamANDAssem               =   0x0002;     // Accessible by sub-types only in this Assembly.
        /// Accessibly by anyone in the Assembly.
        const mdAssem                     =   0x0003;     // Accessibly by anyone in the Assembly.
        /// Accessible only by type and sub-types.
        const mdFamily                    =   0x0004;     // Accessible only by type and sub-types.
        /// Accessibly by sub-types anywhere, plus anyone in assembly.
        const mdFamORAssem                =   0x0005;     // Accessibly by sub-types anywhere, plus anyone in assembly.
        /// Accessibly by anyone who has visibility to this scope.
        const mdPublic                    =   0x0006;     // Accessibly by anyone who has visibility to this scope.
        // end member access mask

        // method contract attributes.
        /// Defined on type, else per instance.
        const mdStatic                    =   0x0010;     // Defined on type, else per instance.
        /// Method may not be overridden.
        const mdFinal                     =   0x0020;     // Method may not be overridden.
        /// Method virtual.
        const mdVirtual                   =   0x0040;     // Method virtual.
        /// Method hides by name+sig, else just by name.
        const mdHideBySig                 =   0x0080;     // Method hides by name+sig, else just by name.

        // vtable layout mask - Use this mask to retrieve vtable attributes.
        /// Native symbolic value `mdVtableLayoutMask`; interpret it according to the enclosing flags or API contract.
        const mdVtableLayoutMask          =   0x0100;
        /// The default.
        const mdReuseSlot                 =   0x0000;     // The default.
        /// Method always gets a new slot in the vtable.
        const mdNewSlot                   =   0x0100;     // Method always gets a new slot in the vtable.
        // end vtable layout mask

        // method implementation attributes.
        /// Overridability is the same as the visibility.
        const mdCheckAccessOnOverride     =   0x0200;     // Overridability is the same as the visibility.
        /// Method does not provide an implementation.
        const mdAbstract                  =   0x0400;     // Method does not provide an implementation.
        /// Method is special.  Name describes how.
        const mdSpecialName               =   0x0800;     // Method is special.  Name describes how.

        // interop attributes
        /// Implementation is forwarded through pinvoke.
        const mdPinvokeImpl               =   0x2000;     // Implementation is forwarded through pinvoke.
        /// Managed method exported via thunk to unmanaged code.
        const mdUnmanagedExport           =   0x0008;     // Managed method exported via thunk to unmanaged code.

        // Reserved flags for runtime use only.
        /// Native symbolic value `mdReservedMask`; interpret it according to the enclosing flags or API contract.
        const mdReservedMask              =   0xd000;
        /// Runtime should check name encoding.
        const mdRTSpecialName             =   0x1000;     // Runtime should check name encoding.
        /// Method has security associate with it.
        const mdHasSecurity               =   0x4000;     // Method has security associate with it.
        /// Method calls another method containing security code.
        const mdRequireSecObject          =   0x8000;     // Method calls another method containing security code.
    }
}
bitflags! {
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// Method implementation flags stored in metadata.
    pub struct CorMethodImpl: DWORD {
        // code impl mask
        /// Flags about code type.
        const miCodeTypeMask       =   0x0003;   // Flags about code type.
        /// Method impl is IL.
        const miIL                 =   0x0000;   // Method impl is IL.
        /// Method impl is native.
        const miNative             =   0x0001;   // Method impl is native.
        /// Method impl is OPTIL
        const miOPTIL              =   0x0002;   // Method impl is OPTIL
        /// Method impl is provided by the runtime.
        const miRuntime            =   0x0003;   // Method impl is provided by the runtime.
        // end code impl mask

        // managed mask
        /// Flags specifying whether the code is managed or unmanaged.
        const miManagedMask        =   0x0004;   // Flags specifying whether the code is managed or unmanaged.
        /// Method impl is unmanaged, otherwise managed.
        const miUnmanaged          =   0x0004;   // Method impl is unmanaged, otherwise managed.
        /// Method impl is managed.
        const miManaged            =   0x0000;   // Method impl is managed.
        // end managed mask

        // implementation info and interop
        /// Indicates method is defined; used primarily in merge scenarios.
        const miForwardRef         =   0x0010;   // Indicates method is defined; used primarily in merge scenarios.
        /// Indicates method sig is not to be mangled to do HRESULT conversion.
        const miPreserveSig        =   0x0080;   // Indicates method sig is not to be mangled to do HRESULT conversion.

        /// Reserved for internal use.
        const miInternalCall       =   0x1000;   // Reserved for internal use.

        /// Method is single threaded through the body.
        const miSynchronized       =   0x0020;   // Method is single threaded through the body.
        /// Method may not be inlined.
        const miNoInlining         =   0x0008;   // Method may not be inlined.
        /// Method should be inlined if possible.
        const miAggressiveInlining =   0x0100;   // Method should be inlined if possible.
        /// Method may not be optimized.
        const miNoOptimization     =   0x0040;   // Method may not be optimized.
        /// Method may contain hot code and should be aggressively optimized.
        const miAggressiveOptimization = 0x0200; // Method may contain hot code and should be aggressively optimized.

        // These are the flags that are allowed in MethodImplAttribute's Value
        // property. This should include everything above except the code impl
        // flags (which are used for MethodImplAttribute's MethodCodeType field).
        /// Native symbolic value `miUserMask`; interpret it according to the enclosing flags or API contract.
        const miUserMask = Self::miManagedMask.bits()
            | Self::miForwardRef.bits()
            | Self::miPreserveSig.bits()
            | Self::miInternalCall.bits()
            | Self::miSynchronized.bits()
            | Self::miNoInlining.bits()
            | Self::miAggressiveInlining.bits()
            | Self::miNoOptimization.bits()
            | Self::miAggressiveOptimization.bits();

        /// Range check value
        const miMaxMethodImplVal   =   0xffff;   // Range check value
    }
}
bitflags! {
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// P/Invoke mapping flags for native calling convention, character encoding and name matching.
    pub struct CorPinvokeMap: DWORD {
        /// Pinvoke is to use the member name as specified.
        const pmNoMangle          = 0x0001;   // Pinvoke is to use the member name as specified.

        // Use this mask to retrieve the CharSet information.
        /// Native symbolic value `pmCharSetMask`; interpret it according to the enclosing flags or API contract.
        const pmCharSetMask       = 0x0006;
        /// Native symbolic value `pmCharSetNotSpec`; interpret it according to the enclosing flags or API contract.
        const pmCharSetNotSpec    = 0x0000;
        /// Native symbolic value `pmCharSetAnsi`; interpret it according to the enclosing flags or API contract.
        const pmCharSetAnsi       = 0x0002;
        /// Native symbolic value `pmCharSetUnicode`; interpret it according to the enclosing flags or API contract.
        const pmCharSetUnicode    = 0x0004;
        /// Native symbolic value `pmCharSetAuto`; interpret it according to the enclosing flags or API contract.
        const pmCharSetAuto       = 0x0006;

        /// Native symbolic value `pmBestFitUseAssem`; interpret it according to the enclosing flags or API contract.
        const pmBestFitUseAssem   = 0x0000;
        /// Native symbolic value `pmBestFitEnabled`; interpret it according to the enclosing flags or API contract.
        const pmBestFitEnabled    = 0x0010;
        /// Native symbolic value `pmBestFitDisabled`; interpret it according to the enclosing flags or API contract.
        const pmBestFitDisabled   = 0x0020;
        /// Native symbolic value `pmBestFitMask`; interpret it according to the enclosing flags or API contract.
        const pmBestFitMask       = 0x0030;

        /// Native symbolic value `pmThrowOnUnmappableCharUseAssem`; interpret it according to the enclosing flags or API contract.
        const pmThrowOnUnmappableCharUseAssem   = 0x0000;
        /// Native symbolic value `pmThrowOnUnmappableCharEnabled`; interpret it according to the enclosing flags or API contract.
        const pmThrowOnUnmappableCharEnabled    = 0x1000;
        /// Native symbolic value `pmThrowOnUnmappableCharDisabled`; interpret it according to the enclosing flags or API contract.
        const pmThrowOnUnmappableCharDisabled   = 0x2000;
        /// Native symbolic value `pmThrowOnUnmappableCharMask`; interpret it according to the enclosing flags or API contract.
        const pmThrowOnUnmappableCharMask       = 0x3000;

        /// Information about target function. Not relevant for fields.
        const pmSupportsLastError = 0x0040;   // Information about target function. Not relevant for fields.

        // None of the calling convention flags is relevant for fields.
        /// Native symbolic value `pmCallConvMask`; interpret it according to the enclosing flags or API contract.
        const pmCallConvMask      = 0x0700;
        /// Pinvoke will use native callconv appropriate to target windows platform.
        const pmCallConvWinapi    = 0x0100;   // Pinvoke will use native callconv appropriate to target windows platform.
        /// Native symbolic value `pmCallConvCdecl`; interpret it according to the enclosing flags or API contract.
        const pmCallConvCdecl     = 0x0200;
        /// Native symbolic value `pmCallConvStdcall`; interpret it according to the enclosing flags or API contract.
        const pmCallConvStdcall   = 0x0300;
        /// In M9, pinvoke will raise exception.
        const pmCallConvThiscall  = 0x0400;   // In M9, pinvoke will raise exception.
        /// Native symbolic value `pmCallConvFastcall`; interpret it according to the enclosing flags or API contract.
        const pmCallConvFastcall  = 0x0500;

        /// Native symbolic value `pmMaxValue`; interpret it according to the enclosing flags or API contract.
        const pmMaxValue          = 0xFFFF;
    }
}

/// Native symbolic value `E_NOINTERFACE`; interpret it according to the enclosing flags or API contract.
pub const E_NOINTERFACE: HRESULT = 0x8000_4002;
/// Native symbolic value `E_OUTOFMEMORY`; interpret it according to the enclosing flags or API contract.
pub const E_OUTOFMEMORY: HRESULT = 0x8007_000E;
/// Native symbolic value `CLASS_E_NOAGGREGATION`; interpret it according to the enclosing flags or API contract.
pub const CLASS_E_NOAGGREGATION: HRESULT = 0x8004_0110;
/// Native symbolic value `E_FAIL`; interpret it according to the enclosing flags or API contract.
pub const E_FAIL: HRESULT = 0x8000_4005;
/// Native symbolic value `COR_E_INVALIDPROGRAM`; interpret it according to the enclosing flags or API contract.
pub const COR_E_INVALIDPROGRAM: HRESULT = 0x8013_153A;
/// Native symbolic value `COR_E_INVALIDOPERATION`; interpret it according to the enclosing flags or API contract.
pub const COR_E_INVALIDOPERATION: HRESULT = 0x8013_1509;
/// Native symbolic value `COR_E_INDEXOUTOFRANGE`; interpret it according to the enclosing flags or API contract.
pub const COR_E_INDEXOUTOFRANGE: HRESULT = 0x8;
/// record not found on lookup
pub const CLDB_E_RECORD_NOTFOUND: HRESULT = 0x80131130;

bitflags! {
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// Assembly identity and content flags stored in metadata.
    pub struct CorAssemblyFlags: DWORD {
        /// Native symbolic value `afPublicKey`; interpret it according to the enclosing flags or API contract.
        const afPublicKey             =   0x0001;
        /// Native symbolic value `afPA_None`; interpret it according to the enclosing flags or API contract.
        const afPA_None               =   0x0000;
        /// Native symbolic value `afPA_MSIL`; interpret it according to the enclosing flags or API contract.
        const afPA_MSIL               =   0x0010;
        /// Native symbolic value `afPA_x86`; interpret it according to the enclosing flags or API contract.
        const afPA_x86                =   0x0020;
        /// Native symbolic value `afPA_IA64`; interpret it according to the enclosing flags or API contract.
        const afPA_IA64               =   0x0030;
        /// Native symbolic value `afPA_AMD64`; interpret it according to the enclosing flags or API contract.
        const afPA_AMD64              =   0x0040;
        /// Native symbolic value `afPA_ARM`; interpret it according to the enclosing flags or API contract.
        const afPA_ARM                =   0x0050;
        /// Native symbolic value `afPA_NoPlatform`; interpret it according to the enclosing flags or API contract.
        const afPA_NoPlatform         =   0x0070;
        /// Native symbolic value `afPA_Specified`; interpret it according to the enclosing flags or API contract.
        const afPA_Specified          =   0x0080;
        /// Native symbolic value `afPA_Mask`; interpret it according to the enclosing flags or API contract.
        const afPA_Mask               =   0x0070;
        /// Native symbolic value `afPA_FullMask`; interpret it according to the enclosing flags or API contract.
        const afPA_FullMask           =   0x00F0;
        /// Native symbolic value `afPA_Shift`; interpret it according to the enclosing flags or API contract.
        const afPA_Shift              =   0x0004;

        /// Native symbolic value `afEnableJITcompileTracking`; interpret it according to the enclosing flags or API contract.
        const afEnableJITcompileTracking  =   0x8000;
        /// Native symbolic value `afDisableJITcompileOptimizer`; interpret it according to the enclosing flags or API contract.
        const afDisableJITcompileOptimizer=   0x4000;

        /// Native symbolic value `afRetargetable`; interpret it according to the enclosing flags or API contract.
        const afRetargetable          =   0x0100;
        /// Native symbolic value `afContentType_Default`; interpret it according to the enclosing flags or API contract.
        const afContentType_Default        =   0x0000;
        /// Native symbolic value `afContentType_WindowsRuntime`; interpret it according to the enclosing flags or API contract.
        const afContentType_WindowsRuntime =   0x0200;
        /// Native symbolic value `afContentType_Mask`; interpret it according to the enclosing flags or API contract.
        const afContentType_Mask           =   0x0E00;
    }
}

bitflags! {
    /// Contains values that indicate type metadata.
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct CorTypeAttr: DWORD {
        /// Used for type visibility information.
        const tdVisibilityMask        =   0x00000007;
        /// Specifies that the type is not in public scope.
        const tdNotPublic             =   0x00000000;
        /// Specifies that the type is in public scope.
        const tdPublic                =   0x00000001;
        /// Specifies that the type is nested with public visibility.
        const tdNestedPublic          =   0x00000002;
        /// Specifies that the type is nested with private visibility.
        const tdNestedPrivate         =   0x00000003;
        /// Native symbolic value `tdNestedFamily`; interpret it according to the enclosing flags or API contract.
        const tdNestedFamily          =   0x00000004;
        /// Native symbolic value `tdNestedAssembly`; interpret it according to the enclosing flags or API contract.
        const tdNestedAssembly        =   0x00000005;
        /// Native symbolic value `tdNestedFamANDAssem`; interpret it according to the enclosing flags or API contract.
        const tdNestedFamANDAssem     =   0x00000006;
        /// Native symbolic value `tdNestedFamORAssem`; interpret it according to the enclosing flags or API contract.
        const tdNestedFamORAssem      =   0x00000007;

        /// Native symbolic value `tdLayoutMask`; interpret it according to the enclosing flags or API contract.
        const tdLayoutMask            =   0x00000018;
        /// Native symbolic value `tdAutoLayout`; interpret it according to the enclosing flags or API contract.
        const tdAutoLayout            =   0x00000000;
        /// Native symbolic value `tdSequentialLayout`; interpret it according to the enclosing flags or API contract.
        const tdSequentialLayout      =   0x00000008;
        /// Native symbolic value `tdExplicitLayout`; interpret it according to the enclosing flags or API contract.
        const tdExplicitLayout        =   0x00000010;

        /// Native symbolic value `tdClassSemanticsMask`; interpret it according to the enclosing flags or API contract.
        const tdClassSemanticsMask    =   0x00000020;
        /// Native symbolic value `tdClass`; interpret it according to the enclosing flags or API contract.
        const tdClass                 =   0x00000000;
        /// Native symbolic value `tdInterface`; interpret it according to the enclosing flags or API contract.
        const tdInterface             =   0x00000020;

        /// Native symbolic value `tdAbstract`; interpret it according to the enclosing flags or API contract.
        const tdAbstract              =   0x00000080;
        /// Native symbolic value `tdSealed`; interpret it according to the enclosing flags or API contract.
        const tdSealed                =   0x00000100;
        /// Native symbolic value `tdSpecialName`; interpret it according to the enclosing flags or API contract.
        const tdSpecialName           =   0x00000400;

        /// Native symbolic value `tdImport`; interpret it according to the enclosing flags or API contract.
        const tdImport                =   0x00001000;
        /// Native symbolic value `tdSerializable`; interpret it according to the enclosing flags or API contract.
        const tdSerializable          =   0x00002000;
        /// Native symbolic value `tdWindowsRuntime`; interpret it according to the enclosing flags or API contract.
        const tdWindowsRuntime        =   0x00004000;

        /// Native symbolic value `tdStringFormatMask`; interpret it according to the enclosing flags or API contract.
        const tdStringFormatMask      =   0x00030000;
        /// Native symbolic value `tdAnsiClass`; interpret it according to the enclosing flags or API contract.
        const tdAnsiClass             =   0x00000000;
        /// Native symbolic value `tdUnicodeClass`; interpret it according to the enclosing flags or API contract.
        const tdUnicodeClass          =   0x00010000;
        /// Native symbolic value `tdAutoClass`; interpret it according to the enclosing flags or API contract.
        const tdAutoClass             =   0x00020000;
        /// Native symbolic value `tdCustomFormatClass`; interpret it according to the enclosing flags or API contract.
        const tdCustomFormatClass     =   0x00030000;
        /// Native symbolic value `tdCustomFormatMask`; interpret it according to the enclosing flags or API contract.
        const tdCustomFormatMask      =   0x00C00000;

        /// Native symbolic value `tdBeforeFieldInit`; interpret it according to the enclosing flags or API contract.
        const tdBeforeFieldInit       =   0x00100000;
        /// Native symbolic value `tdForwarder`; interpret it according to the enclosing flags or API contract.
        const tdForwarder             =   0x00200000;

        /// Native symbolic value `tdReservedMask`; interpret it according to the enclosing flags or API contract.
        const tdReservedMask          =   0x00040800;
        /// Native symbolic value `tdRTSpecialName`; interpret it according to the enclosing flags or API contract.
        const tdRTSpecialName         =   0x00000800;
        /// Native symbolic value `tdHasSecurity`; interpret it according to the enclosing flags or API contract.
        const tdHasSecurity           =   0x00040000;
    }
}

bitflags! {
    /// Type of metadata token.
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct CorTokenType: DWORD {
        /// Native symbolic value `mdtModule`; interpret it according to the enclosing flags or API contract.
        const mdtModule                       = 0x00000000;
        /// Native symbolic value `mdtTypeRef`; interpret it according to the enclosing flags or API contract.
        const mdtTypeRef                      = 0x01000000;
        /// Native symbolic value `mdtTypeDef`; interpret it according to the enclosing flags or API contract.
        const mdtTypeDef                      = 0x02000000;
        /// Native symbolic value `mdtFieldDef`; interpret it according to the enclosing flags or API contract.
        const mdtFieldDef                     = 0x04000000;
        /// Native symbolic value `mdtMethodDef`; interpret it according to the enclosing flags or API contract.
        const mdtMethodDef                    = 0x06000000;
        /// Native symbolic value `mdtParamDef`; interpret it according to the enclosing flags or API contract.
        const mdtParamDef                     = 0x08000000;
        /// Native symbolic value `mdtInterfaceImpl`; interpret it according to the enclosing flags or API contract.
        const mdtInterfaceImpl                = 0x09000000;
        /// Native symbolic value `mdtMemberRef`; interpret it according to the enclosing flags or API contract.
        const mdtMemberRef                    = 0x0a000000;
        /// Native symbolic value `mdtCustomAttribute`; interpret it according to the enclosing flags or API contract.
        const mdtCustomAttribute              = 0x0c000000;
        /// Native symbolic value `mdtPermission`; interpret it according to the enclosing flags or API contract.
        const mdtPermission                   = 0x0e000000;
        /// Native symbolic value `mdtSignature`; interpret it according to the enclosing flags or API contract.
        const mdtSignature                    = 0x11000000;
        /// Native symbolic value `mdtEvent`; interpret it according to the enclosing flags or API contract.
        const mdtEvent                        = 0x14000000;
        /// Native symbolic value `mdtProperty`; interpret it according to the enclosing flags or API contract.
        const mdtProperty                     = 0x17000000;
        /// Native symbolic value `mdtModuleRef`; interpret it according to the enclosing flags or API contract.
        const mdtModuleRef                    = 0x1a000000;
        /// Native symbolic value `mdtTypeSpec`; interpret it according to the enclosing flags or API contract.
        const mdtTypeSpec                     = 0x1b000000;
        /// Native symbolic value `mdtAssembly`; interpret it according to the enclosing flags or API contract.
        const mdtAssembly                     = 0x20000000;
        /// Native symbolic value `mdtAssemblyRef`; interpret it according to the enclosing flags or API contract.
        const mdtAssemblyRef                  = 0x23000000;
        /// Native symbolic value `mdtFile`; interpret it according to the enclosing flags or API contract.
        const mdtFile                         = 0x26000000;
        /// Native symbolic value `mdtExportedType`; interpret it according to the enclosing flags or API contract.
        const mdtExportedType                 = 0x27000000;
        /// Native symbolic value `mdtManifestResource`; interpret it according to the enclosing flags or API contract.
        const mdtManifestResource             = 0x28000000;
        /// Native symbolic value `mdtGenericParam`; interpret it according to the enclosing flags or API contract.
        const mdtGenericParam                 = 0x2a000000;
        /// Native symbolic value `mdtMethodSpec`; interpret it according to the enclosing flags or API contract.
        const mdtMethodSpec                   = 0x2b000000;
        /// Native symbolic value `mdtGenericParamConstraint`; interpret it according to the enclosing flags or API contract.
        const mdtGenericParamConstraint       = 0x2c000000;
        /// Native symbolic value `mdtString`; interpret it according to the enclosing flags or API contract.
        const mdtString                       = 0x70000000;
        /// Native symbolic value `mdtName`; interpret it according to the enclosing flags or API contract.
        const mdtName                         = 0x71000000;
        /// Native symbolic value `mdtBaseType`; interpret it according to the enclosing flags or API contract.
        const mdtBaseType                     = 0x72000000;
    }
}

bitflags! {
    /// Method calling convention
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct CorCallingConvention : COR_SIGNATURE {
        /// Indicates a default calling convention.
        const IMAGE_CEE_CS_CALLCONV_DEFAULT = 0x0;
        /// Indicates that the method takes a variable number of parameters.
        const IMAGE_CEE_CS_CALLCONV_VARARG = 0x5;
        /// Indicates that the call is to a field.
        const IMAGE_CEE_CS_CALLCONV_FIELD = 0x6;
        /// Indicates that the call is to a local method.
        const IMAGE_CEE_CS_CALLCONV_LOCAL_SIG = 0x7;
        /// Indicates that the call is to a property.
        const IMAGE_CEE_CS_CALLCONV_PROPERTY = 0x8;
        /// Indicates that the call is unmanaged.
        const IMAGE_CEE_CS_CALLCONV_UNMANAGED = 0x9;
        /// Indicates a generic method instantiation.
        const IMAGE_CEE_CS_CALLCONV_GENERICINST = 0xa;
        /// Indicates a 64-bit PInvoke call to a method that takes a variable number of parameters.
        const IMAGE_CEE_CS_CALLCONV_NATIVEVARARG = 0xb;
        /// Describes an invalid 4-bit value.
        const IMAGE_CEE_CS_CALLCONV_MAX = 0xc;
        /// Indicates that the calling convention is described by the bottom four bits.
        const IMAGE_CEE_CS_CALLCONV_MASK = 0x0f;
        /// Indicates that the top bit describes a 'this' parameter.
        const IMAGE_CEE_CS_CALLCONV_HASTHIS = 0x20;
        /// Indicates that a 'this' parameter is explicitly described in the signature.
        const IMAGE_CEE_CS_CALLCONV_EXPLICITTHIS = 0x40;
        /// Indicates a generic method signature with an explicit number of type arguments.
        /// This precedes an ordinary parameter count.
        const IMAGE_CEE_CS_CALLCONV_GENERIC = 0x10;
    }
}

impl CorCallingConvention {
    /// Whether the calling convention is generic
    pub fn is_generic(&self) -> bool {
        self.contains(CorCallingConvention::IMAGE_CEE_CS_CALLCONV_GENERIC)
    }
}

// Native profiling types from dotnet/runtime db819c2bdb5aa4c2efc4de8d935de245dd100e36 corprof.idl.
// .NET Foundation and contributors. MIT license; see NOTICE and LICENSE-DOTNET-MIT.
/// Opaque pointer-sized EventPipe provider identifier.
pub type EVENTPIPE_PROVIDER = usize;
/// Opaque pointer-sized EventPipe event identifier.
pub type EVENTPIPE_EVENT = usize;
/// Opaque 64-bit EventPipe session identifier.
pub type EVENTPIPE_SESSION = u64;
/// Borrowed pointer to a GUID, used for EventPipe activity identifiers.
pub type LPCGUID = *const GUID;
/// CLR/PAL scalar alias represented by `u8` on every supported target.
pub type UINT8 = u8;
/// CLR/PAL scalar alias represented by `u32` on every supported target.
pub type UINT32 = u32;
/// CLR/PAL scalar alias represented by `u64` on every supported target.
pub type UINT64 = u64;
/// Runtime-owned object-handle identifier. Use the CLR handle APIs to create, inspect and destroy it.
pub type ObjectHandleID = *mut *mut c_void;
/// Native object-handle strength code for `ICorProfilerInfo13::CreateHandle`.
pub type COR_PRF_HANDLE_TYPE = u32;
/// Native symbolic value `COR_PRF_HANDLE_TYPE_WEAK`; interpret it according to the enclosing flags or API contract.
pub const COR_PRF_HANDLE_TYPE_WEAK: u32 = 1;
/// Native symbolic value `COR_PRF_HANDLE_TYPE_STRONG`; interpret it according to the enclosing flags or API contract.
pub const COR_PRF_HANDLE_TYPE_STRONG: u32 = 2;
/// Native symbolic value `COR_PRF_HANDLE_TYPE_PINNED`; interpret it according to the enclosing flags or API contract.
pub const COR_PRF_HANDLE_TYPE_PINNED: u32 = 3;
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Native EventPipe parameter type codes for `COR_PRF_EVENTPIPE_PARAM_DESC::type`.
/// Unknown integer values are representable; callers must check values before interpreting them.
pub struct COR_PRF_EVENTPIPE_PARAM_TYPE(pub u32);
impl COR_PRF_EVENTPIPE_PARAM_TYPE {
    /// Native symbolic value `COR_PRF_EVENTPIPE_OBJECT`: an instance that is not a value type.
    pub const COR_PRF_EVENTPIPE_OBJECT: Self = Self(1);
    /// Native symbolic value `COR_PRF_EVENTPIPE_BOOLEAN`: a Boolean.
    pub const COR_PRF_EVENTPIPE_BOOLEAN: Self = Self(3);
    /// Native symbolic value `COR_PRF_EVENTPIPE_CHAR`: a UTF-16 character.
    pub const COR_PRF_EVENTPIPE_CHAR: Self = Self(4);
    /// Native symbolic value `COR_PRF_EVENTPIPE_SBYTE`: a signed 8-bit integer.
    pub const COR_PRF_EVENTPIPE_SBYTE: Self = Self(5);
    /// Native symbolic value `COR_PRF_EVENTPIPE_BYTE`: an unsigned 8-bit integer.
    pub const COR_PRF_EVENTPIPE_BYTE: Self = Self(6);
    /// Native symbolic value `COR_PRF_EVENTPIPE_INT16`: a signed 16-bit integer.
    pub const COR_PRF_EVENTPIPE_INT16: Self = Self(7);
    /// Native symbolic value `COR_PRF_EVENTPIPE_UINT16`: an unsigned 16-bit integer.
    pub const COR_PRF_EVENTPIPE_UINT16: Self = Self(8);
    /// Native symbolic value `COR_PRF_EVENTPIPE_INT32`: a signed 32-bit integer.
    pub const COR_PRF_EVENTPIPE_INT32: Self = Self(9);
    /// Native symbolic value `COR_PRF_EVENTPIPE_UINT32`: an unsigned 32-bit integer.
    pub const COR_PRF_EVENTPIPE_UINT32: Self = Self(10);
    /// Native symbolic value `COR_PRF_EVENTPIPE_INT64`: a signed 64-bit integer.
    pub const COR_PRF_EVENTPIPE_INT64: Self = Self(11);
    /// Native symbolic value `COR_PRF_EVENTPIPE_UINT64`: an unsigned 64-bit integer.
    pub const COR_PRF_EVENTPIPE_UINT64: Self = Self(12);
    /// Native symbolic value `COR_PRF_EVENTPIPE_SINGLE`: an IEEE 32-bit float.
    pub const COR_PRF_EVENTPIPE_SINGLE: Self = Self(13);
    /// Native symbolic value `COR_PRF_EVENTPIPE_DOUBLE`: an IEEE 64-bit float.
    pub const COR_PRF_EVENTPIPE_DOUBLE: Self = Self(14);
    /// Native symbolic value `COR_PRF_EVENTPIPE_DECIMAL`: a .NET decimal.
    pub const COR_PRF_EVENTPIPE_DECIMAL: Self = Self(15);
    /// Native symbolic value `COR_PRF_EVENTPIPE_DATETIME`: a .NET DateTime.
    pub const COR_PRF_EVENTPIPE_DATETIME: Self = Self(16);
    /// Native symbolic value `COR_PRF_EVENTPIPE_GUID`: a GUID.
    pub const COR_PRF_EVENTPIPE_GUID: Self = Self(17);
    /// Native symbolic value `COR_PRF_EVENTPIPE_STRING`: a UTF-16 character string.
    pub const COR_PRF_EVENTPIPE_STRING: Self = Self(18);
    /// Native symbolic value `COR_PRF_EVENTPIPE_ARRAY`: an arbitrary-length array.
    pub const COR_PRF_EVENTPIPE_ARRAY: Self = Self(19);
}
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
/// Native EventPipe logging levels, for example `COR_PRF_EVENTPIPE_PROVIDER_CONFIG::loggingLevel`.
/// Unknown integer values are representable; callers must check values before interpreting them.
pub struct COR_PRF_EVENTPIPE_LEVEL(pub u32);
impl COR_PRF_EVENTPIPE_LEVEL {
    /// Native symbolic value `COR_PRF_EVENTPIPE_LOGALWAYS`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_EVENTPIPE_LOGALWAYS: Self = Self(0);
    /// Native symbolic value `COR_PRF_EVENTPIPE_CRITICAL`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_EVENTPIPE_CRITICAL: Self = Self(1);
    /// Native symbolic value `COR_PRF_EVENTPIPE_ERROR`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_EVENTPIPE_ERROR: Self = Self(2);
    /// Native symbolic value `COR_PRF_EVENTPIPE_WARNING`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_EVENTPIPE_WARNING: Self = Self(3);
    /// Native symbolic value `COR_PRF_EVENTPIPE_INFORMATIONAL`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_EVENTPIPE_INFORMATIONAL: Self = Self(4);
    /// Native symbolic value `COR_PRF_EVENTPIPE_VERBOSE`; interpret it according to the enclosing flags or API contract.
    pub const COR_PRF_EVENTPIPE_VERBOSE: Self = Self(5);
}
#[repr(C)]
#[derive(Clone, Copy)]
/// Borrowed provider configuration passed when starting an EventPipe session.
pub struct COR_PRF_EVENTPIPE_PROVIDER_CONFIG {
    /// Borrowed NUL-terminated UTF-16 provider name.
    pub providerName: *const WCHAR,
    /// Provider keyword selection mask.
    pub keywords: u64,
    /// Native EventPipe logging level.
    pub loggingLevel: u32,
    /// Borrowed NUL-terminated UTF-16 provider filter text, or null when absent.
    pub filterData: *const WCHAR,
}
#[repr(C)]
#[derive(Clone, Copy)]
/// Borrowed name and native type description for an EventPipe event parameter.
pub struct COR_PRF_EVENTPIPE_PARAM_DESC {
    /// Native EventPipe parameter type code.
    pub r#type: u32,
    /// Native element type code for an array-valued parameter.
    pub elementType: u32,
    /// Borrowed NUL-terminated UTF-16 parameter name.
    pub name: *const WCHAR,
}
#[repr(C)]
#[derive(Clone, Copy)]
/// One buffer descriptor passed when writing an EventPipe event. The record owns no memory.
pub struct COR_PRF_EVENT_DATA {
    /// Address of the event payload buffer encoded as a 64-bit integer.
    pub ptr: u64,
    /// Length of this memory range or event buffer in bytes.
    pub size: u32,
    /// Reserved native field; initialize to zero when constructing an event descriptor.
    pub reserved: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
/// Borrowed filter-data descriptor delivered to an EventPipe provider callback.
pub struct COR_PRF_FILTER_DATA {
    /// Address of the filter-data buffer encoded as a 64-bit integer.
    pub Ptr: u64,
    /// Filter-data buffer length in bytes.
    pub Size: u32,
    /// Native provider-specific filter type code.
    pub Type: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
/// Address range in a runtime heap that is not moved by garbage collection.
pub struct COR_PRF_NONGC_HEAP_RANGE {
    /// Start address of the range. This value is not a GC root.
    pub rangeStart: ObjectID,
    /// Length of the used portion of the range, in bytes.
    pub rangeLength: usize,
    /// Length of the reserved range, in bytes.
    pub rangeLengthReserved: usize,
}
/// Native `EventPipeProviderCallback` callback signature.
/// The callback must not unwind into native code. Obey the registering API's calling convention, GC restrictions and callback-scoped pointer lifetimes.
pub type EventPipeProviderCallback =
    unsafe extern "system" fn(*const u8, u32, u8, u64, u64, *mut COR_PRF_FILTER_DATA, *mut c_void);
#[repr(transparent)]
#[derive(Clone, Copy)]
/// Nullable callback used when enumerating runtime objects.
/// The callback must obey the native enumeration's GC and object-lifetime contract
/// and must not unwind into the CLR.
pub struct ObjectCallback(pub Option<unsafe extern "system" fn(ObjectID, *mut c_void) -> BOOL>);
/// Gets the type from the token
/// <https://github.com/dotnet/coreclr/blob/a9f3fc16483eecfc47fb79c362811d870be02249/src/inc/corhdr.h#L1516>
pub fn type_from_token(token: mdToken) -> ULONG32 {
    token & 0xff000000
}

/// Extract the low 24-bit row/index portion of a metadata token without validating its table.
pub fn rid_from_token(token: mdToken) -> RID {
    token & 0x00ffffff
}

/// Combine a row/index and table tag by bitwise OR; neither input is masked or validated.
pub fn token_from_rid(rid: RID, token_type: mdToken) -> mdToken {
    rid | token_type
}

/// Combine a row/index and table tag; alias of [`token_from_rid`]. Inputs are not validated.
pub fn rid_to_token(rid: RID, token_type: mdToken) -> mdToken {
    rid | token_type
}

/// Test whether a token's low 24-bit row/index is zero, independently of its table tag.
pub fn is_nil_token(token: mdToken) -> bool {
    rid_from_token(token) == 0
}

// allow types defined here to be passed across FFI boundary
macro_rules! primitive_transferable_type {
    ($($t:ty),+) => {
        $(
        // SAFETY: each listed Copy type has identical Rust and native value representations.
        unsafe impl AbiTransferable for $t {
            type Abi = Self;
            fn get_abi(&self) -> Self::Abi {
                *self
            }
        })*
    };
}

primitive_transferable_type! {
    COR_PRF_JIT_CACHE,
    COR_PRF_TRANSITION_REASON,
    COR_PRF_SUSPEND_REASON,
    COR_PRF_GC_REASON,
    CorSaveSize,
    LARGE_INTEGER,
    ULARGE_INTEGER,
    COR_PRF_EVENTPIPE_PROVIDER_CONFIG,
    ObjectCallback
}
