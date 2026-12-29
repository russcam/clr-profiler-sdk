# IL and metadata

## Editing method bodies

`clr-profiler-il` provides two views of a method body:

- `Method` parses the header, instructions and exception-handling sections, and encodes them back to bytes.
  It is a structural view for inspection.
- `MethodEditor` is the editing API.
  It converts relative branch targets, switch targets and exception-region boundaries to stable labels before editing, widens short branches (including `leave.s`) when they no longer fit, emits fat exception sections when needed, and rejects edits that would split a prefix from its instruction.

```rust
use clr_profiler_il::{Error, Instruction, MethodEditor};

fn main() -> Result<(), Error> {
    // A tiny method body: ldc.i4.1; ret
    let mut method = MethodEditor::parse(&[10, 0x17, 0x2a])?;
    let first = method.labels().next().unwrap();
    method.insert_before(first, [Instruction::nop()])?;
    let body = method.emit()?;
    assert_eq!(body, [14, 0x00, 0x17, 0x2a]);
    Ok(())
}
```

Inserting before a label leaves the label attached to the original instruction, so branches to it skip the inserted code.
An entry probe inserted before the first instruction is therefore outside any original `try` region.

Emission validates structure, not semantics.
The editor keeps the max stack of the header it parsed, and `emit` writes it back.
There is no automatic stack inference for arbitrary calls, so raise the bound with `set_max_stack` when inserted code needs more.
The caller is also responsible for correct call signatures, tokens, locals and exception-handling semantics.
Invalid and reserved opcodes are rejected by the editor, when it parses a body and when an edit supplies an instruction.
`Opcode::is_reserved` identifies the reserved entries, which the runtime's table names `unused`.
One of them is `0xFE 0x19`, which ECMA-335 assigns to the `no.` prefix: the runtime does not implement that prefix, so a body that uses it is rejected.

The opcode table is a set of associated constants on `Opcode`, such as `Opcode::CALL` and `Opcode::RET`, so an instruction's opcode is compared or matched by name.
The constants and the byte decoding tables are generated from the .NET runtime's `opcode.def`; see the [development guide](development.md#opcodes).

Instructions and operands implement `PartialEq`, `Eq` and `Hash`, so a whole instruction is compared with one built by a constructor, as in `instruction == Instruction::call(token)`.
Floating-point operands compare by bit pattern, so a NaN operand equals itself and `0.0` differs from `-0.0`, as the encoded instructions do.
Methods, headers, sections and signatures compare structurally in the same way.

### Errors

The parsers and the editor return `Error`, which has a `kind()` and an `offset()`.
The offset counts bytes from the start of the input: it is the first byte of the instruction or section that could not be decoded, or of the instruction the editor rejected, such as a branch whose target is not an instruction.
An exception clause that is malformed, or whose try block, handler or filter does not start and end on an instruction, is reported at the first byte of that clause.
A prefix separated from the instruction it qualifies, because a branch, a switch or an exception region lands between them or the body ends after it, is reported at the first byte of the prefix.
When `MethodEditor::parse` fails, only a malformed header is left without a position.
An edit that names an unknown label, or a size that cannot be encoded, reports no offset because it does not belong to a position in the input.
`ErrorKind` is `#[non_exhaustive]`, so match it with a wildcard arm.
The message says both the kind and the offset, as in `unknown or unsupported opcode at byte offset 12`.

## Signatures

`Signature::parse` supports method, field, local variable and method specification blobs, including generic parameters and instantiations, arrays, custom modifiers, function pointers and vararg sentinels.
Parsing bounds counts by the input length and nesting depth by 64.
It does not resolve tokens, check generic constraints or verify legality.
A malformed blob is reported as `ErrorKind::InvalidSignature` with the offset at which decoding stopped.

## Metadata

The callback-scoped `ModuleMetadata` supports type and method lookup, method enumeration, user strings, type, member and assembly references and local signature emission.
Native enumeration handles are closed automatically, including on errors.
Emitted metadata belongs to the CLR; copied names and signatures belong to Rust.
No wrapper keeps a module loaded.
Emission APIs whose correctness depends on token validity are `unsafe`.

## Installing IL

`JitContext::set_il` (during `jit_compilation_started`) and `RejitContext::set_il` (during `get_rejit_parameters`) install a new method body.
Both are `unsafe`: syntax, stack bounds, call signatures, metadata tokens, control flow and exception semantics are the caller's responsibility.
`replace_return_i32` is a checked alternative that emits a known-valid body for methods with the supported signature.

## Examples

- The [instrumentation example](../examples/instrumentation-profiler/src/lib.rs) replaces a method body at JIT time.
- The [coverage example](../examples/coverage-profiler/src/lib.rs) emits a member reference and inserts a counter call at method entry, and grows a method containing a `switch` and `try`/`finally` by 200 `nop`s to exercise relocation.
- The [entry/exit example](../examples/entry-exit-profiler/README.md) calls managed probes on entry and on every normal return.
- The [ReJIT example](../examples/rejit-profiler/src/lib.rs) requests recompilation and supplies the new body.

## Testing

Unit fixtures compare 15 compiler-produced method bodies with `System.Reflection.Metadata` results (code bytes, max stack, exception-clause counts and normalized round trips).
Relocation is tested against a reference model in `crates/clr-profiler-il/tests/support/reference.rs` that shares no code with the editor.
The model reads headers, branch operands and exception clauses from the raw bytes, knows each instruction only by where it was in the original body, and predicts every byte of the emitted body, including all six fields of every exception clause.
The relocation tests apply each edit to the editor and to the model, which must agree on whether the edit is accepted and on the emitted body.
They cover chains of short branches in which widening one pushes the next out of range, forward and backward, for every short branch form at its exact limit; switches with no cases, with cases before, after and at the switch, and with a large table; insertion at every boundary of catch, filter, finally and fault regions, nested and adjacent regions, and small clause fields that outgrow their width; and every insertion point, removal, replacement and inserted branch in the 15 compiler-produced bodies.
Every instruction constructor is checked against the opcode table: it builds the opcode it is named after, its encoding decodes to the same instruction, and every executable opcode has exactly one.
Fuzzing exercises malformed bodies and signatures, and edits every body the editor accepts with a script taken from the input, compared with the same model after each step.
These tests validate structure; they do not prove that a transformation preserves program meaning.
`cargo xtask coverage` reports the line and branch coverage of these tests; see the [development guide](development.md#coverage).
Automatic max-stack inference and ILVerify-based differential testing are not implemented.
