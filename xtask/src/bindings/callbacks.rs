// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Generate the raw callback trait and static callback dispatch from the binding declarations.
//!
//! Checked-in output is compiled normally; consumers need no code generation.
use super::docs::{Contracts, method_docs, parameter_docs};
use super::text::{generated_header, read_text, split_license_header, strip, write_text};
use crate::Result;
use std::path::Path;

/// Callback methods with typed dispatch instead of a raw default.
const SPECIAL: &[(&str, &str)] = &[
    ("Initialize", "object.initialize(pICorProfilerInfoUnk)"),
    ("Shutdown", "object.shutdown()"),
    (
        "InitializeForAttach",
        "object.initialize_for_attach(pCorProfilerInfoUnk, pvClientData, cbClientData)",
    ),
    ("ProfilerAttachComplete", "object.user()?.attach_complete()"),
    ("ProfilerDetachSucceeded", "object.detach_succeeded()"),
    (
        "JITCompilationStarted",
        "object.jit_started(functionId, fIsSafeToBlock != 0)",
    ),
    (
        "JITCompilationFinished",
        "object.user()?.jit_compilation_finished(crate::JitCompilationFinished { function_id: crate::FunctionId::from_raw(functionId), status: crate::HResult::from_raw(hrStatus) })",
    ),
    (
        "ModuleLoadFinished",
        "object.module_loaded(moduleId, hrStatus)",
    ),
    ("ObjectAllocated", "object.allocated(objectId, classId)"),
    ("ExceptionThrown", "object.exception(thrownObjectId)"),
    (
        "GarbageCollectionStarted",
        "object.gc_started(cGenerations, generationCollected, reason)",
    ),
    (
        "GarbageCollectionFinished",
        "object.user()?.garbage_collection_finished()",
    ),
    (
        "GetReJITParameters",
        "object.rejit_parameters(moduleId, methodId, pFunctionControl)",
    ),
    (
        "EventPipeEventDelivered",
        "object.event_delivered(provider, eventId, eventVersion, cbMetadataBlob, metadataBlob, cbEventData, eventData, pActivityId, pRelatedActivityId, eventThread, numStackFrames, stackFrames)",
    ),
    (
        "EventPipeProviderCreated",
        "object.provider_created(provider)",
    ),
    (
        "ReJITCompilationFinished",
        "object.user()?.rejit_compilation_finished(crate::RejitCompilationFinished { function_id: crate::FunctionId::from_raw(functionId), rejit_id: crate::RejitId::from_raw(rejitId), status: crate::HResult::from_raw(hrStatus) })",
    ),
];

/// Raw callbacks that the runtime also makes from inside the profiler's own call into
/// it, on the calling thread, with what the profiler is then not told of. The SDK does
/// not call the profiler with such a report when the SDK made the call, because it
/// would run under the operation gate; the raw trait method stays for every other one.
const REENTRANT: &[(&str, &str)] = &[
    (
        "HandleCreated",
        "a handle that [`ObjectContext::create_handle`](crate::ObjectContext::create_handle) makes",
    ),
    (
        "HandleDestroyed",
        "the destruction of an [`ObjectHandle`](crate::ObjectHandle)",
    ),
];

/// Callback outputs the CLR expects initialized when the profiler does not decide.
const DEFAULTS: &[(&str, &str)] = &[
    (
        "JITCachedFunctionSearchStarted",
        "if !pbUseCachedFunction.is_null() {\n        // SAFETY: CLR supplies writable callback output storage when non-null.\n        unsafe { *pbUseCachedFunction = 1; } }",
    ),
    (
        "JITInlining",
        "if !pfShouldInline.is_null() {\n        // SAFETY: CLR supplies writable callback output storage when non-null.\n        unsafe { *pfShouldInline = 1; } }",
    ),
    (
        "LoadAsNotificationOnly",
        "if !pbNotificationOnly.is_null() {\n        // SAFETY: CLR supplies writable callback output storage when non-null.\n        unsafe { *pbNotificationOnly = 0; } }",
    ),
];

