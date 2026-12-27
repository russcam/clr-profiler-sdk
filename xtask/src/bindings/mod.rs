// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Binding generation and ABI audits derived from pinned native declarations.
//!
//! Generated files carry the license header of their binding input, or an
//! Apache-2.0 header for ABI fixtures; the staging caller runs rustfmt.
use crate::Result;
use std::path::Path;

/// Compile a constant pattern once; invalid built-in patterns are programming errors.
macro_rules! regex {
    ($pattern:expr) => {{
        static PATTERN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new($pattern).expect("built-in pattern must compile")
        });
        &*PATTERN
    }};
}

mod abi;
mod callbacks;
pub(crate) mod constants;
mod docs;
mod interfaces;
mod layout;
mod profiling;
mod signatures;
mod text;

/// Regenerate binding inputs, wrappers, callbacks and ABI fixtures under `root`.
///
/// `root` is normally an isolated stage. Audits fail before any later step runs;
/// generated Rust is left unformatted for the caller.
pub(crate) fn generate(root: &Path) -> Result<()> {
    profiling::refresh(root)?;
    let contracts = docs::load_contracts(root)?;
    interfaces::generate(root, &contracts)?;
    callbacks::generate(root, &contracts)?;
    abi::check(root)?;
    signatures::audit(root)?;
    layout::probe(root)?;
    layout::import(root, &root.join("tests/abi/windows-x64-layout.json"))
}

/// Check formatted output under `root` for complete native documentation coverage.
pub(crate) fn validate(root: &Path) -> Result<()> {
    docs::validate(root)
}
