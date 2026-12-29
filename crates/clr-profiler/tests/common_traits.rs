// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! The public types implement the common traits, checked as another crate sees them.

use clr_profiler::{
    AllocationKind, AllocationSample, AllocationSampleSource, AllocationSampling, AssemblyMetadata,
    AssemblyReference, AssemblyReferenceKey, AssemblyVersion, Capabilities, ClassInfo,
    CollectedGenerations, DetachRequester, EnterLeaveHooks, Error, EventDefinition, EventField,
    EventLevel, EventMask, EventPayload, EventPipeContext, EventPipeEvent, EventPipeEventDelivered,
    EventPipeProvider, EventPipeProviderConfig, EventPipeProviderCreated, EventPipeProviderId,
    EventPipeSession, EventType, EventValue, ExceptionThrown, FunctionContext, FunctionId,
    FunctionMapping, GarbageCollectionStarted, GcGeneration, GcReason, HResult, HandleKind,
    JitCompilationFinished, JitCompilationStarted, JitContext, MetadataScopeInfo, MethodInfo,
    ModuleContext, ModuleId, ModuleInfo, ModuleLoadFinished, ModuleMetadata, ObjectAllocated,
    ObjectContext, ObjectHandle, ProfilerContext, RejitCompilationFinished, RejitContext,
    RejitRequester, RuntimeInfo, RuntimeKind, StackFrame, StackSnapshotSummary, ThreadId, Token,
    TypeInfo,
};
use std::{collections::HashSet, fmt::Debug, hash::Hash};

/// A callback scope or handle: printable, but neither comparable nor constructible.
fn scope<T: Debug>() {}
/// A value the SDK reports: printable, comparable and usable as a map key.
fn value<T: Debug + Clone + PartialEq + Eq + Hash>() {}
/// An owned snapshot: a value that other crates can also build from its default.
fn snapshot<T: Debug + Clone + Default + PartialEq + Eq + Hash>() {}

#[test]
fn every_public_type_implements_the_traits_of_its_kind() {
    scope::<ProfilerContext<'_>>();
    scope::<JitContext<'_>>();
    scope::<ModuleContext<'_>>();
    scope::<ObjectContext<'_>>();
    scope::<RejitContext<'_>>();
    scope::<ModuleMetadata<'_>>();
    scope::<RejitRequester>();
    scope::<DetachRequester>();
    scope::<FunctionContext<'_>>();
    value::<EnterLeaveHooks>();
    value::<FunctionMapping>();
    scope::<ObjectHandle>();
    scope::<EventPipeProvider<'_>>();
    scope::<EventPipeEvent>();
    scope::<EventPipeSession>();
    scope::<EventPipeContext<'_>>();
    scope::<AllocationSampling>();

    // A handle, an event and a session are the scopes that leave their callbacks, for
    // any thread to use.
    fn shared<T: Send + Sync>() {}
    shared::<ObjectHandle>();
    shared::<DetachRequester>();
    shared::<EventPipeEvent>();
    shared::<EventPipeSession>();
    shared::<AllocationSampling>();

    // A value of an event is printable and comparable, and holds floats, which are
    // neither totally equal nor keys.
    fn written<T: Debug + Clone + Copy + PartialEq>() {}
    written::<EventValue<'_>>();

    value::<HandleKind>();
    value::<EventType>();
    value::<EventField<'_>>();
    value::<EventDefinition<'_>>();
    value::<EventLevel>();
    value::<EventPipeProviderId>();
    value::<EventPipeProviderConfig<'_>>();
    value::<EventPipeProviderCreated>();
    value::<EventPipeEventDelivered<'_>>();
    value::<EventPayload<'_>>();
    value::<ThreadId>();
    value::<AllocationKind>();
    value::<AllocationSampleSource>();
    value::<AllocationSample<'_>>();
    value::<JitCompilationStarted>();
    value::<JitCompilationFinished>();
    value::<ModuleLoadFinished>();
    value::<ObjectAllocated>();
    value::<ExceptionThrown>();
    value::<RejitCompilationFinished>();
    value::<GarbageCollectionStarted<'_>>();
    value::<CollectedGenerations<'_>>();
    value::<Error>();
    value::<EventMask>();
    value::<HResult>();
    value::<GcReason>();
    value::<GcGeneration>();

    snapshot::<RuntimeInfo>();
    snapshot::<RuntimeKind>();
    snapshot::<Capabilities>();
    snapshot::<MethodInfo>();
    snapshot::<ClassInfo>();
    snapshot::<StackFrame>();
    snapshot::<StackSnapshotSummary>();
    snapshot::<ModuleInfo>();
    snapshot::<MetadataScopeInfo>();
    snapshot::<TypeInfo>();
    snapshot::<AssemblyVersion>();
    snapshot::<AssemblyMetadata>();
    snapshot::<AssemblyReference>();
    snapshot::<AssemblyReferenceKey>();
    snapshot::<ModuleId>();
    snapshot::<FunctionId>();
    snapshot::<Token>();
}

#[cfg(feature = "il")]
#[test]
fn the_assembly_loader_types_implement_the_value_traits() {
    value::<clr_profiler::AssemblyLoader>();
    value::<clr_profiler::AssemblyLoaderOptions<'_>>();
}

/// A helper of the kind a profiler would unit test: it decides from a snapshot alone.
fn should_instrument(method: &MethodInfo) -> bool {
    method.type_name == "Program" && method.name == "Target"
}

#[test]
fn snapshots_can_be_built_outside_the_sdk_for_tests() {
    let mut method = MethodInfo::default();
    assert!(!should_instrument(&method));
    method.type_name = "Program".into();
    method.name = "Target".into();
    method.token = Token::from_raw(0x0600_0001);
    assert!(should_instrument(&method));

    let mut runtime = RuntimeInfo::default();
    assert_eq!(runtime.kind, RuntimeKind::default());
    assert_ne!(runtime.kind, RuntimeKind::CORE_CLR);
    runtime.major = 10;
    runtime.kind = RuntimeKind::CORE_CLR;
    assert_eq!(runtime.clone(), runtime);

    let mut frame = StackFrame::default();
    frame.function_id = FunctionId::from_raw(0x1000);
    let frames: HashSet<StackFrame> = [frame, frame, StackFrame::default()].into();
    assert_eq!(frames.len(), 2);
}

#[test]
fn an_assembly_identity_needs_only_the_fields_it_sets() {
    let identity = AssemblyMetadata {
        name: "Sdk.Probes".into(),
        version: AssemblyVersion {
            major: 1,
            ..AssemblyVersion::default()
        },
        ..AssemblyMetadata::default()
    };
    assert_eq!(identity.version.to_string(), "1.0.0.0");
    assert_eq!(identity.culture, None);
    assert!(identity.public_key.is_empty());
    assert!(identity.flags.is_empty());
    assert_eq!(identity.token, Token::NIL);
    assert_eq!(
        AssemblyReference::default().public_key_or_token,
        AssemblyReferenceKey::None
    );
    assert_eq!(MetadataScopeInfo::default().module_token, Token::NIL);
}