const TRAIT: &[&str] = &[
    "use crate::{sys::*, Result};\nuse std::ffi::c_void;\nuse crate::sys::AbiTransferable;\n",
    "/// Implement the synchronous CLR notifications your profiler needs; defaults do nothing.\n///\n/// The SDK creates the profiler by calling [`Profiler::initialize`], shares it by reference\n/// with every callback, and drops it when the CLR releases its last reference to the callback\n/// object. A process exit normally skips that release, so finish work in [`Profiler::shutdown`].\n///\n/// Callbacks can be concurrent and reentrant. Keep blocking, allocation and locks\n/// within each callback's CLR restrictions; borrowed contexts cannot escape.\n/// Returned errors become HRESULTs and do not automatically disable later callbacks.\n/// An unwinding panic is contained and disables subsequent user callbacks, including\n/// user shutdown. Abort-mode panics and native faults cannot be contained.\n/// Raw callbacks retain the full native pointer, GC and thread contracts.\n#[allow(unused_variables, non_snake_case, clippy::too_many_arguments)]\n",
    "pub trait Profiler: Send + Sync + Sized + 'static {\n",
    "    /// Create the profiler during the CLR `Initialize` callback, before any other callback is dispatched.\n    ///\n    /// Set the event mask, check requirements and build the profiler's state here; the context\n    /// cannot be kept. Returning an error or panicking fails the CLR callback: no profiler is\n    /// created and no other callback, including [`Profiler::shutdown`], runs. The runtime\n    /// then unloads the library of the profiler, so an implementation that fails must first\n    /// stop whatever it started that runs code of the library, such as a thread.\n    fn initialize(context: &crate::ProfilerContext<'_>) -> Result<Self>;\n",
    "    /// Create the profiler when the runtime attaches it to a process that is already running, during the CLR `InitializeForAttach` callback.\n    ///\n    /// The default refuses, with the status that the runtime knows as the answer of a\n    /// profiler that does not attach, and so does any implementation that returns\n    /// [`Error::Unsupported`](crate::Error::Unsupported). A profiler that was written only\n    /// for startup is then not loaded into a running process by a request that names it.\n    ///\n    /// `client_data` is what the program that asked for the attach sent with its request,\n    /// borrowed for this callback. It comes from outside the process: check it.\n    ///\n    /// The context is that of [`Profiler::initialize`], and\n    /// [`ProfilerContext::is_attached`](crate::ProfilerContext::is_attached) is true. An\n    /// attached profiler may ask only for the events of\n    /// [`EventMask::ALLOWED_AFTER_ATTACH`](crate::EventMask::ALLOWED_AFTER_ATTACH), and was\n    /// not there for what happened before: the modules that are loaded, the methods that\n    /// are compiled and the objects that are allocated are not reported to it.\n    ///\n    /// The callback runs on the thread of the runtime that serves diagnostic requests, and\n    /// the program that asked waits for it. The runtime makes no other callback until this\n    /// one has returned. Returning an error or panicking fails the attach: no profiler is\n    /// created, no other callback runs, and the runtime releases the callback object and\n    /// unloads the library of the profiler while the process runs on. An implementation\n    /// that fails must first stop whatever it started that runs code of the library, such\n    /// as a thread.\n    fn initialize_for_attach(context: &crate::ProfilerContext<'_>, client_data: &[u8]) -> Result<Self> { Err(crate::Error::Unsupported(\"dynamic attachment\")) }\n",
    "    /// The runtime has attached the profiler: the callbacks that it asked for in [`Profiler::initialize_for_attach`] are now made, on every thread.\n    ///\n    /// This runs once, on the thread that ran `initialize_for_attach`, and callbacks can\n    /// arrive on other threads before it and during it.\n    fn attach_complete(&self) -> Result { Ok(()) }\n",
    "    /// The runtime has detached the profiler, after a request that [`DetachRequester::request_detach`](crate::DetachRequester::request_detach) made: this is the last callback.\n    ///\n    /// It runs on a thread of the runtime, when no thread of the application is inside a\n    /// callback. Every operation of the SDK has returned [`Error::Shutdown`](crate::Error::Shutdown)\n    /// since the request was accepted, and does so here. When this returns, the runtime\n    /// releases the callback object, which drops the profiler, and unloads the library: by\n    /// then no thread of the profiler may run its code.\n    ///\n    /// [`Profiler::shutdown`] is not called for a profiler that detaches. If the process\n    /// exits before the runtime gets here, neither callback is made.\n    fn detach_succeeded(&self) -> Result { Ok(()) }\n",
    "    /// Decide whether the code of a function calls the enter and leave hooks, and with which value. The runtime asks while it compiles the function, once [`ProfilerContext::set_enter_leave_hooks`](crate::ProfilerContext::set_enter_leave_hooks) has set hooks.\n    ///\n    /// It can ask again when it compiles the function another time: answer the same each time. For a generic function, `function` is the one identifier that all its instantiations share. An error leaves the function without hooks, as [`FunctionMapping::Skip`](crate::FunctionMapping::Skip) does.\n    fn map_function(&self, context: &crate::FunctionContext<'_>, function: crate::FunctionId) -> Result<crate::FunctionMapping> { Ok(crate::FunctionMapping::Hook) }\n",
    "    /// A function was entered. `id` is the value that [`Profiler::map_function`] chose for it, which by default is its identifier, [`FunctionId::as_raw`](crate::FunctionId::as_raw).\n    ///\n    /// The compiled code of the function makes this call itself, on the thread that runs it, before the body of the function. The thread is in the middle of managed code, where the runtime cannot suspend it: return quickly, and never wait for a lock that another thread can hold while it calls the runtime, because a collection waits for this thread. No context is given, so the only operations of the SDK that are in reach are those of values that outlive a callback, such as writing an EventPipe event. Nothing can be reported from here, so there is no result, and a panic disables the profiler.\n    fn function_enter(&self, id: usize) {}\n",
    "    /// A function returned to its caller. It is not called for a function that an exception leaves, nor for one that leaves by a tail call. See [`Profiler::function_enter`] for `id` and for what a hook may do.\n    fn function_leave(&self, id: usize) {}\n",
    "    /// A function is about to leave by a tail call, after which the function that it calls returns to its caller in its place. See [`Profiler::function_enter`] for `id` and for what a hook may do.\n    fn function_tail_call(&self, id: usize) {}\n",
    "    /// Release profiler-owned resources after SDK native operations have drained. Other user callbacks may still overlap; do not call CLR APIs here.\n    fn shutdown(&self) -> Result { Ok(()) }\n",
    "    /// Observe initial JIT compilation and optionally replace its IL. Metadata access requires `event.safe_to_block`.\n    fn jit_compilation_started(&self, context: &crate::JitContext<'_>, event: crate::JitCompilationStarted) -> Result { Ok(()) }\n",
    "    /// Observe a completed JIT attempt. Inspect its status; repeated compilation of a function is possible.\n    fn jit_compilation_finished(&self, event: crate::JitCompilationFinished) -> Result { Ok(()) }\n",
    "    /// Observe a module load result. The context only permits metadata access after successful loading.\n    fn module_load_finished(&self, context: &crate::ModuleContext<'_>, event: crate::ModuleLoadFinished) -> Result { Ok(()) }\n",
    "    /// Observe an allocation while the object context is valid. Enable both allocation event-mask flags at startup.\n    fn object_allocated(&self, context: &crate::ObjectContext<'_>, event: crate::ObjectAllocated) -> Result { Ok(()) }\n",
    "    /// Observe a thrown managed exception while its object context is valid, even if the exception is later caught.\n    fn exception_thrown(&self, context: &crate::ObjectContext<'_>, event: crate::ExceptionThrown) -> Result { Ok(()) }\n",
    "    /// Observe collection start. The collected generations borrow CLR storage only for this callback.\n    fn garbage_collection_started(&self, event: crate::GarbageCollectionStarted<'_>) -> Result { Ok(()) }\n",
    "    /// Observe collection completion. Keep work short while the runtime completes GC notifications.\n    fn garbage_collection_finished(&self) -> Result { Ok(()) }\n",
    "    /// Supply replacement IL for a requested method recompilation. The context is valid only during this callback.\n    fn get_rejit_parameters(&self, context: &crate::RejitContext<'_>) -> Result { Ok(()) }\n",
    "    /// Observe a completed ReJIT attempt; inspect its status to determine success.\n    fn rejit_compilation_finished(&self, event: crate::RejitCompilationFinished) -> Result { Ok(()) }\n",
    "    /// Observe an event of a session that the profiler started with [`ProfilerContext::start_event_pipe_session`](crate::ProfilerContext::start_event_pipe_session).\n    ///\n    /// The callback runs on the thread that writes the event, inside the write, wherever the\n    /// writer is: it can be inside a garbage collection or hold locks of the runtime. Do\n    /// little here, do not block, and do not wait for another thread. The context names\n    /// the provider; an [`EventPipeEvent`](crate::EventPipeEvent) can be written and an\n    /// [`ObjectHandle`](crate::ObjectHandle) destroyed from here.\n    ///\n    /// # Reports from inside the SDK\n    ///\n    /// The runtime delivers an event from inside the call that writes it. The SDK does not\n    /// call the profiler from inside an operation of the SDK on the same thread, so this\n    /// callback is not made for an event that\n    /// [`EventPipeEvent::write`](crate::EventPipeEvent::write) writes, nor for an event that\n    /// the runtime writes on the calling thread while it carries out any other operation of\n    /// the SDK. The events of every other writer arrive.\n    fn event_pipe_event_delivered(&self, context: &crate::EventPipeContext<'_>, event: crate::EventPipeEventDelivered<'_>) -> Result { Ok(()) }\n",
    "    /// Observe a new EventPipe provider. Enable [`EventMask::EVENT_PIPE`](crate::EventMask::EVENT_PIPE) at startup.\n    ///\n    /// The context names the provider. The providers that exist before the profiler loads,\n    /// which include those of the runtime, are not reported.\n    ///\n    /// # Reports from inside the SDK\n    ///\n    /// The runtime reports a provider from inside the call that creates it. The SDK does\n    /// not call the profiler from inside an operation of the SDK on the same thread, so\n    /// this callback is not made for a provider that\n    /// [`ProfilerContext::create_event_pipe_provider`](crate::ProfilerContext::create_event_pipe_provider)\n    /// creates.\n    fn event_pipe_provider_created(&self, context: &crate::EventPipeContext<'_>, event: crate::EventPipeProviderCreated) -> Result { Ok(()) }\n",
];

