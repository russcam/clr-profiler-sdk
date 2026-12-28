// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Read-only module and metadata snapshots within an admitted callback operation.
use super::{ModuleContext, ModuleMetadata, utf16};
use crate::{AssemblyId, Error, ModuleId, Result, Token, error::check, sys};
use std::ptr;

/// Owned module information copied during a successful module-load callback.
/// Addresses and identifiers are observations, not leases on the loaded module.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ModuleInfo {
    /// CLR module identifier; retaining it does not prevent unloading.
    pub module_id: ModuleId,
    /// Native module filename/path; dynamic modules may report an empty string.
    pub name: String,
    /// Observed image base address, or zero when unavailable (for example, dynamic modules).
    /// This value does not authorize dereferencing module memory.
    pub base_address: usize,
    /// Parent assembly identifier if already available. The CLR does not guarantee
    /// availability until `ModuleAttachedToAssembly`, which can occur after this callback.
    pub assembly_id: Option<AssemblyId>,
}

/// Owned identity information from a module's metadata scope.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct MetadataScopeInfo {
    /// Name stored in the metadata scope, distinct from its filesystem path.
    pub name: String,
    /// Module version identifier (MVID) identifying this build of the module.
    pub mvid: sys::GUID,
    /// Metadata image version string, such as `v4.0.30319`.
    /// This is not the version of the currently executing runtime.
    pub metadata_version: String,
    /// Module-table token, meaningful only in this metadata scope.
    pub module_token: Token,
}

impl Default for MetadataScopeInfo {
    /// An empty scope: empty names, the nil GUID and the nil token.
    fn default() -> Self {
        Self {
            name: String::new(),
            mvid: sys::GUID {
                data1: 0,
                data2: 0,
                data3: 0,
                data4: [0; 8],
            },
            metadata_version: String::new(),
            module_token: Token::NIL,
        }
    }
}

/// Owned type-definition metadata without loading or resolving the managed type.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct TypeInfo {
    /// Module containing the definition; this copied ID does not prevent unloading.
    pub module_id: ModuleId,
    /// Module-scoped TypeDef token.
    pub token: Token,
    /// Name returned by `GetTypeDefProps`; enclosing names of nested types are not expanded.
    pub name: String,
    /// Raw `CorTypeAttr` bits from metadata, preserving unknown values.
    pub attributes: u32,
    /// Module-scoped base-type token, or a nil token when no base type is specified.
    pub extends: Token,
}

impl ModuleContext<'_> {
    /// Copy this module's filename/path, base address and available assembly ID.
    ///
    /// A failed load returns [`Error::InvalidState`] and an operation after shutdown begins returns [`Error::Shutdown`].
    /// Native errors are preserved. No assembly or type is loaded by this lookup.
    pub fn info(&self) -> Result<ModuleInfo> {
        let _operation = self.runtime.operations.enter()?;
        if !self.loaded {
            return Err(super::MODULE_NOT_LOADED);
        }
        let mut address = ptr::null();
        let mut assembly = 0;
        let name = read_utf16(|buffer, capacity, length| {
            // SAFETY: this successful module callback protects module lifetime.
            // read_utf16 supplies initialized, writable storage of capacity units;
            // address, assembly and length are valid output slots for this call.
            check(unsafe {
                self.runtime.info.GetModuleInfo(
                    self.module.as_raw(),
                    &mut address,
                    capacity,
                    length,
                    buffer,
                    &mut assembly,
                )
            })
        })?;
        Ok(ModuleInfo {
            module_id: self.module,
            name,
            base_address: address as usize,
            assembly_id: (assembly != 0).then_some(AssemblyId::from_raw(assembly)),
        })
    }
}

