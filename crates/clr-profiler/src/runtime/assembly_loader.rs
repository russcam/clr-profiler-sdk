// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Managed loading through application-executed IL, never a native callback.
//! See docs/decisions/0004-managed-assembly-loading.md for the design.
use super::{AssemblyMetadata, JitContext, ModuleContext, native_name, set_initial_il};
use crate::{Error, ModuleId, Result, Token, error::check, il::*, sys};
use std::{path::Path, ptr};

/// The signature blob of both loader methods: `static void ()`.
const LOADER_SIGNATURE: [u8; 3] = [0, 0, 1];

/// Configuration for an application-executed managed assembly loader.
/// No file is opened and no managed code runs while defining the loader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AssemblyLoaderOptions<'a> {
    /// Absolute Unicode path embedded in IL for `Assembly.LoadFrom(string)`.
    /// The file and its dependencies must be trusted and available when IL executes.
    pub assembly_path: &'a Path,
    /// Public concrete type with a public parameterless constructor to initialize
    /// through `Assembly.CreateInstance(string)`. A missing type can return null.
    pub bootstrap_type: &'a str,
    /// Unique metadata full name for the injected private static loader type.
    /// Create each loader once; reusing an existing name is rejected.
    pub loader_type: &'a str,
}

/// Module-scoped tokens of an emitted loader, not evidence that an assembly loaded.
///
/// This owns no CLR interface and does not keep the module loaded. Discard it on
/// module unload; numerical IDs can be reused. Only the emitting module may call it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AssemblyLoader {
    module: ModuleId,
    entry: Token,
}
impl AssemblyLoader {
    /// Observed containing module ID; retaining it is not an ownership lease.
    pub fn module_id(&self) -> ModuleId {
        self.module
    }
    /// Token of the generated static `void TryLoad()` method in this module.
    /// Advanced rewriters can emit a call under the same obligations as
    /// [`JitContext::inject_assembly_loader`].
    pub fn method_token(&self) -> Token {
        self.entry
    }
}

