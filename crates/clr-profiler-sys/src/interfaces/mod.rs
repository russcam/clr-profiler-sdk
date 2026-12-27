// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.
//
// Portions derived from the Elastic APM .NET agent (https://github.com/elastic/apm-agent-dotnet).
// Original notice:
//
//   Licensed to Elasticsearch B.V under
//   one or more agreements.
//   Elasticsearch B.V licenses this file to you under the Apache 2.0 License.
//   See the LICENSE file in the project root for more information

mod icor_profiler_assembly_reference_provider;
mod icor_profiler_callback;
mod icor_profiler_function_control;
mod icor_profiler_function_enum;
mod icor_profiler_info;
mod icor_profiler_method_enum;
mod icor_profiler_module_enum;
mod icor_profiler_object_enum;
mod icor_profiler_thread_enum;
mod imap_token;
mod imetadata_assembly_emit;
mod imetadata_assembly_import;
mod imetadata_dispenser;
mod imetadata_emit;
mod imetadata_import;
mod imethod_malloc;
mod istream;

pub use icor_profiler_assembly_reference_provider::*;
pub use icor_profiler_callback::*;
pub use icor_profiler_function_control::*;
pub use icor_profiler_function_enum::*;
pub use icor_profiler_info::*;
pub use icor_profiler_method_enum::*;
pub use icor_profiler_module_enum::*;
pub use icor_profiler_object_enum::*;
pub use icor_profiler_thread_enum::*;
pub use imap_token::*;
pub use imetadata_assembly_emit::*;
pub use imetadata_assembly_import::*;
pub use imetadata_dispenser::*;
pub use imetadata_emit::*;
pub use imetadata_import::*;
pub use imethod_malloc::*;
pub use istream::*;

// Preserve the existing interfaces::* paths for the shared native value types.
pub use crate::ffi::{
    COR_PRF_EVENT_DATA, COR_PRF_EVENTPIPE_PARAM_DESC, COR_PRF_EVENTPIPE_PROVIDER_CONFIG,
    COR_PRF_FILTER_DATA, COR_PRF_HANDLE_TYPE, COR_PRF_HANDLE_TYPE_PINNED,
    COR_PRF_HANDLE_TYPE_STRONG, COR_PRF_HANDLE_TYPE_WEAK, COR_PRF_NONGC_HEAP_RANGE,
    EVENTPIPE_EVENT, EVENTPIPE_PROVIDER, EVENTPIPE_SESSION, EventPipeProviderCallback, LPCGUID,
    ObjectCallback, ObjectHandleID, UINT8, UINT32, UINT64,
};
