# Opcode generation input

`opcode.def` is an unmodified copy of the .NET runtime's [`src/coreclr/inc/opcode.def`](https://github.com/dotnet/runtime/blob/6d574553e558082e62acb45eec182efb57f44762/src/coreclr/inc/opcode.def) at commit `6d574553e558082e62acb45eec182efb57f44762`, retrieved 2026-12-08.
SHA-256: `53da8edf795fef2ae49f363b3681548ee7ae9e8428f2b319870127d896f6bdec`.
The source carries .NET Foundation MIT notices; the license is retained here.
Machine-readable provenance is in `source.json`.

This copy makes generation and CI independent of the network.
To update it, download an explicitly pinned official revision, retain the notices, update the provenance and hash, regenerate, and review the opcode changes.
Do not silently replace the source with an unrecorded `main` snapshot.

From the workspace root:

```text
cargo xtask generate-opcodes xtask/vendor/opcode.def
cargo xtask generate-opcodes xtask/vendor/opcode.def --check
```

An arbitrary local copy can be supplied instead.
The SDK's default output is `crates/clr-profiler-il/src/cil/opcode.rs`.
This input and the generator are not dependencies of the published SDK crates or ordinary consumer builds.