impl ModuleContext<'_> {
    /// Define a managed assembly loader during a successful module-load callback.
    ///
    /// Emits a new type, a static once-attempted flag, and two non-inlineable
    /// methods. `TryLoad` uses `Interlocked.CompareExchange`, then catches
    /// `System.Exception` around a separate `Load` method. `Load` calls
    /// `Assembly.LoadFrom` and `Assembly.CreateInstance`. Keeping these methods
    /// separate also catches failures while JIT-compiling `Load`.
    ///
    /// `core_library` must be an owned manifest snapshot of this runtime's actual
    /// `System.Private.CoreLib`. `options` supplies the file, bootstrap type and
    /// unique injected type name. Use [`JitContext::inject_assembly_loader`] later
    /// to insert a call. No managed execution happens here, so the return value
    /// does not indicate loading or initialization success.
    ///
    /// The flag permits at most one load attempt per injected type. Concurrent
    /// or reentrant callers skip without waiting; completion is not a readiness
    /// barrier. A failed attempt is not retried. Exceptions caught by the wrapper
    /// are discarded; fatal errors and exceptions compiling the wrapper itself
    /// cannot be contained by that wrapper. No custom assembly resolver is installed.
    ///
    /// This API requires CoreCLR and the default `il` feature. Metadata changes
    /// occur before ModuleLoadFinished returns, before the new type is published;
    /// it is deliberately unavailable on a JIT metadata view. Invalid options,
    /// duplicate names, unsuccessful module-load callbacks, shutdown and native
    /// failures return errors.
    /// Native emission is not transactional; a failure may leave unused metadata.
    ///
    /// # Safety
    /// Call once per unique name/module and serialize competing definitions. The
    /// core-library identity must be correct. The helper constructor and its
    /// dependencies must be compatible with this runtime and safe to run at the
    /// chosen application call site. Follow the insertion method's ordering and
    /// module-lifetime obligations. Do not hold user locks across CLR operations.
    pub unsafe fn define_assembly_loader(
        &self,
        core_library: &AssemblyMetadata,
        options: &AssemblyLoaderOptions<'_>,
    ) -> Result<AssemblyLoader> {
        let path = validate_options(options)?;
        let _operation = self.runtime.operations.enter()?;
        if !self.loaded {
            return Err(super::MODULE_NOT_LOADED);
        }
        if self.runtime.description.kind != crate::RuntimeKind::CORE_CLR
            || core_library.name != "System.Private.CoreLib"
        {
            return Err(Error::Unsupported(
                "assembly loader requires the current CoreCLR core library",
            ));
        }
        let metadata = self.metadata()?;
        let type_name = native_name(options.loader_type)?;
        let mut existing = 0;
        // SAFETY: callback keeps the import live; terminated name and output slot are valid.
        let found = unsafe {
            metadata
                .import
                .FindTypeDefByName(type_name.as_ptr(), 0, &mut existing)
        };
        if found >= 0 {
            return Err(Error::InvalidInput("loader type name already exists"));
        }
        if found as u32 != 0x80131130 {
            return Err(Error::native(found));
        } // CLDB_E_RECORD_NOTFOUND
        // SAFETY: caller supplies the runtime's actual core-library identity.
        let corlib = unsafe { metadata.define_assembly_ref(core_library) }?;
        // SAFETY: all named types exist with these exact identities in CoreCLR.
        let (object, exception, assembly, interlocked) = unsafe {
            (
                metadata.define_type_ref(corlib, "System.Object")?,
                metadata.define_type_ref(corlib, "System.Exception")?,
                metadata.define_type_ref(corlib, "System.Reflection.Assembly")?,
                metadata.define_type_ref(corlib, "System.Threading.Interlocked")?,
            )
        };
        let emitter = metadata.emitter()?;
        let mut loader_type = 0;
        // SAFETY: new unique type, live scope, valid System.Object base and output;
        // null implements means none. No type has been published or instantiated.
        check(unsafe {
            emitter.DefineTypeDef(
                type_name.as_ptr(),
                (sys::CorTypeAttr::tdAbstract | sys::CorTypeAttr::tdSealed).bits(),
                object.as_raw(),
                ptr::null(),
                &mut loader_type,
            )
        })?;
        let mut flag = 0;
        let field_name = native_name("attempted")?;
        let field_sig = [6, 8]; // FIELD int32
        // SAFETY: add a static int32 field to the fresh type before it is loaded;
        // no default constant, native metadata copies the live name/signature.
        check(unsafe {
            emitter.DefineField(
                loader_type,
                field_name.as_ptr(),
                (sys::CorFieldAttr::fdStatic | sys::CorFieldAttr::fdPrivate).bits(),
                field_sig.as_ptr(),
                field_sig.len() as u32,
                0,
                ptr::null(),
                0,
                &mut flag,
            )
        })?;
        let signature = LOADER_SIGNATURE;
        let mut methods = [0; 2];
        for ((name, visibility), token) in [
            ("TryLoad", sys::CorMethodAttr::mdPublic),
            ("Load", sys::CorMethodAttr::mdPrivate),
        ]
        .into_iter()
        .zip(&mut methods)
        {
            let name = native_name(name)?;
            // SAFETY: fresh type, copied terminated name/signature, zero RVA until
            // installed below, and writable token. Both methods are non-inlineable.
            check(unsafe {
                emitter.DefineMethod(
                    loader_type,
                    name.as_ptr(),
                    (visibility | sys::CorMethodAttr::mdStatic | sys::CorMethodAttr::mdHideBySig)
                        .bits(),
                    signature.as_ptr(),
                    signature.len() as u32,
                    0,
                    (sys::CorMethodImpl::miIL | sys::CorMethodImpl::miNoInlining).bits(),
                    token,
                )
            })?;
        }
        let mut load_signature = vec![0, 1, 0x12]; // static class Assembly(string)
        load_signature.extend(compress_token(assembly).ok_or(Error::InvalidNativeData(
            "DefineTypeRefByName returned a token that is not a type",
        ))?);
        load_signature.push(0x0e);
        // SAFETY: exact signatures of CoreCLR APIs; all type tokens belong to this scope.
        let (load_from, create, compare) = unsafe {
            (
                metadata.define_member_ref(assembly, "LoadFrom", &load_signature)?,
                metadata.define_member_ref(assembly, "CreateInstance", &[0x20, 1, 0x1c, 0x0e])?,
                metadata.define_member_ref(
                    interlocked,
                    "CompareExchange",
                    &[0, 3, 8, 0x10, 8, 8, 8],
                )?,
            )
        };
        let path = metadata.define_user_string(path)?;
        let bootstrap = metadata.define_user_string(options.bootstrap_type)?;
        let [entry, load] = methods.map(Token::from_raw);
        let inner = load_body(path, bootstrap, load_from, create)?;
        let outer = wrapper_body(Token::from_raw(flag), compare, load, exception)?;
        // SAFETY: both methods are fresh static void definitions with valid
        // metadata, stack budgets and EH; neither has been JIT-compiled. The
        // allocator-owned bodies and COM releases stay within the operation gate.
        unsafe {
            set_initial_il(&self.runtime.info, self.module, load, &inner)?;
            set_initial_il(&self.runtime.info, self.module, entry, &outer)?;
        }
        Ok(AssemblyLoader {
            module: self.module,
            entry,
        })
    }
}

