// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Assembly manifest and reference snapshots from callback-scoped metadata.
use super::ModuleMetadata;
use crate::{Error, ModuleId, Result, Token, error::check, sys};
use std::{ffi::c_void, fmt, ptr};
use sys::Interface;

/// Metadata table identifier of Assembly tokens.
const ASSEMBLY: u8 = 0x20;
/// Metadata table identifier of AssemblyRef tokens.
const ASSEMBLY_REF: u8 = 0x23;

/// A successful manifest lookup must supply an Assembly token.
const NOT_AN_ASSEMBLY: &str = "GetAssemblyFromScope returned a token that is not an Assembly";
/// The reported name or culture length kept growing across the bounded retries.
const PROPERTIES_CHANGED: Error =
    Error::InvalidNativeData("assembly properties changed size between reads");
/// The CLR reported truncation although every length it returned fits.
const PROPERTIES_TRUNCATED: Error = Error::InvalidNativeData("assembly properties were truncated");
/// A nonempty blob needs a readable pointer and a length that fits a slice.
const BLOB_OUT_OF_RANGE: Error =
    Error::InvalidNativeData("metadata blob pointer is null or its length is out of range");

/// Four assembly identity version components, independent of the runtime version.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AssemblyVersion {
    /// Major version component.
    pub major: u16,
    /// Minor version component.
    pub minor: u16,
    /// Build component.
    pub build: u16,
    /// Revision component.
    pub revision: u16,
}

impl fmt::Display for AssemblyVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}.{}.{}.{}",
            self.major, self.minor, self.build, self.revision
        )
    }
}

/// Owned assembly-manifest properties copied while its module is live.
/// Keeping this snapshot does not keep the module or assembly loaded.
///
/// Unlike the other snapshots, this type can be built by hand, because
/// [`ModuleMetadata::define_assembly_ref`] accepts the identity of an assembly that
/// no callback has delivered yet.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AssemblyMetadata {
    /// Observed module ID; it is not a lifetime lease.
    pub module_id: ModuleId,
    /// Assembly-definition token, meaningful only in this module's metadata.
    pub token: Token,
    /// Simple assembly name, distinct from the module filename.
    pub name: String,
    /// Assembly identity version.
    pub version: AssemblyVersion,
    /// Culture name; `None` represents the empty (neutral) culture.
    pub culture: Option<String>,
    /// Full public-key blob, or empty for an unsigned assembly. No token is computed.
    pub public_key: Vec<u8>,
    /// Native assembly hash-algorithm identifier, preserving unknown values.
    pub hash_algorithm: u32,
    /// Native assembly flags, preserving unknown bits.
    pub flags: sys::CorAssemblyFlags,
}

impl Default for AssemblyMetadata {
    /// An empty identity: no name, version 0.0.0.0, the neutral culture, no key and no flags.
    ///
    /// Use it with struct update syntax to fill in only what an assembly reference needs.
    fn default() -> Self {
        Self {
            module_id: ModuleId::default(),
            token: Token::NIL,
            name: String::new(),
            version: AssemblyVersion::default(),
            culture: None,
            public_key: Vec::new(),
            hash_algorithm: 0,
            flags: sys::CorAssemblyFlags::empty(),
        }
    }
}

/// Key data stored in an assembly reference; no key verification or hashing occurs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum AssemblyReferenceKey {
    /// No key or token blob is present.
    #[default]
    None,
    /// Full public-key blob, identified by the native `afPublicKey` flag.
    PublicKey(Vec<u8>),
    /// Public-key token blob (normally eight bytes), copied without normalization.
    Token(Vec<u8>),
}

impl AssemblyReferenceKey {
    /// Borrow the stored bytes; absent key data yields an empty slice.
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::None => &[],
            Self::PublicKey(bytes) | Self::Token(bytes) => bytes,
        }
    }
}

