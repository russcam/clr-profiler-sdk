# 0001: Own the COM ownership layer

Status: Accepted.

## Context

The profiling and metadata interfaces were originally declared with Microsoft's [`com`](https://github.com/microsoft/com-rs) crate, version 0.6.
Its ABI layouts work with the CLR, but its public `AbiTransferable` API has two safety problems.
Safe `from_abi` can construct an owning interface from an arbitrary `NonNull` pointer, or duplicate ownership without `AddRef`.
The interface `set_abi` implementation returns a pointer into temporary storage.
The repository is archived, so an upstream fix cannot be relied on.

## Options

- Vendor a corrected fork.
  This would also keep registration, apartments, class macros and platform APIs that a CLR profiler does not use.
- Adopt a Windows-focused COM library such as `windows-rs`.
  Switching the whole binding surface would need separate evidence that it works with the CLR's cross-platform PAL on Linux.
- Keep the interface declarations and add a small, explicit ownership layer.

## Decision

Keep the declarations in `crates/clr-profiler-sys/bindings` and generate wrappers with a small `native_interface!` macro.
Generation is checked in and never runs during consumers' builds.

- Constructing an owning reference from a raw pointer is `unsafe` and transfers exactly one reference.
- `Clone` calls `AddRef`; `Drop` calls `Release`; borrowing an ABI pointer does neither.
- Interfaces are neither `Send` nor `Sync` by default.
- All native methods are `unsafe`.
- `QueryInterface` accepts every non-negative `HRESULT` and rejects a null result.
- There is no temporary output-storage helper.

## Consequences

The SDK has no COM dependency and controls every ownership transition.
Vtable layout and identity tests against the official headers, reference-balance tests and real CLR loading and instrumentation tests guard the layer.
Matching slot counts alone does not prove the full native contract, so argument classes and structure layouts are checked separately, and parameter semantics remain documented `unsafe` obligations.
