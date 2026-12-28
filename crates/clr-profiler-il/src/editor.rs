// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Label-based relocation over the instruction decoder. Emission validates structure,
//! not CLR type safety or stack semantics; callers supply a sufficient max stack.
use crate::*;
use std::collections::HashMap;

/// Stable position in one editor. Labels remain attached to their original instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Label(usize);
#[derive(Clone)]
enum Target {
    None,
    Branch(Label),
    Switch(Vec<Label>),
}
#[derive(Clone)]
struct Node {
    label: Label,
    instruction: Instruction,
    target: Target,
}
struct Region {
    flags: CorExceptionFlag,
    try_start: Label,
    try_end: Label,
    handler_start: Label,
    handler_end: Label,
    filter: Option<Label>,
    token: u32,
}

/// Edits instructions while retaining branch, switch and exception boundaries.
///
/// Inserting before a label leaves existing branches/EH boundaries attached to the
/// original instruction. Thus an entry prelude is outside an original try region.
/// Prefix groups cannot be split. Removed labels must be unreferenced.
///
/// ```
/// use clr_profiler_il::{Instruction, Method, MethodEditor};
/// // Tiny header (one code byte), followed by ret.
/// let mut editor = MethodEditor::parse(&[0x06, 0x2a])?;
/// let entry = editor.labels().next().unwrap();
/// editor.insert_before(entry, [Instruction::nop()])?;
/// let body = editor.emit(editor.max_stack())?;
/// assert_eq!(Method::parse(&body)?.instructions.len(), 2);
/// # Ok::<(), clr_profiler_il::Error>(())
/// ```
pub struct MethodEditor {
    nodes: Vec<Node>,
    regions: Vec<Region>,
    end: Label,
    next: usize,
    locals: Token,
    init_locals: bool,
    original_max_stack: u16,
}
impl MethodEditor {
    /// Parse a complete method body and resolve branches, switches and EH boundaries to labels.
    ///
    /// Rejects malformed bodies, targets outside instruction boundaries and split prefix
    /// groups. It does not resolve metadata tokens or verify stack/type semantics.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let mut method = Method::parse(bytes)?;
        method.expand_small_sections_to_fat();
        let end = Label(method.instructions.len());
        let mut labels = HashMap::new();
        let mut offset = 0usize;
        for (i, instruction) in method.instructions.iter().enumerate() {
            validate_instruction(instruction)?;
            labels.insert(offset, Label(i));
            offset = offset
                .checked_add(instruction.len())
                .ok_or(Error::CodeSize)?;
        }
        labels.insert(offset, end);
        let label = |offset: usize| labels.get(&offset).copied().ok_or(Error::InvalidCil);
        let mut nodes = Vec::with_capacity(method.instructions.len());
        offset = 0;
        for (i, instruction) in method.instructions.into_iter().enumerate() {
            offset += instruction.len();
            let relative = |delta: i32| -> Result<Label, Error> {
                let target =
                    usize::try_from(offset as i64 + delta as i64).map_err(|_| Error::InvalidCil)?;
                let result = label(target)?;
                if result == end {
                    Err(Error::InvalidCil)
                } else {
                    Ok(result)
                }
            };
            let target = match &instruction.operand {
                Operand::ShortInlineBrTarget(x) => Target::Branch(relative(*x as i32)?),
                Operand::InlineBrTarget(x) => Target::Branch(relative(*x)?),
                Operand::InlineSwitch(_, targets) => Target::Switch(
                    targets
                        .iter()
                        .map(|&x| relative(x))
                        .collect::<Result<_, _>>()?,
                ),
                _ => Target::None,
            };
            nodes.push(Node {
                label: Label(i),
                instruction,
                target,
            });
        }
        let mut regions = Vec::new();
        for section in method.sections {
            let Section::FatSection(_, clauses) = section else {
                return Err(Error::InvalidSectionHeader);
            };
            for clause in clauses {
                let try_end = clause
                    .try_offset
                    .checked_add(clause.try_length)
                    .ok_or(Error::InvalidSectionHeader)?;
                let handler_end = clause
                    .handler_offset
                    .checked_add(clause.handler_length)
                    .ok_or(Error::InvalidSectionHeader)?;
                if clause.try_length == 0 || clause.handler_length == 0 {
                    return Err(Error::InvalidSectionHeader);
                }
                regions.push(Region {
                    flags: clause.flag,
                    try_start: label(clause.try_offset as usize)?,
                    try_end: label(try_end as usize)?,
                    handler_start: label(clause.handler_offset as usize)?,
                    handler_end: label(handler_end as usize)?,
                    filter: if clause
                        .flag
                        .contains(CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FILTER)
                    {
                        Some(label(clause.class_token_or_filter_offset as usize)?)
                    } else {
                        None
                    },
                    token: clause.class_token_or_filter_offset,
                });
            }
        }
        let result = Self {
            nodes,
            regions,
            end,
            next: end.0 + 1,
            locals: method.header.local_var_sig_tok(),
            init_locals: matches!(method.header, MethodHeader::Fat(_))
                && method.header.to_bytes()[0] & 0x10 != 0,
            original_max_stack: method.header.max_stack(),
        };
        result.validate_prefixes()?;
        Ok(result)
    }
    /// Iterate instruction labels in their current order, excluding the end-of-body sentinel.
    /// Labels must only be used with the editor that produced them.
    pub fn labels(&self) -> impl Iterator<Item = Label> + '_ {
        self.nodes.iter().map(|n| n.label)
    }
    /// Look up the instruction at a label from this editor, or `None` if it has been removed.
    /// Branch operands retain their stored displacements; [`Self::emit`] performs relocation.
    pub fn instruction(&self, label: Label) -> Option<&Instruction> {
        self.nodes
            .iter()
            .find(|n| n.label == label)
            .map(|n| &n.instruction)
    }
    /// Return the original header's stack bound, which is not recalculated after edits.
    pub fn max_stack(&self) -> u16 {
        self.original_max_stack
    }
    /// Return the module-scoped StandAloneSig token, or [`Token::NIL`] if no local signature is set.
    pub fn local_signature(&self) -> Token {
        self.locals
    }
    /// Set an emitted StandAloneSig token. Semantic validity is the emitter's responsibility.
    pub fn set_local_signature(&mut self, token: Token, initialize: bool) {
        self.locals = token;
        self.init_locals = initialize;
    }
    fn position(&self, at: Label) -> Result<usize, Error> {
        self.nodes
            .iter()
            .position(|n| n.label == at)
            .ok_or(Error::InvalidCil)
    }
    fn editable(&self, index: usize) -> Result<(), Error> {
        if index > 0 && self.nodes[index - 1].instruction.opcode.opcode_kind == OpcodeKind::Prefix {
            Err(Error::InvalidCil)
        } else {
            Ok(())
        }
    }
    /// Insert nonbranch instructions. Use insert_branch_before for a labeled branch.
    pub fn insert_before(
        &mut self,
        at: Label,
        instructions: impl IntoIterator<Item = Instruction>,
    ) -> Result<(), Error> {
        let index = self.position(at)?;
        self.editable(index)?;
        self.insert_at(index, instructions)
    }
    /// Insert nonbranch instructions immediately after an instruction, including the last.
    ///
    /// Existing labels and incoming branches remain attached to their original
    /// instructions. Exception boundaries retain the same labels; an inserted block
    /// before an end boundary belongs to the preceding region. Insertion after a
    /// prefix is rejected. Stack and control-flow validity remain the caller's concern.
    pub fn insert_after(
        &mut self,
        at: Label,
        instructions: impl IntoIterator<Item = Instruction>,
    ) -> Result<(), Error> {
        let index = self.position(at)? + 1;
        self.editable(index)?;
        self.insert_at(index, instructions)
    }
    fn insert_at(
        &mut self,
        index: usize,
        instructions: impl IntoIterator<Item = Instruction>,
    ) -> Result<(), Error> {
        let mut inserted = Vec::new();
        for instruction in instructions {
            validate_instruction(&instruction)?;
            if matches!(
                instruction.operand,
                Operand::InlineBrTarget(_)
                    | Operand::ShortInlineBrTarget(_)
                    | Operand::InlineSwitch(..)
            ) || instruction.opcode.opcode_kind == OpcodeKind::Prefix
            {
                return Err(Error::InvalidCil);
            }
            let label = Label(self.next + inserted.len());
            inserted.push(Node {
                label,
                instruction,
                target: Target::None,
            });
        }
        self.next += inserted.len();
        self.nodes.splice(index..index, inserted);
        Ok(())
    }
    /// Insert a branch to `target` immediately before `at`, returning the new label.
    ///
    /// Both labels must belong to this editor. Rejects nonbranch opcodes and positions
    /// that split prefix groups. Emission widens short branches when necessary.
    pub fn insert_branch_before(
        &mut self,
        at: Label,
        opcode: Opcode,
        target: Label,
    ) -> Result<Label, Error> {
        let index = self.position(at)?;
        self.editable(index)?;
        self.editable(self.position(target)?)?;
        let operand = match opcode.operand_params {
            OperandParams::ShortInlineBrTarget => Operand::ShortInlineBrTarget(0),
            OperandParams::InlineBrTarget => Operand::InlineBrTarget(0),
            _ => return Err(Error::InvalidCil),
        };
        let instruction = Instruction { opcode, operand };
        validate_instruction(&instruction)?;
        let label = Label(self.next);
        self.next += 1;
        self.nodes.insert(
            index,
            Node {
                label,
                instruction,
                target: Target::Branch(target),
            },
        );
        Ok(label)
    }
    /// Replace a nonprefix instruction, keeping its incoming label. Relative branches are rejected.
    pub fn replace(&mut self, at: Label, instruction: Instruction) -> Result<(), Error> {
        let index = self.position(at)?;
        self.editable(index)?;
        validate_instruction(&instruction)?;
        if self.nodes[index].instruction.opcode.opcode_kind == OpcodeKind::Prefix
            || instruction.opcode.opcode_kind == OpcodeKind::Prefix
            || matches!(
                instruction.operand,
                Operand::InlineBrTarget(_)
                    | Operand::ShortInlineBrTarget(_)
                    | Operand::InlineSwitch(..)
            )
        {
            return Err(Error::InvalidCil);
        }
        self.nodes[index].instruction = instruction;
        self.nodes[index].target = Target::None;
        Ok(())
    }
    /// Remove an instruction whose label is not referenced by branches, switches or EH boundaries.
    ///
    /// Rejects a missing label, the final remaining instruction, or removal that would
    /// split a prefix group. Use a label obtained from this editor.
    pub fn remove(&mut self, at: Label) -> Result<(), Error> {
        let index = self.position(at)?;
        self.editable(index)?;
        if self.nodes.len() == 1
            || self.nodes[index].instruction.opcode.opcode_kind == OpcodeKind::Prefix
            || self.referenced(at)
        {
            return Err(Error::InvalidCil);
        }
        self.nodes.remove(index);
        Ok(())
    }
    fn referenced(&self, at: Label) -> bool {
        self.nodes.iter().any(|n| match &n.target {
            Target::Branch(t) => *t == at,
            Target::Switch(t) => t.contains(&at),
            Target::None => false,
        }) || self.regions.iter().any(|r| {
            [r.try_start, r.try_end, r.handler_start, r.handler_end].contains(&at)
                || r.filter == Some(at)
        })
    }
    fn validate_prefixes(&self) -> Result<(), Error> {
        for (i, node) in self.nodes.iter().enumerate() {
            if i > 0
                && self.nodes[i - 1].instruction.opcode.opcode_kind == OpcodeKind::Prefix
                && self.referenced(node.label)
            {
                return Err(Error::InvalidCil);
            }
        }
        if self
            .nodes
            .last()
            .is_some_and(|n| n.instruction.opcode.opcode_kind == OpcodeKind::Prefix)
        {
            return Err(Error::InvalidCil);
        }
        Ok(())
    }
    /// Relocate and emit. max_stack must cover all execution paths; this is not a verifier.
    pub fn emit(&self, max_stack: u16) -> Result<Vec<u8>, Error> {
        let mut nodes = self.nodes.clone();
        let (offsets, size) = loop {
            let mut offsets = HashMap::with_capacity(nodes.len() + 1);
            let mut size = 0usize;
            for node in &nodes {
                offsets.insert(node.label, size);
                size = size
                    .checked_add(node.instruction.len())
                    .ok_or(Error::CodeSize)?;
            }
            offsets.insert(self.end, size);
            if size > u32::MAX as usize {
                return Err(Error::CodeSize);
            }
            let mut expanded = false;
            for node in &mut nodes {
                if let (Target::Branch(target), Operand::ShortInlineBrTarget(_)) =
                    (&node.target, &node.instruction.operand)
                {
                    let delta = offsets[target] as i64
                        - (offsets[&node.label] + node.instruction.len()) as i64;
                    if i8::try_from(delta).is_err() {
                        node.instruction.opcode = if node.instruction.opcode == Opcode::LEAVE_S {
                            Opcode::LEAVE
                        } else {
                            Opcode::short_to_long_form(node.instruction.opcode)
                        };
                        node.instruction.operand = Operand::InlineBrTarget(0);
                        expanded = true;
                    }
                }
            }
            if !expanded {
                break (offsets, size);
            }
        };
        let header = if self.regions.is_empty()
            && self.locals == Token::NIL
            && !self.init_locals
            && max_stack <= 8
            && size <= 63
        {
            MethodHeader::tiny(size as u8)
        } else {
            MethodHeader::fat(
                !self.regions.is_empty(),
                self.init_locals,
                max_stack,
                size as u32,
                self.locals,
            )
        };
        let mut result = header.to_bytes();
        for node in &mut nodes {
            let base = offsets[&node.label] + node.instruction.len();
            let delta = |label: &Label| {
                i32::try_from(offsets[label] as i64 - base as i64).map_err(|_| Error::CodeSize)
            };
            match &node.target {
                Target::Branch(target) => {
                    let d = delta(target)?;
                    node.instruction.operand =
                        if matches!(node.instruction.operand, Operand::ShortInlineBrTarget(_)) {
                            Operand::ShortInlineBrTarget(
                                i8::try_from(d).map_err(|_| Error::CodeSize)?,
                            )
                        } else {
                            Operand::InlineBrTarget(d)
                        };
                }
                Target::Switch(targets) => {
                    node.instruction.operand = Operand::InlineSwitch(
                        u32::try_from(targets.len()).map_err(|_| Error::CodeSize)?,
                        targets.iter().map(delta).collect::<Result<_, _>>()?,
                    )
                }
                Target::None => (),
            }
            result.extend(node.instruction.to_bytes());
        }
        if !self.regions.is_empty() {
            while result.len() % 4 != 0 {
                result.push(0);
            }
            let data_size = 4usize
                .checked_add(self.regions.len().checked_mul(24).ok_or(Error::CodeSize)?)
                .ok_or(Error::CodeSize)?;
            if data_size > 0xffffff {
                return Err(Error::CodeSize);
            }
            result.extend(
                FatSectionHeader {
                    is_eh_table: true,
                    more_sects: false,
                    data_size: data_size as u32,
                }
                .to_bytes(),
            );
            for r in &self.regions {
                result.extend(
                    FatSectionClause {
                        flag: r.flags,
                        try_offset: offsets[&r.try_start] as u32,
                        try_length: u32::try_from(
                            offsets[&r.try_end]
                                .checked_sub(offsets[&r.try_start])
                                .ok_or(Error::InvalidSectionHeader)?,
                        )
                        .map_err(|_| Error::CodeSize)?,
                        handler_offset: offsets[&r.handler_start] as u32,
                        handler_length: u32::try_from(
                            offsets[&r.handler_end]
                                .checked_sub(offsets[&r.handler_start])
                                .ok_or(Error::InvalidSectionHeader)?,
                        )
                        .map_err(|_| Error::CodeSize)?,
                        class_token_or_filter_offset: r
                            .filter
                            .map(|label| offsets[&label] as u32)
                            .unwrap_or(r.token),
                    }
                    .to_bytes(),
                );
            }
        }
        Ok(result)
    }
}
fn validate_instruction(instruction: &Instruction) -> Result<(), Error> {
    if instruction.opcode.opcode_kind == OpcodeKind::Internal {
        return Err(Error::InvalidCilOpcode);
    }
    let bytes = instruction.to_bytes();
    let decoded = Instruction::parse(&bytes)?;
    if decoded.len() != bytes.len() || decoded.opcode != instruction.opcode {
        return Err(Error::InvalidCil);
    }
    Ok(())
}
