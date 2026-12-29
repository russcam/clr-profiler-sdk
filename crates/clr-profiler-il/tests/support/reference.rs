// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! A reference model of method-body relocation, and a driver that applies every edit to
//! the model and to `MethodEditor` and requires the two to agree.
//!
//! The model shares no code with the editor. It reads the header, the branch operands and
//! the exception clauses from the raw bytes with its own tables from ECMA-335 (II.25.4
//! and III.1.2.1), knows an instruction only by where it was in the original body, and
//! predicts every byte of the emitted body, including the stack bound in the header. The
//! one thing it takes from the crate under test is the length of each instruction, which
//! `managed_reference.rs` compares with System.Reflection.Metadata.

use clr_profiler_il::{
    Error, Incoming, InsertPolicy, Instruction, Label, Method, MethodEditor, Opcode, Probe,
    RegionMembership, Signature,
};
use std::collections::HashMap;

#[path = "effects.rs"]
mod effects;
use effects::stack_effect;

/// The identity of the end of the code, which exception regions may name and branches
/// may not.
const END: usize = usize::MAX;
/// `switch`.
const SWITCH: u8 = 0x45;
/// `leave`, the four-byte form of `leave.s`.
const LEAVE: u8 = 0xdd;
/// `leave.s`.
const LEAVE_S: u8 = 0xde;
/// The first byte of a two-byte opcode.
const TWO_BYTE: u8 = 0xfe;
/// The second byte of each prefix opcode: `unaligned.`, `volatile.`, `tail.`,
/// `constrained.`, `no.` and `readonly.`.
///
/// The runtime reserves the encoding of `no.`, so the editor rejects a body that has it
/// and the model never sees one. It is listed because ECMA-335 defines it: fuzzing found
/// through this entry that the editor accepted reserved opcodes.
const PREFIXES: [u8; 6] = [0x12, 0x13, 0x14, 0x16, 0x19, 0x1e];
/// `ret`.
const RET: u8 = 0x2a;
/// The largest stack bound that a method header can state.
const LARGEST_BOUND: usize = 0xffff;

/// One instruction of a probe, with the signature blob of the method it calls if it is a
/// call.
pub type Step = (Instruction, Option<&'static [u8]>);

/// What relocation has to know about an instruction, read from its first bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Copied as it is.
    Plain,
    /// Qualifies the instruction after it, so nothing may come between the two.
    Prefix,
    /// A branch with a one-byte displacement: `br.s` to `blt.un.s`, and `leave.s`.
    Short,
    /// A branch with a four-byte displacement: `br` to `blt.un`, and `leave`.
    Long,
    /// `switch`, with a count and that many four-byte displacements.
    Switch,
}

fn kind(bytes: &[u8]) -> Kind {
    match bytes {
        [TWO_BYTE, second, ..] if PREFIXES.contains(second) => Kind::Prefix,
        [0x2b..=0x37 | LEAVE_S, ..] => Kind::Short,
        [0x38..=0x44 | LEAVE, ..] => Kind::Long,
        [SWITCH, ..] => Kind::Switch,
        _ => Kind::Plain,
    }
}

/// The opcode a branch has once its displacement takes four bytes. The long form of
/// `br.s` to `blt.un.s` is thirteen opcodes on.
fn long_form(opcode: u8) -> u8 {
    match opcode {
        0x2b..=0x37 => opcode + 13,
        LEAVE_S => LEAVE,
        _ => opcode,
    }
}

fn u16_at(bytes: &[u8], index: usize) -> u16 {
    u16::from_le_bytes([bytes[index], bytes[index + 1]])
}

fn u32_at(bytes: &[u8], index: usize) -> u32 {
    u32::from_le_bytes([
        bytes[index],
        bytes[index + 1],
        bytes[index + 2],
        bytes[index + 3],
    ])
}

/// Where control goes from an instruction, by the identity of each target.
#[derive(Clone)]
enum Flow {
    /// Nowhere that relocation changes.
    Plain,
    /// To `target`, from a branch that had a four-byte displacement to begin with if
    /// `long` is set.
    Branch { target: usize, long: bool },
    /// To one target for each case.
    Switch(Vec<usize>),
}

/// How an instruction counts towards the stack bound.
#[derive(Clone, Copy)]
enum Counted {
    /// It was in the body when the bound was last stated.
    Stated,
    /// An edit added it, and what it puts on the stack with it.
    Added,
    /// A probe holds it, and in the probe it takes this many values.
    Probe(usize),
}

#[derive(Clone)]
struct Item {
    /// The index of the instruction in the original body, or a later number for an
    /// inserted instruction.
    id: usize,
    /// The encoding the instruction had. Only the opcode of a branch or switch is used.
    bytes: Vec<u8>,
    flow: Flow,
    counted: Counted,
}

/// A probe as the model sees it: the encoding of each instruction with the number of
/// values it takes, and the most values the probe has on the stack at once.
struct Checked {
    steps: Vec<(Vec<u8>, usize)>,
    depth: usize,
}

/// Read a compressed unsigned integer of a signature blob (ECMA-335 II.23.2).
fn compressed(blob: &[u8], at: &mut usize) -> usize {
    let first = usize::from(blob[*at]);
    let (value, length) = if first & 0x80 == 0 {
        (first, 1)
    } else if first & 0x40 == 0 {
        ((first & 0x3f) << 8 | usize::from(blob[*at + 1]), 2)
    } else {
        (
            (first & 0x1f) << 24
                | usize::from(blob[*at + 1]) << 16
                | usize::from(blob[*at + 2]) << 8
                | usize::from(blob[*at + 3]),
            4,
        )
    };
    *at += length;
    value
}

