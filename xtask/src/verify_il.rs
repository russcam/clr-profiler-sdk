// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! ILVerify differential testing of rewritten method bodies.
//!
//! Every method body of a compiled fixture is rewritten with `MethodEditor`, patched
//! into a copy of the assembly, verified with ILVerify and run. A method that verified
//! before has to verify after, and the program has to print what it printed before.
//! Two transformations are broken on purpose, one for each of those checks, to show that
//! a broken body is noticed.
use crate::{Result, cli::VerifyIlArgs, process as p, support};
use clr_profiler_il::{
    ControlFlow, CorExceptionFlag, ExceptionRegion, Incoming, InsertPolicy, Instruction, Label,
    LocalSignature, Method, MethodEditor, Opcode, OpcodeKind, Operand, Probe, RegionKind,
    RegionMembership, Section, Signature, SingleByte, Token, decode_instructions,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
};

const FIXTURE: &str = "IlVerifyFixture";
const TOOL: &str = "IlVerifyTool";
/// The method that inserted probes call, and the line of output that counts its calls.
const PROBE: &str = "IlVerifyFixture.Probes::Hit";
const HITS: &str = "HITS=";

type Edit = fn(
    &Probes,
    &Shape,
    Option<ResultLocal>,
    &mut MethodEditor,
) -> std::result::Result<(), clr_profiler_il::Error>;

/// A local for what a method returns, which a method that returns nothing does not have.
///
/// No body has the local as it is compiled. A rewrite that needs it gives the body the
/// signature, and that signature then goes into the copy of the fixture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ResultLocal {
    /// The index of the local, after the locals that the body has.
    index: u16,
    /// The token that the signature with the local gets when a body takes it.
    signature: Token,
}

impl ResultLocal {
    /// Give the body of `editor` the signature with the local, and return its index.
    ///
    /// A body with locals keeps what its header says of clearing them. A body without
    /// has them cleared: with a local that is not, no method verifies.
    fn declare(local: Option<Self>, editor: &mut MethodEditor) -> Option<u16> {
        let local = local?;
        let initialize = editor.initializes_locals() || editor.local_signature().is_nil();
        editor.set_local_signature(local.signature, initialize);
        Some(local.index)
    }
}

/// What a transformation has to do to the fixture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expected {
    /// Every method verifies as it did, and the program prints what it printed.
    Holds,
    /// A negative control for ILVerify: every method gains a verification error.
    Unverifiable,
    /// A negative control for the run: every method verifies as it did, and the program
    /// does not print what it printed.
    Misbehaves,
}

impl Expected {
    fn name(self) -> &'static str {
        match self {
            Self::Holds => "holds",
            Self::Unverifiable => "unverifiable",
            Self::Misbehaves => "misbehaves",
        }
    }
}

/// One way of rewriting a method body.
struct Transformation {
    name: &'static str,
    about: &'static str,
    edit: Edit,
    /// Whether the rewritten bodies call the probe, which changes the count it prints.
    calls_probe: bool,
    expected: Expected,
}

