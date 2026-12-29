# clr-profiler-il

Decode, edit and encode .NET CIL method bodies.

- `Method` parses tiny and fat method headers, instructions and exception-handling sections, and encodes them back to bytes.
- `MethodEditor` edits a method body through stable labels: it widens short branches, relocates branch and switch targets and exception regions, and writes exception clauses in fat sections.
  An `InsertPolicy` says whether branches to the place of an insertion run the inserted code and which exception regions that code joins.
  Branches and switches are read, retargeted, inverted, inserted and put in the place of other instructions by label.
  Exception regions are listed, added, changed and removed, and checked against the runtime's rules for where their blocks lie.
  A whole body is wrapped in a `try` block with a finally or fault handler, with every return rewritten to leave through it.
  `MethodEditor::new` builds a body from instructions.
- `decode_instructions` returns owned instructions with their byte offsets.
- `Signature` parses ECMA-335 method, field, local variable and method specification signatures with bounded recursion, and encodes them again.
  `LocalSignature` adds locals to the signature of a body.
- `Opcode` holds the opcode table as associated constants, such as `Opcode::CALL` and `Opcode::RET`, with lookups by encoding; both are generated from the .NET runtime's `opcode.def`.

The names are uniform: a type that reads the binary format has a `parse` constructor, and a type that writes it has `to_bytes`.

```rust
use clr_profiler_il::{Error, Instruction, MethodEditor};

fn main() -> Result<(), Error> {
    // A tiny method body: ldc.i4.1; ret
    let mut editor = MethodEditor::parse(&[10, 0x17, 0x2a])?;
    let first = editor.labels().next().unwrap();
    editor.insert_before(first, [Instruction::nop()])?;
    let body = editor.emit()?;
    assert_eq!(body, [14, 0x00, 0x17, 0x2a]);
    Ok(())
}
```

The editor keeps a stack bound for the header, which grows with each edit.
A `Probe` is a checked, stack-neutral sequence that raises the bound by exactly its own depth; other inserted instructions raise it by what they push.
State an exact bound with `set_max_stack`, which is also needed after an edit that changes control flow.

Instructions, operands, methods, sections and signatures implement `Clone`, `PartialEq`, `Eq` and `Hash`, so an instruction is compared with one built by a constructor, as in `instruction == Instruction::call(token)`.
Floating-point operands compare by bit pattern, as the encoded instructions do.

An `Error` has a `kind()` and, when the failure belongs to a position in the input, an `offset()`: the first byte of the instruction or section that could not be decoded, or the point at which a signature stopped decoding.
Its message says both, as in `unknown or unsupported opcode at byte offset 12`.

Parsing and encoding validate structure, not semantics: they do not verify stack depth, types, tokens or exception-handling rules.
Callers that install rewritten IL must supply valid tokens and signatures, and must state the stack bound themselves where the editor cannot keep it.
Token operands and local signatures use the `Token` type; wrapping a value does not check that the row exists.

The crate has no runtime dependency on the CLR and can be used to process method bodies offline.
It is part of [clr-profiler-sdk](https://github.com/russcam/clr-profiler-sdk) and re-exported by [`clr-profiler`](https://docs.rs/clr-profiler) as `clr_profiler::il`.

## License

Licensed under the Apache License, Version 2.0.
Portions derived from [clr-profiler](https://github.com/camdenreslink/clr-profiler) and from the .NET runtime opcode definitions are licensed under the MIT License, as identified in source file headers.
See `LICENSE`, `LICENSE-DOTNET-MIT` and `NOTICE` in the package.
