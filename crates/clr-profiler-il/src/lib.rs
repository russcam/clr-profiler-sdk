// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

#![doc = include_str!("../README.md")]
#![allow(non_upper_case_globals, non_snake_case)]

mod ffi {
    pub use clr_profiler_sys::ffi::*;
}
pub use clr_profiler_sys::Token;
mod cil;
mod decode;
pub use decode::{DecodedInstruction, decode_instructions};
mod editor;
mod error;
pub use editor::{Label, MethodEditor};
mod signature;
pub use cil::*;
pub use error::Error;
pub use signature::{MethodSignature, Signature, TypeSignature};
