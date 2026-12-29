# IL and metadata

## Editing method bodies

`clr-profiler-il` provides two views of a method body:

- `Method` parses the header, instructions and exception-handling sections, and encodes them back to bytes.
  It is a structural view for inspection.
- `MethodEditor` is the editing API.
  It converts relative branch targets, switch targets and exception-region boundaries to stable labels before editing, widens short branches (including `leave.s`) when they no longer fit, writes every exception clause in a fat section, and rejects edits that would split a prefix from its instruction.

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
Every insertion returns the labels of the instructions that it inserted, in order, so inserted code can be the target of a branch and can be inserted at, replaced and removed later.

### Where inserted code is valid

What is inserted between two instructions joins the exception regions of the first of them, whether it is inserted after the first or before the second.
Code inserted before the first instruction of a handler or a filter, or before the instruction that follows a protected block or a handler, is therefore the last code of the region before it, after that region's `leave`, `endfinally`, `endfilter`, `throw` or `rethrow`.
Nothing reaches such code, and it still must not fall through into what follows.
The JIT checks the control flow between exception regions for every block of a method, reached or not, in [`fgCheckBasicBlockControlFlow`](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/fgbasic.cpp#L4113-L4220), and it refuses a method whose last instruction [does not transfer control](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/fgbasic.cpp#L3326-L3333), so nothing that falls through can be inserted after the last instruction either.
On .NET 10.0.16 and 11.0.1, a `nop` inserted at any of these places makes the method throw `InvalidProgramException` when it is first called, and ILVerify reports nothing.
Until the editor can put code into the region that it is inserted in front of, which is [roadmap](roadmap.md#il-rewriting) work, insert after the first instruction of that region, or end the inserted code with a `leave` or a branch.

Two sequences have to stay whole for a method to stay verifiable, although it runs either way.
A delegate is verifiable only when `ldftn; newobj` or `dup; ldvirtftn; newobj` makes it, with nothing in between (ECMA-335 III.1.8.1.5), so ILVerify reports `DelegatePattern` after an insertion there.

Emission validates structure, not semantics.
The caller is responsible for correct call signatures, tokens, locals and exception-handling semantics.
Invalid and reserved opcodes are rejected by the editor, when it parses a body and when an edit supplies an instruction.
`Opcode::is_reserved` identifies the reserved entries, which the runtime's table names `unused`.
One of them is `0xFE 0x19`, which ECMA-335 assigns to the `no.` prefix: the runtime does not implement that prefix, so a body that uses it is rejected.

The opcode table is a set of associated constants on `Opcode`, such as `Opcode::CALL` and `Opcode::RET`, so an instruction's opcode is compared or matched by name.
The constants and the byte decoding tables are generated from the .NET runtime's `opcode.def`; see the [development guide](development.md#opcodes).

Instructions and operands implement `PartialEq`, `Eq` and `Hash`, so a whole instruction is compared with one built by a constructor, as in `instruction == Instruction::call(token)`.
Floating-point operands compare by bit pattern, so a NaN operand equals itself and `0.0` differs from `-0.0`, as the encoded instructions do.
Methods, headers, sections and signatures compare structurally in the same way.

### Stack bound

A method header states how many values the evaluation stack can hold, and the runtime rejects a method that pushes more.
The exact depth at an instruction depends on the signature of every call before it, which the editor does not have, so it keeps a bound that grows with each edit and `emit` writes it to the header.

A `Probe` is the checked way to insert code.
It is a straight-line sequence that takes no value it did not push and leaves none behind, so it can run wherever it is inserted, and the method needs at most the probe's own depth more than before.
`ProbeBuilder` tracks the depth as instructions are added.
Instructions with a fixed effect are counted from the opcode table, and a `call`, `callvirt`, `newobj` or `calli` is counted from the `MethodSignature` of what it calls.
Branches, `ret`, `throw`, `jmp`, prefixes and `localloc` are rejected, and so is a sequence that would take a value of the method's or leave one of its own.

```rust
use clr_profiler_il::{Error, Instruction, MethodEditor, Probe, Signature, Token};

fn main() -> Result<(), Error> {
    // static void Hit(int32), as its metadata signature.
    let Signature::Method(hit) = Signature::parse(&[0x00, 0x01, 0x01, 0x08])? else {
        unreachable!()
    };
    let probe = Probe::builder()
        .instruction(Instruction::load_int32(7))?
        .call(Instruction::call(Token::from_raw(0x0600_0002)), &hit)?
        .build()?;
    assert_eq!(probe.max_stack(), 1);

    // A tiny method body, whose header allows eight values: ldc.i4.1; ret
    let mut method = MethodEditor::parse(&[10, 0x17, 0x2a])?;
    let first = method.labels().next().unwrap();
    method.insert_probe_before(first, &probe)?;
    assert_eq!(method.max_stack(), 9);
    Ok(())
}
```

The signature given to `ProbeBuilder::call` is trusted.
It has to be the signature of the method that the token names, such as the blob that `define_member_ref` was called with or that `find_method` returned.

The bound is the sum of three parts:

- the bound of the parsed header, which is eight for a tiny header whatever the body needs;
- the depth of the deepest probe, because probes do not run inside one another;
- an allowance for plain edits.
  An inserted instruction adds what it pushes, with a call counted as pushing a result.
  Removing or replacing an instruction adds what it took from the stack, because those values now stay; for a call that is unknown, and the whole bound that the body had is added.

The result is never too small while every path through the edited body is a path of the body before, with instructions added or left out.
It is usually larger than the body needs.
A larger bound makes the JIT compiler's importer allocate a larger model of the evaluation stack while it compiles the method.
An edit that would take the bound past 65,535, the most a header can state, fails with `ErrorKind::StackDepth` and changes nothing.

`set_max_stack` states the bound of the body as it is, and later edits add to that.
Use it to state an exact bound that is known from the signatures.
It is required after an edit that changes where control goes and lets code be reached with more values on the stack than before: an inserted branch, or a removed or replaced branch, `ret` or `throw`.
The editor cannot bound those; exact stack analysis from signatures is on the [roadmap](roadmap.md).

### Errors

The parsers and the editor return `Error`, which has a `kind()` and an `offset()`.
The offset counts bytes from the start of the input: it is the first byte of the instruction or section that could not be decoded, or of the instruction the editor rejected, such as a branch whose target is not an instruction.
An exception clause that is malformed, or whose try block, handler or filter does not start and end on an instruction, is reported at the first byte of that clause.
A prefix separated from the instruction it qualifies, because a branch, a switch or an exception region lands between them or the body ends after it, is reported at the first byte of the prefix.
When `MethodEditor::parse` fails, only a malformed header is left without a position.
A rejected edit, or a size that cannot be encoded, reports no offset because it does not belong to a position in the input.
A rejected edit changes nothing, and its kind says what was wrong with it:

| Kind | The edit |
| --- | --- |
| `ErrorKind::UnknownLabel` | names a label that is not an instruction of the editor, as after its instruction was removed |
| `ErrorKind::SplitPrefix` | would come between a prefix and the instruction it qualifies, or would replace or remove one of the two |
| `ErrorKind::ReferencedLabel` | would remove an instruction that a branch, a switch or an exception region refers to |
| `ErrorKind::InvalidCil` | was given an instruction that it cannot take, such as a branch without a label, a prefix or an operand that the opcode does not take, or would remove the only instruction left |
| `ErrorKind::InvalidCilOpcode` | was given an internal or reserved opcode |

Labels are numbers, so a label of another editor is only reported when no instruction of this editor has that number.
`ErrorKind::StackDepth` is a probe that is not balanced, or a stack bound that a header cannot state; it has no offset either.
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
A body emitted by `MethodEditor` has valid syntax, and its stack bound holds under the conditions [above](#stack-bound).
`replace_return_i32` is a checked alternative that emits a known-valid body for methods with the supported signature.

## Examples

- The [instrumentation example](../examples/instrumentation-profiler/src/lib.rs) replaces a method body at JIT time.
- The [coverage example](../examples/coverage-profiler/src/lib.rs) emits a member reference and inserts a counter call at method entry as a probe, and grows a method containing a `switch` and `try`/`finally` by 200 `nop`s to exercise relocation.
- The [entry/exit example](../examples/entry-exit-profiler/README.md) calls managed probes on entry and on every normal return.
- The [ReJIT example](../examples/rejit-profiler/src/lib.rs) requests recompilation and supplies the new body.

## Testing

Unit fixtures compare 15 compiler-produced method bodies with `System.Reflection.Metadata` results (code bytes, max stack, exception-clause counts and normalized round trips).
Relocation is tested against a reference model in `crates/clr-profiler-il/tests/support/reference.rs` that shares no code with the editor.
The model reads headers, branch operands and exception clauses from the raw bytes, knows each instruction only by where it was in the original body, and predicts every byte of the emitted body, including all six fields of every exception clause.
The relocation tests apply each edit to the editor and to the model, which must agree on whether the edit is accepted and on the emitted body.
They cover chains of short branches in which widening one pushes the next out of range, forward and backward, for every short branch form at its exact limit; switches with no cases, with cases before, after and at the switch, and with a large table; insertion at every boundary of catch, filter, finally and fault regions, nested and adjacent regions, and small clause fields that outgrow their width; and every insertion point, removal, replacement and inserted branch in the 15 compiler-produced bodies.
The stack bound is part of what the model predicts: it has its own table of what each instruction takes from the stack and puts on it, written out from ECMA-335, and reads call signatures from their blobs.
The same table is compared with the generated opcode table for every opcode.
Probes are tested for each call form, for every kind of instruction they reject, and at the largest bound a header can state.
Every instruction constructor is checked against the opcode table: it builds the opcode it is named after, its encoding decodes to the same instruction, and every executable opcode has exactly one.
Fuzzing exercises malformed bodies and signatures, and edits every body the editor accepts with a script taken from the input, compared with the same model after each step.
These tests validate structure; they do not prove that a transformation preserves program meaning.
`cargo xtask coverage` reports the line and branch coverage of these tests; see the [development guide](development.md#coverage).
`cargo xtask verify-il` goes further for a compiled program: it rewrites every method body with a catalogue of transformations, and requires ILVerify to accept every method that it accepted before and the program to print what it printed before; see the [development guide](development.md#ilverify-differential-testing).
That is how the limits on [where inserted code is valid](#where-inserted-code-is-valid) were found.
Exact max-stack inference from signatures is not implemented.