impl ModuleMetadata<'_> {
    /// Copy the scope name, MVID, metadata image version and module token.
    ///
    /// These are metadata values, not the executing runtime's identity. Native
    /// lookup failures and attempts after shutdown are returned as errors. Each
    /// value is copied while the callback protects this module.
    pub fn scope_info(&self) -> Result<MetadataScopeInfo> {
        let _operation = self.runtime.operations.enter()?;
        let mut mvid = sys::GUID::parse("00000000-0000-0000-0000-000000000000");
        let name = read_utf16(|buffer, capacity, length| {
            // SAFETY: the callback keeps this metadata import live; the helper's
            // writable UTF16 buffer and the GUID/count outputs match the native ABI.
            check(unsafe {
                self.import
                    .GetScopeProps(buffer, capacity, length, &mut mvid)
            })
        })?;
        let metadata_version = read_utf16(|buffer, capacity, length| {
            // SAFETY: this admitted operation protects import lifetime; the helper
            // supplies writable output storage with the declared capacity.
            check(unsafe { self.import.GetVersionString(buffer, capacity, length) })
        })?;
        let mut module_token = 0;
        // SAFETY: import is live and module_token is writable mdModule storage.
        check(unsafe { self.import.GetModuleFromScope(&mut module_token) })?;
        Ok(MetadataScopeInfo {
            name,
            mvid,
            metadata_version,
            module_token: Token::from_raw(module_token),
        })
    }

    /// Enumerate type definitions into owned snapshots, closing the native enumeration on every exit.
    ///
    /// The special `<Module>` pseudo-type is excluded by the native enumerator.
    /// This reads names, attributes and base-type tokens without loading types or
    /// resolving those tokens. Native failures and shutdown return errors.
    pub fn types(&self) -> Result<Vec<TypeInfo>> {
        let _operation = self.runtime.operations.enter()?;
        struct Enumeration<'a> {
            import: &'a sys::IMetaDataImport2,
            handle: sys::HCORENUM,
        }
        impl Drop for Enumeration<'_> {
            fn drop(&mut self) {
                if !self.handle.is_null() {
                    // SAFETY: this import owns the enumeration, and the outer
                    // operation guard remains held until after this destructor.
                    unsafe { self.import.CloseEnum(self.handle) };
                }
            }
        }
        let mut enumeration = Enumeration {
            import: &self.import,
            handle: ptr::null(),
        };
        let mut types = Vec::new();
        loop {
            let mut tokens = [0; 64];
            let mut count = 0;
            // SAFETY: handle belongs to this import, tokens holds 64 writable
            // mdTypeDefs, and count is a writable ULONG output.
            check(unsafe {
                self.import.EnumTypeDefs(
                    &mut enumeration.handle,
                    tokens.as_mut_ptr(),
                    tokens.len() as u32,
                    &mut count,
                )
            })?;
            let batch = tokens
                .get(..count as usize)
                .ok_or(Error::InvalidNativeData(
                    "EnumTypeDefs returned more tokens than requested",
                ))?;
            if batch.is_empty() {
                break;
            }
            for &token in batch {
                let (mut attributes, mut extends) = (0, 0);
                let name = read_utf16(|buffer, capacity, length| {
                    // SAFETY: EnumTypeDefs returned this scope's TypeDef token;
                    // the scope remains live and all outputs have matching storage.
                    check(unsafe {
                        self.import.GetTypeDefProps(
                            token,
                            buffer,
                            capacity,
                            length,
                            &mut attributes,
                            &mut extends,
                        )
                    })
                })?;
                types.push(TypeInfo {
                    module_id: self.module,
                    token: Token::from_raw(token),
                    name,
                    attributes,
                    extends: Token::from_raw(extends),
                });
            }
        }
        Ok(types)
    }
}

/// The reported text length kept growing across the bounded retries.
const TEXT_CHANGED: Error = Error::InvalidNativeData("metadata text changed size between reads");

// Private callbacks only: callers hold an operation gate and module-protecting
// callback scope. Native queries must respect the supplied buffer capacity.
fn read_utf16(mut query: impl FnMut(*mut u16, u32, *mut u32) -> Result) -> Result<String> {
    let mut buffer = vec![0; 256];
    for attempt in 0..2 {
        let mut length = 0;
        let capacity = u32::try_from(buffer.len())
            .map_err(|_| Error::InvalidNativeData("metadata text length is out of range"))?;
        query(buffer.as_mut_ptr(), capacity, &mut length)?;
        let needed = length as usize;
        if needed <= buffer.len() {
            return Ok(utf16(&buffer[..needed]));
        }
        if attempt == 1 {
            // A changing/malformed scope must not cause unbounded buffer retries.
            return Err(TEXT_CHANGED);
        }
        buffer
            .try_reserve_exact(needed - buffer.len())
            .map_err(|_| Error::native(sys::E_OUTOFMEMORY))?;
        buffer.resize(needed, 0);
    }
    Err(TEXT_CHANGED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_retries_long_names_without_truncating_unicode() {
        let expected = "module-\u{1f980}".repeat(40);
        let units: Vec<_> = expected.encode_utf16().chain(Some(0)).collect();
        let mut calls = 0;
        let actual = read_utf16(|buffer, capacity, length| {
            calls += 1;
            // SAFETY: helper supplies writable count storage and capacity units.
            unsafe {
                *length = units.len() as u32;
                ptr::copy_nonoverlapping(
                    units.as_ptr(),
                    buffer,
                    units.len().min(capacity as usize),
                );
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(actual, expected);
        assert_eq!(calls, 2);
    }

    #[test]
    fn utf16_bounds_retries_and_preserves_errors_and_empty_names() {
        let mut calls = 0;
        assert_eq!(
            read_utf16(|_, capacity, length| {
                calls += 1;
                // SAFETY: helper supplies a live writable ULONG count slot.
                unsafe { *length = capacity + 1 };
                Ok(())
            }),
            Err(TEXT_CHANGED)
        );
        assert_eq!(calls, 2);
        assert_eq!(
            read_utf16(|_, _, _| Err(Error::native(-1))),
            Err(Error::native(-1))
        );
        assert_eq!(read_utf16(|_, _, _| Ok(())), Ok(String::new()));
    }
}
