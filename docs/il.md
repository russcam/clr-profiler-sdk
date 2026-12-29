# IL and metadata

## Editing method bodies

`clr-profiler-il` provides two views of a method body:

- `Method` parses the header, instructions and exception-handling sections, and encodes them back to bytes.
  It is a structural view for inspection.
- `MethodEditor` is the editing API.
  It converts relative branch targets, switch targets and exception-region boundaries to stable labels before editing, widens short branches (including `leave.s`) when they no longer fit, writes every exception clause in a fat section, and rejects edits that would split a prefix from its instruction.
  An insertion says whether the branches that went to its place run the inserted code and which exception regions that code joins; see [insertion policies](#insertion-policies).
  Branches and switches are read and changed by label; see [branches and switches](#branches-and-switches).
  Exception regions are listed, added, changed and removed by name; see [exception regions](#exception-regions).
  A whole body is put in a `try` block with a finally or fault handler by one call; see [wrapping a body](#wrapping-a-body).
  `MethodEditor::new` starts a body from instructions instead of parsing one.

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

### Insertion policies

Two things refer to the place where code is inserted: the branches and switch cases that go to the instruction after it, and the exception regions that start or end there.
An `InsertPolicy` says what happens to each, in two fields that are independent of each other.

| Field | Choice | Effect |
| --- | --- | --- |
| `incoming` | `Incoming::Keep` | Branches and switch cases keep going to the instruction, past the inserted code, which runs only when control falls into it. |
| `incoming` | `Incoming::Redirect` | Branches and switch cases go to the first inserted instruction, so the inserted code runs on every path to the instruction. |
| `regions` | `RegionMembership::Preceding` | The inserted code is in the exception regions of the instruction before it: a region that ended there grows to hold it, and a region that started there starts after it. |
| `regions` | `RegionMembership::Following` | The inserted code is in the exception regions of the instruction after it: a region that started there starts with it, and a region that ended there ends before it. |

Two combinations have names:

- `InsertPolicy::DETACHED` keeps the branches and joins the regions before.
  It is what `insert_before`, `insert_after`, `insert_probe_before` and `insert_probe_after` do.
  An entry probe inserted this way runs once for each call, even when a loop branches back to the first instruction, and stays outside a `try` block that starts there.
- `InsertPolicy::ATTACHED` redirects the branches and joins the regions after, so the inserted code takes the place of the instruction.
  A probe inserted this way before a `ret` runs however the `ret` is reached, and one inserted before the first instruction of a handler is the first code of that handler.

```rust
use clr_profiler_il::{Error, InsertPolicy, Instruction, MethodEditor, Probe};

fn main() -> Result<(), Error> {
    // br.s to the ret; nop; ret
    let mut method = MethodEditor::parse(&[0x12, 0x2b, 0x01, 0x00, 0x2a])?;
    let ret = method.labels().last().unwrap();
    let probe = Probe::builder()
        .instructions([Instruction::ldnull(), Instruction::pop()])?
        .build()?;
    method.insert_probe_before_with(ret, InsertPolicy::ATTACHED, &probe)?;
    // The branch goes to the probe: br.s; nop; ldnull; pop; ret, after a fat header.
    assert_eq!(method.emit()?[12..], [0x2b, 0x01, 0x00, 0x14, 0x26, 0x2a]);
    Ok(())
}
```

`insert_before_with`, `insert_after_with`, `insert_probe_before_with` and `insert_probe_after_with` take a policy.
Inserting after an instruction is inserting before the next one, so a policy means the same for both.
After the last instruction there are no branches to move, and `RegionMembership::Following` leaves the code outside the regions that ran to the end of the body.
Where no region starts or ends, the two choices for `regions` do the same.
A filter ends where its handler starts, so code inserted before the first instruction of the handler of a filter clause is in the filter with `RegionMembership::Preceding` and in the handler with `RegionMembership::Following`.
`insert_branch_before` and `insert_branch_after` insert a branch detached.
Only the first inserted instruction takes anything over, and an insertion of no instructions moves nothing.

The ILRewriter of the CLR profiler samples, and rewriters derived from it such as [the Datadog tracer's](https://github.com/DataDog/dd-trace-dotnet/blob/76ea08276a77979578d1aa8616e44415c6db6432/shared/src/native-src/il_rewriter.cpp#L337-L346), keep a clause as four pointers to instructions.
Their try end points at the first instruction after the block and their handler end at the last instruction of the handler.
Code that they insert before the instruction after a block therefore joins a `try` block, as `RegionMembership::Preceding` does, and stays out of a handler, as `RegionMembership::Following` does.
Where a handler and the `try` block around it end at the same instruction, those pointers put the code in the block and outside the handler.
One insertion here puts it in both or in neither; `set_region_bounds` then moves the one boundary, as [exception regions](#exception-regions) describes.

### Branches and switches

A branch and a switch name where they go by label, so the editor can say where control goes and an edit can change it without computing an offset.

| Method | What it does |
| --- | --- |
| `branch_target` | The label that a branch goes to, or `None` for an instruction that is not a branch. |
| `switch_targets` | The labels that the cases of a switch go to, in order, or `None` for an instruction that is not a switch. |
| `incoming` | The branches and switches that go to an instruction, in the order of the body, with a switch listed once however many of its cases go there. |
| `set_branch_target` | Sends a branch somewhere else. |
| `set_branch_opcode` | Gives a branch another branch opcode, such as the inverse of its condition, and keeps its target. |
| `set_switch_target` | Sends one case of a switch somewhere else. |
| `set_switch_targets` | Gives a switch a new list of cases, of any length. |
| `insert_switch_before`, `insert_switch_after` | Insert a switch with the given cases, detached, and return its label. |
| `retarget` | Sends every branch and switch case that goes to one instruction to another, and returns how many there were. |
| `replace_with_branch` | Puts a branch in the place of an instruction, under the same label. |
| `remove_with` | Removes an instruction and, with `Incoming::Redirect`, hands what referred to it to the instruction after it. |

A target is always an instruction of the editor.
It cannot be the end of the code, and it cannot be an instruction that a prefix qualifies, because a branch may only go to the prefix.
Either form of a branch opcode can be given.
A short branch is widened when it is emitted with its target out of reach of one byte, and a long branch stays long.

```rust
use clr_profiler_il::{Error, MethodEditor, Opcode};

fn main() -> Result<(), Error> {
    // ldc.i4.0; brtrue.s to the ret; nop; ret
    let mut method = MethodEditor::parse(&[0x16, 0x16, 0x2d, 0x01, 0x00, 0x2a])?;
    let labels: Vec<_> = method.labels().collect();
    let (branch, nop, ret) = (labels[1], labels[2], labels[3]);
    assert_eq!(method.branch_target(branch), Some(ret));
    assert_eq!(method.incoming(ret), [branch]);

    // Invert the condition and exchange the two ways out: brfalse.s to the nop, and a
    // branch to the ret for when the condition holds.
    method.set_branch_opcode(branch, Opcode::BRFALSE_S)?;
    method.set_branch_target(branch, nop)?;
    let taken = method.insert_branch_after(branch, Opcode::BR_S, ret)?;
    assert_eq!(method.incoming(ret), [taken]);
    // ldc.i4.0; brfalse.s; br.s; nop; ret, after a fat header.
    assert_eq!(
        method.emit()?[12..],
        [0x16, 0x2c, 0x02, 0x2b, 0x01, 0x00, 0x2a]
    );
    Ok(())
}
```

`retarget` moves the branches and the switch cases and leaves the exception regions where they are.
It is how code is put on the way to an instruction for some of what goes there: insert the code detached, then retarget, or set the target of the one branch that should run it.

`replace_with_branch` keeps the label of the instruction, so what went to the instruction goes to the branch.
A `ret` replaced with a `leave` to a shared epilogue is still reached by every branch that went to the `ret`, and the regions that started or ended at the `ret` start or end at the `leave`.
`replace` does the same for an instruction that is not a branch.

`remove` rejects an instruction that anything refers to.
`remove_with(label, Incoming::Redirect)` removes it and moves the references to the instruction after it, which is where they are once the instruction is gone: branches and switch cases go to the next instruction, and a region that started or ended at the instruction starts or ends at the next one.
It rejects a removal that would leave a reference with nowhere to go: a branch or a case to the last instruction of the body, or the only instruction of a `try` block, a filter or a handler.
It also rejects one that would make a handler or a filter start where another one does, which the [rules for regions](#exception-regions) forbid.
Removing an attached insertion this way puts back what the insertion took over.

#### A probe on an edge

A probe goes between instructions, so code that should run only when a branch is taken, or only when it is not, needs a place of its own.
That place is right after the branch, where inserted code joins the exception regions that the branch is in and may go wherever the branch could:

```text
    brtrue target               brtrue taken
next:                           <probe for the way on>
                                br next
                            taken:
                                <probe for the branch>
                                br target
                            next:
```

The way on gets `insert_probe_after` at the branch and `insert_branch_after` to the next instruction.
Each other way gets the same pair after that, to where it went, and `set_branch_target` or `set_switch_target` sends the branch or the case to its probe.
Nothing else is retargeted: what went to `target` or to `next` before still goes there, without running a probe.
The condition is not inverted, so this works for the comparisons that have no inverse for both integers and floating-point numbers.
Every instruction is reached with the stack that it was reached with before, so the stack bound that the editor keeps for the probes holds without `set_max_stack`.
The [coverage example](../examples/coverage-profiler/src/lib.rs) counts every way out of every conditional branch and switch of a method this way.

These edits change where control goes, so [where inserted code is valid](#where-inserted-code-is-valid) applies to them, and the editor does not check it.
A branch may not go into or out of a `try` block, a filter or a handler, an instruction that is reached with different stack depths does not verify, and the body may not end with an instruction that falls through.
After any of them the [stack bound](#stack-bound) is the caller's to state when code can be reached with more on the stack than before.

### Exception regions

An exception region is one clause of the exception table: a protected block, a handler, and a kind that says when the handler runs.
The editor names each region with a `RegionId`, which stays the same while the region changes, and describes it as an `ExceptionRegion`.

| Method | What it does |
| --- | --- |
| `regions` | The regions in the order of the exception table. |
| `region` | One region by name, or `None` once it is removed. |
| `add_region` | Adds a region of a kind for a protected block and a handler, and returns its name. |
| `remove_region` | Removes a region and leaves its instructions. |
| `set_region_bounds` | Gives a region another protected block, another handler, or both. |
| `set_region_kind` | Gives a region another kind: another type to catch, another filter, or a finally or fault for a catch. |

A block is named by its first and its last instruction, as in `first..=last`, so that no label stands for the end of the code.
`RegionKind` is `Catch` with the token of a type, `Filter` with the first instruction of the filter, `Finally` or `Fault`.
A filter runs from its first instruction to the first instruction of the handler, because the clause has no field for where it ends.
An `ExceptionRegion` is a view of the body as it is: after code is inserted into a block, the same region has another last instruction.

```rust
use clr_profiler_il::{Error, Instruction, MethodEditor, Opcode, RegionKind};

fn main() -> Result<(), Error> {
    // nop; ret
    let mut method = MethodEditor::parse(&[0x0a, 0x00, 0x2a])?;
    let labels: Vec<_> = method.labels().collect();
    let (nop, ret) = (labels[0], labels[1]);
    // try { nop; leave.s } finally { endfinally } ret
    let leave = method.insert_branch_after(nop, Opcode::LEAVE_S, ret)?;
    let handler = method.insert_after(leave, [Instruction::endfinally()])?[0];
    let region = method.add_region(RegionKind::Finally, nop..=leave, handler..=handler)?;
    assert_eq!(method.region(region).unwrap().try_block, nop..=leave);
    // After a fat header: nop; leave.s; endfinally; ret, and then the clause.
    assert_eq!(method.emit()?[12..17], [0x00, 0xde, 0x01, 0xdc, 0x2a]);
    Ok(())
}
```

The editor checks where the blocks of a region lie, by themselves and with the blocks of every other region.
The rules are those that the JIT checks for the exception table before it compiles anything, [as it lists them](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/jiteh.cpp#L3792-L3798) and [as it enforces them](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/jiteh.cpp#L3918-L4053):

- A block has at least one instruction.
  The blocks of one region share none, and its filter lies before its handler.
- Two blocks of different regions share no instruction, or one of them holds the other.
  Blocks that only overlap are rejected.
- Two regions protect the same block only when each is a catch or a filter.
  A finally or a fault is the only handler of what it protects, and no handler is shared.
- A block that holds one block of a region [holds all of them](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/jiteh.cpp#L4138-L4240): a region lies as a whole inside one block of another, or outside it.
- Of two blocks that start at the same instruction, one is a protected block.
- Nothing lies in a filter.
  The JIT [rejects that](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/jiteh.cpp#L4072-L4075) when the region inside comes first in the table, which is the order that nesting otherwise calls for.

An edit that breaks a rule of the first group fails with `ErrorKind::InvalidRegion`, and one that breaks a later rule fails with `ErrorKind::OverlappingRegion`.
The rules are checked for the region that an edit names, against every other region, so a region can be added to a parsed body whose other regions break them.
`MethodEditor::parse` does not apply them.
Edits of instructions keep them: an insertion moves the boundaries at its place together, and a removal that would break one is rejected.

The order of the table matters twice.
The runtime asks the regions that protect an instruction for a handler in that order, and it requires a region to come [before every region whose protected block holds it](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/jiteh.cpp#L3998-L4005).
A region in a handler may come before or after the region that the handler belongs to; [the JIT sorts those](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/jiteh.cpp#L1896-L1963).
`add_region` puts a region after the regions that are there, except that it puts it before the first region with a protected block or a handler around it, and never before a region inside its own protected block.
A new handler for a block that already has one is therefore asked last, and a region around everything is last.
`set_region_bounds` leaves a region in its place unless the required order then puts it elsewhere.
Removing the regions of a compiler-produced body and adding them again in the order of `regions` gives the table that the compiler wrote.

The editor does not check what the code in the blocks does: that control enters a protected block at its first instruction with nothing on the stack, that it leaves the block and a catch handler with `leave`, a finally or fault with `endfinally` and a filter with `endfilter`, or that the stack bound has room for the exception that a catch handler and a filter start with.
[Where inserted code is valid](#where-inserted-code-is-valid) says what the runtime was observed to refuse.

### Building a body

`MethodEditor::new` starts a body from instructions that are not branches, switches or prefixes.
The instructions get labels in order, and the body is then edited like a parsed one: branches and switches are inserted at labels, and regions are added.

```rust
use clr_profiler_il::{Error, Instruction, MethodEditor, Opcode};

fn main() -> Result<(), Error> {
    let mut method = MethodEditor::new([
        Instruction::ldarg_0(),
        Instruction::ldc_i4_0(),
        Instruction::ret(),
        Instruction::ldc_i4_1(),
        Instruction::ret(),
    ])?;
    let labels: Vec<_> = method.labels().collect();
    // Return one when the argument is not zero.
    method.insert_branch_after(labels[0], Opcode::BRTRUE_S, labels[3])?;
    // A tiny header, then ldarg.0; brtrue.s; ldc.i4.0; ret; ldc.i4.1; ret
    assert_eq!(method.emit()?, [0x1e, 0x02, 0x2d, 0x02, 0x16, 0x2a, 0x17, 0x2a]);
    Ok(())
}
```

The stack bound of such a body starts as everything that its instructions push, with a call counted as pushing a result.
That is enough for code in which every instruction is reached with one stack depth, and usually more than it needs, so state the exact bound with `set_max_stack` when it is known.
The body has no local signature until `set_local_signature` gives it one.
The managed assembly loader builds its two methods this way; see `crates/clr-profiler/src/runtime/assembly_loader.rs`.

### Wrapping a body

`wrap_in_try_finally` puts the whole body in a protected block with a finally handler, so that a `Probe` runs however the method ends: when it returns and when an exception leaves it.
`wrap_in_try_fault` does the same with a fault handler, which runs only when an exception leaves the method.

A method cannot return from inside a protected block; the JIT [rejects a `ret` there](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/fgbasic.cpp#L4143-L4147).
So the wrap adds one place that returns, after the handler, and makes every `ret` of the body leave the block for it.
A value that the method returns waits in a local while the handler runs.

```text
    ldarg.0                 .try {
    brtrue.s other              ldarg.0
    ldc.i4.1                    brtrue.s other
    ret                         ldc.i4.1
other:                          stloc.2
    ldc.i4.2                    leave.s done
    ret                     other:
                                ldc.i4.2
                                stloc.2
                                leave.s done
                            } finally {
                                <the probe>
                                endfinally
                            }
                            done:
                                ldloc.2
                                ret
```

```rust
use clr_profiler_il::{Error, Instruction, LocalSignature, MethodEditor, Probe, Signature};

fn main() -> Result<(), Error> {
    // static int32 (), and a body without locals: ldc.i4.1; ret
    let Signature::Method(method) = Signature::parse(&[0x00, 0x00, 0x08])? else {
        unreachable!()
    };
    let mut body = MethodEditor::parse(&[0x0a, 0x17, 0x2a])?;

    // One more local, of the type that the method returns, after the locals of the body.
    let mut locals = LocalSignature::new();
    let result = locals.push_result(&method)?;
    assert_eq!((result, locals.to_bytes()), (Some(0), vec![0x07, 0x01, 0x08]));
    // A profiler defines a token for the blob with `define_local_signature`, and then:
    // body.set_local_signature(token, true);

    let probe = Probe::builder()
        .instructions([Instruction::ldnull(), Instruction::pop()])?
        .build()?;
    let wrapped = body.wrap_in_try_finally(result, &probe)?;
    assert_eq!(wrapped.epilogue.len(), 2);
    // After a fat header: ldc.i4.1; stloc.0; leave.s; ldnull; pop; endfinally; ldloc.0; ret
    let code = [0x17, 0x0a, 0xde, 0x03, 0x14, 0x26, 0xdc, 0x06, 0x2a];
    assert_eq!(body.emit()?[12..21], code);
    Ok(())
}
```

- `result` is the index of a local of the method's return type that nothing else uses, and `None` for a method that returns nothing.
  The editor knows neither the return type nor the locals and checks neither.
  `LocalSignature::push_result` adds such a local to the signature of a body, and answers `None` for a method that returns nothing; see [signatures](#signatures).
- Every label keeps its instruction, where a `ret` counts as what took its place: the `stloc`, or the `leave` when there is no result.
  A branch to a `ret` therefore still leaves the method through the handler.
- The exception regions of the body lie inside the new protected block, and the new region is the last of the table, as [the order of the table](#exception-regions) requires.
- The protected block starts at the first instruction of the body.
  To run code before it and outside it, such as an entry probe, insert that code afterwards with `insert_before` at the first instruction.
  That leaves the start of the block, and the branches to it, where they are.
- The stack bound grows only as far as it must: to the depth of the probe, and to one for a result.
  Both start from an empty stack, so nothing is added to what the body needed.
- `WrappedBody` names the new region and the labels of the handler and of the instructions that return, so each can be edited further.

A body is not wrapped, and the wrap fails with `ErrorKind::Unwrappable`, when it has

- a `jmp`, which leaves the method without returning to it and which the JIT [rejects in a protected block](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/importer.cpp#L7062-L7067);
- a `tail.` call, which has to be [followed by the `ret`](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/fgbasic.cpp#L3181-L3186) that the wrap would replace;
- a `ret` inside a block of an exception region, which no valid body has.

A handler written by hand has the same shape: `add_region` with a block that ends in a `leave`, as in [exception regions](#exception-regions).
A catch handler around a body is built that way, because what it does with the exception, and where control goes afterwards, is for the profiler to decide.

#### Locals that a rewrite adds

A body names the signature of its locals with a StandAloneSig token, and a local is added by giving the body another signature.
`LocalSignature` holds the locals of a body: start it with `new` for a body without locals, or with `parse` from the blob that `ModuleMetadata::standalone_signature` reads for `MethodEditor::local_signature`.
`push` adds a local of a type and `push_result` one of the type that a method returns, and each answers the index of the new local.
The locals that were there keep their indexes and their bytes.
`to_bytes` gives the blob for `ModuleMetadata::define_local_signature`, whose token goes to `set_local_signature`.

The header of a body says whether the runtime clears the locals before the method starts, and `initializes_locals` reads that flag.
A new local is cleared like the others when the flag is set.
Without the flag it holds whatever the stack held, so the rewrite has to write to it before reading it, as the wrap does with the result.
A method with locals that are not cleared does not verify, so give a body that had no locals the flag, and let a body that had locals keep what it says: the flag also decides whether `localloc` clears what it allocates.

### Where inserted code is valid

The editor moves what the policy says and does not check that control may flow the way the result has it.
The runtime does: the JIT checks the control flow between exception regions for every block of a method, reached or not, in [`fgCheckBasicBlockControlFlow`](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/fgbasic.cpp#L4113-L4220).
What follows was observed on .NET 10.0.16, where each body that is called invalid makes its method throw `InvalidProgramException` when it is first called.
The first three points were observed on .NET 11.0.1 as well.

- Attached code that falls through and leaves the stack as it found it, such as a `Probe`, is valid before every instruction, apart from the sequences below that have to stay whole.
  It runs whenever the instruction does, in the regions of the instruction.
- Detached code is valid where the instruction before it falls through, and where the two instructions around it are in the same regions.
  Before the first instruction of a handler or a filter, or before the instruction that follows a protected block or a handler, detached code is the last code of the region before it, after that region's `leave`, `endfinally`, `endfilter`, `throw` or `rethrow`.
  Nothing reaches such code, and it still must not fall through into what follows.
  ILVerify reports nothing for it.
  Attach the code instead, or end it with a `leave` or a branch.
- Nothing that falls through is valid after the last instruction, under any policy: the JIT refuses a method whose last instruction [does not transfer control](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/fgbasic.cpp#L3326-L3333).
- `Incoming::Keep` with `RegionMembership::Following` is invalid at the first instruction of a `try` block that a branch outside the block goes to.
  The branch then goes [into the middle of the block](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/fgbasic.cpp#L4451-L4457), which ILVerify reports as `BranchIntoTry`.
  The C# compiler emits no such branch, because it puts a `nop` in front of a block that is branched to.
- `Incoming::Redirect` with `RegionMembership::Preceding` is invalid at the first instruction of a `try` block that a branch inside the block goes back to.
  The branch then [leaves the block without a `leave`](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/fgbasic.cpp#L4444-L4449), which ILVerify reports as `BranchOutOfTry`.

Some sequences have to stay whole.
The editor refuses to part a prefix from the instruction that it qualifies.
A delegate is verifiable only when `ldftn; newobj` or `dup; ldvirtftn; newobj` makes it, with nothing in between (ECMA-335 III.1.8.1.5), so ILVerify reports `DelegatePattern` after an insertion there, although the method runs either way.
The JIT requires a `tail.` call to be [followed by its `ret`](https://github.com/dotnet/runtime/blob/db819c2bdb5aa4c2efc4de8d935de245dd100e36/src/coreclr/jit/fgbasic.cpp#L3176-L3186), so nothing can go between the two; this is read from the JIT and was not observed, because the fixture has no `tail.` call.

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
It is required after an edit that changes where control goes and lets code be reached with more values on the stack than before: an inserted branch or switch, a branch or a case with a new target, or a removed or replaced branch, `ret` or `throw`.
`set_branch_opcode` and `replace_with_branch` count as replacements, so the bound grows by what the old instruction took.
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
| `ErrorKind::ReferencedLabel` | would remove an instruction that a branch, a switch or an exception region refers to, or with `Incoming::Redirect` one whose references have nowhere to go |
| `ErrorKind::NotBranch` | changes the target or the opcode of an instruction that is not a branch, or a case of an instruction that is not a switch, or a case that the switch does not have |
| `ErrorKind::UnknownRegion` | names an exception region that the editor does not have, as after the region was removed |
| `ErrorKind::InvalidRegion` | states a region with a block that ends before it starts, a handler in the protected block, or a filter that is not before the handler and apart from the protected block |
| `ErrorKind::OverlappingRegion` | states a region whose blocks do not lie with those of another region as the [rules](#exception-regions) require |
| `ErrorKind::Unwrappable` | would [wrap a body](#wrapping-a-body) that has a `jmp`, a `tail.` call, or a `ret` inside an exception region |
| `ErrorKind::InvalidCil` | was given an instruction that it cannot take, such as a branch without a label, a prefix or an operand that the opcode does not take, was given an opcode that is not a branch where it makes one, or would remove the only instruction left |
| `ErrorKind::InvalidCilOpcode` | was given an internal or reserved opcode |

Labels are numbers, so a label of another editor is only reported when no instruction of this editor has that number.
The same holds for the names of regions.
`ErrorKind::StackDepth` is a probe that is not balanced, or a stack bound that a header cannot state; it has no offset either.
`ErrorKind` is `#[non_exhaustive]`, so match it with a wildcard arm.
The message says both the kind and the offset, as in `unknown or unsupported opcode at byte offset 12`.

## Signatures

`Signature::parse` supports method, field, local variable and method specification blobs, including generic parameters and instantiations, arrays, custom modifiers, function pointers and vararg sentinels.
Parsing bounds counts by the input length and nesting depth by 64.
It does not resolve tokens, check generic constraints or verify legality.
A malformed blob is reported as `ErrorKind::InvalidSignature` with the offset at which decoding stopped.

`Signature::to_bytes` encodes a signature as a blob, with every number in its shortest form.
A blob that the compilers write is encoded as it was parsed.
A value that is no signature, such as a method with more parameters than it has types for, or types nested deeper than the parser reads, is rejected with `ErrorKind::InvalidSignature`.
`MethodSignature::returns_void` says whether a method returns nothing.
`LocalSignature` adds locals to the signature of a body without decoding the locals that are there; see [locals that a rewrite adds](#locals-that-a-rewrite-adds).

## Metadata

The callback-scoped `ModuleMetadata` supports type and method lookup, method enumeration, user strings, type, member and assembly references, and reading and emitting local signatures.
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
- The [coverage example](../examples/coverage-profiler/src/lib.rs) emits a member reference and inserts a counter call at method entry as a probe, counts every way out of every conditional branch and switch of a method that has a loop, a condition, a `switch` and a `try`/`finally`, and grows the method by 200 `nop`s to exercise relocation.
  Its fixture works out from its inputs how often each way is taken, and the harness compares that with the counts.
- The [entry/exit example](../examples/entry-exit-profiler/README.md) calls managed probes on entry and on every way out of a method, a thrown exception included, by wrapping the body in a `try` block with a finally handler.
- The [ReJIT example](../examples/rejit-profiler/src/lib.rs) requests recompilation and supplies the new body.

## Testing

Unit fixtures compare 15 compiler-produced method bodies with `System.Reflection.Metadata` results (code bytes, max stack, exception-clause counts and normalized round trips).
Relocation is tested against a reference model in `crates/clr-profiler-il/tests/support/reference.rs` that shares no code with the editor.
The model reads headers, branch operands and exception clauses from the raw bytes, knows each instruction only by where it was in the original body, and predicts every byte of the emitted body, including all six fields of every exception clause.
The relocation tests apply each edit to the editor and to the model, which must agree on whether the edit is accepted and on the emitted body.
They cover chains of short branches in which widening one pushes the next out of range, forward and backward, for every short branch form at its exact limit; switches with no cases, with cases before, after and at the switch, and with a large table; insertion at every boundary of catch, filter, finally and fault regions under every insertion policy, nested and adjacent regions, and small clause fields that outgrow their width; every edit of a branch and a switch, with every target that is rejected; removal with redirection at every region boundary and of the last instruction of a block; and every insertion point under every policy, removal, replacement, inserted branch and switch, retargeting and branch edit in the 15 compiler-produced bodies.
Whenever a body is emitted, what the editor says about where control goes (`branch_target`, `switch_targets` and `incoming`) is compared with the model as well, and so is every region that it lists.
Region edits are tested for each rule of where blocks lie, which the model states over sets of instructions and the editor over positions, for where a new region goes in the table, and for bodies built from instructions.
The model also checks that no edit of instructions turns an exception table that follows the rules into one that does not.
Wrapping is tested with a finally and a fault handler, with and without a result, for each body that is rejected, for the regions that the body has, and for how far the stack bound grows; the model wraps a body by its own reading of what a `ret`, a `jmp` and a `tail.` prefix are.
Signature encoding is tested by parsing blobs of every kind of signature and type and encoding them to the same bytes, and `LocalSignature` up to the number of locals that a body can have.
The stack bound is part of what the model predicts: it has its own table of what each instruction takes from the stack and puts on it, written out from ECMA-335, and reads call signatures from their blobs.
The same table is compared with the generated opcode table for every opcode.
Probes are tested for each call form, for every kind of instruction they reject, and at the largest bound a header can state.
Every instruction constructor is checked against the opcode table: it builds the opcode it is named after, its encoding decodes to the same instruction, and every executable opcode has exactly one.
Fuzzing exercises malformed bodies and signatures, and edits every body the editor accepts with a script taken from the input, compared with the same model after each step.
These tests validate structure; they do not prove that a transformation preserves program meaning.
`cargo xtask coverage` reports the line and branch coverage of these tests; see the [development guide](development.md#coverage).
`cargo xtask verify-il` goes further for a compiled program: it rewrites every method body with a catalogue of transformations, and requires ILVerify to accept every method that it accepted before and the program to print what it printed before; see the [development guide](development.md#ilverify-differential-testing).
Its catalogue attaches a probe before every instruction of every method of its fixture, apart from the sequences that have to stay whole, which is the evidence for what [where inserted code is valid](#where-inserted-code-is-valid) says about attached code, and it is how the limits on detached code were found.
It also inverts conditional branches with their two ways out exchanged, retargets branches to inserted code, replaces every `ret` with a branch to a shared one, and extends and inserts switches.
And it wraps every method, constructors and iterators included, with a finally and with a fault handler that call a probe, with a new local signature in the copy of the fixture for each method that returns a value.
It puts a probe on every way out of every conditional branch and switch as [a probe on an edge](#a-probe-on-an-edge) describes, which is the evidence that the code for an edge is valid after a branch in any region.
It removes and adds back every region, puts a new finally and a new filter region in front of every method, and nests a new fault region at the start of every `try` block, finally and fault.
Exact max-stack inference from signatures is not implemented.