/// An owned AssemblyRef row. Reading it neither loads nor resolves that assembly.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct AssemblyReference {
    /// Module containing the reference; retaining this ID does not prevent unloading.
    pub module_id: ModuleId,
    /// AssemblyRef token scoped to the containing module, not a runtime assembly ID.
    pub token: Token,
    /// Referenced assembly's simple name.
    pub name: String,
    /// Version requested by the reference, not necessarily the version bound at runtime.
    pub version: AssemblyVersion,
    /// Requested culture; `None` represents the empty (neutral) culture.
    pub culture: Option<String>,
    /// Key or token as distinguished by the native `afPublicKey` flag.
    pub public_key_or_token: AssemblyReferenceKey,
    /// Optional hash blob stored in this AssemblyRef row; empty when absent.
    /// It is copied as bytes without interpreting or validating its algorithm.
    pub hash_value: Vec<u8>,
    /// Native reference flags, preserving unknown bits.
    pub flags: sys::CorAssemblyFlags,
}

impl Default for AssemblyReference {
    /// An empty reference: no name, version 0.0.0.0, the neutral culture, no key and no flags.
    fn default() -> Self {
        Self {
            module_id: ModuleId::default(),
            token: Token::NIL,
            name: String::new(),
            version: AssemblyVersion::default(),
            culture: None,
            public_key_or_token: AssemblyReferenceKey::None,
            hash_value: Vec::new(),
            flags: sys::CorAssemblyFlags::empty(),
        }
    }
}

