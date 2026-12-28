# clr-profiler-il

Decode, edit and encode .NET CIL method bodies.

- `Method` parses tiny and fat method headers, instructions and exception-handling sections, and encodes them back to bytes.
- `MethodEditor` edits a method body through stable labels: it widens short branches, relocates branch and switch targets and exception regions, and emits fat sections when needed.
- `decode_instructions` returns owned instructions with their byte offsets.
- `Signature` parses ECMA-335 method, field, local variable and method specification signatures with bounded recursion.
- `Opcode` holds the opcode table as associated constants, such as `Opcode::CALL` and `Opcode::RET`, with lookups by encoding; both are generated from the .NET runtime's `opcode.def`.

The names are uniform: a type that reads the binary format has a `parse` constructor, and a type that writes it has `to_bytes`.

```rust
use clr_profiler_il::{Instruction, MethodEditor};

// A tiny method body: ldc.i4.1; ret
let mut editor = MethodEditor::parse(&[10, 0x17, 0x2a])?;
let first = editor.labels().next().unwrap();
editor.insert_before(first, [Instruction::nop()])?;
let body = editor.emit(editor.max_stack())?;
assert_eq!(body, [14, 0x00, 0x17, 0x2a]);
# Ok::<(), clr_profiler_il::Error>(())
```

Parsing and encoding validate structure, not semantics: they do not verify stack depth, types, tokens or exception-handling rules.
Callers that install rewritten IL must supply a sufficient max stack and valid tokens and signatures.
Token operands and local signatures use the `Token` type; wrapping a value does not check that the row exists.

The crate has no runtime dependency on the CLR and can be used to process method bodies offline.
It is part of [clr-profiler-sdk](https://github.com/russcam/clr-profiler-sdk) and re-exported by [`clr-profiler`](https://docs.rs/clr-profiler) as `clr_profiler::il`.

## License

Licensed under the Apache License, Version 2.0.
Portions derived from [clr-profiler](https://github.com/camdenreslink/clr-profiler) and from the .NET runtime opcode definitions are licensed under the MIT License, as identified in source file headers.
See `LICENSE`, `LICENSE-DOTNET-MIT` and `NOTICE` in the package.