const DISPATCH: &str = "#![allow(non_snake_case, unused_variables, clippy::too_many_arguments)]\nuse crate::{sys::*, Profiler};\nuse crate::sys::AbiTransferable;\nuse std::{ffi::c_void, ptr::NonNull};\nuse super::Object;\n";

const INPUT: &str = "crates/clr-profiler-sys/bindings/icor_profiler_callback.rs.in";

const IUNKNOWN: &str = "crate::sys::IUnknownVTable { QueryInterface: super::object_query::<P>, AddRef: super::object_add_ref::<P>, Release: super::object_release::<P> }";

struct Method {
    name: String,
    parameters: Vec<(String, String)>,
}

struct Interface {
    name: String,
    parent: String,
    methods: Vec<Method>,
}

/// Snake-case a callback name, keeping JIT/ReJIT/GC acronyms as one word.
pub(super) fn snake(name: &str) -> String {
    let name = name
        .replace("ReJIT", "Rejit")
        .replace("JIT", "Jit")
        .replace("GC", "Gc");
    // Emulates `(?<!^)(?=[A-Z][a-z])`: an underscore before every interior
    // uppercase letter that starts a capitalized word.
    let characters: Vec<char> = name.chars().collect();
    let mut output = String::with_capacity(name.len() + 8);
    for (index, &character) in characters.iter().enumerate() {
        if index > 0
            && character.is_ascii_uppercase()
            && characters
                .get(index + 1)
                .is_some_and(char::is_ascii_lowercase)
        {
            output.push('_');
        }
        output.push(character);
    }
    output.to_lowercase()
}