impl ModuleMetadata<'_> {
    /// Emit an AssemblyRef to an assembly described by an owned manifest snapshot.
    ///
    /// Copies name, version, culture, public key and flags. The snapshot's module
    /// ID, definition token and definition hash algorithm are not reference fields
    /// and are ignored. No reference hash is supplied. The public-key flag follows
    /// the presence of the full key; a token is not computed. Returns a token in
    /// this metadata scope. Native failures and shutdown propagate.
    ///
    /// # Safety
    /// The identity, key and flags must describe the intended assembly. Before
    /// installing IL that uses the reference, ensure the loader can resolve that
    /// assembly and that its types/members have the expected signatures. Defining
    /// a reference does not load an assembly or keep a dynamic assembly alive.
    pub unsafe fn define_assembly_ref(&self, assembly: &AssemblyMetadata) -> Result<Token> {
        let _operation = self.runtime.operations.enter()?;
        let name = super::native_name(&assembly.name)?;
        let mut culture = super::native_name(assembly.culture.as_deref().unwrap_or(""))?;
        let key_length = u32::try_from(assembly.public_key.len())
            .map_err(|_| Error::InvalidInput("public key too large"))?;
        let metadata = sys::ASSEMBLYMETADATA {
            usMajorVersion: assembly.version.major,
            usMinorVersion: assembly.version.minor,
            usBuildNumber: assembly.version.build,
            usRevisionNumber: assembly.version.revision,
            szLocale: culture.as_mut_ptr(),
            cbLocale: u32::try_from(culture.len())
                .map_err(|_| Error::InvalidInput("culture too large"))?,
            ..Default::default()
        };
        let mut flags = assembly.flags;
        flags.set(sys::CorAssemblyFlags::afPublicKey, key_length != 0);
        let emitter = self
            .emitter()?
            .query_interface::<sys::IMetaDataAssemblyEmit>()
            .map_err(Error::native)?;
        let mut token = 0;
        // SAFETY: the callback protects the destination scope; all input buffers
        // outlive this call. Caller owns identity validity. Native emission copies
        // inputs under its metadata write lock; no user code is invoked here.
        check(unsafe {
            emitter.DefineAssemblyRef(
                if key_length == 0 {
                    ptr::null()
                } else {
                    assembly.public_key.as_ptr().cast()
                },
                key_length,
                name.as_ptr(),
                &metadata,
                ptr::null(),
                0,
                flags.bits(),
                &mut token,
            )
        })?;
        Ok(Token::from_raw(token))
    }
    /// Copy this scope's assembly manifest, or return `None` if it has no Assembly row.
    ///
    /// Ordinary manifest modules return `Some`; a standalone netmodule may have
    /// no assembly definition. Other native failures propagate unchanged. Shutdown
    /// or inconsistent output returns an error. This does not load assemblies.
    /// Names/cultures use bounded buffer retries; all key bytes are copied before
    /// releasing the runtime operation gate. Legacy processor/OS arrays are omitted.
    /// Invalid UTF-16 is decoded with replacement characters, as in other metadata APIs.
    ///
    /// # Examples
    /// ```no_run
    /// # fn inspect(metadata: &clr_profiler::ModuleMetadata<'_>) -> clr_profiler::Result {
    /// if let Some(assembly) = metadata.assembly()? {
    ///     println!("{} {}", assembly.name, assembly.version);
    /// }
    /// # Ok(()) }
    /// ```
    pub fn assembly(&self) -> Result<Option<AssemblyMetadata>> {
        let _operation = self.runtime.operations.enter()?;
        let import = self
            .import
            .query_interface::<sys::IMetaDataAssemblyImport>()
            .map_err(Error::native)?;
        let mut token = 0;
        // SAFETY: the callback protects this scope and token is writable mdAssembly storage.
        let status = unsafe { import.GetAssemblyFromScope(&mut token) };
        let Some(token) = manifest_token(status, token)? else {
            return Ok(None);
        };
        // SAFETY: this live native import honors the supplied buffer capacities and
        // returns borrowed blobs valid until they are copied under this operation.
        let properties = unsafe {
            read_properties(|query| {
                import.GetAssemblyProps(
                    token.as_raw(),
                    &mut query.key,
                    &mut query.key_len,
                    &mut query.hash_algorithm,
                    query.name_pointer(),
                    query.name.len() as u32,
                    &mut query.name_len,
                    &mut query.metadata,
                    &mut query.flags,
                )
            })
        }?;
        Ok(Some(AssemblyMetadata {
            module_id: self.module,
            token,
            name: properties.name,
            version: properties.version,
            culture: properties.culture,
            public_key: properties.key,
            hash_algorithm: properties.hash_algorithm,
            flags: properties.flags,
        }))
    }

    /// Copy every AssemblyRef row in this module without resolving its references.
    ///
    /// Returns an empty vector when there are no references. Enumeration and COM
    /// references are released before the operation gate, including on failures.
    /// Native failures propagate; shutdown, inconsistent counts or repeatedly
    /// growing string buffers return an error rather than a partial result.
    /// Invalid UTF-16 is decoded with replacement characters. Legacy processor/OS
    /// arrays are omitted. Returned snapshots remain usable after module unloading.
    pub fn assembly_references(&self) -> Result<Vec<AssemblyReference>> {
        let _operation = self.runtime.operations.enter()?;
        let import = self
            .import
            .query_interface::<sys::IMetaDataAssemblyImport>()
            .map_err(Error::native)?;
        struct Enumeration<'a> {
            import: &'a sys::IMetaDataAssemblyImport,
            handle: sys::HCORENUM,
        }
        impl Drop for Enumeration<'_> {
            fn drop(&mut self) {
                if !self.handle.is_null() {
                    // SAFETY: this handle belongs to this live import; the operation
                    // guard is declared first and remains held during cleanup.
                    unsafe { self.import.CloseEnum(self.handle) };
                }
            }
        }
        let mut enumeration = Enumeration {
            import: &import,
            handle: ptr::null(),
        };
        let mut references = Vec::new();
        loop {
            let mut tokens = [0; 64];
            let mut count = 0;
            // SAFETY: enumeration belongs to import; tokens and count are writable
            // native outputs with the declared capacity. The callback keeps the scope live.
            check(unsafe {
                import.EnumAssemblyRefs(
                    &mut enumeration.handle,
                    tokens.as_mut_ptr(),
                    tokens.len() as u32,
                    &mut count,
                )
            })?;
            let batch = tokens
                .get(..count as usize)
                .ok_or(Error::InvalidNativeData(
                    "EnumAssemblyRefs returned more tokens than requested",
                ))?;
            if batch.is_empty() {
                break;
            }
            for &token in batch {
                let token = Token::from_raw(token);
                if token.table() != ASSEMBLY_REF || token.is_nil() {
                    return Err(Error::InvalidNativeData(
                        "EnumAssemblyRefs returned a token that is not an AssemblyRef",
                    ));
                }
                // SAFETY: token was enumerated from this live scope. Native methods
                // honor buffer capacities; borrowed blobs are copied under the gate.
                let properties = unsafe {
                    read_properties(|query| {
                        import.GetAssemblyRefProps(
                            token.as_raw(),
                            &mut query.key,
                            &mut query.key_len,
                            query.name_pointer(),
                            query.name.len() as u32,
                            &mut query.name_len,
                            &mut query.metadata,
                            &mut query.hash,
                            &mut query.hash_len,
                            &mut query.flags,
                        )
                    })
                }?;
                references.push(AssemblyReference {
                    module_id: self.module,
                    token,
                    name: properties.name,
                    version: properties.version,
                    culture: properties.culture,
                    public_key_or_token: reference_key(properties.flags, properties.key),
                    hash_value: properties.hash,
                    flags: properties.flags,
                });
            }
        }
        Ok(references)
    }
}

