// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Shared profiler DLL link settings; copied into independent generated projects.
fn main() {
    println!("cargo::rerun-if-changed={}", file!());
    // The repository's Cargo example launcher rebuilds its cdylib for this target.
    println!(
        "cargo::rustc-env=CLR_EXAMPLE_TARGET={}",
        std::env::var("TARGET").expect("Cargo supplies TARGET to build scripts")
    );
    // Inspect the target rather than the build-script host for cross compilation.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        // COM loads these by name. PRIVATE keeps the DLL exports while excluding
        // them from the import library, as required by MSVC's LNK4104 diagnostic.
        // Restrict the flags to the cdylib, never test executables or build tools.
        println!("cargo::rustc-link-arg-cdylib=/EXPORT:DllGetClassObject,PRIVATE");
        println!("cargo::rustc-link-arg-cdylib=/EXPORT:DllCanUnloadNow,PRIVATE");
    }
}
