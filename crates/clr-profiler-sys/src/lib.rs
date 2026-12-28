// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

#![doc = include_str!("../README.md")]

//!
//! # Safety
//!
//! Native methods are `unsafe`: callers must obey each method's callback, thread,
//! buffer, ownership and runtime-lifetime restrictions. Owning a COM reference does
//! not keep the CLR, a module or the profiler library alive.
#![allow(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    unused_imports
)]

mod abi;
/// Native-width scalar aliases, structures, callback pointers, flags and metadata tokens.
pub mod ffi;
/// Owning COM wrappers and native vtables. All native operations retain their unsafe contracts.
pub mod interfaces;
mod token;
pub use abi::*;
pub use ffi::*;
pub use interfaces::*;
pub use token::Token;
