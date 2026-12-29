// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! A reference model of method-body relocation, and a driver that applies every edit to
//! the model and to `MethodEditor` and requires the two to agree.
//!
//! The model shares no code with the editor. It reads the header, the branch operands and
//! the exception clauses from the raw bytes with its own tables from ECMA-335 (II.25.4
//! and III.1.2.1), knows an instruction only by where it was in the original body, and
//! predicts every byte of the emitted body. The one thing it takes from the crate under
//! test is the length of each instruction, which `managed_reference.rs` compares with
//! System.Reflection.Metadata.

use clr_profiler_il::{Instruction, Label, Method, MethodEditor, Opcode};
use std::collections::HashMap;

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

#[derive(Clone)]
struct Item {
    /// The index of the instruction in the original body, or a later number for an
    /// inserted branch. Other inserted instructions cannot be named and have none.
    id: Option<usize>,
    /// The encoding the instruction had. Only the opcode of a branch or switch is used.
    bytes: Vec<u8>,
    flow: Flow,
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
    max_stack: u16,
    locals: u32,
    init_locals: bool,
    items: Vec<Item>,
    clauses: Vec<Clause>,
    /// The identity that the next inserted branch gets.
    next: usize,
}

impl Model {
    /// Read a body that the editor accepted.
    fn new(body: &[u8]) -> Self {
        let fat = body[0] & 3 == 3;
        let (start, size, max_stack, locals) = if fat {
            let size = u32_at(body, 4) as usize;
            (12, size, u16_at(body, 2), u32_at(body, 8))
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
                id: Some(id),
                bytes: bytes.to_vec(),
                flow,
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
            max_stack,
            locals,
            init_locals: fat && body[0] & 0x10 != 0,
            next: items.len(),
            items,
            clauses,
        }
    }

    fn position(&self, id: usize) -> Option<usize> {
        self.items.iter().position(|item| item.id == Some(id))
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

    /// Insert instructions before `at`, or after it. Everything that referred to an
    /// instruction still refers to that instruction.
    fn insert(&mut self, at: usize, after: bool, instructions: &[Instruction]) -> bool {
        let Some(position) = self.position(at) else {
            return false;
        };
        let position = position + usize::from(after);
        let encoded: Vec<_> = instructions.iter().map(Instruction::to_bytes).collect();
        if self.splits_prefix(position) || encoded.iter().any(|bytes| kind(bytes) != Kind::Plain) {
            return false;
        }
        let inserted = encoded.into_iter().map(|bytes| Item {
            id: None,
            bytes,
            flow: Flow::Plain,
        });
        self.items.splice(position..position, inserted);
        true
    }

    /// Insert a branch with the opcode bytes `opcode` before `at`, and return its identity.
    fn insert_branch(&mut self, at: usize, opcode: &[u8], target: usize) -> Option<usize> {
        let position = self.position(at)?;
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
                id: Some(id),
                bytes: opcode.to_vec(),
                flow: Flow::Branch { target, long },
            },
        );
        Some(id)
    }

    /// Put an instruction that is not a branch in the place of `at`, under the same identity.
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
        self.items[position] = Item {
            id: Some(at),
            bytes,
            flow: Flow::Plain,
        };
        true
    }

    /// Remove `at` unless something refers to it, it is part of a prefix group, or it is
    /// all that is left.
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
            if let Some(id) = item.id {
                offsets.insert(id, offset);
            }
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
        let tiny = self.clauses.is_empty()
            && self.locals == 0
            && !self.init_locals
            && self.max_stack <= 8
            && size <= 63;
        let mut body = if tiny {
            vec![(size as u8) << 2 | 2]
        } else {
            let flags =
                3 | u8::from(!self.clauses.is_empty()) << 3 | u8::from(self.init_locals) << 4;
            // The second byte holds the header length of three four-byte words.
            let mut header = vec![flags, 0x30];
            header.extend(self.max_stack.to_le_bytes());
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
/// inserted branch by the number that [`Self::insert_branch_before`] returned. Every edit
/// panics unless the editor and the model both accept it or both reject it, and returns
/// whether it was accepted.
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

    /// Insert `instructions` before instruction `at`.
    #[track_caller]
    pub fn insert_before(&mut self, at: usize, instructions: &[Instruction]) -> bool {
        let edited = self
            .editor
            .insert_before(self.labels[at], instructions.iter().cloned());
        let expected = self.model.insert(at, false, instructions);
        assert_eq!(edited.is_ok(), expected, "insert before {at}: {edited:?}");
        expected
    }

    /// Insert `instructions` after instruction `at`.
    #[track_caller]
    pub fn insert_after(&mut self, at: usize, instructions: &[Instruction]) -> bool {
        let edited = self
            .editor
            .insert_after(self.labels[at], instructions.iter().cloned());
        let expected = self.model.insert(at, true, instructions);
        assert_eq!(edited.is_ok(), expected, "insert after {at}: {edited:?}");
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
        let encoded = [opcode.byte_1, opcode.byte_2];
        let expected = self
            .model
            .insert_branch(at, &encoded[2 - opcode.len as usize..], target);
        assert_eq!(
            edited.is_ok(),
            expected.is_some(),
            "insert {} to {target} before {at}: {edited:?}",
            opcode.name
        );
        self.labels.extend(edited);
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

    /// Emit the edited body, which has to be the one the model predicts byte for byte and
    /// has to come out of the editor unchanged when it is parsed and emitted again.
    #[track_caller]
    pub fn emit(&self) -> Vec<u8> {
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