/// How many values a call with the opcode byte `opcode` takes and puts, read from the
/// blob of the signature it calls, unless the blob does not say.
fn call_effect(opcode: u8, blob: &[u8]) -> Option<(usize, usize)> {
    let convention = blob[0];
    let mut at = 1;
    if convention & 0x10 != 0 {
        // The number of generic parameters, which are not arguments.
        compressed(blob, &mut at);
    }
    let parameters = compressed(blob, &mut at);
    // Custom modifiers may come before the return type.
    while matches!(blob[at], 0x1f | 0x20) {
        at += 1;
        compressed(blob, &mut at);
    }
    let returns = usize::from(blob[at] != 0x01);
    // A vararg call site has its own argument list, and a property is not called.
    if !matches!(convention & 0x0f, 0..=4 | 9) {
        return None;
    }
    // `this` is an argument unless the parameters list it.
    let this = usize::from(convention & 0x60 == 0x20);
    match opcode {
        // call and callvirt.
        0x28 | 0x6f => Some((parameters + this, returns)),
        // calli, which also takes the function pointer.
        0x29 => Some((parameters + this + 1, returns)),
        // newobj makes `this`, and a constructor returns nothing.
        0x73 => (this == 1 && returns == 0).then_some((parameters, 1)),
        _ => None,
    }
}

impl Checked {
    /// Work out a probe from its steps, or `None` for steps that are not a probe.
    fn new(steps: &[Step]) -> Option<Self> {
        let mut depth = 0usize;
        let mut deepest = 0;
        let mut checked = Vec::with_capacity(steps.len());
        for (instruction, signature) in steps {
            let bytes = instruction.to_bytes();
            // Not a branch or a prefix, and nothing that leaves the method or needs the
            // stack to be empty: jmp, ret, throw, endfinally, localloc, endfilter, rethrow.
            if kind(&bytes) != Kind::Plain
                || matches!(bytes[..], [0x27 | RET | 0x7a | 0xdc, ..])
                || matches!(bytes[..], [TWO_BYTE, 0x0f | 0x11 | 0x1a, ..])
            {
                return None;
            }
            let (taken, put) = match signature {
                Some(blob) => call_effect(bytes[0], blob)?,
                None => match stack_effect(&bytes)? {
                    (Some(taken), Some(put)) => (taken, put),
                    _ => return None,
                },
            };
            depth = depth.checked_sub(taken)? + put;
            deepest = deepest.max(depth);
            checked.push((bytes, taken));
        }
        (depth == 0 && deepest <= LARGEST_BOUND).then_some(Self {
            steps: checked,
            depth: deepest,
        })
    }
}

/// What follows the first instruction of an insertion instead of staying with the
/// instruction that the insertion is in front of.
#[derive(Clone, Copy)]
struct Moves {
    /// Branches and switch cases.
    branches: bool,
    /// The starts and ends of try blocks, filters and handlers.
    boundaries: bool,
}

impl Moves {
    /// Nothing: every reference stays with its instruction.
    const NONE: Self = Self {
        branches: false,
        boundaries: false,
    };

    fn of(policy: InsertPolicy) -> Self {
        Self {
            branches: policy.incoming == Incoming::Redirect,
            boundaries: policy.regions == RegionMembership::Following,
        }
    }
}

struct Clause {
    flags: u32,
    /// The identities of the try start, try end, handler start and handler end.
    bounds: [usize; 4],
    /// The identity of the filter start, in a filter clause.
    filter: Option<usize>,
    /// The last field as it was read, which is copied unless the clause has a filter.
    token: u32,
}

/// A method body as a list of instructions with identities, and what refers to them.
struct Model {
    /// The stack bound that was last stated, by the header or by `set_max_stack`.
    stated: usize,
    /// What edits have added to the bound since.
    added: usize,
    /// The deepest probe inserted since.
    probe: usize,
    locals: u32,
    init_locals: bool,
    items: Vec<Item>,
    clauses: Vec<Clause>,
    /// The identity that the next inserted instruction gets.
    next: usize,
}

impl Model {
    /// Read a body that the editor accepted.
    fn new(body: &[u8]) -> Self {
        let fat = body[0] & 3 == 3;
        let (start, size, stated, locals) = if fat {
            let size = u32_at(body, 4) as usize;
            (12, size, usize::from(u16_at(body, 2)), u32_at(body, 8))
        } else {
            (1, (body[0] >> 2) as usize, 8, 0)
        };
        let code = &body[start..start + size];
        let lengths: Vec<usize> = Method::parse(body)
            .expect("the editor parsed this body")
            .instructions
            .iter()
            .map(Instruction::len)
            .collect();
        // The identity of the instruction that starts at each offset.
        let mut starts = HashMap::new();
        let mut offset = 0;
        for (id, length) in lengths.iter().enumerate() {
            starts.insert(offset, id);
            offset += length;
        }
        starts.insert(offset, END);
        let target = |from: usize, displacement: i64| {
            starts[&usize::try_from(from as i64 + displacement).expect("a target in the code")]
        };
        let mut items = Vec::with_capacity(lengths.len());
        let mut offset = 0;
        for (id, length) in lengths.iter().enumerate() {
            let bytes = &code[offset..offset + length];
            // Displacements count from the instruction that follows.
            offset += length;
            let flow = match kind(bytes) {
                Kind::Plain | Kind::Prefix => Flow::Plain,
                Kind::Short => Flow::Branch {
                    target: target(offset, bytes[1] as i8 as i64),
                    long: false,
                },
                Kind::Long => Flow::Branch {
                    target: target(offset, u32_at(bytes, 1) as i32 as i64),
                    long: true,
                },
                Kind::Switch => Flow::Switch(
                    (0..u32_at(bytes, 1) as usize)
                        .map(|case| target(offset, u32_at(bytes, 5 + 4 * case) as i32 as i64))
                        .collect(),
                ),
            };
            items.push(Item {
                id,
                bytes: bytes.to_vec(),
                flow,
                counted: Counted::Stated,
            });
        }
        let mut clauses = Vec::new();
        let mut section = (start + size).next_multiple_of(4);
        let mut more = fat && body[0] & 0x08 != 0;
        while more {
            let flags = body[section];
            let (length, clause_length) = if flags & 0x40 != 0 {
                ((u32_at(body, section) >> 8) as usize, 24)
            } else {
                (body[section + 1] as usize, 12)
            };
            for clause in body[section + 4..section + length].chunks_exact(clause_length) {
                let [
                    flags,
                    try_start,
                    try_length,
                    handler_start,
                    handler_length,
                    last,
                ] = if clause_length == 24 {
                    std::array::from_fn(|field| u32_at(clause, 4 * field))
                } else {
                    [
                        u32::from(u16_at(clause, 0)),
                        u32::from(u16_at(clause, 2)),
                        u32::from(clause[4]),
                        u32::from(u16_at(clause, 5)),
                        u32::from(clause[7]),
                        u32_at(clause, 8),
                    ]
                };
                let boundary = |offset: u32| starts[&(offset as usize)];
                clauses.push(Clause {
                    flags,
                    bounds: [
                        boundary(try_start),
                        boundary(try_start + try_length),
                        boundary(handler_start),
                        boundary(handler_start + handler_length),
                    ],
                    filter: (flags & 1 != 0).then(|| boundary(last)),
                    token: last,
                });
            }
            more = flags & 0x80 != 0;
            section = (section + length).next_multiple_of(4);
        }
        Self {
            stated,
            added: 0,
            probe: 0,
            locals,
            init_locals: fat && body[0] & 0x10 != 0,
            next: items.len(),
            items,
            clauses,
        }
    }

