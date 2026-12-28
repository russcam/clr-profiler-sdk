# clr-profiler-sys

Raw .NET CLR profiling and metadata COM interfaces for Rust.

This crate provides:

- All `ICorProfilerCallback` (1-11) and `ICorProfilerInfo` (1-15) interfaces, the profiling enumerators, `ICorProfilerFunctionControl`, `IMethodMalloc` and `ICorProfilerAssemblyReferenceProvider`.
- The metadata interfaces used by profilers: `IMetaDataImport`, `IMetaDataImport2`, `IMetaDataEmit`, `IMetaDataEmit2`, `IMetaDataAssemblyImport`, `IMetaDataAssemblyEmit`, `IMetaDataDispenser` and `IMapToken`.
- Native types, flags, structures and callback signatures from `corprof.idl`, `cor.h` and `corhdr.h`.
- Owning COM references: cloning calls `AddRef`, dropping calls `Release`, and constructing from a raw pointer is `unsafe`.
- `Token`, a metadata token as a distinct type, shared by the IL and SDK crates.

Every native method is `unsafe` and documents the native parameters, directions and buffer annotations from the official headers.
Interface identities, vtable layouts, argument classes and structure layouts are tested against the official native headers.
Native enumerations are represented as open integer newtypes or `bitflags`, so values added by newer runtimes remain representable.

Most profilers should use the safe, scoped API in [`clr-profiler`](https://docs.rs/clr-profiler), which re-exports this crate as `clr_profiler::sys`.

This crate is part of [clr-profiler-sdk](https://github.com/russcam/clr-profiler-sdk).

## License

Licensed under the Apache License, Version 2.0.
Declarations and documentation derived from the .NET runtime headers are licensed under the MIT License.
See `LICENSE`, `LICENSE-DOTNET-MIT` and `NOTICE` in the package.