/// Rewrites that keep what a method does, then the negative controls, which do not.
/// Later editor features add their rewrites here.
const CATALOGUE: [Transformation; 32] = [
    Transformation {
        name: "identity",
        about: "parse and emit",
        edit: |_, _, _, _| Ok(()),
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "nop-before",
        about: "a nop before every instruction that it can go before",
        edit: |_, shape, _, editor| {
            for label in shape.insertable(editor) {
                editor.insert_before(label, [Instruction::nop()])?;
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "nop-after",
        about: "a nop after every instruction that it can go after",
        edit: |_, shape, _, editor| {
            for label in shape.appendable(editor) {
                editor.insert_after(label, [Instruction::nop()])?;
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "padding",
        about: "300 nops before every tenth such instruction, which widens short branches",
        edit: |_, shape, _, editor| {
            for label in shape.insertable(editor).into_iter().step_by(10) {
                editor.insert_before(label, vec![Instruction::nop(); 300])?;
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "insert-remove",
        about: "a nop before every such instruction, removed again",
        edit: |_, shape, _, editor| {
            let original: HashSet<_> = editor.labels().collect();
            for label in shape.insertable(editor) {
                editor.insert_before(label, [Instruction::nop()])?;
            }
            for label in editor.labels().collect::<Vec<_>>() {
                if !original.contains(&label) {
                    editor.remove(label)?;
                }
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "pushes",
        about: "ldnull; pop before every such instruction, as plain insertions",
        edit: |_, shape, _, editor| {
            for label in shape.insertable(editor) {
                editor.insert_before(label, [Instruction::ldnull(), Instruction::pop()])?;
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "long-constants",
        about: "every short int32 constant replaced by its four-byte form",
        edit: |_, _, _, editor| {
            for label in editor.labels().collect::<Vec<_>>() {
                if let Some(value) = editor.instruction(label).and_then(short_constant) {
                    editor.replace(label, Instruction::ldc_i4(value))?;
                }
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "branches",
        about: "a branch over nothing before every third instruction that is fallen into",
        edit: |_, shape, _, editor| {
            for label in shape.fallen_into(editor).into_iter().step_by(3) {
                editor.insert_branch_before(label, Opcode::BR_S, label)?;
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "entry-probe",
        about: "a call of the probe at entry",
        edit: |probes, _, _, editor| {
            let first = editor.labels().next().expect("a method has an instruction");
            editor.insert_probe_before(first, &probes.call)?;
            Ok(())
        },
        calls_probe: true,
        expected: Expected::Holds,
    },
    Transformation {
        name: "return-probe",
        about: "a call of the probe before every ret",
        edit: |probes, _, _, editor| {
            for label in returns(editor) {
                editor.insert_probe_before(label, &probes.call)?;
            }
            Ok(())
        },
        calls_probe: true,
        expected: Expected::Holds,
    },
    Transformation {
        name: "deep-probe",
        about: "a probe three values deep at entry and before every ret",
        edit: |probes, _, _, editor| {
            let first = editor.labels().next().expect("a method has an instruction");
            editor.insert_probe_before(first, &probes.deep)?;
            for label in returns(editor) {
                editor.insert_probe_before(label, &probes.deep)?;
            }
            Ok(())
        },
        calls_probe: true,
        expected: Expected::Holds,
    },
    // Attached code takes the place of the instruction after it, so it can go where
    // detached code cannot: at the start of a handler or a filter, and after a region.
    Transformation {
        name: "attached-nop",
        about: "a nop attached before every instruction that is not part of a group",
        edit: |_, shape, _, editor| {
            for label in shape.attachable(editor) {
                editor.insert_before_with(label, InsertPolicy::ATTACHED, [Instruction::nop()])?;
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "attached-padding",
        about: "300 nops attached before every seventh such instruction",
        edit: |_, shape, _, editor| {
            for label in shape.attachable(editor).into_iter().step_by(7) {
                let nops = vec![Instruction::nop(); 300];
                editor.insert_before_with(label, InsertPolicy::ATTACHED, nops)?;
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "attached-probe",
        about: "a call of the probe attached before every such instruction",
        edit: |probes, shape, _, editor| {
            for label in shape.attachable(editor) {
                editor.insert_probe_before_with(label, InsertPolicy::ATTACHED, &probes.call)?;
            }
            Ok(())
        },
        calls_probe: true,
        expected: Expected::Holds,
    },
    Transformation {
        name: "attached-deep-probe",
        about: "a probe three values deep attached before every third such instruction",
        edit: |probes, shape, _, editor| {
            for label in shape.attachable(editor).into_iter().step_by(3) {
                editor.insert_probe_before_with(label, InsertPolicy::ATTACHED, &probes.deep)?;
            }
            Ok(())
        },
        calls_probe: true,
        expected: Expected::Holds,
    },
    Transformation {
        name: "attached-return-probe",
        about: "a call of the probe attached before every ret, where branches to it run it",
        edit: |probes, _, _, editor| {
            for label in returns(editor) {
                editor.insert_probe_before_with(label, InsertPolicy::ATTACHED, &probes.call)?;
            }
            Ok(())
        },
        calls_probe: true,
        expected: Expected::Holds,
    },
    // A branch from outside to the first instruction of a protected block, which a C#
    // compiler does not emit, has to go to what is attached there: the attached code
    // is the first instruction of the block now.
    Transformation {
        name: "attached-after-branch",
        about: "a branch before every third instruction that is fallen into, to a nop attached there",
        edit: |_, shape, _, editor| {
            for label in shape.fallen_into(editor).into_iter().step_by(3) {
                editor.insert_branch_before(label, Opcode::BR_S, label)?;
                editor.insert_before_with(label, InsertPolicy::ATTACHED, [Instruction::nop()])?;
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "attach-remove",
        about: "a nop attached before every such instruction, removed again with what went to it",
        edit: |_, shape, _, editor| {
            let original: HashSet<_> = editor.labels().collect();
            for label in shape.attachable(editor) {
                editor.insert_before_with(label, InsertPolicy::ATTACHED, [Instruction::nop()])?;
            }
            for label in editor.labels().collect::<Vec<_>>() {
                if !original.contains(&label) {
                    editor.remove_with(label, Incoming::Redirect)?;
                }
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    // Edits of where control goes, each of which keeps where it ends up.
    Transformation {
        name: "inverted-branches",
        about: "every brtrue, brfalse, beq and bne.un inverted, with its two ways out exchanged",
        edit: |_, _, _, editor| {
            let labels: Vec<Label> = editor.labels().collect();
            for (index, label) in labels.iter().enumerate() {
                let inverse = editor.instruction(*label).and_then(|i| inverse(i.opcode));
                let (Some(inverse), Some(target), Some(next)) =
                    (inverse, editor.branch_target(*label), labels.get(index + 1))
                else {
                    continue;
                };
                editor.set_branch_opcode(*label, inverse)?;
                editor.set_branch_target(*label, *next)?;
                editor.insert_branch_after(*label, Opcode::BR_S, target)?;
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "retargeted",
        about: "a nop before every instruction that branches from its region go to, and the branches sent to the nop",
        edit: |_, shape, _, editor| {
            let labels: Vec<Label> = editor.labels().collect();
            let position = |label: &Label| labels.iter().position(|other| other == label);
            for (index, label) in labels.iter().enumerate().skip(1) {
                let sources = editor.incoming(*label);
                // The nop joins the regions of the instruction before it, so every
                // branch has to be allowed to go there.
                let allowed = |source: &Label| {
                    position(source).is_some_and(|source| shape.together(source, index - 1))
                };
                if shape.gaps[index] && !sources.is_empty() && sources.iter().all(allowed) {
                    let nop = editor.insert_before(*label, [Instruction::nop()])?[0];
                    editor.retarget(*label, nop)?;
                }
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "replaced-returns",
        about: "every ret replaced by a branch to one ret after the last instruction",
        edit: |_, _, _, editor| {
            let returns = returns(editor);
            let (Some(last), false) = (editor.labels().last(), returns.is_empty()) else {
                return Ok(());
            };
            // Outside a handler that runs to the end of the body, which a ret cannot be in.
            let outside = InsertPolicy {
                incoming: Incoming::Keep,
                regions: RegionMembership::Following,
            };
            let epilogue = editor.insert_after_with(last, outside, [Instruction::ret()])?[0];
            for label in returns {
                editor.replace_with_branch(label, Opcode::BR_S, epilogue)?;
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "extended-switches",
        about: "every switch given one more case, which goes where the switch falls through to",
        edit: |_, _, _, editor| {
            let labels: Vec<Label> = editor.labels().collect();
            for (index, label) in labels.iter().enumerate() {
                let (Some(cases), Some(next)) =
                    (editor.switch_targets(*label), labels.get(index + 1))
                else {
                    continue;
                };
                // A value past the last case falls through, so the new case changes
                // nothing. It is set once with the others and once by itself.
                let mut cases = cases.to_vec();
                cases.push(cases.first().copied().unwrap_or(*next));
                let added = cases.len() - 1;
                editor.set_switch_targets(*label, cases)?;
                editor.set_switch_target(*label, added, *next)?;
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "switch-over-nothing",
        about: "ldc.i4.0 and a switch with one case before every third instruction that is fallen into, to that instruction",
        edit: |_, shape, _, editor| {
            for label in shape.fallen_into(editor).into_iter().step_by(3) {
                editor.insert_before(label, [Instruction::ldc_i4_0()])?;
                editor.insert_switch_before(label, [label])?;
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    // Edits of exception regions. A new region protects code that throws nothing, so
    // its handler never runs.
    Transformation {
        name: "re-added-regions",
        about: "every exception region removed, and added again from what the editor said of it",
        edit: |_, _, _, editor| {
            let regions: Vec<ExceptionRegion> = editor.regions().collect();
            for region in &regions {
                editor.remove_region(region.id)?;
            }
            for region in regions {
                editor.add_region(region.kind, region.try_block, region.handler)?;
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "guarded-entry",
        about: "a try block of two nops with a finally in front of the first instruction",
        edit: |_, _, _, editor| {
            let Some(first) = editor.labels().next() else {
                return Ok(());
            };
            let nops = [Instruction::nop(), Instruction::nop()];
            let code = editor.insert_before(first, nops)?;
            let leave = editor.insert_branch_after(code[1], Opcode::LEAVE_S, first)?;
            let handler = editor.insert_after(leave, [Instruction::endfinally()])?[0];
            // A fault for the second nop first, then widened and made a finally.
            let region =
                editor.add_region(RegionKind::Fault, code[1]..=leave, handler..=handler)?;
            editor.set_region_bounds(region, code[0]..=leave, handler..=handler)?;
            editor.set_region_kind(region, RegionKind::Finally)
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "filtered-entry",
        about: "a try block of a nop with a filter that declines, in front of the first instruction",
        edit: |_, _, _, editor| {
            let Some(first) = editor.labels().next() else {
                return Ok(());
            };
            // try { nop; leave } filter { pop; ldc.i4.0; endfilter } { pop; leave }
            let code = editor.insert_before(
                first,
                [
                    Instruction::nop(),
                    Instruction::pop(),
                    Instruction::ldc_i4_0(),
                    Instruction::endfilter(),
                    Instruction::pop(),
                ],
            )?;
            let left = editor.insert_branch_after(code[0], Opcode::LEAVE_S, first)?;
            let handled = editor.insert_branch_after(code[4], Opcode::LEAVE_S, first)?;
            editor.add_region(
                RegionKind::Filter(code[1]),
                code[0]..=left,
                code[4]..=handled,
            )?;
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "nested-regions",
        about: "a try block of a nop with a fault at the start of every try block, finally and fault",
        edit: |_, _, _, editor| {
            // Where a block starts that control enters with nothing on the stack.
            let mut starts: Vec<Label> = Vec::new();
            for region in editor.regions() {
                let unwinding = matches!(region.kind, RegionKind::Finally | RegionKind::Fault);
                let handler = unwinding.then_some(*region.handler.start());
                for start in [Some(*region.try_block.start()), handler] {
                    starts.extend(start.filter(|start| !starts.contains(start)));
                }
            }
            for start in starts {
                // The code takes the place of the first instruction, inside the blocks
                // that started there: try { nop; leave } fault { endfault }
                let code = editor.insert_before_with(
                    start,
                    InsertPolicy::ATTACHED,
                    [Instruction::nop(), Instruction::endfinally()],
                )?;
                let leave = editor.insert_branch_after(code[0], Opcode::LEAVE_S, start)?;
                editor.add_region(RegionKind::Fault, code[0]..=leave, code[1]..=code[1])?;
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Holds,
    },
    Transformation {
        name: "wrapped-finally",
        about: "the body in a try block with a finally handler that calls the probe, and one return after it",
        edit: |probes, _, result, editor| {
            let result = ResultLocal::declare(result, editor);
            editor.wrap_in_try_finally(result, &probes.call)?;
            Ok(())
        },
        calls_probe: true,
        expected: Expected::Holds,
    },
    Transformation {
        name: "wrapped-fault",
        about: "a call of the probe, then the body in a try block with a fault handler that calls it",
        edit: |probes, _, result, editor| {
            let Some(first) = editor.labels().next() else {
                return Ok(());
            };
            let result = ResultLocal::declare(result, editor);
            editor.wrap_in_try_fault(result, &probes.deep)?;
            // In front of the block, which starts where the body started.
            editor.insert_probe_before(first, &probes.call)?;
            Ok(())
        },
        calls_probe: true,
        expected: Expected::Holds,
    },
    Transformation {
        name: "edge-probes",
        about: "a call of the probe on each way out of every conditional branch and switch",
        edit: |probes, _, _, editor| {
            let labels: Vec<Label> = editor.labels().collect();
            for (at, next) in labels.iter().zip(&labels[1..]) {
                let cases = match (editor.switch_targets(*at), editor.branch_target(*at)) {
                    (Some(cases), _) => cases.to_vec(),
                    (None, Some(target)) if conditional(editor, *at) => vec![target],
                    _ => continue,
                };
                let switch = editor.switch_targets(*at).is_some();
                // The way on: the probe, then a branch over the code for the other ways.
                let on = editor.insert_probe_after(*at, &probes.call)?;
                let mut end = editor.insert_branch_after(on[on.len() - 1], Opcode::BR_S, *next)?;
                // Each other way goes to a probe of its own, and from there to where it went.
                for (case, target) in cases.into_iter().enumerate() {
                    let landing = editor.insert_probe_after(end, &probes.call)?;
                    end = editor.insert_branch_after(
                        landing[landing.len() - 1],
                        Opcode::BR_S,
                        target,
                    )?;
                    if switch {
                        editor.set_switch_target(*at, case, landing[0])?;
                    } else {
                        editor.set_branch_target(*at, landing[0])?;
                    }
                }
            }
            Ok(())
        },
        calls_probe: true,
        expected: Expected::Holds,
    },
    // No method verifies with a pop where the stack is empty.
    Transformation {
        name: "underflow",
        about: "a pop at entry, where the stack is empty",
        edit: |_, _, _, editor| {
            let first = editor.labels().next().expect("a method has an instruction");
            editor.insert_before(first, [Instruction::pop()])?;
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Unverifiable,
    },
    // Another constant of the same type verifies and computes something else.
    Transformation {
        name: "wrong-constants",
        about: "every short int32 constant replaced by the four-byte form of the next one",
        edit: |_, _, _, editor| {
            for label in editor.labels().collect::<Vec<_>>() {
                if let Some(value) = editor.instruction(label).and_then(short_constant) {
                    editor.replace(label, Instruction::ldc_i4(value + 1))?;
                }
            }
            Ok(())
        },
        calls_probe: false,
        expected: Expected::Misbehaves,
    },
];

/// The probes that the catalogue inserts.
struct Probes {
    call: Probe,
    deep: Probe,
}

impl Probes {
    /// Build the probes for the method `token` with the signature blob `signature`.
    fn new(token: Token, signature: &[u8]) -> Result<Self> {
        let Signature::Method(signature) = Signature::parse(signature)? else {
            return Err("the probe has no method signature".into());
        };
        let call = Instruction::call(token);
        Ok(Self {
            call: Probe::builder().call(call.clone(), &signature)?.build()?,
            deep: Probe::builder()
                .instructions([
                    Instruction::ldc_i4_1(),
                    Instruction::ldc_i4_2(),
                    Instruction::ldc_i4_3(),
                    Instruction::add(),
                    Instruction::add(),
                    Instruction::pop(),
                ])?
                .call(call, &signature)?
                .build()?,
        })
    }
}

/// The branch that goes exactly when `opcode` does not, for the conditions that have one
/// whatever they compare: `.un` means unsigned for integers and unordered for floating
/// point numbers, so the other comparisons have no inverse that is right for both.
fn inverse(opcode: Opcode) -> Option<Opcode> {
    const PAIRS: [(Opcode, Opcode); 4] = [
        (Opcode::BRTRUE, Opcode::BRFALSE),
        (Opcode::BRTRUE_S, Opcode::BRFALSE_S),
        (Opcode::BEQ, Opcode::BNE_UN),
        (Opcode::BEQ_S, Opcode::BNE_UN_S),
    ];
    PAIRS.iter().find_map(|(one, other)| {
        if opcode == *one {
            Some(*other)
        } else if opcode == *other {
            Some(*one)
        } else {
            None
        }
    })
}

/// Whether control goes from an instruction to the one after it.
fn falls_through(instruction: &Instruction) -> bool {
    match instruction.opcode.control_flow {
        ControlFlow::Next | ControlFlow::Break | ControlFlow::CondBranch => true,
        // `jmp` is a call in the opcode table and leaves the method.
        ControlFlow::Call => instruction.opcode != Opcode::JMP,
        ControlFlow::Return | ControlFlow::Branch | ControlFlow::Throw | ControlFlow::Meta => false,
    }
}

/// Whether nothing can go between two adjacent instructions and leave the method as
/// verifiable as it was.
fn inseparable(before: &Instruction, after: &Instruction) -> bool {
    let (before, after) = (before.opcode, after.opcode);
    // A prefix qualifies the instruction after it, and the editor refuses to part them.
    before.opcode_kind == OpcodeKind::Prefix
        // A delegate is verifiable only when `ldftn; newobj` or `dup; ldvirtftn; newobj`
        // makes it, with nothing in between.
        || ((before == Opcode::LDFTN || before == Opcode::LDVIRTFTN) && after == Opcode::NEWOBJ)
        || (before == Opcode::DUP && after == Opcode::LDVIRTFTN)
}

/// Where in a method body something can be inserted and leave it as valid as it was.
///
/// What a plain insertion puts between two instructions joins the exception regions of
/// the first one. Where the first one does not fall through, nothing reaches what is
/// inserted, and the JIT still refuses a body in which it falls out of a `try` block, a
/// filter or a handler into what follows. ILVerify does not look at code that nothing
/// reaches. What is inserted with [`InsertPolicy::ATTACHED`] joins the regions of the
/// second instruction and is reached by whatever reaches that, so it can go before any
/// instruction that is not part of a group.
struct Shape {
    /// For each instruction, the try blocks, filters and handlers that it is in.
    blocks: Vec<Vec<usize>>,
    /// For each instruction, whether it and the one before are not a group that has to
    /// stay whole.
    parted: Vec<bool>,
    /// For each instruction, whether something that joins the regions of the one before
    /// can go between the two.
    gaps: Vec<bool>,
    /// For each instruction, whether what is inserted before it runs when it does.
    reached: Vec<bool>,
}

impl Shape {
    /// Read the instructions and the exception regions of a method body.
    fn new(body: &[u8]) -> Result<Self> {
        let decoded = decode_instructions(body)?;
        // The blocks of every clause: the protected block, the handler, and the filter,
        // which ends where its handler starts.
        let mut blocks = Vec::new();
        let mut clause = |flag: CorExceptionFlag, offsets: [u32; 5]| {
            let [
                try_offset,
                try_length,
                handler_offset,
                handler_length,
                filter_offset,
            ] = offsets;
            blocks.push(try_offset..try_offset + try_length);
            blocks.push(handler_offset..handler_offset + handler_length);
            if flag.contains(CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FILTER) {
                blocks.push(filter_offset..handler_offset);
            }
        };
        for section in Method::parse(body)?.sections {
            match section {
                Section::FatSection(_, clauses) => {
                    for c in clauses {
                        clause(
                            c.flag,
                            [
                                c.try_offset,
                                c.try_length,
                                c.handler_offset,
                                c.handler_length,
                                c.class_token_or_filter_offset,
                            ],
                        );
                    }
                }
                Section::SmallSection(_, clauses) => {
                    for c in clauses {
                        clause(
                            c.flag,
                            [
                                c.try_offset.into(),
                                c.try_length.into(),
                                c.handler_offset.into(),
                                c.handler_length.into(),
                                c.class_token_or_filter_offset,
                            ],
                        );
                    }
                }
            }
        }
        let within = |offset: u32| -> Vec<usize> {
            (0..blocks.len())
                .filter(|&block| blocks[block].contains(&offset))
                .collect()
        };
        let mut parted = vec![true];
        let mut gaps = vec![true];
        let mut reached = vec![true];
        for pair in decoded.windows(2) {
            let (before, after) = (&pair[0], &pair[1]);
            let falls = falls_through(&before.instruction);
            let apart = !inseparable(&before.instruction, &after.instruction);
            parted.push(apart);
            gaps.push(apart && (falls || within(before.offset) == within(after.offset)));
            reached.push(apart && falls);
        }
        let blocks = decoded.iter().map(|d| within(d.offset)).collect();
        Ok(Self {
            blocks,
            parted,
            gaps,
            reached,
        })
    }

    /// The labels of the instructions of a method as it was parsed, with their positions.
    fn labels(&self, editor: &MethodEditor) -> Vec<(usize, Label)> {
        let labels: Vec<_> = editor.labels().enumerate().collect();
        assert_eq!(labels.len(), self.gaps.len(), "the method was edited");
        labels
    }

    /// Whether two instructions of the method as it was parsed are in the same try
    /// blocks, filters and handlers, so that a branch may go from one to the other.
    fn together(&self, one: usize, other: usize) -> bool {
        self.blocks[one] == self.blocks[other]
    }

    /// The instructions that something can take the place of: all that are not the
    /// later part of a group.
    fn attachable(&self, editor: &MethodEditor) -> Vec<Label> {
        let labels = self.labels(editor);
        let kept = labels.iter().filter(|(index, _)| self.parted[*index]);
        kept.map(|(_, label)| *label).collect()
    }

    /// The instructions that something can be inserted before.
    fn insertable(&self, editor: &MethodEditor) -> Vec<Label> {
        let labels = self.labels(editor);
        let kept = labels.iter().filter(|(index, _)| self.gaps[*index]);
        kept.map(|(_, label)| *label).collect()
    }

    /// The instructions that something can be inserted after. Nothing can follow the
    /// last one, which would then fall off the end of the method.
    fn appendable(&self, editor: &MethodEditor) -> Vec<Label> {
        let labels = self.labels(editor);
        let kept = labels
            .iter()
            .filter(|(index, _)| self.gaps.get(index + 1) == Some(&true));
        kept.map(|(_, label)| *label).collect()
    }

    /// The instructions that something can be inserted before and that control reaches
    /// from the instruction before them, so that what is inserted there runs.
    fn fallen_into(&self, editor: &MethodEditor) -> Vec<Label> {
        let labels = self.labels(editor);
        let kept = labels.iter().filter(|(index, _)| self.reached[*index]);
        kept.map(|(_, label)| *label).collect()
    }
}

/// Whether the instruction is a branch that goes one of two ways.
fn conditional(editor: &MethodEditor, at: Label) -> bool {
    editor.instruction(at).is_some_and(|instruction| {
        instruction.opcode.control_flow == ControlFlow::CondBranch
            && instruction.opcode != Opcode::SWITCH
    })
}

fn returns(editor: &MethodEditor) -> Vec<Label> {
    editor
        .labels()
        .filter(|label| editor.instruction(*label).map(|i| i.opcode) == Some(Opcode::RET))
        .collect()
}

/// The value of `ldc.i4.m1` to `ldc.i4.8` and `ldc.i4.s`.
fn short_constant(instruction: &Instruction) -> Option<i32> {
    let opcode = instruction.opcode;
    if opcode == Opcode::LDC_I4_S {
        return match instruction.operand {
            Operand::ShortInlineI(SingleByte::Signed(value)) => Some(i32::from(value)),
            _ => None,
        };
    }
    (-1..=8).find(|value| Instruction::load_int32(*value).opcode == opcode)
}

/// One method of the fixture, as the tool exported it.
struct Exported {
    token: String,
    name: String,
    signature: Vec<u8>,
    /// The signature of the locals of the body, if it has locals.
    locals: Option<Vec<u8>>,
    body: Vec<u8>,
}

impl Exported {
    /// The local for what the method returns, and the signature of the locals that has
    /// it, which gets row `row` of the StandAloneSig table.
    fn result_local(&self, row: u32) -> Result<Option<(ResultLocal, Vec<u8>)>> {
        let Signature::Method(signature) = Signature::parse(&self.signature)? else {
            return Err(format!("{} has no method signature", self.name).into());
        };
        let mut locals = match &self.locals {
            Some(locals) => LocalSignature::parse(locals)?,
            None => LocalSignature::new(),
        };
        let local = locals.push_result(&signature)?.map(|index| ResultLocal {
            index,
            signature: Token::from_raw(0x1100_0000 | row),
        });
        Ok(local.map(|local| (local, locals.to_bytes())))
    }
}

/// The bytes that `digits` are the hexadecimal form of.
fn bytes(digits: &str) -> Option<Vec<u8>> {
    (0..digits.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(digits.get(at..at + 2)?, 16).ok())
        .collect()
}

/// Read the tool's `methods.txt` (token, signature in hexadecimal, signature of the
/// locals in hexadecimal or `-`, name) and the body that it wrote beside it for each
/// method.
fn exported(directory: &Path) -> Result<Vec<Exported>> {
    let listing = fs::read_to_string(directory.join("methods.txt"))?;
    listing
        .lines()
        .map(|line| {
            let mut fields = line.splitn(4, ' ');
            let (Some(token), Some(signature), Some(locals), Some(name)) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                return Err(format!("malformed method line: {line}").into());
            };
            let malformed = || format!("malformed signature: {line}");
            Ok(Exported {
                token: token.into(),
                name: name.into(),
                signature: bytes(signature).ok_or_else(malformed)?,
                locals: match locals {
                    "-" => None,
                    locals => Some(bytes(locals).ok_or_else(malformed)?),
                },
                body: fs::read(directory.join(format!("{token}.bin")))?,
            })
        })
        .collect()
}

/// Read the tool's verification output: one JSON object a method, with its token and the
/// codes of its verification errors.
fn verified(output: &str) -> Result<BTreeMap<String, BTreeSet<String>>> {
    let mut results = BTreeMap::new();
    for line in output.lines().filter(|line| line.starts_with('{')) {
        let value: Value = serde_json::from_str(line)?;
        let (Some(token), Some(errors)) = (value["token"].as_str(), value["errors"].as_array())
        else {
            return Err(format!("malformed verification line: {line}").into());
        };
        let errors = errors
            .iter()
            .filter_map(|code| code.as_str().map(String::from))
            .collect();
        results.insert(token.to_owned(), errors);
    }
    Ok(results)
}

/// The verification errors that each method has now and did not have before, by token.
fn regressions(
    baseline: &BTreeMap<String, BTreeSet<String>>,
    current: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, Vec<String>> {
    let mut found = BTreeMap::new();
    for (token, before) in baseline {
        let new: Vec<String> = match current.get(token) {
            Some(after) => after.difference(before).cloned().collect(),
            None => vec!["Missing".into()],
        };
        if !new.is_empty() {
            found.insert(token.clone(), new);
        }
    }
    found
}

/// What differs between the output of the fixture and of a rewritten copy, if anything.
///
/// The count of probe calls is the one line that may differ, and has to when the
/// rewritten bodies call the probe.
fn output_difference(before: &str, after: &str, calls_probe: bool) -> Option<String> {
    let hits = |output: &str| {
        output
            .lines()
            .find_map(|line| line.strip_prefix(HITS))
            .and_then(|count| count.trim().parse::<u64>().ok())
    };
    let rest = |output: &str| -> Vec<String> {
        output
            .lines()
            .filter(|line| !line.starts_with(HITS))
            .map(String::from)
            .collect()
    };
    let (expected, actual) = (rest(before), rest(after));
    if let Some(line) =
        (0..expected.len().max(actual.len())).find(|&line| expected.get(line) != actual.get(line))
    {
        return Some(format!(
            "line {} is {:?}, not {:?}",
            line + 1,
            actual.get(line).map_or("missing", String::as_str),
            expected.get(line).map_or("missing", String::as_str),
        ));
    }
    match (hits(before), hits(after)) {
        (Some(0), Some(count)) if (count > 0) == calls_probe => None,
        (before, after) => Some(format!(
            "the probe was called {after:?} times, from {before:?} in the original"
        )),
    }
}

/// The fixture, the tool and the runtime that they run on.
struct Session<'a> {
    root: &'a Path,
    dotnet: &'a Path,
    version: String,
    out: PathBuf,
}

impl Session<'_> {
    fn managed(&self, project: &str) -> PathBuf {
        self.root.join(format!(
            "tests/managed/{project}/bin/Release/net10.0/{project}.dll"
        ))
    }

    /// Run the tool with `arguments`, and return what it printed.
    fn tool(&self, log: &str, arguments: &[&Path]) -> Result<String> {
        let mut command = p::command(self.dotnet, self.root);
        command
            .args(["--fx-version", &self.version])
            .arg(self.managed(TOOL))
            .args(arguments);
        p::checked(&mut command, &self.out.join(log), 120)
    }

    /// Run a copy of the fixture, and return what it printed.
    fn fixture(&self, log: &str, assembly: &Path) -> Result<String> {
        let mut command = p::command(self.dotnet, self.root);
        command.args(["--fx-version", &self.version]).arg(assembly);
        p::checked(&mut command, &self.out.join(log), 120)
    }
}

/// What one transformation did to the fixture.
struct Outcome {
    /// Methods that the editor refused to rewrite, with the error.
    rejected: BTreeMap<String, String>,
    /// Verification errors that each method gained.
    regressions: BTreeMap<String, Vec<String>>,
    /// How the output of the rewritten fixture differs, or why it did not run.
    output: Option<String>,
    /// How many bodies came out different from the originals.
    changed: usize,
}

/// Rewrite every method with `transformation`, patch the bodies into a copy of the
/// fixture, verify the copy and run it. The fixture has `signatures` rows in its
/// StandAloneSig table, and the copy gets one more for each body that takes a local.
fn apply(
    session: &Session<'_>,
    transformation: &Transformation,
    methods: &[Exported],
    signatures: u32,
    probes: &Probes,
    baseline: &BTreeMap<String, BTreeSet<String>>,
    baseline_output: &str,
) -> Result<Outcome> {
    let name = transformation.name;
    let bodies = session.out.join(name).join("bodies");
    let application = session.out.join(name).join("app");
    fs::create_dir_all(&bodies)?;
    let fixture = session.managed(FIXTURE);
    p::copy_tree(
        fixture.parent().ok_or("fixture has no parent")?,
        &application,
    )?;

    let mut rejected = BTreeMap::new();
    let mut changed = 0;
    // The signatures that bodies took, each with its token, in the order of their rows.
    let mut added = Vec::new();
    for method in methods {
        // A probe inside the method that probes call would call itself.
        if transformation.calls_probe && method.name == PROBE {
            continue;
        }
        let shape = Shape::new(&method.body)?;
        let next = signatures + 1 + u32::try_from(added.len())?;
        let (local, signature) = method.result_local(next)?.unzip();
        let rewritten = MethodEditor::parse(&method.body).and_then(|mut editor| {
            (transformation.edit)(probes, &shape, local, &mut editor)?;
            Ok((editor.local_signature(), editor.emit()?))
        });
        match rewritten {
            Ok((locals, body)) => {
                changed += usize::from(body != method.body);
                fs::write(bodies.join(format!("{}.bin", method.token)), body)?;
                let taken = local.is_some_and(|local| local.signature == locals);
                if let Some(signature) = signature.filter(|_| taken) {
                    let digits: String =
                        signature.iter().map(|byte| format!("{byte:02x}")).collect();
                    added.push(format!("{:08x} {digits}", locals.as_raw()));
                }
            }
            Err(error) => {
                rejected.insert(method.token.clone(), error.to_string());
            }
        }
    }
    if !added.is_empty() {
        fs::write(bodies.join("locals.txt"), added.join("\n"))?;
    }
    let patched = application.join(format!("{FIXTURE}.dll"));
    session.tool(
        &format!("{name}-patch.log"),
        &[Path::new("patch"), &fixture, &bodies, &patched],
    )?;
    let current = verified(&session.tool(
        &format!("{name}-verify.log"),
        &[Path::new("verify"), &patched],
    )?)?;
    // A body that does not verify may not run at all, which is not a second finding.
    let regressions = regressions(baseline, &current);
    let output = if regressions.is_empty() {
        match session.fixture(&format!("{name}-run.log"), &patched) {
            Ok(output) => output_difference(baseline_output, &output, transformation.calls_probe),
            Err(error) => Some(format!("the rewritten fixture failed: {error}")),
        }
    } else {
        None
    };
    Ok(Outcome {
        rejected,
        regressions,
        output,
        changed,
    })
}

pub(crate) fn run(root: &Path, args: &VerifyIlArgs) -> Result<()> {
    let dotnet = args.dotnet.as_path();
    let installed = p::checked(
        p::command(dotnet, root).arg("--list-runtimes"),
        &root.join("artifacts/xtask/runtimes.log"),
        30,
    )?;
    let version = support::select_runtime(&installed, &args.runtime)?;
    let out = root.join(format!(
        "artifacts/il-verify/{}-{version}",
        std::env::consts::OS
    ));
    // Bodies and patched copies from an earlier run must not be mistaken for this one's.
    if out.exists() {
        fs::remove_dir_all(&out)?;
    }
    fs::create_dir_all(&out)?;
    let session = Session {
        root,
        dotnet,
        version,
        out,
    };
    if !args.skip_build {
        for project in [FIXTURE, TOOL] {
            p::checked(
                p::command(dotnet, root).args([
                    "build",
                    &format!("tests/managed/{project}"),
                    "-c",
                    "Release",
                    "--nologo",
                ]),
                &session.out.join(format!("build-{project}.log")),
                600,
            )?;
        }
    }
    let fixture = session.managed(FIXTURE);
    for path in [&fixture, &session.managed(TOOL)] {
        if !path.is_file() {
            return Err(format!("missing {}; run without --skip-build", path.display()).into());
        }
    }

    let original = session.out.join("original");
    session.tool("export.log", &[Path::new("export"), &fixture, &original])?;
    let methods = exported(&original)?;
    let signatures: u32 = fs::read_to_string(original.join("signatures.txt"))?
        .trim()
        .parse()?;
    let probe = methods
        .iter()
        .find(|method| method.name == PROBE)
        .ok_or_else(|| format!("the fixture has no {PROBE}"))?;
    let probes = Probes::new(
        Token::from_raw(u32::from_str_radix(&probe.token, 16)?),
        &probe.signature,
    )?;
    let baseline =
        verified(&session.tool("original-verify.log", &[Path::new("verify"), &fixture])?)?;
    if baseline.len() != methods.len() {
        return Err(format!(
            "{} methods were exported and {} verified",
            methods.len(),
            baseline.len()
        )
        .into());
    }
    let baseline_output = session.fixture("original-run.log", &fixture)?;
    let verifiable = baseline.values().filter(|errors| errors.is_empty()).count();
    println!(
        "{FIXTURE} on .NET {}: {} methods, {verifiable} verifiable",
        session.version,
        methods.len()
    );

    let names: BTreeMap<&str, &str> = methods
        .iter()
        .map(|method| (method.token.as_str(), method.name.as_str()))
        .collect();
    let mut failures = Vec::new();
    let mut report = Vec::new();
    for transformation in &CATALOGUE {
        let outcome = apply(
            &session,
            transformation,
            &methods,
            signatures,
            &probes,
            &baseline,
            &baseline_output,
        )?;
        let name = transformation.name;
        let mut findings = Vec::new();
        for (token, error) in &outcome.rejected {
            let method = names[token.as_str()];
            findings.push(format!("{name}: {method} was not rewritten: {error}"));
        }
        for (token, errors) in &outcome.regressions {
            let method = names[token.as_str()];
            findings.push(format!(
                "{name}: {method} no longer verifies: {}",
                errors.join(", ")
            ));
        }
        if let Some(difference) = &outcome.output {
            findings.push(format!("{name}: the output changed: {difference}"));
        }
        // With the flag, a control is held to the standard of the others, and fails.
        let expected = if args.negative_control {
            Expected::Holds
        } else {
            transformation.expected
        };
        let missed = match expected {
            Expected::Holds => findings,
            Expected::Unverifiable if outcome.regressions.len() == methods.len() => Vec::new(),
            Expected::Unverifiable => vec![format!(
                "{name}: ILVerify noticed {} of {} broken methods",
                outcome.regressions.len(),
                methods.len()
            )],
            Expected::Misbehaves if outcome.output.is_some() && findings.len() == 1 => Vec::new(),
            Expected::Misbehaves => {
                findings.push(format!("{name}: the run did not notice a changed program"));
                findings
            }
        };
        let passed = missed.is_empty();
        failures.extend(missed);
        println!(
            "{} {name}{}: {} ({} of {} bodies changed)",
            if passed { "PASS" } else { "FAIL" },
            match transformation.expected {
                Expected::Holds => "",
                Expected::Unverifiable => " (negative control for ILVerify)",
                Expected::Misbehaves => " (negative control for the run)",
            },
            transformation.about,
            outcome.changed,
            methods.len()
        );
        report.push(json!({
            "name": name,
            "about": transformation.about,
            "expected": transformation.expected.name(),
            "passed": passed,
            "changed_bodies": outcome.changed,
            "rejected": outcome.rejected,
            "regressions": outcome.regressions,
            "output": outcome.output,
        }));
    }
    let methods_report: Vec<Value> = methods
        .iter()
        .map(|method| {
            let changes: BTreeMap<&str, Value> = report
                .iter()
                .filter(|entry| entry["expected"] == Expected::Holds.name())
                .map(|entry| {
                    let name = entry["name"].as_str().unwrap_or_default();
                    let gained = &entry["regressions"][&method.token];
                    let rejected = &entry["rejected"][&method.token];
                    let state = if !rejected.is_null() {
                        json!({ "rejected": rejected })
                    } else if !gained.is_null() {
                        json!({ "gained": gained })
                    } else {
                        json!("unchanged")
                    };
                    (name, state)
                })
                .collect();
            json!({
                "token": method.token,
                "name": method.name,
                "errors": baseline[&method.token],
                "verifiability": changes,
            })
        })
        .collect();
    let path = session.out.join("report.json");
    fs::write(
        &path,
        serde_json::to_string_pretty(&json!({
            "runtime": session.version,
            "fixture": FIXTURE,
            "methods": methods_report,
            "transformations": report,
        }))?,
    )?;
    println!("Report: {}", path.display());
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n").into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn results(entries: &[(&str, &[&str])]) -> BTreeMap<String, BTreeSet<String>> {
        entries
            .iter()
            .map(|(token, errors)| {
                (
                    (*token).to_owned(),
                    errors.iter().map(|code| (*code).to_owned()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn verification_lines_are_read_by_token() {
        let output = "noise\n\
            {\"token\":\"06000001\",\"name\":\"A::B\",\"errors\":[]}\n\
            {\"token\":\"06000002\",\"name\":\"A::C\",\"errors\":[\"StackOverflow\",\"ReturnVoid\"]}\n";
        assert_eq!(
            verified(output).unwrap(),
            results(&[
                ("06000001", &[]),
                ("06000002", &["ReturnVoid", "StackOverflow"])
            ])
        );
        assert!(verified("{\"token\":1,\"errors\":[]}").is_err());
        assert!(verified("{\"token\":\"06000001\"}").is_err());
        assert!(verified("{not json").is_err());
    }

    #[test]
    fn a_method_regresses_by_gaining_an_error_or_by_disappearing() {
        let baseline = results(&[
            ("06000001", &[]),
            ("06000002", &["Unverifiable"]),
            ("06000003", &[]),
            ("06000004", &[]),
        ]);
        // The second method keeps the error it had and the third gains one.
        let current = results(&[
            ("06000001", &[]),
            ("06000002", &["Unverifiable"]),
            ("06000003", &["StackOverflow"]),
        ]);
        let found = regressions(&baseline, &current);
        assert_eq!(found.len(), 2);
        assert_eq!(found["06000003"], ["StackOverflow"]);
        assert_eq!(found["06000004"], ["Missing"]);
        // An error that goes away is not a regression.
        assert!(
            regressions(
                &baseline,
                &results(&[
                    ("06000001", &[]),
                    ("06000002", &[]),
                    ("06000003", &[]),
                    ("06000004", &[]),
                ])
            )
            .is_empty()
        );
    }

    #[test]
    fn output_may_differ_only_in_the_probe_count() {
        let before = "A=1\nB=2\nHITS=0\n";
        assert_eq!(output_difference(before, before, false), None);
        assert_eq!(output_difference(before, "A=1\nB=2\nHITS=7\n", true), None);
        // A probe that was never called, and one that was called when none was inserted.
        assert!(output_difference(before, before, true).is_some());
        assert!(output_difference(before, "A=1\nB=2\nHITS=7\n", false).is_some());
        // A changed line, a missing line and a missing count.
        let changed = output_difference(before, "A=1\nB=3\nHITS=0\n", false).unwrap();
        assert!(
            changed.contains("line 2") && changed.contains("B=3"),
            "{changed}"
        );
        assert!(output_difference(before, "A=1\nHITS=0\n", false).is_some());
        assert!(output_difference(before, "A=1\nB=2\n", false).is_some());
    }

    /// ldc.i4.1; ldc.i4.s 9; add; brtrue.s to the ret; volatile. ldsfld; pop; ret
    fn body() -> Vec<u8> {
        let code = [
            0x17, 0x1f, 9, 0x58, 0x2d, 7, 0xfe, 0x13, 0x7e, 1, 0, 0, 4, 0x26, 0x2a,
        ];
        let mut body = vec![(u8::try_from(code.len()).unwrap() << 2) | 2];
        body.extend(code);
        body
    }

    #[test]
    fn every_transformation_rewrites_a_body_that_parses_again() {
        let probes = Probes::new(Token::from_raw(0x0600_0001), &[0, 0, 1]).unwrap();
        let shape = Shape::new(&body()).unwrap();
        let original = MethodEditor::parse(&body()).unwrap().emit().unwrap();
        for transformation in &CATALOGUE {
            let mut editor = MethodEditor::parse(&body()).unwrap();
            (transformation.edit)(&probes, &shape, None, &mut editor).unwrap();
            let emitted = editor.emit().unwrap();
            let again = MethodEditor::parse(&emitted).unwrap();
            let same = emitted == original;
            let name = transformation.name;
            // These leave the bytes as they were: three that put back what they changed,
            // and three for which this body has no switch and no exception region.
            let untouched = matches!(
                name,
                "identity"
                    | "insert-remove"
                    | "attach-remove"
                    | "extended-switches"
                    | "re-added-regions"
                    | "nested-regions"
            );
            assert_eq!(same, untouched, "{name}");
            let calls = again
                .labels()
                .filter(|label| again.instruction(*label).map(|i| i.opcode) == Some(Opcode::CALL))
                .count();
            assert_eq!(calls > 0, transformation.calls_probe, "{name}");
        }
        let editor = MethodEditor::parse(&body()).unwrap();
        assert_eq!(returns(&editor).len(), 1);
        // ldc.i4.0; switch with one case, to the ret; nop; ret
        let switched = [0x32, 0x16, 0x45, 1, 0, 0, 0, 1, 0, 0, 0, 0x00, 0x2a];
        let mut editor = MethodEditor::parse(&switched).unwrap();
        let extend = CATALOGUE.iter().find(|t| t.name == "extended-switches");
        let shape = Shape::new(&switched).unwrap();
        (extend.unwrap().edit)(&probes, &shape, None, &mut editor).unwrap();
        let labels: Vec<_> = editor.labels().collect();
        // The new case goes to the nop, where the switch falls through to.
        assert_eq!(
            editor.switch_targets(labels[1]),
            Some(&[labels[3], labels[2]][..])
        );
        // Each condition has the inverse that inverts it back, and no other branch has one.
        for opcode in [
            Opcode::BRTRUE,
            Opcode::BRFALSE_S,
            Opcode::BEQ,
            Opcode::BNE_UN_S,
        ] {
            let inverted = inverse(opcode).unwrap();
            assert_ne!(inverted, opcode);
            assert_eq!(inverse(inverted), Some(opcode));
        }
        for opcode in [
            Opcode::BR,
            Opcode::BLT_S,
            Opcode::BGE_UN,
            Opcode::LEAVE,
            Opcode::NOP,
        ] {
            assert_eq!(inverse(opcode), None, "{}", opcode.name);
        }
        // The controls come last, one for each way of noticing.
        let expected: Vec<_> = CATALOGUE.iter().map(|t| t.expected).collect();
        let (holding, controls) = expected.split_at(expected.len() - 2);
        assert!(holding.iter().all(|expected| *expected == Expected::Holds));
        assert_eq!(controls, [Expected::Unverifiable, Expected::Misbehaves]);
        let mut names: Vec<_> = CATALOGUE.iter().map(|t| t.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), CATALOGUE.len());
    }

    /// A tiny body of these instructions and a ret.
    fn tiny(instructions: &[Instruction]) -> Vec<u8> {
        let mut editor = MethodEditor::parse(&[(1 << 2) | 2, 0x2a]).unwrap();
        let ret = editor.labels().next().unwrap();
        editor
            .insert_before(ret, instructions.iter().cloned())
            .unwrap();
        editor.emit().unwrap()
    }

    /// A fat body of this code and one small exception clause.
    fn guarded(code: &[u8], clause: [u8; 12]) -> Vec<u8> {
        let mut body = vec![0x0b, 0x30, 2, 0];
        body.extend(u32::try_from(code.len()).unwrap().to_le_bytes());
        body.extend([0; 4]);
        body.extend(code);
        body.resize(body.len().next_multiple_of(4), 0);
        body.extend([1, 16, 0, 0]);
        body.extend(clause);
        body
    }

    /// The positions of the instructions that something can be inserted before, of those
    /// that something can be inserted after, of those where what is inserted runs, and
    /// of those that something can take the place of.
    fn places(body: &[u8]) -> [Vec<usize>; 4] {
        let shape = Shape::new(body).unwrap();
        let editor = MethodEditor::parse(body).unwrap();
        let all: Vec<_> = editor.labels().collect();
        [
            shape.insertable(&editor),
            shape.appendable(&editor),
            shape.fallen_into(&editor),
            shape.attachable(&editor),
        ]
        .map(|labels| {
            labels
                .iter()
                .map(|label| all.iter().position(|other| other == label).unwrap())
                .collect()
        })
    }

    #[test]
    fn nothing_is_inserted_where_it_would_change_what_verifies() {
        let method = Token::from_raw(0x0600_0001);
        // 0 ldnull, 1 ldftn, 2 newobj, 3 dup, 4 ldvirtftn, 5 newobj, 6 pop, 7 pop, 8 ret:
        // the two ways of making a delegate stay whole.
        let [before, after, reached, attached] = places(&tiny(&[
            Instruction::ldnull(),
            Instruction::ldftn(method),
            Instruction::newobj(method),
            Instruction::dup(),
            Instruction::ldvirtftn(method),
            Instruction::newobj(method),
            Instruction::pop(),
            Instruction::pop(),
        ]));
        assert_eq!(before, [0, 1, 3, 6, 7, 8]);
        assert_eq!(after, [0, 2, 5, 6, 7]);
        assert_eq!(reached, before);
        assert_eq!(attached, before);

        // 0 ldftn, 1 pop, 2 ldnull, 3 dup, 4 pop, 5 pop, 6 ret: a function pointer that
        // makes no delegate and a dup that is not of a delegate's target can be parted
        // from what follows them.
        let [before, after, _, attached] = places(&tiny(&[
            Instruction::ldftn(method),
            Instruction::pop(),
            Instruction::ldnull(),
            Instruction::dup(),
            Instruction::pop(),
            Instruction::pop(),
        ]));
        assert_eq!(before, [0, 1, 2, 3, 4, 5, 6]);
        assert_eq!(after, [0, 1, 2, 3, 4, 5]);
        assert_eq!(attached, before);

        // The body with a prefix: 4 is `volatile.` and 5 the `ldsfld` that it qualifies.
        // 3 is a conditional branch, which falls through, and nothing follows the ret.
        let [before, after, reached, attached] = places(&body());
        assert_eq!(before, [0, 1, 2, 3, 4, 6, 7]);
        assert_eq!(after, [0, 1, 2, 3, 5, 6]);
        assert_eq!(reached, before);
        assert_eq!(attached, before);
    }

    #[test]
    fn nothing_is_inserted_where_it_would_fall_into_another_region() {
        // 0 br.s to the ret, 1 ldnull, 2 throw, 3 ret, with no exception regions: what
        // nothing reaches can still be inserted, and runs only where the instruction
        // before falls through.
        let mut jumps =
            MethodEditor::parse(&tiny(&[Instruction::ldnull(), Instruction::throw()])).unwrap();
        let labels: Vec<_> = jumps.labels().collect();
        jumps
            .insert_branch_before(labels[0], Opcode::BR_S, labels[2])
            .unwrap();
        let [before, after, reached, attached] = places(&jumps.emit().unwrap());
        assert_eq!(before, [0, 1, 2, 3]);
        assert_eq!(after, [0, 1, 2]);
        assert_eq!(reached, [0, 2]);
        assert_eq!(attached, before);

        // try { 0 nop, 1 leave.s } catch { 2 pop, 3 leave.s } 4 ret
        // Before the handler is the end of the protected block, and before the ret is the
        // end of the handler: what is inserted there would fall out of them.
        let caught = guarded(
            &[0x00, 0xde, 3, 0x26, 0xde, 0, 0x2a],
            [0, 0, 0, 0, 3, 3, 0, 3, 1, 0, 0, 1],
        );
        let [before, after, reached, attached] = places(&caught);
        assert_eq!(before, [0, 1, 3]);
        assert_eq!(after, [0, 2]);
        assert_eq!(reached, before);
        // Something can take the place of the first instruction of the handler and of
        // the ret, because it starts the handler and follows it as they do.
        assert_eq!(attached, [0, 1, 2, 3, 4]);

        // try { 0 nop, 1 leave.s } filter { 2 pop, 3 ldc.i4.0, 4 endfilter }
        // { 5 pop, 6 leave.s } 7 ret
        // The filter ends where its handler starts, so nothing goes after `endfilter`.
        let filtered = guarded(
            &[0x00, 0xde, 7, 0x26, 0x16, 0xfe, 0x11, 0x26, 0xde, 0, 0x2a],
            [1, 0, 0, 0, 3, 7, 0, 3, 3, 0, 0, 0],
        );
        let [before, after, reached, attached] = places(&filtered);
        assert_eq!(before, [0, 1, 3, 4, 6]);
        assert_eq!(after, [0, 2, 3, 5]);
        assert_eq!(reached, before);
        assert_eq!(attached, [0, 1, 2, 3, 4, 5, 6, 7]);

        // The same clause in a fat section.
        let mut fat = filtered[..24].to_vec();
        fat.extend([0x41, 28, 0, 0]);
        for field in [1u32, 0, 3, 7, 3, 3] {
            fat.extend(field.to_le_bytes());
        }
        assert_eq!(places(&fat), places(&filtered));
    }

    #[test]
    fn a_method_that_returns_something_gets_a_local_after_its_own() {
        let method = |signature: &[u8], locals: Option<&[u8]>| Exported {
            token: "06000001".into(),
            name: "Type::Method".into(),
            signature: signature.to_vec(),
            locals: locals.map(<[u8]>::to_vec),
            body: body(),
        };
        // static void (), with an int32 local
        let nothing = method(&[0, 0, 1], Some(&[7, 1, 8]));
        assert_eq!(nothing.result_local(5).unwrap(), None);
        // static int32 (), without locals
        let (first, signature) = method(&[0, 0, 8], None).result_local(5).unwrap().unwrap();
        let expected = ResultLocal {
            index: 0,
            signature: Token::from_raw(0x1100_0005),
        };
        assert_eq!((first, signature.as_slice()), (expected, &[7, 1, 8][..]));
        // instance string (int32), with two int32 locals
        let returning = method(&[0x20, 1, 0x0e, 8], Some(&[7, 2, 8, 8]));
        let (third, signature) = returning.result_local(0x14).unwrap().unwrap();
        let expected = ResultLocal {
            index: 2,
            signature: Token::from_raw(0x1100_0014),
        };
        assert_eq!(
            (third, signature.as_slice()),
            (expected, &[7, 3, 8, 8, 0x0e][..])
        );
        // A field signature, and locals that are no signature of locals.
        assert!(method(&[6, 8], None).result_local(5).is_err());
        assert!(method(&[0, 0, 8], Some(&[6, 8])).result_local(5).is_err());

        // A body without locals has them cleared when it takes the signature.
        let mut editor = MethodEditor::parse(&body()).unwrap();
        assert_eq!(ResultLocal::declare(None, &mut editor), None);
        assert!(editor.local_signature().is_nil() && !editor.initializes_locals());
        assert_eq!(ResultLocal::declare(Some(first), &mut editor), Some(0));
        assert_eq!(editor.local_signature(), first.signature);
        assert!(editor.initializes_locals());
        // A body with locals keeps what it says of clearing them.
        for initialize in [false, true] {
            let mut editor = MethodEditor::parse(&body()).unwrap();
            editor.set_local_signature(Token::from_raw(0x1100_0001), initialize);
            assert_eq!(ResultLocal::declare(Some(third), &mut editor), Some(2));
            assert_eq!(editor.local_signature(), third.signature);
            assert_eq!(editor.initializes_locals(), initialize);
        }

        // Only the rewrites that wrap a body take the signature. ldc.i4.1; ret
        let returning = [(2 << 2) | 2, 0x17, 0x2a];
        let probes = Probes::new(Token::from_raw(0x0600_0001), &[0, 0, 1]).unwrap();
        let shape = Shape::new(&returning).unwrap();
        for transformation in &CATALOGUE {
            let mut editor = MethodEditor::parse(&returning).unwrap();
            (transformation.edit)(&probes, &shape, Some(first), &mut editor).unwrap();
            let name = transformation.name;
            let taken = editor.local_signature() == first.signature;
            assert_eq!(taken, name.starts_with("wrapped-"), "{name}");
            if !taken {
                continue;
            }
            // The value goes to the local, and the one ret loads it after the handler.
            let codes: Vec<_> = editor
                .labels()
                .filter_map(|label| editor.instruction(label))
                .map(|instruction| instruction.opcode)
                .collect();
            assert_eq!(codes.iter().filter(|code| **code == Opcode::RET).count(), 1);
            assert_eq!(
                codes[codes.len() - 2..],
                [Opcode::LDLOC_0, Opcode::RET],
                "{name}"
            );
            assert!(codes.contains(&Opcode::STLOC_0), "{name}");
            let kinds: Vec<_> = editor.regions().map(|region| region.kind).collect();
            let fault = name == "wrapped-fault";
            let kind = if fault {
                RegionKind::Fault
            } else {
                RegionKind::Finally
            };
            assert_eq!(kinds, [kind], "{name}");
        }
    }

    #[test]
    fn hexadecimal_digits_are_read_in_pairs() {
        assert_eq!(bytes("0703080e"), Some(vec![7, 3, 8, 0x0e]));
        assert_eq!(bytes(""), Some(Vec::new()));
        for digits in ["070", "0g", "-"] {
            assert_eq!(bytes(digits), None, "{digits}");
        }
    }

    #[test]
    fn short_constants_have_their_values() {
        for value in -1..=8 {
            assert_eq!(short_constant(&Instruction::load_int32(value)), Some(value));
        }
        assert_eq!(short_constant(&Instruction::ldc_i4_s(-128)), Some(-128));
        assert_eq!(short_constant(&Instruction::ldc_i4_s(127)), Some(127));
        assert_eq!(short_constant(&Instruction::ldc_i4(5)), None);
        assert_eq!(short_constant(&Instruction::nop()), None);
    }

    #[test]
    fn a_probe_needs_a_method_signature() {
        // A field signature, and a method that takes an argument the probe does not push.
        assert!(Probes::new(Token::from_raw(0x0600_0001), &[6, 8]).is_err());
        assert!(Probes::new(Token::from_raw(0x0600_0001), &[0, 1, 1, 8]).is_err());
    }
}