    fn position(&self, id: usize) -> Option<usize> {
        self.items.iter().position(|item| item.id == id)
    }

    /// Whether an instruction put at `position` would come between a prefix and the
    /// instruction it qualifies.
    fn splits_prefix(&self, position: usize) -> bool {
        position > 0 && kind(&self.items[position - 1].bytes) == Kind::Prefix
    }

    fn referenced(&self, id: usize) -> bool {
        self.items.iter().any(|item| match &item.flow {
            Flow::Plain => false,
            Flow::Branch { target, .. } => *target == id,
            Flow::Switch(targets) => targets.contains(&id),
        }) || self
            .clauses
            .iter()
            .any(|clause| clause.bounds.contains(&id) || clause.filter == Some(id))
    }

    /// The stack bound that the header has to state.
    fn bound(&self) -> usize {
        self.stated + self.added + self.probe
    }

    /// Raise the bound by `added` for edits and to hold a probe of depth `probe`, unless
    /// a header could not state the result.
    fn raise(&mut self, added: usize, probe: usize) -> bool {
        let deepest = self.probe.max(probe);
        if self.stated + self.added + added + deepest > LARGEST_BOUND {
            return false;
        }
        self.added += added;
        self.probe = deepest;
        true
    }

    /// How many values stay on the stack when the instruction at `position` goes: those
    /// it took, as far as the bound does not have them already.
    fn taken(&self, position: usize) -> usize {
        let item = &self.items[position];
        match item.counted {
            Counted::Added => 0,
            Counted::Probe(taken) => taken,
            Counted::Stated => match stack_effect(&item.bytes) {
                Some((Some(taken), _)) => taken,
                // `ret` takes the value it returns, if there is one.
                _ if item.bytes[0] == RET => 1,
                // A call takes arguments, and no more than the stack could hold.
                _ => self.stated,
            },
        }
    }

    /// State the bound of the body as it is.
    fn set_max_stack(&mut self, max_stack: u16) {
        self.stated = usize::from(max_stack);
        self.added = 0;
        self.probe = 0;
        for item in &mut self.items {
            item.counted = Counted::Stated;
        }
    }

    /// Make what referred to the instruction at `position`, or to the end of the code
    /// when `position` is past the last instruction, refer to `first` instead, as far as
    /// `moves` says. `first` is about to be put at `position`.
    fn hand_over(&mut self, position: usize, first: usize, moves: Moves) {
        let old = self.items.get(position).map_or(END, |item| item.id);
        self.rename(old, first, moves);
    }

    /// Make what referred to `old` refer to `new`, as far as `moves` says.
    fn rename(&mut self, old: usize, new: usize, moves: Moves) {
        let renamed = |id: usize| if id == old { new } else { id };
        if moves.branches {
            for item in &mut self.items {
                match &mut item.flow {
                    Flow::Plain => {}
                    Flow::Branch { target, .. } => *target = renamed(*target),
                    Flow::Switch(targets) => {
                        *targets = targets.iter().copied().map(renamed).collect();
                    }
                }
            }
        }
        if moves.boundaries {
            for clause in &mut self.clauses {
                clause.bounds = clause.bounds.map(renamed);
                clause.filter = clause.filter.map(renamed);
            }
        }
    }

    /// Insert instructions before `at`, or after it, under the next identities in order.
    /// What referred to the instruction that they are put in front of refers to the
    /// first of them as far as `moves` says, and to that instruction otherwise. The
    /// bound grows by what the instructions put on the stack, where a call may put one
    /// value.
    fn insert(
        &mut self,
        at: usize,
        after: bool,
        moves: Moves,
        instructions: &[Instruction],
    ) -> bool {
        let Some(position) = self.position(at) else {
            return false;
        };
        let position = position + usize::from(after);
        let encoded: Vec<_> = instructions.iter().map(Instruction::to_bytes).collect();
        if self.splits_prefix(position) || encoded.iter().any(|bytes| kind(bytes) != Kind::Plain) {
            return false;
        }
        let mut put = 0;
        for bytes in &encoded {
            match stack_effect(bytes) {
                Some((_, count)) => put += count.unwrap_or(1),
                None => return false,
            }
        }
        if !self.raise(put, 0) {
            return false;
        }
        let first = self.next;
        self.next += encoded.len();
        if !encoded.is_empty() {
            self.hand_over(position, first, moves);
        }
        let inserted = encoded.into_iter().enumerate().map(|(index, bytes)| Item {
            id: first + index,
            bytes,
            flow: Flow::Plain,
            counted: Counted::Added,
        });
        self.items.splice(position..position, inserted);
        true
    }