fn interfaces(root: &Path) -> Result<Vec<Interface>> {
    let source = read_text(&root.join(INPUT))?;
    let source = regex!(r"//[^\n]*").replace_all(&source, "");
    let mut interfaces = Vec::new();
    for found in
        regex!(r"(?s)pub unsafe interface (\w+): (\w+)\s*\{(.*?)\n    \}").captures_iter(&source)
    {
        if !found[1].starts_with("ICorProfilerCallback") {
            continue;
        }
        let mut methods = Vec::new();
        for method in
            regex!(r"(?s)pub (?:unsafe )?fn (\w+)\((.*?)\)\s*->\s*(\w+);").captures_iter(&found[3])
        {
            let parameters = method[2]
                .replace("&self", "")
                .split(',')
                .filter(|argument| !strip(argument).is_empty())
                .map(|argument| {
                    let (name, ty) = strip(argument).split_once(':').ok_or_else(|| {
                        format!(
                            "Unrecognized callback parameter in {}: {argument}",
                            &method[1]
                        )
                    })?;
                    Ok((strip(name).to_string(), strip(ty).to_string()))
                })
                .collect::<Result<Vec<_>>>()?;
            methods.push(Method {
                name: method[1].to_string(),
                parameters,
            });
        }
        interfaces.push(Interface {
            name: found[1].to_string(),
            parent: found[2].to_string(),
            methods,
        });
    }
    Ok(interfaces)
}