fn manifest_token(status: i32, token: u32) -> Result<Option<Token>> {
    super::found(status, token, ASSEMBLY, NOT_AN_ASSEMBLY)
}

fn reference_key(flags: sys::CorAssemblyFlags, bytes: Vec<u8>) -> AssemblyReferenceKey {
    if bytes.is_empty() {
        AssemblyReferenceKey::None
    } else if flags.contains(sys::CorAssemblyFlags::afPublicKey) {
        AssemblyReferenceKey::PublicKey(bytes)
    } else {
        AssemblyReferenceKey::Token(bytes)
    }
}

#[derive(Default)]
struct PropertyQuery {
    name: Vec<u16>,
    culture: Vec<u16>,
    name_len: u32,
    metadata: sys::ASSEMBLYMETADATA,
    key: *mut c_void,
    key_len: u32,
    hash: *mut c_void,
    hash_len: u32,
    hash_algorithm: u32,
    flags: u32,
}

impl PropertyQuery {
    fn name_pointer(&mut self) -> *mut u16 {
        if self.name.is_empty() {
            ptr::null_mut()
        } else {
            self.name.as_mut_ptr()
        }
    }
}

struct Properties {
    name: String,
    culture: Option<String>,
    version: AssemblyVersion,
    key: Vec<u8>,
    hash: Vec<u8>,
    hash_algorithm: u32,
    flags: sys::CorAssemblyFlags,
}

/// # Safety
/// The private query must respect the supplied writable buffer capacities and
/// return readable key/hash blobs for their lengths on success. Those blobs must
/// remain live through copying. Callers hold the module callback and operation gate.
unsafe fn read_properties(mut query: impl FnMut(&mut PropertyQuery) -> i32) -> Result<Properties> {
    let mut buffers = PropertyQuery::default();
    // Size discovery, fill, and at most one retry for a changing metadata scope.
    for attempt in 0..3 {
        buffers.metadata = sys::ASSEMBLYMETADATA {
            szLocale: if buffers.culture.is_empty() {
                ptr::null_mut()
            } else {
                buffers.culture.as_mut_ptr()
            },
            cbLocale: buffers.culture.len() as u32,
            ..Default::default()
        };
        buffers.name_len = 0;
        buffers.key = ptr::null_mut();
        buffers.key_len = 0;
        buffers.hash = ptr::null_mut();
        buffers.hash_len = 0;
        buffers.flags = 0;
        buffers.hash_algorithm = 0;
        let status = query(&mut buffers);
        check(status)?;
        let name_len = buffers.name_len as usize;
        let culture_len = buffers.metadata.cbLocale as usize;
        if name_len > buffers.name.len() || culture_len > buffers.culture.len() {
            if attempt == 2 {
                return Err(PROPERTIES_CHANGED);
            }
            resize(&mut buffers.name, name_len)?;
            resize(&mut buffers.culture, culture_len)?;
            continue;
        }
        // CLDB_S_TRUNCATION can describe a different field; never accept it as
        // a complete result merely because both returned string lengths fit.
        if status == 0x0013_1106 {
            return Err(PROPERTIES_TRUNCATED);
        }
        let culture = super::utf16(&buffers.culture[..culture_len]);
        return Ok(Properties {
            name: super::utf16(&buffers.name[..name_len]),
            culture: (!culture.is_empty()).then_some(culture),
            version: AssemblyVersion {
                major: buffers.metadata.usMajorVersion,
                minor: buffers.metadata.usMinorVersion,
                build: buffers.metadata.usBuildNumber,
                revision: buffers.metadata.usRevisionNumber,
            },
            // SAFETY: the query contract keeps successful blob outputs valid for copying.
            key: unsafe { copy_blob(buffers.key, buffers.key_len) }?,
            // SAFETY: same query contract for the optional AssemblyRef hash blob.
            hash: unsafe { copy_blob(buffers.hash, buffers.hash_len) }?,
            hash_algorithm: buffers.hash_algorithm,
            flags: sys::CorAssemblyFlags::from_bits_retain(buffers.flags),
        });
    }
    Err(PROPERTIES_CHANGED)
}