    /// Insert a probe before `at`, or after it, as `insert` inserts instructions. The
    /// bound has room for the deepest probe.
    fn insert_probe(&mut self, at: usize, after: bool, moves: Moves, probe: &Checked) -> bool {
        let Some(position) = self.position(at) else {
            return false;
        };
        let position = position + usize::from(after);
        if self.splits_prefix(position) || !self.raise(0, probe.depth) {
            return false;
        }
        let first = self.next;
        self.next += probe.steps.len();
        if !probe.steps.is_empty() {
            self.hand_over(position, first, moves);
        }
        let inserted = probe
            .steps
            .iter()
            .enumerate()
            .map(|(index, (bytes, taken))| Item {
                id: first + index,
                bytes: bytes.clone(),
                flow: Flow::Plain,
                counted: Counted::Probe(*taken),
            });
        self.items.splice(position..position, inserted);
        true
    }

    /// Insert a branch with the opcode bytes `opcode` before `at`, or after it, and
    /// return its identity. Every reference stays with its instruction.
    fn insert_branch(
        &mut self,
        at: usize,
        after: bool,
        opcode: &[u8],
        target: usize,
    ) -> Option<usize> {
        let position = self.position(at)? + usize::from(after);
        let target_position = self.position(target)?;
        let long = match kind(opcode) {
            Kind::Short => false,
            Kind::Long => true,
            Kind::Plain | Kind::Prefix | Kind::Switch => return None,
        };
        if self.splits_prefix(position) || self.splits_prefix(target_position) {
            return None;
        }
        let id = self.next;
        self.next += 1;
        self.items.insert(
            position,
            Item {
                id,
                bytes: opcode.to_vec(),
                flow: Flow::Branch { target, long },
                // A branch puts nothing on the stack.
                counted: Counted::Added,
            },
        );
        Some(id)
    }

    /// Put an instruction that is not a branch in the place of `at`, under the same
    /// identity. The bound grows by what the old instruction took and the new one puts.
    fn replace(&mut self, at: usize, instruction: &Instruction) -> bool {
        let Some(position) = self.position(at) else {
            return false;
        };
        let bytes = instruction.to_bytes();
        if self.splits_prefix(position)
            || kind(&self.items[position].bytes) == Kind::Prefix
            || kind(&bytes) != Kind::Plain
        {
            return false;
        }
        let Some((_, put)) = stack_effect(&bytes) else {
            return false;
        };
        if !self.raise(self.taken(position) + put.unwrap_or(1), 0) {
            return false;
        }
        self.items[position] = Item {
            id: at,
            bytes,
            flow: Flow::Plain,
            counted: Counted::Added,
        };
        true
    }

    /// Remove `at` unless something refers to it, it is part of a prefix group, or it is
    /// all that is left. The bound grows by what the instruction took.
    fn remove(&mut self, at: usize) -> bool {
        let Some(position) = self.position(at) else {
            return false;
        };
        if self.items.len() == 1
            || self.splits_prefix(position)
            || kind(&self.items[position].bytes) == Kind::Prefix
            || self.referenced(at)
        {
            return false;
        }
        if !self.raise(self.taken(position), 0) {
            return false;
        }
        self.items.remove(position);
        true
    }

    /// How many branches and switch cases go to `id`.
    fn incoming(&self, id: usize) -> usize {
        let to = |item: &Item| match &item.flow {
            Flow::Plain => 0,
            Flow::Branch { target, .. } => usize::from(*target == id),
            Flow::Switch(targets) => targets.iter().filter(|target| **target == id).count(),
        };
        self.items.iter().map(to).sum()
    }

    /// Whether a branch or a switch case may go to `target`: it is an instruction, and
    /// not one that a prefix qualifies.
    fn reachable(&self, target: usize) -> bool {
        self.position(target)
            .is_some_and(|position| !self.splits_prefix(position))
    }

    /// Whether `opcode` is the opcode of a branch, and if so whether it is one with a
    /// four-byte displacement.
    fn long_branch(opcode: &[u8]) -> Option<bool> {
        match kind(opcode) {
            Kind::Short => Some(false),
            Kind::Long => Some(true),
            Kind::Plain | Kind::Prefix | Kind::Switch => None,
        }
    }

    /// Make the branch `at` go to `target`. The bound stays.
    fn set_branch_target(&mut self, at: usize, target: usize) -> bool {
        let Some(position) = self.position(at) else {
            return false;
        };
        if !self.reachable(target) {
            return false;
        }
        match &mut self.items[position].flow {
            Flow::Branch { target: old, .. } => {
                *old = target;
                true
            }
            Flow::Plain | Flow::Switch(_) => false,
        }
    }

    /// Give the branch `at` the opcode bytes `opcode`, which have to be those of a
    /// branch. The bound grows by what the old branch took.
    fn set_branch_opcode(&mut self, at: usize, opcode: &[u8]) -> bool {
        let Some(position) = self.position(at) else {
            return false;
        };
        let Flow::Branch { target, .. } = self.items[position].flow else {
            return false;
        };
        let Some(long) = Self::long_branch(opcode) else {
            return false;
        };
        if !self.raise(self.taken(position), 0) {
            return false;
        }
        self.items[position] = Item {
            id: at,
            bytes: opcode.to_vec(),
            flow: Flow::Branch { target, long },
            counted: Counted::Added,
        };
        true
    }

    /// Make case `case` of the switch `at` go to `target`.
    fn set_switch_target(&mut self, at: usize, case: usize, target: usize) -> bool {
        let Some(position) = self.position(at) else {
            return false;
        };
        if !self.reachable(target) {
            return false;
        }
        match &mut self.items[position].flow {
            Flow::Switch(targets) if case < targets.len() => {
                targets[case] = target;
                true
            }
            _ => false,
        }
    }

    /// Give the switch `at` one case for each of `targets`.
    fn set_switch_targets(&mut self, at: usize, targets: &[usize]) -> bool {
        let Some(position) = self.position(at) else {
            return false;
        };
        if !matches!(self.items[position].flow, Flow::Switch(_))
            || !targets.iter().all(|target| self.reachable(*target))
        {
            return false;
        }
        self.items[position].flow = Flow::Switch(targets.to_vec());
        true
    }