impl JitContext<'_> {
    /// Prepend a call to a loader previously defined in this method's module.
    ///
    /// Returns `true` after installing the prelude, or `false` if the first
    /// instruction already calls this loader. Existing branches and EH regions
    /// stay attached to original instructions; the prelude is outside original
    /// try regions. The stack bound is retained because the call is static void().
    /// A successful return means IL installation, not assembly loading success.
    /// Disallowed blocking, shutdown, another module, malformed IL and native
    /// failures return errors. Available with the default `il` feature.
    ///
    /// # Safety
    /// `loader` must still identify its original, live module generation. Choose
    /// a method that executes before any instrumented method needs the helper;
    /// helper-dependent calls must be in a separate non-inlineable method, since
    /// JIT resolution precedes execution of this prelude. Do not rely on skipped
    /// concurrent attempts as a readiness signal. The helper constructor must
    /// be safe at this call site. Do not race other IL writers for this method.
    pub unsafe fn inject_assembly_loader(&self, loader: &AssemblyLoader) -> Result<bool> {
        let method = self.method()?;
        if method.module_id != loader.module {
            return Err(Error::InvalidInput("loader belongs to another module"));
        }
        let Some(body) = prepend_loader(&self.il_body()?, loader.entry)? else {
            return Ok(false);
        };
        // SAFETY: verified module match; the call is a probe built from the loader's own
        // signature, so the editor keeps the stack balanced and bounded, along with the
        // original branches and regions. Caller owns call-site/order validity.
        unsafe { self.set_il(&body) }?;
        Ok(true)
    }
}

fn validate_options<'a>(options: &'a AssemblyLoaderOptions<'_>) -> Result<&'a str> {
    if !options.assembly_path.is_absolute() {
        return Err(Error::InvalidInput("assembly path must be absolute"));
    }
    let path = options
        .assembly_path
        .to_str()
        .ok_or(Error::InvalidInput("assembly path must be Unicode"))?;
    if path.contains('\0') || options.bootstrap_type.is_empty() || options.loader_type.is_empty() {
        return Err(Error::InvalidInput(
            "loader path and type names must be nonempty and contain no NUL",
        ));
    }
    native_name(options.bootstrap_type)?;
    native_name(options.loader_type)?;
    Ok(path)
}