fn lookup(table: &[(&str, &'static str)], method: &str) -> Option<&'static str> {
    table
        .iter()
        .find(|(name, _)| *name == method)
        .map(|(_, value)| *value)
}

/// Write the `Profiler` trait with raw callback defaults and the static vtables.
pub(super) fn generate(root: &Path, contracts: &Contracts) -> Result<()> {
    let input = root.join(INPUT);
    let source = read_text(&input)?;
    let (header, _) = split_license_header(&source, &input)?;
    let header = generated_header(header, INPUT) + "\n";
    let mut trait_source = header.clone() + &TRAIT.concat();
    let mut dispatch = header + DISPATCH;
    for Interface {
        name,
        parent,
        methods,
    } in interfaces(root)?
    {
        for Method {
            name: method,
            parameters,
        } in &methods
        {
            let function = snake(method);
            let abi_parameters = parameters
                .iter()
                .map(|(name, ty)| format!("{name}: <{ty} as AbiTransferable>::Abi"))
                .collect::<Vec<_>>()
                .join(", ");
            let separator = if abi_parameters.is_empty() { "" } else { ", " };
            let signature =
                format!("this: NonNull<NonNull<{name}VTable>>{separator}{abi_parameters}");
            let arguments = parameters
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let special = lookup(SPECIAL, method);
            if special.is_none() {
                let names: Vec<String> = parameters.iter().map(|(name, _)| name.clone()).collect();
                let documentation = parameter_docs(contracts, &name, method, &names)?;
                let mut native = method_docs(contracts, &name, method);
                if native.is_empty() {
                    native = format!("/// Native {name}::{method}.\n");
                }
                let separator = if parameters.is_empty() { "" } else { ", " };
                let reentrant = lookup(REENTRANT, method).map_or_else(String::new, |what| {
                    format!(
                        "    ///\n    /// # Reports from inside the SDK\n    ///\n    /// The runtime also makes this callback from inside the call that causes it, on\n    /// the calling thread. The SDK does not call this method on a thread that is\n    /// inside one of its own native operations, so the profiler is not told of\n    /// {what}.\n"
                    )
                });
                trait_source.push_str(&format!(
                    "{native}{documentation}{reentrant}    ///\n    /// # Safety\n    /// Arguments are valid only for this callback. Obey the official thread/GC rules.\n    #[allow(unused_variables)]\n    unsafe fn raw_{function}(&self{separator}{abi_parameters}) -> Result {{ Ok(()) }}\n"
                ));
            }
            let defaults = lookup(DEFAULTS, method).unwrap_or_default();
            let call = match special {
                Some(call) => call.to_string(),
                None if lookup(REENTRANT, method).is_some() => {
                    format!("object.unless_reentrant(|user| user.raw_{function}({arguments}))")
                }
                None => format!("object.user()?.raw_{function}({arguments})"),
            };
            let unsafe_call = special.is_none()
                || matches!(
                    method.as_str(),
                    "Initialize"
                        | "InitializeForAttach"
                        | "GarbageCollectionStarted"
                        | "GetReJITParameters"
                        | "EventPipeEventDelivered"
                );
            let (safety, expression) = if unsafe_call {
                (
                    "// SAFETY: dispatch is synchronous within the native callback; CLR-supplied\n    // arguments and borrowed interfaces remain valid until this call returns.\n    ",
                    format!("unsafe {{ {call} }}"),
                )
            } else {
                ("", call)
            };
            let lifecycle = matches!(
                method.as_str(),
                "Initialize" | "InitializeForAttach" | "Shutdown" | "ProfilerDetachSucceeded"
            );
            dispatch.push_str(&format!(
                "unsafe extern \"system\" fn {function}<P: Profiler>({signature}) -> HRESULT {{\n    // SAFETY: CLR calls the vtable with this live COM object's first field.\n    let object = unsafe {{ &*this.as_ptr().cast::<Object<P>>() }};\n    {defaults}\n    {safety}object.invoke({lifecycle}, || {expression})\n}}\n"
            ));
        }
        let fields = methods
            .iter()
            .map(|method| format!("            {}: {}::<P>", method.name, snake(&method.name)))
            .collect::<Vec<_>>()
            .join(",\n");
        let parent_value = if parent == "IUnknown" {
            IUNKNOWN.to_string()
        } else {
            format!("Object::<P>::{}", parent.to_uppercase())
        };
        dispatch.push_str(&format!(
            "impl<P: Profiler> Object<P> {{\n    pub(super) const {}: {name}VTable = {name}VTable {{\n        parent: {parent_value},\n{fields}\n    }};\n}}\n",
            name.to_uppercase()
        ));
    }
    trait_source.push_str("}\n");
    let crate_source = root.join("crates/clr-profiler/src");
    write_text(&crate_source.join("raw_callbacks.rs"), &trait_source)?;
    write_text(&crate_source.join("dispatch/generated.rs"), &dispatch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snake_case_matches_the_lookahead_rules() {
        assert_eq!(snake("Initialize"), "initialize");
        assert_eq!(snake("JITCompilationStarted"), "jit_compilation_started");
        assert_eq!(snake("GetReJITParameters"), "get_rejit_parameters");
        assert_eq!(
            snake("GarbageCollectionStarted"),
            "garbage_collection_started"
        );
        assert_eq!(snake("RootReferences2"), "root_references2");
        assert_eq!(
            snake("COMClassicVTableCreated"),
            "com_classicv_table_created"
        );
        assert_eq!(snake("GetReJITParametersAB"), "get_rejit_parametersab");
        assert_eq!(snake("MovedReferences"), "moved_references");
        assert_eq!(snake("Ab"), "ab");
    }
}