    /// Insert a switch with one case for each of `targets` before `at`, or after it, and
    /// return its identity. Every reference stays with its instruction.
    fn insert_switch(&mut self, at: usize, after: bool, targets: &[usize]) -> Option<usize> {
        let position = self.position(at)? + usize::from(after);
        if self.splits_prefix(position) || !targets.iter().all(|target| self.reachable(*target)) {
            return None;
        }
        let id = self.next;
        self.next += 1;
        self.items.insert(
            position,
            Item {
                id,
                bytes: vec![SWITCH],
                flow: Flow::Switch(targets.to_vec()),
                // A switch puts nothing on the stack.
                counted: Counted::Added,
            },
        );
        Some(id)
    }

    /// Make every branch and switch case that goes to `from` go to `to`, and return how
    /// many there were.
    fn retarget(&mut self, from: usize, to: usize) -> Option<usize> {
        self.position(from)?;
        if !self.reachable(to) {
            return None;
        }
        let moved = self.incoming(from);
        let branches = Moves {
            branches: true,
            boundaries: false,
        };
        self.rename(from, to, branches);
        Some(moved)
    }

    /// Put a branch with the opcode bytes `opcode` to `target` in the place of `at`,
    /// under the same identity. The bound grows by what the old instruction took.
    fn replace_with_branch(&mut self, at: usize, opcode: &[u8], target: usize) -> bool {
        let Some(position) = self.position(at) else {
            return false;
        };
        if self.splits_prefix(position)
            || kind(&self.items[position].bytes) == Kind::Prefix
            || !self.reachable(target)
        {
            return false;
        }
        let Some(long) = Self::long_branch(opcode) else {
            return false;
        };
        if !self.raise(self.taken(position), 0) {
            return false;
        }
        self.items[position] = Item {
            id: at,
            bytes: opcode.to_vec(),
            flow: Flow::Branch { target, long },
            counted: Counted::Added,
        };
        true
    }

    /// Remove `at` and make what referred to it refer to the instruction after it,
    /// unless a branch would then go to the end of the code or a try block, a filter or
    /// a handler would have nothing in it. The bound grows by what the instruction took.
    fn remove_and_redirect(&mut self, at: usize) -> bool {
        let Some(position) = self.position(at) else {
            return false;
        };
        if self.items.len() == 1
            || self.splits_prefix(position)
            || kind(&self.items[position].bytes) == Kind::Prefix
        {
            return false;
        }
        let next = self.items.get(position + 1).map_or(END, |item| item.id);
        let emptied = self.clauses.iter().any(|clause| {
            let [try_start, try_end, handler_start, handler_end] = clause.bounds;
            [
                (Some(try_start), try_end),
                (Some(handler_start), handler_end),
                (clause.filter, handler_start),
            ]
            .contains(&(Some(at), next))
        });
        if emptied || (next == END && self.incoming(at) > 0) {
            return false;
        }
        if !self.raise(self.taken(position), 0) {
            return false;
        }
        let everything = Moves {
            branches: true,
            boundaries: true,
        };
        self.rename(at, next, everything);
        self.items.remove(position);
        true
    }

    /// Where each instruction ends, and the offset of each identity, when the branches
    /// marked in `long` have four-byte displacements.
    fn layout(&self, long: &[bool]) -> (Vec<usize>, HashMap<usize, usize>) {
        let mut ends = Vec::with_capacity(self.items.len());
        let mut offsets = HashMap::with_capacity(self.items.len() + 1);
        let mut offset = 0;
        for (item, long) in self.items.iter().zip(long) {
            offsets.insert(item.id, offset);
            offset += match &item.flow {
                Flow::Plain => item.bytes.len(),
                Flow::Branch { .. } if *long => 5,
                Flow::Branch { .. } => 2,
                Flow::Switch(targets) => 5 + 4 * targets.len(),
            };
            ends.push(offset);
        }
        offsets.insert(END, offset);
        (ends, offsets)
    }

    /// The body that emission has to produce.
    ///
    /// Branches keep their one-byte displacements wherever those still reach. Widening a
    /// branch only ever moves targets further away, so the smallest set of widened
    /// branches is unique, and it is found here one branch at a time.
    fn body(&self) -> Vec<u8> {
        let mut long: Vec<bool> = self
            .items
            .iter()
            .map(|item| matches!(item.flow, Flow::Branch { long: true, .. }))
            .collect();
        let (ends, offsets) = loop {
            let (ends, offsets) = self.layout(&long);
            let outgrown = (0..self.items.len()).find(|&index| match self.items[index].flow {
                Flow::Branch { target, .. } if !long[index] => {
                    i8::try_from(offsets[&target] as i64 - ends[index] as i64).is_err()
                }
                _ => false,
            });
            match outgrown {
                Some(index) => long[index] = true,
                None => break (ends, offsets),
            }
        };
        let size = offsets[&END];
        let displacement =
            |index: usize, target: &usize| (offsets[target] as i64 - ends[index] as i64) as i32;
        let bound = self.bound();
        let tiny = self.clauses.is_empty()
            && self.locals == 0
            && !self.init_locals
            && bound <= 8
            && size <= 63;
        let mut body = if tiny {
            vec![(size as u8) << 2 | 2]
        } else {
            let flags =
                3 | u8::from(!self.clauses.is_empty()) << 3 | u8::from(self.init_locals) << 4;
            // The second byte holds the header length of three four-byte words.
            let mut header = vec![flags, 0x30];
            header.extend((bound as u16).to_le_bytes());
            header.extend((size as u32).to_le_bytes());
            header.extend(self.locals.to_le_bytes());
            header
        };
        for (index, item) in self.items.iter().enumerate() {
            match &item.flow {
                Flow::Plain => body.extend(&item.bytes),
                Flow::Branch { target, .. } if long[index] => {
                    body.push(long_form(item.bytes[0]));
                    body.extend(displacement(index, target).to_le_bytes());
                }
                Flow::Branch { target, .. } => {
                    body.push(item.bytes[0]);
                    body.push(displacement(index, target) as i8 as u8);
                }
                Flow::Switch(targets) => {
                    body.push(SWITCH);
                    body.extend((targets.len() as u32).to_le_bytes());
                    for target in targets {
                        body.extend(displacement(index, target).to_le_bytes());
                    }
                }
            }
        }
        if !self.clauses.is_empty() {
            // One fat exception section, on the next four-byte boundary.
            body.resize(body.len().next_multiple_of(4), 0);
            body.push(0x41);
            body.extend(&((4 + 24 * self.clauses.len()) as u32).to_le_bytes()[..3]);
            for clause in &self.clauses {
                let [try_start, try_end, handler_start, handler_end] =
                    clause.bounds.map(|id| offsets[&id] as u32);
                let last = clause.filter.map_or(clause.token, |id| offsets[&id] as u32);
                for field in [
                    clause.flags,
                    try_start,
                    try_end - try_start,
                    handler_start,
                    handler_end - handler_start,
                    last,
                ] {
                    body.extend(field.to_le_bytes());
                }
            }
        }
        body
    }
}

