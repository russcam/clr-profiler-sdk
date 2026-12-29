// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

#![doc = include_str!("../README.md")]

mod ffi {
    pub use clr_profiler_sys::ffi::*;
}
pub use clr_profiler_sys::Token;
mod cil;
mod decode;
pub use decode::{DecodedInstruction, decode_instructions};
mod editor;
mod error;
pub use editor::{
    ExceptionRegion, Incoming, InsertPolicy, Label, MethodEditor, RegionId, RegionKind,
    RegionMembership, WrappedBody,
};
mod probe;
pub use probe::{Probe, ProbeBuilder};
mod signature;
pub use cil::*;
pub use error::{Error, ErrorKind};
pub use signature::{LocalSignature, MethodSignature, Signature, TypeSignature};