/// `Assembly.LoadFrom(path).CreateInstance(bootstrap)`, with the instance dropped.
fn load_body(path: Token, bootstrap: Token, load: Token, create: Token) -> Result<Vec<u8>> {
    // Each of the four pushes counts towards the stack bound, which stays within what a
    // tiny header implies.
    let editor = MethodEditor::new([
        Instruction::ldstr(path),
        Instruction::call(load),
        Instruction::ldstr(bootstrap),
        Instruction::callvirt(create),
        Instruction::pop(),
        Instruction::ret(),
    ])?;
    Ok(editor.emit()?)
}

/// The once guard and the guarded load:
///
/// ```text
/// if (Interlocked.CompareExchange(ref flag, 1, 0) != 0) return;
/// try { load(); } catch (Exception) { }
/// ```
fn wrapper_body(flag: Token, compare: Token, load: Token, exception: Token) -> Result<Vec<u8>> {
    let mut editor = MethodEditor::new([
        Instruction::ldsflda(flag),
        Instruction::ldc_i4_1(),
        Instruction::ldc_i4_0(),
        Instruction::call(compare),
        Instruction::ret(),
        Instruction::call(load),
        Instruction::pop(),
        Instruction::ret(),
    ])?;
    let at: Vec<Label> = editor.labels().collect();
    let (exchanged, loaded, caught, done) = (at[3], at[5], at[6], at[7]);
    // The first caller goes on to the load, and every other one returns.
    editor.insert_branch_after(exchanged, Opcode::BRFALSE_S, loaded)?;
    // The catch consumes its exception; leave empties the evaluation stack.
    let left = editor.insert_branch_after(loaded, Opcode::LEAVE_S, done)?;
    let handled = editor.insert_branch_after(caught, Opcode::LEAVE_S, done)?;
    editor.add_region(
        RegionKind::Catch(exception),
        loaded..=left,
        caught..=handled,
    )?;
    // The guard has its three arguments on the stack, and nothing else has more.
    editor.set_max_stack(3);
    Ok(editor.emit()?)
}