/// A `MethodEditor` and the reference model of the same body, edited together.
///
/// Instructions are named by number: those of the parsed body by their index, and each
/// inserted instruction by the next number, in the order of insertion, so that an accepted
/// insertion of three instructions when [`Self::count`] is ten adds the numbers ten to
/// twelve. Every edit panics unless the editor and the model both accept it or both reject
/// it, and returns whether it was accepted.
pub struct Differential {
    editor: MethodEditor,
    model: Model,
    labels: Vec<Label>,
}

impl Differential {
    /// Parse `body`, or return `None` if the editor rejects it.
    pub fn parse(body: &[u8]) -> Option<Self> {
        let editor = MethodEditor::parse(body).ok()?;
        Some(Self {
            labels: editor.labels().collect(),
            model: Model::new(body),
            editor,
        })
    }

    /// How many instructions have a number, including those since removed.
    pub fn count(&self) -> usize {
        self.labels.len()
    }

    /// Give the instructions of an accepted insertion the next numbers, in order. The
    /// editor has to return one new label for each of them.
    #[track_caller]
    fn number(&mut self, inserted: Result<Vec<Label>, Error>, count: usize) {
        if let Ok(labels) = inserted {
            assert_eq!(labels.len(), count, "one label for each instruction");
            for label in labels {
                assert!(!self.labels.contains(&label), "{label:?} was given twice");
                self.labels.push(label);
            }
        }
        assert_eq!(self.labels.len(), self.model.next);
    }

    /// Insert `instructions` before instruction `at`. Every reference stays with its
    /// instruction.
    #[track_caller]
    pub fn insert_before(&mut self, at: usize, instructions: &[Instruction]) -> bool {
        let edited = self
            .editor
            .insert_before(self.labels[at], instructions.iter().cloned());
        let expected = self.model.insert(at, false, Moves::NONE, instructions);
        assert_eq!(edited.is_ok(), expected, "insert before {at}: {edited:?}");
        self.number(edited, instructions.len());
        expected
    }

    /// Insert `instructions` after instruction `at`. Every reference stays with its
    /// instruction.
    #[track_caller]
    pub fn insert_after(&mut self, at: usize, instructions: &[Instruction]) -> bool {
        let edited = self
            .editor
            .insert_after(self.labels[at], instructions.iter().cloned());
        let expected = self.model.insert(at, true, Moves::NONE, instructions);
        assert_eq!(edited.is_ok(), expected, "insert after {at}: {edited:?}");
        self.number(edited, instructions.len());
        expected
    }

    /// Insert `instructions` before instruction `at`, moving what `policy` says to the
    /// first of them.
    #[track_caller]
    pub fn insert_before_with(
        &mut self,
        at: usize,
        policy: InsertPolicy,
        instructions: &[Instruction],
    ) -> bool {
        let edited =
            self.editor
                .insert_before_with(self.labels[at], policy, instructions.iter().cloned());
        let expected = self
            .model
            .insert(at, false, Moves::of(policy), instructions);
        assert_eq!(
            edited.is_ok(),
            expected,
            "insert before {at}, {policy:?}: {edited:?}"
        );
        self.number(edited, instructions.len());
        expected
    }

    /// Insert `instructions` after instruction `at`, moving what `policy` says to the
    /// first of them.
    #[track_caller]
    pub fn insert_after_with(
        &mut self,
        at: usize,
        policy: InsertPolicy,
        instructions: &[Instruction],
    ) -> bool {
        let edited =
            self.editor
                .insert_after_with(self.labels[at], policy, instructions.iter().cloned());
        let expected = self.model.insert(at, true, Moves::of(policy), instructions);
        assert_eq!(
            edited.is_ok(),
            expected,
            "insert after {at}, {policy:?}: {edited:?}"
        );
        self.number(edited, instructions.len());
        expected
    }

    /// Insert a branch to instruction `target` before instruction `at`, and return the
    /// number of the branch.
    #[track_caller]
    pub fn insert_branch_before(
        &mut self,
        at: usize,
        opcode: Opcode,
        target: usize,
    ) -> Option<usize> {
        let edited = self
            .editor
            .insert_branch_before(self.labels[at], opcode, self.labels[target]);
        self.insert_branch(edited, at, false, opcode, target)
    }

    /// Insert a branch to instruction `target` after instruction `at`, and return the
    /// number of the branch.
    #[track_caller]
    pub fn insert_branch_after(
        &mut self,
        at: usize,
        opcode: Opcode,
        target: usize,
    ) -> Option<usize> {
        let edited = self
            .editor
            .insert_branch_after(self.labels[at], opcode, self.labels[target]);
        self.insert_branch(edited, at, true, opcode, target)
    }

    /// Give the model the branch that the editor was given, and compare the two.
    #[track_caller]
    fn insert_branch(
        &mut self,
        edited: Result<Label, Error>,
        at: usize,
        after: bool,
        opcode: Opcode,
        target: usize,
    ) -> Option<usize> {
        let expected = self
            .model
            .insert_branch(at, after, &Self::encoded(opcode), target);
        assert_eq!(
            edited.is_ok(),
            expected.is_some(),
            "insert {} to {target} at {at}: {edited:?}",
            opcode.name
        );
        self.number(edited.map(|label| vec![label]), 1);
        expected
    }

