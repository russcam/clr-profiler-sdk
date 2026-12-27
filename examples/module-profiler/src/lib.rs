// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Print runtime identity, loaded module names and their metadata using the public SDK.
//!
//! `CLR_MODULE_PROFILER_DETAILS=*` also lists types and methods for every module.
//! Set it to a metadata scope name such as `RuntimeFixture.dll` to limit detail.
use clr_profiler::{AssemblyReferenceKey, ModuleContext, ModuleLoadFinished, prelude::*};
use std::{
    path::Path,
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

#[derive(Default)]
struct ModuleProfiler {
    details: OnceLock<String>,
    modules: AtomicUsize,
}

impl Profiler for ModuleProfiler {
    fn initialize(&self, ctx: &ProfilerContext<'_>) -> Result {
        self.details
            .set(std::env::var("CLR_MODULE_PROFILER_DETAILS").unwrap_or_default())
            .map_err(|_| Error::InvalidState)?;
        let runtime = ctx.runtime_info();
        let capabilities = ctx.capabilities();
        println!(
            "SDK_INITIALIZED runtime={:?} version={}.{}.{}.{} family={} info_version={} rejit={} high_event_mask={}",
            runtime.version,
            runtime.major,
            runtime.minor,
            runtime.build,
            runtime.revision,
            if runtime.desktop {
                "DesktopCLR"
            } else {
                "CoreCLR"
            },
            capabilities.profiler_info_version,
            capabilities.rejit,
            capabilities.high_event_mask,
        );
        ctx.set_event_mask(EventMask::MODULE_LOADS)
    }

    fn module_load_finished(&self, ctx: &ModuleContext<'_>, event: ModuleLoadFinished) -> Result {
        if event.status < 0 {
            eprintln!(
                "SDK_MODULE_FAILED id=0x{:x} status=0x{:08x}",
                event.module_id, event.status
            );
            return Ok(());
        }
        self.modules.fetch_add(1, Ordering::Relaxed);
        if let Err(error) = self.print_module(ctx) {
            // Some modules have no accessible metadata. Report this observation
            // and continue receiving later load callbacks.
            eprintln!(
                "SDK_MODULE_UNAVAILABLE id=0x{:x} error={error}",
                event.module_id
            );
        }
        Ok(())
    }

    fn shutdown(&self) -> Result {
        println!(
            "SDK_SHUTDOWN modules={}",
            self.modules.load(Ordering::Relaxed)
        );
        Ok(())
    }
}

impl ModuleProfiler {
    fn print_module(&self, ctx: &ModuleContext<'_>) -> Result {
        let module = ctx.info()?;
        let name = Path::new(&module.name)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("<unnamed>");
        println!(
            "SDK_MODULE id=0x{:x} name={name:?} path={:?} base=0x{:x} assembly={:?}",
            module.module_id, module.name, module.base_address, module.assembly_id,
        );
        let metadata = ctx.metadata()?;
        let scope = metadata.scope_info()?;
        println!(
            "SDK_METADATA module=0x{:x} name={:?} mvid={:?} metadata_version={:?} token=0x{:08x}",
            module.module_id, scope.name, scope.mvid, scope.metadata_version, scope.module_token,
        );
        if let Some(assembly) = metadata.assembly()? {
            println!(
                "SDK_ASSEMBLY module=0x{:x} token=0x{:08x} name={:?} version={} culture={:?} public_key={:02x?} hash_algorithm=0x{:08x} flags=0x{:08x}",
                assembly.module_id,
                assembly.token,
                assembly.name,
                assembly.version,
                assembly.culture.as_deref().unwrap_or(""),
                assembly.public_key,
                assembly.hash_algorithm,
                assembly.flags.bits(),
            );
        } else {
            println!("SDK_ASSEMBLY_NONE module=0x{:x}", module.module_id);
        }
        let references = metadata.assembly_references()?;
        println!(
            "SDK_ASSEMBLY_REFS module=0x{:x} count={}",
            module.module_id,
            references.len()
        );
        for reference in references {
            let kind = match &reference.public_key_or_token {
                AssemblyReferenceKey::None => "none",
                AssemblyReferenceKey::PublicKey(_) => "public_key",
                AssemblyReferenceKey::Token(_) => "token",
            };
            println!(
                "SDK_ASSEMBLY_REF module=0x{:x} token=0x{:08x} name={:?} version={} culture={:?} key_kind={kind} key={:02x?} hash={:02x?} flags=0x{:08x}",
                reference.module_id,
                reference.token,
                reference.name,
                reference.version,
                reference.culture.as_deref().unwrap_or(""),
                reference.public_key_or_token.as_bytes(),
                reference.hash_value,
                reference.flags.bits(),
            );
        }
        if self
            .details
            .get()
            .is_some_and(|selection| selection == "*" || selection == &scope.name)
        {
            for definition in metadata.types()? {
                println!(
                    "SDK_TYPE module=0x{:x} token=0x{:08x} name={:?} attributes=0x{:08x} extends=0x{:08x}",
                    definition.module_id,
                    definition.token,
                    definition.name,
                    definition.attributes,
                    definition.extends,
                );
                for method in metadata.methods(definition.token)? {
                    println!(
                        "SDK_METHOD module=0x{:x} token=0x{:08x} type={:?} name={:?} signature={:02x?}",
                        method.module_id,
                        method.token,
                        method.type_name,
                        method.name,
                        method.signature,
                    );
                }
            }
        }
        Ok(())
    }
}

export_profiler!(
    ModuleProfiler,
    clsid = "B74E3B42-182D-4E43-89C0-37E954B81820"
);