fn resize(buffer: &mut Vec<u16>, length: usize) -> Result {
    if length > buffer.len() {
        buffer
            .try_reserve_exact(length - buffer.len())
            .map_err(|_| Error::native(sys::E_OUTOFMEMORY))?;
        buffer.resize(length, 0);
    }
    Ok(())
}

/// # Safety
/// A non-null pointer with nonzero length must address that many readable bytes.
/// Null/nonzero and lengths larger than isize::MAX are rejected before dereference.
pub(super) unsafe fn copy_blob(pointer: *mut c_void, length: u32) -> Result<Vec<u8>> {
    if length == 0 {
        return Ok(Vec::new());
    }
    if pointer.is_null() || length as usize > isize::MAX as usize {
        return Err(BLOB_OUT_OF_RANGE);
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length as usize)
        .map_err(|_| Error::native(sys::E_OUTOFMEMORY))?;
    // SAFETY: length is bounded and the caller guarantees readable native storage.
    bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(pointer.cast(), length as usize) });
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_growth_and_native_blobs_are_copied() {
        let name = "AnAssembly_\u{1f980}".repeat(32);
        let name_utf16: Vec<_> = name.encode_utf16().chain(Some(0)).collect();
        let culture: Vec<_> = "en-US".encode_utf16().chain(Some(0)).collect();
        let mut key = [1u8, 2, 3, 4];
        let mut hash = [5u8, 6, 7];
        let mut calls = 0;
        // SAFETY: the test callback writes within supplied capacities. Both blobs
        // remain live and unmodified until read_properties finishes copying them.
        let properties = unsafe {
            read_properties(|query| {
                calls += 1;
                let required_name = if calls == 1 { 2 } else { name_utf16.len() };
                assert_eq!(query.metadata.cbLocale as usize, query.culture.len());
                assert_eq!(query.metadata.ulProcessor, 0);
                assert_eq!(query.metadata.ulOS, 0);
                if calls == 1 {
                    assert!(query.name_pointer().is_null());
                    assert!(query.metadata.szLocale.is_null());
                }
                if query.name.len() >= required_name {
                    query.name[..required_name].copy_from_slice(&name_utf16[..required_name]);
                }
                if query.culture.len() >= culture.len() {
                    ptr::copy_nonoverlapping(
                        culture.as_ptr(),
                        query.metadata.szLocale,
                        culture.len(),
                    );
                }
                query.name_len = required_name as u32;
                query.metadata.cbLocale = culture.len() as u32;
                query.metadata.usMajorVersion = 1;
                query.metadata.usMinorVersion = 2;
                query.metadata.usBuildNumber = 3;
                query.metadata.usRevisionNumber = 4;
                query.key = key.as_mut_ptr().cast();
                query.key_len = key.len() as u32;
                query.hash = hash.as_mut_ptr().cast();
                query.hash_len = hash.len() as u32;
                query.hash_algorithm = 0x8004;
                query.flags = 0x8000_0001;
                // Native GetAssemblyRefProps can return S_OK despite a truncated
                // culture, so lengths must be inspected independently of status.
                0
            })
        }
        .unwrap();
        key.fill(0);
        hash.fill(0);
        assert_eq!(calls, 3);
        assert_eq!(properties.name, name);
        assert_eq!(properties.culture.as_deref(), Some("en-US"));
        assert_eq!(properties.version.to_string(), "1.2.3.4");
        assert_eq!(properties.key, [1, 2, 3, 4]);
        assert_eq!(properties.hash, [5, 6, 7]);
        assert_eq!(properties.hash_algorithm, 0x8004);
        assert_eq!(properties.flags.bits(), 0x8000_0001);
    }

    #[test]
    fn continually_growing_output_is_bounded() {
        let mut calls = 0;
        // SAFETY: no pointers are dereferenced and no borrowed blobs are supplied.
        let result = unsafe {
            read_properties(|query| {
                calls += 1;
                query.name_len = query.name.len() as u32 + 1;
                0x0013_1106
            })
        };
        assert!(matches!(result, Err(PROPERTIES_CHANGED)));
        assert_eq!(calls, 3);
    }

    #[test]
    fn failures_and_inconsistent_truncation_are_not_partial_success() {
        // SAFETY: no outputs or borrowed pointers are supplied.
        let failed = unsafe { read_properties(|_| sys::E_FAIL) };
        assert!(matches!(
            failed,
            Err(Error::HResult(crate::HResult::E_FAIL))
        ));
        // SAFETY: no outputs or borrowed pointers are supplied.
        let truncated = unsafe { read_properties(|_| 0x0013_1106) };
        assert!(matches!(truncated, Err(PROPERTIES_TRUNCATED)));
        // SAFETY: null/nonzero is explicitly rejected before dereference.
        let invalid = unsafe { copy_blob(ptr::null_mut(), 1) };
        assert_eq!(invalid, Err(BLOB_OUT_OF_RANGE));
    }

    #[test]
    fn neutral_culture_and_absent_blobs_need_no_allocation() {
        // SAFETY: default null/zero outputs represent empty data.
        let properties = unsafe { read_properties(|_| 0) }.unwrap();
        assert_eq!(properties.culture, None);
        assert!(properties.key.is_empty());
        assert!(properties.hash.is_empty());
    }

    #[test]
    fn only_record_not_found_means_no_manifest() {
        assert_eq!(manifest_token(sys::CLDB_E_RECORD_NOTFOUND, 0), Ok(None));
        assert_eq!(
            manifest_token(sys::E_FAIL, 0),
            Err(Error::native(sys::E_FAIL))
        );
        assert_eq!(
            manifest_token(0, 0),
            Err(Error::InvalidNativeData(NOT_AN_ASSEMBLY))
        );
        assert_eq!(
            manifest_token(0, 0x2000_0000),
            Err(Error::InvalidNativeData(NOT_AN_ASSEMBLY))
        );
        assert_eq!(
            manifest_token(0, 0x2300_0001),
            Err(Error::InvalidNativeData(NOT_AN_ASSEMBLY))
        );
        assert_eq!(
            manifest_token(0, 0x2000_0001),
            Ok(Some(Token::from_raw(0x2000_0001)))
        );
    }

    #[test]
    fn key_kind_comes_from_flags_not_blob_length() {
        let flags = sys::CorAssemblyFlags::from_bits_retain(0x8000_0001);
        assert_eq!(
            reference_key(flags, vec![1, 2]),
            AssemblyReferenceKey::PublicKey(vec![1, 2])
        );
        assert_eq!(
            reference_key(sys::CorAssemblyFlags::empty(), vec![1, 2]),
            AssemblyReferenceKey::Token(vec![1, 2])
        );
        assert_eq!(reference_key(flags, vec![]), AssemblyReferenceKey::None);
        assert_eq!(AssemblyReferenceKey::None.as_bytes(), &[] as &[u8]);
        assert_eq!(AssemblyReferenceKey::Token(vec![8]).as_bytes(), &[8]);
    }
}