    /// Replace instruction `at` with `instruction`.
    #[track_caller]
    pub fn replace(&mut self, at: usize, instruction: Instruction) -> bool {
        let expected = self.model.replace(at, &instruction);
        let edited = self.editor.replace(self.labels[at], instruction);
        assert_eq!(edited.is_ok(), expected, "replace {at}: {edited:?}");
        expected
    }

    /// Remove instruction `at`.
    #[track_caller]
    pub fn remove(&mut self, at: usize) -> bool {
        let edited = self.editor.remove(self.labels[at]);
        let expected = self.model.remove(at);
        assert_eq!(edited.is_ok(), expected, "remove {at}: {edited:?}");
        expected
    }

    /// The bytes of an opcode, which the model knows opcodes by.
    fn encoded(opcode: Opcode) -> Vec<u8> {
        [opcode.byte_1, opcode.byte_2][2 - opcode.len as usize..].to_vec()
    }

    /// Make the branch `at` go to instruction `target`.
    #[track_caller]
    pub fn set_branch_target(&mut self, at: usize, target: usize) -> bool {
        let edited = self
            .editor
            .set_branch_target(self.labels[at], self.labels[target]);
        let expected = self.model.set_branch_target(at, target);
        assert_eq!(
            edited.is_ok(),
            expected,
            "branch {at} to {target}: {edited:?}"
        );
        expected
    }

    /// Give the branch `at` another opcode.
    #[track_caller]
    pub fn set_branch_opcode(&mut self, at: usize, opcode: Opcode) -> bool {
        let edited = self.editor.set_branch_opcode(self.labels[at], opcode);
        let expected = self.model.set_branch_opcode(at, &Self::encoded(opcode));
        assert_eq!(
            edited.is_ok(),
            expected,
            "{} at {at}: {edited:?}",
            opcode.name
        );
        expected
    }

    /// Make case `case` of the switch `at` go to instruction `target`.
    #[track_caller]
    pub fn set_switch_target(&mut self, at: usize, case: usize, target: usize) -> bool {
        let edited = self
            .editor
            .set_switch_target(self.labels[at], case, self.labels[target]);
        let expected = self.model.set_switch_target(at, case, target);
        assert_eq!(
            edited.is_ok(),
            expected,
            "case {case} of {at} to {target}: {edited:?}"
        );
        expected
    }

    /// Give the switch `at` one case for each of `targets`.
    #[track_caller]
    pub fn set_switch_targets(&mut self, at: usize, targets: &[usize]) -> bool {
        let labels = targets.iter().map(|target| self.labels[*target]);
        let edited = self.editor.set_switch_targets(self.labels[at], labels);
        let expected = self.model.set_switch_targets(at, targets);
        assert_eq!(
            edited.is_ok(),
            expected,
            "cases of {at} to {targets:?}: {edited:?}"
        );
        expected
    }

    /// Insert a switch with one case for each of `targets` before instruction `at`, and
    /// return the number of the switch.
    #[track_caller]
    pub fn insert_switch_before(&mut self, at: usize, targets: &[usize]) -> Option<usize> {
        let labels: Vec<Label> = targets.iter().map(|target| self.labels[*target]).collect();
        let edited = self.editor.insert_switch_before(self.labels[at], labels);
        self.insert_switch(edited, at, false, targets)
    }

    /// Insert a switch with one case for each of `targets` after instruction `at`, and
    /// return the number of the switch.
    #[track_caller]
    pub fn insert_switch_after(&mut self, at: usize, targets: &[usize]) -> Option<usize> {
        let labels: Vec<Label> = targets.iter().map(|target| self.labels[*target]).collect();
        let edited = self.editor.insert_switch_after(self.labels[at], labels);
        self.insert_switch(edited, at, true, targets)
    }

    /// Give the model the switch that the editor was given, and compare the two.
    #[track_caller]
    fn insert_switch(
        &mut self,
        edited: Result<Label, Error>,
        at: usize,
        after: bool,
        targets: &[usize],
    ) -> Option<usize> {
        let expected = self.model.insert_switch(at, after, targets);
        assert_eq!(
            edited.is_ok(),
            expected.is_some(),
            "insert a switch to {targets:?} at {at}: {edited:?}"
        );
        self.number(edited.map(|label| vec![label]), 1);
        expected
    }

    /// Make every branch and switch case that goes to instruction `from` go to
    /// instruction `to`, and return how many there were.
    #[track_caller]
    pub fn retarget(&mut self, from: usize, to: usize) -> Option<usize> {
        let edited = self.editor.retarget(self.labels[from], self.labels[to]);
        let expected = self.model.retarget(from, to);
        assert_eq!(edited.ok(), expected, "retarget {from} to {to}");
        expected
    }

    /// Replace instruction `at` with a branch to instruction `target`.
    #[track_caller]
    pub fn replace_with_branch(&mut self, at: usize, opcode: Opcode, target: usize) -> bool {
        let edited = self
            .editor
            .replace_with_branch(self.labels[at], opcode, self.labels[target]);
        let expected = self
            .model
            .replace_with_branch(at, &Self::encoded(opcode), target);
        assert_eq!(
            edited.is_ok(),
            expected,
            "replace {at} with {} to {target}: {edited:?}",
            opcode.name
        );
        expected
    }

    /// Remove instruction `at`, sending what referred to it where `incoming` says.
    #[track_caller]
    pub fn remove_with(&mut self, at: usize, incoming: Incoming) -> bool {
        let edited = self.editor.remove_with(self.labels[at], incoming);
        let expected = if incoming == Incoming::Redirect {
            self.model.remove_and_redirect(at)
        } else {
            self.model.remove(at)
        };
        assert_eq!(
            edited.is_ok(),
            expected,
            "remove {at}, {incoming:?}: {edited:?}"
        );
        expected
    }

