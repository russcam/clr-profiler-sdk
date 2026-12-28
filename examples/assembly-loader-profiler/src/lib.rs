// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Load a managed helper by injecting application-executed IL, without a startup hook.
use clr_profiler::{
    AssemblyLoader, AssemblyLoaderOptions, AssemblyMetadata, Error, Result,
    il::{Instruction, Method, MethodEditor, Opcode, Operand},
    prelude::*,
};
use std::{path::PathBuf, sync::OnceLock};

const FIXTURE: &str = "AssemblyLoaderFixture";
const HELPER: &str = "Sdk.LoadedProbes";
const LOADER: &str = "__ClrProfilerSdk.AssemblyLoader";
const VOID_METHOD: &[u8] = &[0, 0, 1];

struct Configuration {
    path: PathBuf,
    dump: bool,
    bootstrap: String,
    defer_to_barrier: bool,
}
struct LoaderProfiler {
    config: Configuration,
    core_library: OnceLock<AssemblyMetadata>,
    loader: OnceLock<AssemblyLoader>,
    helper: OnceLock<AssemblyMetadata>,
}
impl Profiler for LoaderProfiler {
    fn initialize(ctx: &ProfilerContext<'_>) -> Result<Self> {
        let path = std::env::var_os("CLR_LOADER_ASSEMBLY").ok_or(Error::InvalidInput(
            "set CLR_LOADER_ASSEMBLY to the helper DLL's absolute path",
        ))?;
        let config = Configuration {
            path: path.into(),
            dump: std::env::var("CLR_LOADER_DUMP_IL").as_deref() == Ok("1"),
            bootstrap: std::env::var("CLR_LOADER_BOOTSTRAP")
                .unwrap_or_else(|_| "Sdk.LoadedProbes.Bootstrap".into()),
            defer_to_barrier: std::env::var("CLR_LOADER_TEST_RACE").as_deref() == Ok("1"),
        };
        println!("SDK_INITIALIZED runtime={}", ctx.runtime_info().version);
        ctx.set_event_mask(EventMask::MODULE_LOADS | EventMask::JIT_COMPILATION)?;
        Ok(Self {
            config,
            core_library: OnceLock::new(),
            loader: OnceLock::new(),
            helper: OnceLock::new(),
        })
    }
    fn module_load_finished(&self, ctx: &ModuleContext<'_>, event: ModuleLoadFinished) -> Result {
        if event.status.is_err() {
            return Ok(());
        }
        let Ok(Some(assembly)) = ctx.metadata().and_then(|m| m.assembly()) else {
            return Ok(());
        };
        match assembly.name.as_str() {
            "System.Private.CoreLib" => {
                self.core_library
                    .set(assembly)
                    .map_err(|_| Error::InvalidState("the core library was already recorded"))?;
            }
            FIXTURE => {
                let core = self
                    .core_library
                    .get()
                    .ok_or(Error::InvalidState("the core library has not loaded yet"))?;
                let config = &self.config;
                // SAFETY: this is the fixture's successful ModuleLoadFinished,
                // before publishing types. Identity is copied from the actual
                // core library; this profiler creates one unique loader in the
                // noncollectible main module and holds no user locks.
                let loader = unsafe {
                    ctx.define_assembly_loader(
                        core,
                        &AssemblyLoaderOptions {
                            assembly_path: &config.path,
                            bootstrap_type: &config.bootstrap,
                            loader_type: LOADER,
                        },
                    )
                }?;
                println!("SDK_LOADER_DEFINED token={}", loader.method_token());
                self.loader
                    .set(loader)
                    .map_err(|_| Error::InvalidState("the loader was already defined"))?;
            }
            HELPER => {
                println!("SDK_HELPER_MODULE name={}", assembly.name);
                self.helper
                    .set(assembly)
                    .map_err(|_| Error::InvalidState("the helper assembly was already recorded"))?;
            }
            _ => {}
        }
        Ok(())
    }
    fn jit_compilation_started(
        &self,
        ctx: &JitContext<'_>,
        event: JitCompilationStarted,
    ) -> Result {
        if !event.safe_to_block {
            return Ok(());
        }
        let Ok(method) = ctx.method() else {
            return Ok(());
        };
        let Some(loader) = self.loader.get() else {
            return Ok(());
        };
        if method.module_id != loader.module_id() {
            return Ok(());
        }
        let metadata = ctx.metadata()?;
        let dump = self.config.dump;
        if method.type_name == LOADER {
            if dump {
                let body = Method::parse(&ctx.il_body()?)?;
                println!("{}", metadata.il_listing("Loader", &body, &method)?);
            }
            return Ok(());
        }
        if method.type_name != "AssemblyLoaderFixture.Program" {
            return Ok(());
        }
        if method.name == "Main" && self.config.defer_to_barrier {
            // Test mode prepares TriggerLoad's JIT before racing its first executions.
            println!("SDK_LOADER_DEFERRED");
            return Ok(());
        }
        if method.name == "Main" || method.name == "TriggerLoad" {
            if dump {
                let body = Method::parse(&ctx.il_body()?)?;
                println!("{}", metadata.il_listing("Before", &body, &method)?);
            }
            // SAFETY: the fixture is noncollectible; Main executes before worker
            // creation and all helper-dependent methods. TriggerLoad is a no-op
            // barrier used to exercise repeat/concurrent attempts after Main.
            // The helper has a compatible public constructor and never waits on
            // another loader caller (the race test adds only a bounded delay).
            let changed = unsafe { ctx.inject_assembly_loader(loader) }?;
            println!(
                "SDK_LOADER_INJECTED method={} changed={changed}",
                method.name
            );
            if dump {
                let body = Method::parse(&ctx.il_body()?)?;
                println!("{}", metadata.il_listing("After", &body, &method)?);
            }
        } else if method.name == "Target" {
            let Some(helper) = self.helper.get() else {
                println!("SDK_HELPER_UNAVAILABLE");
                return Ok(());
            };
            if method.signature != [0, 1, 8, 8] {
                return Err(Error::InvalidInput("expected static int Target(int)"));
            }
            // SAFETY: the loader already loaded this exact noncollectible
            // assembly. Its public static void probes are nonthrowing on failed
            // initialization. Target is a separate non-inlineable JIT boundary.
            let (enter, exit) = unsafe {
                let reference = metadata.define_assembly_ref(helper)?;
                let probes = metadata.define_type_ref(reference, "Sdk.LoadedProbes.Hooks")?;
                (
                    metadata.define_member_ref(probes, "Enter", VOID_METHOD)?,
                    metadata.define_member_ref(probes, "Exit", VOID_METHOD)?,
                )
            };
            metadata.apply_changes()?;
            let original = ctx.il_body()?;
            let mut editor = MethodEditor::parse(&original)?;
            let labels: Vec<_> = editor.labels().collect();
            let first = *labels
                .first()
                .ok_or(Error::InvalidInput("method body has no instructions"))?;
            if editor.instruction(first).is_some_and(|i| {
                i.opcode == Opcode::CALL
                    && matches!(i.operand, Operand::InlineMethod(t) if t == enter)
            }) {
                return Ok(());
            }
            for label in labels {
                if editor
                    .instruction(label)
                    .is_some_and(|i| i.opcode == Opcode::RET)
                {
                    editor.replace(label, Instruction::call(exit))?;
                    editor.insert_after(label, [Instruction::ret()])?;
                }
            }
            editor.insert_before(first, [Instruction::call(enter)])?;
            let rewritten = editor.emit(editor.max_stack())?;
            if dump {
                for (title, bytes) in [
                    ("Before", original.as_slice()),
                    ("After", rewritten.as_slice()),
                ] {
                    let body = Method::parse(bytes)?;
                    println!("{}", metadata.il_listing(title, &body, &method)?);
                }
            }
            // SAFETY: the selected fixture's simple static int method has no tail
            // calls/jmp; void probes preserve its result, stack and control flow.
            unsafe { ctx.set_il(&rewritten) }?;
            println!("SDK_LOADED_PROBES_INSTRUMENTED");
        }
        Ok(())
    }
    fn shutdown(&self) -> Result {
        println!("SDK_SHUTDOWN");
        Ok(())
    }
}
export_profiler!(
    LoaderProfiler,
    clsid = "B74E3B42-182D-4E43-89C0-37E954B81820"
);
