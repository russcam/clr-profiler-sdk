# Inspecting IL

Use `ModuleMetadata::il_listing` for a readable listing, or `JitContext::il_instructions` for owned instruction records with offsets.
Both are available with the default `il` feature, and neither installs or changes IL.

## Running the IL examples

```sh
cargo run --example entry-exit-profiler -- --dump-il
cargo run --example assembly-loader-profiler -- --dump-il
```

These build the native and managed components and stream the complete output; see the [examples guide](../examples/README.md).
To also run the integration assertions and save logs, use:

```sh
cargo xtask inspect-il --example entry-exit --runtime 10
cargo xtask inspect-il --example assembly-loader --runtime 11 --skip-build
```

`--full-output` prints the structured instruction rows and the managed execution trace as well as the listings.
Logs are saved under `artifacts/il-codes`.
The assembly-loader example prints the emitted loader, including its `try`/`catch` wrapper, and the rewritten bootstrap and target methods.

## Readable listings

In a JIT callback that permits blocking:

```rust,ignore
let caller = ctx.method()?;
let metadata = ctx.metadata()?;
let body = clr_profiler::il::Method::parse(&ctx.il_body()?)?;
println!("{}", metadata.il_listing("Before", &body, &caller)?);
```

For a rewritten body, parse the bytes emitted by `MethodEditor` and pass that `Method` with the same caller and metadata scope.
This works before the replacement is installed, as long as new tokens have already been emitted into that scope.
The entry/exit example does this when `CLR_ENTRY_EXIT_DUMP_IL=1`:

```text
After EntryExitFixture.Program::Target (0x06000001)
.maxstack 3
.locals 0x11000004 /* (...); sig: 0704113908113908 */
  IL_0000: call 0x0a000032 /* Sdk.DynamicProbes.Hooks::Enter () -> void */
  .try { // IL_0005 to IL_00d9
    ...
    IL_0035: stloc.3
    IL_0036: leave IL_00df
    ...
    .try { // IL_004c to IL_009f
      ...
    }
    .finally { // IL_009f to IL_00d5
      ...
    }
    IL_00d5: ldloc.1
    IL_00d6: stloc.3
    IL_00d7: leave.s IL_00df
  }
  .finally { // IL_00d9 to IL_00df
    IL_00d9: call 0x0a000033 /* Sdk.DynamicProbes.Hooks::Exit () -> void */
    IL_00de: endfinally
  }
  IL_00df: ldloc.3
  IL_00e0: ret
```

Token values and offsets differ between builds.
Listings include the max stack, decoded locals and raw local signature bytes, method, field and type names, escaped user strings, absolute branch and switch labels, and indented `.try`, `.catch`, `.finally`, `.filter`/`.handler` and `.fault` blocks.
Each nesting level adds two spaces, and range comments use exclusive ends.
Multiple catch clauses that share a `try` range open it once; nested regions close inside-out before any block opening at the same offset; blocks ending at the end of the method close before the end-of-code label.
Method specification arguments are shown alongside the generic method signature without substituting generic parameters.
Type references are metadata names, not proof of assembly binding.

The format is for diagnostics: it is not an ILAsm round-trip format or a stable text protocol, and it does not verify stack types, prefix combinations, branch targets, exception semantics or signature compatibility.
Numeric tokens are always kept, including when a name cannot be resolved.
Invalid tokens, unsupported token kinds, malformed signatures and diagnostic limits are shown as unresolved rather than hiding the rest of the body.
Shutdown, or a caller from a different module, is an error.

Exception ranges that cross, are ambiguous, have zero or overflowing lengths, or do not align with instruction boundaries cannot be shown as nested braces.
In those cases the listing keeps the flat instruction list and prints all raw clause ranges with an explanatory comment.

## Limits

Metadata text reads retry once with a larger buffer and accept at most 65,536 UTF-16 units.
Signature blobs are capped at 65,536 bytes.
Recursive resolution is capped at 32 levels and 512 token or type visits per operand.
Invalid UTF-16 is replaced, and embedded NULs in user strings are escaped.
No assembly is loaded and no managed code runs.
The formatter allocates and queries metadata, so keep it behind a diagnostic setting and avoid holding application locks while calling it.

Native buffer contracts are documented by [GetUserString](https://learn.microsoft.com/en-us/dotnet/core/unmanaged-api/metadata/interfaces/imetadataimport-getuserstring-method) and the runtime's [metadata implementation](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/md/compiler/import.cpp).
User strings use their returned length, including embedded NULs; metadata names use their terminating NUL.

## Programmatic inspection

```rust,ignore
for decoded in ctx.il_instructions()? {
    let instruction = decoded.instruction;
    println!("IL_{:04x}: {} {:?}", decoded.offset,
        instruction.opcode.name, instruction.operand);
}
```

Offsets count bytes from the first opcode, excluding the tiny or fat header and extra sections.
Prefixes have separate records.
Branch operands remain signed displacements from the end of the instruction; switch displacements start at the end of the whole switch table.
Snapshots own their data, but a retained token does not keep its module loaded.

`il::decode_instructions(&body)` returns the same records for bytes already in memory.
It expects a complete method body, including the header, not the output of managed `MethodBody.GetILAsByteArray()`.