fn prepend_loader(body: &[u8], token: Token) -> Result<Option<Vec<u8>>> {
    let mut editor = MethodEditor::parse(body)?;
    let first = editor
        .labels()
        .next()
        .ok_or(Error::InvalidInput("empty bootstrap method"))?;
    if editor.instruction(first) == Some(&Instruction::call(token)) {
        return Ok(None);
    }
    let Signature::Method(signature) = Signature::parse(&LOADER_SIGNATURE)? else {
        return Err(Error::InvalidInput("loader signature is not a method's"));
    };
    let call = Probe::builder()
        .call(Instruction::call(token), &signature)?
        .build()?;
    editor.insert_probe_before(first, &call)?;
    Ok(Some(editor.emit()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrapper() -> Vec<u8> {
        wrapper_body(
            Token::from_raw(0x04000001),
            Token::from_raw(0x0a000001),
            Token::from_raw(0x06000002),
            Token::from_raw(0x01000001),
        )
        .unwrap()
    }

    /// The wrapper as it was written before the editor could build a body: every
    /// displacement and every field of the clause counted by hand.
    fn hand_assembled_wrapper() -> Vec<u8> {
        // 0..15: once guard; 15..22: try; 22..25: catch; 25: ret.
        Method {
            header: MethodHeader::fat(true, false, 3, 26, Token::NIL),
            instructions: vec![
                Instruction::ldsflda(Token::from_raw(0x04000001)),
                Instruction::ldc_i4_1(),
                Instruction::ldc_i4_0(),
                Instruction::call(Token::from_raw(0x0a000001)),
                Instruction::brfalse_s(1),
                Instruction::ret(),
                Instruction::call(Token::from_raw(0x06000002)),
                Instruction::leave_s(3),
                Instruction::pop(),
                Instruction::leave_s(0),
                Instruction::ret(),
            ],
            sections: vec![Section::FatSection(
                FatSectionHeader {
                    is_eh_table: true,
                    more_sects: false,
                    data_size: 28,
                },
                vec![FatSectionClause {
                    flag: CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_NONE,
                    try_offset: 15,
                    try_length: 7,
                    handler_offset: 22,
                    handler_length: 3,
                    class_token_or_filter_offset: 0x01000001,
                }],
            )],
        }
        .to_bytes()
    }

    #[test]
    fn the_built_bodies_are_the_hand_assembled_ones() {
        assert_eq!(wrapper(), hand_assembled_wrapper());
        let tokens = [0x70000001, 0x70000002, 0x0a000001, 0x0a000002].map(Token::from_raw);
        let [path, bootstrap, load, create] = tokens;
        let hand_assembled = Method::tiny(vec![
            Instruction::ldstr(path),
            Instruction::call(load),
            Instruction::ldstr(bootstrap),
            Instruction::callvirt(create),
            Instruction::pop(),
            Instruction::ret(),
        ])
        .unwrap()
        .to_bytes();
        assert_eq!(
            load_body(path, bootstrap, load, create).unwrap(),
            hand_assembled
        );
    }

    #[test]
    fn wrapper_keeps_load_jit_inside_catch_and_guard_outside() {
        let bytes = wrapper();
        let parsed = Method::parse(&bytes).unwrap();
        assert_eq!(parsed.header.code_size(), 26);
        assert_eq!(parsed.header.max_stack(), 3);
        assert_eq!(MethodEditor::parse(&bytes).unwrap().emit().unwrap(), bytes);
        let decoded = decode_instructions(&bytes).unwrap();
        assert_eq!(
            decoded.iter().map(|i| i.offset).collect::<Vec<_>>(),
            [0, 5, 6, 7, 12, 14, 15, 20, 22, 23, 25]
        );
        assert_eq!(
            decoded[6].instruction,
            Instruction::call(Token::from_raw(0x06000002))
        );
        assert_eq!(decoded[8].instruction, Instruction::pop());
    }
    #[test]
    fn insertion_preserves_original_eh_and_is_idempotent() {
        let entry = Token::from_raw(0x06000003);
        let bytes = prepend_loader(&wrapper(), entry).unwrap().unwrap();
        assert!(prepend_loader(&bytes, entry).unwrap().is_none());
        let parsed = Method::parse(&bytes).unwrap();
        let Section::FatSection(_, clauses) = &parsed.sections[0] else {
            panic!("fat EH expected")
        };
        assert_eq!(clauses[0].try_offset, 20);
        assert_eq!(clauses[0].handler_offset, 27);
        assert_eq!(parsed.header.max_stack(), 3);
    }
    #[test]
    fn inner_body_only_refers_to_core_library_members_and_strings() {
        let bytes = load_body(
            Token::from_raw(0x70000001),
            Token::from_raw(0x70000002),
            Token::from_raw(0x0a000001),
            Token::from_raw(0x0a000002),
        )
        .unwrap();
        let decoded = decode_instructions(&bytes).unwrap();
        assert_eq!(
            decoded
                .iter()
                .map(|i| i.instruction.opcode)
                .collect::<Vec<_>>(),
            [
                Opcode::LDSTR,
                Opcode::CALL,
                Opcode::LDSTR,
                Opcode::CALLVIRT,
                Opcode::POP,
                Opcode::RET
            ]
        );
    }
    #[test]
    fn reject_relative_paths_and_invalid_type_names_before_emitting() {
        let mut options = AssemblyLoaderOptions {
            assembly_path: Path::new("helper.dll"),
            bootstrap_type: "Helper.Bootstrap",
            loader_type: "Injected.Loader",
        };
        assert!(validate_options(&options).is_err());
        // Validation is lexical. A fixed absolute path needs no host I/O and
        // keeps this test compatible with Miri's default isolation.
        options.assembly_path = Path::new(if cfg!(windows) {
            r"C:\fixtures\helper.dll"
        } else {
            "/fixtures/helper.dll"
        });
        assert!(validate_options(&options).is_ok());
        options.bootstrap_type = "bad\0name";
        assert!(validate_options(&options).is_err());
        options.bootstrap_type = "";
        assert!(validate_options(&options).is_err());
    }
}