    /// Compare what the editor says about where control goes with what the model has.
    #[track_caller]
    fn check_flow(&self) {
        let labels =
            |ids: &[usize]| -> Vec<Label> { ids.iter().map(|id| self.labels[*id]).collect() };
        // Who goes to each instruction that something goes to, in the order of the body.
        let mut sources: HashMap<usize, Vec<usize>> = HashMap::new();
        for item in &self.model.items {
            let label = self.labels[item.id];
            let (branch, cases) = match &item.flow {
                Flow::Plain => (None, None),
                Flow::Branch { target, .. } => (Some(*target), None),
                Flow::Switch(targets) => (None, Some(targets.clone())),
            };
            assert_eq!(
                self.editor.branch_target(label),
                branch.map(|target| self.labels[target]),
                "the target of {}",
                item.id
            );
            assert_eq!(
                self.editor.switch_targets(label).map(<[Label]>::to_vec),
                cases.as_deref().map(labels),
                "the cases of {}",
                item.id
            );
            for target in branch.into_iter().chain(cases.into_iter().flatten()) {
                let from = sources.entry(target).or_default();
                if from.last() != Some(&item.id) {
                    from.push(item.id);
                }
            }
        }
        // The first and the last instruction as well, which nothing may go to.
        let ends = [self.model.items.first(), self.model.items.last()];
        for id in ends.into_iter().flatten().map(|item| item.id) {
            sources.entry(id).or_default();
        }
        for (target, from) in sources {
            assert_eq!(
                self.editor.incoming(self.labels[target]),
                labels(&from),
                "what goes to {target}"
            );
        }
    }

    /// Insert a probe made of `steps` before instruction `at`. The builder has to accept
    /// the steps exactly when the model takes them for a probe, and with the same depth.
    #[track_caller]
    pub fn insert_probe_before(&mut self, at: usize, steps: &[Step]) -> bool {
        self.insert_probe(at, false, None, steps)
    }

    /// Insert a probe made of `steps` after instruction `at`.
    #[track_caller]
    pub fn insert_probe_after(&mut self, at: usize, steps: &[Step]) -> bool {
        self.insert_probe(at, true, None, steps)
    }

    /// Insert a probe made of `steps` before instruction `at`, moving what `policy` says
    /// to its first instruction.
    #[track_caller]
    pub fn insert_probe_before_with(
        &mut self,
        at: usize,
        policy: InsertPolicy,
        steps: &[Step],
    ) -> bool {
        self.insert_probe(at, false, Some(policy), steps)
    }

    /// Insert a probe made of `steps` after instruction `at`, moving what `policy` says
    /// to its first instruction.
    #[track_caller]
    pub fn insert_probe_after_with(
        &mut self,
        at: usize,
        policy: InsertPolicy,
        steps: &[Step],
    ) -> bool {
        self.insert_probe(at, true, Some(policy), steps)
    }

    /// Without a policy the editor is asked through the methods that take none.
    #[track_caller]
    fn insert_probe(
        &mut self,
        at: usize,
        after: bool,
        policy: Option<InsertPolicy>,
        steps: &[Step],
    ) -> bool {
        let built = steps
            .iter()
            .try_fold(Probe::builder(), |builder, (instruction, signature)| {
                let Some(blob) = signature else {
                    return builder.instruction(instruction.clone());
                };
                let Ok(Signature::Method(signature)) = Signature::parse(blob) else {
                    panic!("{blob:02x?} is not a method signature");
                };
                builder.call(instruction.clone(), &signature)
            })
            .and_then(|builder| builder.build());
        let expected = Checked::new(steps);
        assert_eq!(built.is_ok(), expected.is_some(), "probe: {built:?}");
        let (Ok(probe), Some(expected)) = (built, expected) else {
            return false;
        };
        assert_eq!(usize::from(probe.max_stack()), expected.depth);
        let label = self.labels[at];
        let edited = match (policy, after) {
            (None, false) => self.editor.insert_probe_before(label, &probe),
            (None, true) => self.editor.insert_probe_after(label, &probe),
            (Some(policy), false) => self.editor.insert_probe_before_with(label, policy, &probe),
            (Some(policy), true) => self.editor.insert_probe_after_with(label, policy, &probe),
        };
        let moves = policy.map_or(Moves::NONE, Moves::of);
        let accepted = self.model.insert_probe(at, after, moves, &expected);
        assert_eq!(edited.is_ok(), accepted, "insert probe at {at}: {edited:?}");
        self.number(edited, steps.len());
        accepted
    }

    /// State the stack bound of the body as it is.
    pub fn set_max_stack(&mut self, max_stack: u16) {
        self.editor.set_max_stack(max_stack);
        self.model.set_max_stack(max_stack);
    }

    /// Emit the edited body, which has to be the one the model predicts byte for byte and
    /// has to come out of the editor unchanged when it is parsed and emitted again.
    #[track_caller]
    pub fn emit(&self) -> Vec<u8> {
        // A tiny header states no bound, so compare the bounds as well as the bytes.
        assert_eq!(usize::from(self.editor.max_stack()), self.model.bound());
        self.check_flow();
        let emitted = self.editor.emit().expect("an accepted edit emits");
        let expected = self.model.body();
        if emitted != expected {
            let at = emitted
                .iter()
                .zip(&expected)
                .position(|(emitted, expected)| emitted != expected)
                .unwrap_or(emitted.len().min(expected.len()));
            let from = at.saturating_sub(8);
            panic!(
                "the emitted body of {} bytes and the reference of {} differ at byte {at}: \
                 {:02x?} against {:02x?}",
                emitted.len(),
                expected.len(),
                &emitted[from.min(emitted.len())..(at + 8).min(emitted.len())],
                &expected[from.min(expected.len())..(at + 8).min(expected.len())],
            );
        }
        let again = MethodEditor::parse(&emitted)
            .expect("an emitted body parses")
            .emit()
            .expect("a parsed emission emits");
        assert!(again == emitted, "emitting an emitted body changed it");
        emitted
    }
}
