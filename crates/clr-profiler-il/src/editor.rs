// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Label-based relocation over the instruction decoder. Emission validates structure,
//! not CLR type safety or stack semantics. The stack bound in the header grows with what
//! each edit can add to the depth of the evaluation stack.
use crate::*;
use std::collections::HashMap;

/// Stable position in one editor. Labels remain attached to their original instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Label(usize);

/// Where the branches and switch cases that go to an instruction go once code has been
/// inserted in front of it.
///
/// Later versions may add choices, so match with a wildcard arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Incoming {
    /// They keep going to the instruction, past the inserted code, which then runs only
    /// when control falls into it from the instruction before.
    Keep,
    /// They go to the first inserted instruction, so the inserted code runs on every
    /// path to the instruction.
    Redirect,
}

/// Which exception regions the code inserted between two instructions belongs to, when
/// a protected block, a filter or a handler starts or ends between the two.
///
/// Anywhere else the two instructions are in the same regions and the choice makes no
/// difference.
///
/// Later versions may add choices, so match with a wildcard arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RegionMembership {
    /// The regions of the instruction before the inserted code: a region that ended
    /// there grows to hold the inserted code, and a region that started there starts
    /// after it.
    Preceding,
    /// The regions of the instruction after the inserted code: a region that started
    /// there starts with the inserted code, and a region that ended there ends before
    /// it. After the last instruction of the body that is no region.
    Following,
}

/// What an insertion does with the branches that go to the place where code is inserted
/// and with the exception regions that start or end there.
///
/// The two choices are independent. [`Self::DETACHED`] and [`Self::ATTACHED`] name the
/// two combinations that most edits want.
///
/// The editor moves references as the policy says and does not check that control may
/// flow the way the result has it; see
/// [exception regions](MethodEditor#exception-regions).
///
/// ```
/// use clr_profiler_il::{Incoming, InsertPolicy, Instruction, MethodEditor, RegionMembership};
///
/// // br.s to the ret; nop; ret
/// let mut editor = MethodEditor::parse(&[0x12, 0x2b, 0x01, 0x00, 0x2a])?;
/// let ret = editor.labels().last().unwrap();
/// // Code that runs however the ret is reached, by the branch as well.
/// editor.insert_before_with(ret, InsertPolicy::ATTACHED, [Instruction::nop()])?;
/// // br.s over one instruction to the inserted nop; nop; nop; ret
/// assert_eq!(editor.emit()?, [0x16, 0x2b, 0x01, 0x00, 0x00, 0x2a]);
/// // The same choice spelled out.
/// let policy = InsertPolicy {
///     incoming: Incoming::Redirect,
///     regions: RegionMembership::Following,
/// };
/// assert_eq!(policy, InsertPolicy::ATTACHED);
/// # Ok::<(), clr_profiler_il::Error>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InsertPolicy {
    /// Where branches and switch cases to the instruction after the inserted code go.
    pub incoming: Incoming,
    /// Which exception regions the inserted code belongs to.
    pub regions: RegionMembership,
}
impl InsertPolicy {
    /// The inserted code follows the instruction before it: branches keep going to the
    /// instruction after it, and it belongs to the regions of the instruction before it.
    ///
    /// This is what [`MethodEditor::insert_before`] and [`MethodEditor::insert_after`]
    /// do. It suits code that runs once on the way in, such as an entry probe in front
    /// of a first instruction that a loop branches back to or that starts a protected
    /// block.
    pub const DETACHED: Self = Self {
        incoming: Incoming::Keep,
        regions: RegionMembership::Preceding,
    };
    /// The inserted code takes the place of the instruction after it: branches to that
    /// instruction go to the inserted code, and it belongs to the regions of that
    /// instruction.
    ///
    /// It suits code that has to run whenever the instruction does, such as a probe in
    /// front of a `ret` that branches go to, or at the start of a handler.
    pub const ATTACHED: Self = Self {
        incoming: Incoming::Redirect,
        regions: RegionMembership::Following,
    };
}
#[derive(Debug, Clone)]
enum Target {
    None,
    Branch(Label),
    Switch(Vec<Label>),
}
/// How an instruction is accounted for in the stack bound.
#[derive(Debug, Clone, Copy)]
enum Origin {
    /// Part of the body that the bound was last stated for, by the parsed header or by
    /// [`MethodEditor::set_max_stack`].
    Stated,
    /// Added by an edit, which raised the bound by what the instruction pushes.
    Added,
    /// Added as part of a probe, in which it takes this many values from the stack.
    Probe(u16),
}
#[derive(Debug, Clone)]
struct Node {
    label: Label,
    instruction: Instruction,
    target: Target,
    origin: Origin,
}
#[derive(Debug, Clone)]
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
/// original instruction, unless the insertion is given an [`InsertPolicy`] that moves
/// them. Thus an entry prelude is outside an original try region. Prefix groups cannot
/// be split. A removed instruction must be unreferenced, unless
/// [`Self::remove_with`] hands its references to the instruction after it.
///
/// # Branches and switches
/// A branch and a `switch` go to labels. [`Self::branch_target`],
/// [`Self::switch_targets`] and [`Self::incoming`] say where control goes, and
/// [`Self::set_branch_target`], [`Self::set_branch_opcode`],
/// [`Self::set_switch_target`], [`Self::set_switch_targets`], [`Self::retarget`] and
/// [`Self::replace_with_branch`] change it. A target is an instruction of the editor
/// that no prefix qualifies, never the end of the code. A branch can be given the short
/// or the long form of its opcode: a short branch is widened when it is emitted with
/// its target out of reach of one byte, and a long branch stays long.
///
/// These edits change where control goes, which the editor does not check: a branch may
/// not go into or out of a protected block, a filter or a handler, and the stack bound
/// is the caller's to state when code can be reached with more on the stack than before.
///
/// # Exception regions
/// What [`Self::insert_before`] and [`Self::insert_after`] put between two instructions
/// joins the exception regions of the first of them. Code inserted before the first
/// instruction of a handler or a filter, or before the instruction that follows a
/// protected block or a handler, is therefore the last code of the region before it,
/// where nothing reaches it. The runtime rejects the method unless such code ends with a
/// transfer of control, such as a `leave`: the JIT does not let any block, reached or
/// not, fall from one region into another.
///
/// [`Self::insert_before_with`] and the other methods that take an [`InsertPolicy`] can
/// put the code into the regions of the second instruction instead and send the
/// branches that went to that instruction to the inserted code. With
/// [`InsertPolicy::ATTACHED`], code that falls through and leaves the stack as it found
/// it is valid before every instruction that it can be inserted before, apart from the
/// `ret` that has to follow a `tail.` call.
///
/// The editor moves what a policy says and does not check that control may flow the way
/// the result has it. Nothing that falls through is valid after the last instruction
/// of a body, under any policy.
///
/// Exception clauses are always emitted in a fat section, whichever kind was parsed.
///
/// # Stack bound
/// The header of a method states how many values its evaluation stack can hold, and the
/// runtime rejects a method that pushes more. The editor does not know the depth at any
/// instruction, because that takes the signature of every call, so it keeps a bound that
/// grows with each edit instead:
///
/// - a [`Probe`] leaves the stack as it found it, so all the probes of a method together
///   add the depth of the deepest one;
/// - an inserted instruction adds what it pushes, with a call counted as pushing a result;
/// - removing or replacing an instruction adds what that instruction took from the stack,
///   because those values now stay. For a call that is unknown, and the whole bound that
///   the body had is added.
///
/// The sum is never too small while every path through the edited body is a path of the
/// body before, with instructions added or left out. It is usually larger than the body
/// needs, which costs nothing at run time. An edit that would take it past what the
/// header can state fails with [`ErrorKind::StackDepth`].
///
/// An edit that changes where control goes is outside this rule: an inserted branch, or a
/// removed or replaced branch, `ret` or `throw`, can let code be reached with more values
/// on the stack than any path had before. State the bound with [`Self::set_max_stack`]
/// after such an edit when the stack is not empty there.
///
/// ```
/// use clr_profiler_il::{Instruction, Method, MethodEditor};
/// // Tiny header (one code byte), followed by ret.
/// let mut editor = MethodEditor::parse(&[0x06, 0x2a])?;
/// let entry = editor.labels().next().unwrap();
/// editor.insert_before(entry, [Instruction::nop()])?;
/// let body = editor.emit()?;
/// assert_eq!(Method::parse(&body)?.instructions.len(), 2);
/// # Ok::<(), clr_profiler_il::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct MethodEditor {
    nodes: Vec<Node>,
    regions: Vec<Region>,
    end: Label,
    next: usize,
    locals: Token,
    init_locals: bool,
    /// The bound that was last stated, by the parsed header or by `set_max_stack`.
    max_stack: u16,
    /// What plain edits have added to the bound since it was stated.
    added: u16,
    /// The deepest probe inserted since the bound was stated.
    probe: u16,
}
impl MethodEditor {
    /// Parse a complete method body and resolve branches, switches and EH boundaries to labels.
    ///
    /// Rejects malformed bodies, internal and reserved opcodes, targets outside instruction
    /// boundaries and split prefix groups. It does not resolve metadata tokens or verify
    /// stack/type semantics.
    ///
    /// # Errors
    /// Every failure but a malformed method header says where it is; see
    /// [`Error::offset`]. An exception clause that is malformed or off an instruction
    /// boundary is [`ErrorKind::InvalidSectionHeader`] at the clause, and a prefix
    /// separated from its instruction is [`ErrorKind::InvalidCil`] at the prefix.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let mut method = Method::parse(bytes)?;
        // Clauses are reported where they are in `bytes`, so find them before the small
        // ones are rewritten as fat ones.
        let clause_offsets = method.clause_offsets();
        method.expand_small_sections_to_fat();
        let end = Label(method.instructions.len());
        // Positions in errors count from the start of `bytes`, so add the header length.
        let code_start = method.header.instructions().start;
        let mut labels = HashMap::new();
        // Where each instruction starts in `bytes`, in instruction order.
        let mut positions = Vec::with_capacity(method.instructions.len());
        let mut offset = 0usize;
        for (i, instruction) in method.instructions.iter().enumerate() {
            validate_instruction(instruction).map_err(|error| error.at(code_start + offset))?;
            labels.insert(offset, Label(i));
            positions.push(code_start + offset);
            offset = offset
                .checked_add(instruction.len())
                .ok_or(ErrorKind::CodeSize)?;
        }
        labels.insert(offset, end);
        let mut nodes = Vec::with_capacity(method.instructions.len());
        offset = 0;
        for (i, instruction) in method.instructions.into_iter().enumerate() {
            // A branch whose target is not an instruction is reported at the branch.
            let invalid_target = ErrorKind::InvalidCil.at(code_start + offset);
            offset += instruction.len();
            let relative = |delta: i32| -> Result<Label, Error> {
                let target =
                    usize::try_from(offset as i64 + delta as i64).map_err(|_| invalid_target)?;
                match labels.get(&target) {
                    Some(&result) if result != end => Ok(result),
                    _ => Err(invalid_target),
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
                origin: Origin::Stated,
            });
        }
        let mut regions = Vec::new();
        let mut clause_offsets = clause_offsets.into_iter();
        for section in method.sections {
            let Section::FatSection(_, clauses) = section else {
                return Err(ErrorKind::InvalidSectionHeader.into());
            };
            for clause in clauses {
                // Every failure of a clause is reported at the first byte of that clause.
                let invalid = match clause_offsets.next() {
                    Some(offset) => ErrorKind::InvalidSectionHeader.at(offset),
                    None => ErrorKind::InvalidSectionHeader.into(),
                };
                // An exception region must start and end on an instruction boundary.
                let boundary = |offset: usize| labels.get(&offset).copied().ok_or(invalid);
                let try_end = clause
                    .try_offset
                    .checked_add(clause.try_length)
                    .ok_or(invalid)?;
                let handler_end = clause
                    .handler_offset
                    .checked_add(clause.handler_length)
                    .ok_or(invalid)?;
                if clause.try_length == 0 || clause.handler_length == 0 {
                    return Err(invalid);
                }
                regions.push(Region {
                    flags: clause.flag,
                    try_start: boundary(clause.try_offset as usize)?,
                    try_end: boundary(try_end as usize)?,
                    handler_start: boundary(clause.handler_offset as usize)?,
                    handler_end: boundary(handler_end as usize)?,
                    filter: if clause
                        .flag
                        .contains(CorExceptionFlag::COR_ILEXCEPTION_CLAUSE_FILTER)
                    {
                        // A block may end where the code ends, and a filter has to
                        // start on an instruction.
                        match boundary(clause.class_token_or_filter_offset as usize)? {
                            filter if filter == end => return Err(invalid),
                            filter => Some(filter),
                        }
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
            max_stack: method.header.max_stack(),
            added: 0,
            probe: 0,
        };
        result.validate_prefixes(&positions)?;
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
    /// Return the instruction that the branch at a label goes to, or `None` when the
    /// label is not that of a branch in this editor. A `switch` is not a branch here;
    /// see [`Self::switch_targets`].
    pub fn branch_target(&self, label: Label) -> Option<Label> {
        match self.nodes.iter().find(|n| n.label == label)?.target {
            Target::Branch(target) => Some(target),
            Target::None | Target::Switch(_) => None,
        }
    }
    /// Return the instructions that the cases of the `switch` at a label go to, in the
    /// order of the cases, or `None` when the label is not that of a `switch` in this
    /// editor.
    pub fn switch_targets(&self, label: Label) -> Option<&[Label]> {
        match &self.nodes.iter().find(|n| n.label == label)?.target {
            Target::Switch(targets) => Some(targets),
            Target::None | Target::Branch(_) => None,
        }
    }
    /// Return the labels of the branches and switches that go to an instruction, in the
    /// order of the body.
    ///
    /// A `switch` is listed once however many of its cases go there. Exception regions
    /// that start or end at the instruction are not listed.
    pub fn incoming(&self, target: Label) -> Vec<Label> {
        let goes = |node: &&Node| match &node.target {
            Target::None => false,
            Target::Branch(to) => *to == target,
            Target::Switch(cases) => cases.contains(&target),
        };
        self.nodes.iter().filter(goes).map(|n| n.label).collect()
    }
    /// Return the stack bound that [`Self::emit`] writes to the header.
    ///
    /// It starts as the parsed header's bound, which is eight for a tiny header, and
    /// grows with each edit as the [type documentation](Self#stack-bound) describes.
    pub fn max_stack(&self) -> u16 {
        // No edit is accepted that takes the sum past `u16::MAX`.
        self.max_stack + self.added + self.probe
    }
    /// State the stack bound of the body as it is now.
    ///
    /// The bound has to cover every execution path; the editor does not check it. Edits
    /// made afterwards add to it. Use this when the bound that the editor keeps is not
    /// the one wanted: to state an exact bound that is known from the signatures, or
    /// after an edit that changed where control goes. A bound above eight makes the
    /// emitted header fat.
    ///
    /// # Examples
    /// ```
    /// use clr_profiler_il::{Instruction, MethodEditor};
    ///
    /// // A tiny method body, whose header allows eight stack slots: ldc.i4.1; ret
    /// let mut editor = MethodEditor::parse(&[10, 0x17, 0x2a])?;
    /// let first = editor.labels().next().unwrap();
    /// // Each inserted `dup` may push a value, as far as the editor knows.
    /// editor.insert_after(first, [Instruction::dup(), Instruction::pop()])?;
    /// assert_eq!(editor.max_stack(), 10);
    /// // The body never has more than two values on the stack.
    /// editor.set_max_stack(2);
    /// assert_eq!(editor.max_stack(), 2);
    /// editor.insert_after(first, [Instruction::ldnull(), Instruction::pop()])?;
    /// assert_eq!(editor.max_stack(), 3);
    /// # Ok::<(), clr_profiler_il::Error>(())
    /// ```
    pub fn set_max_stack(&mut self, max_stack: u16) {
        self.max_stack = max_stack;
        self.added = 0;
        self.probe = 0;
        for node in &mut self.nodes {
            node.origin = Origin::Stated;
        }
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
            .ok_or(Error::from(ErrorKind::UnknownLabel))
    }
    fn editable(&self, index: usize) -> Result<(), Error> {
        if index > 0 && self.nodes[index - 1].instruction.opcode.opcode_kind == OpcodeKind::Prefix {
            Err(ErrorKind::SplitPrefix.into())
        } else {
            Ok(())
        }
    }
    /// Insert nonbranch instructions, and return their labels in order. Use
    /// insert_branch_before for a labeled branch.
    ///
    /// The returned labels name the inserted instructions as the labels of the parsed
    /// body name theirs: a branch can go to them, and they can be inserted at, replaced
    /// and removed.
    ///
    /// The stack bound grows by what the instructions push; a [`Probe`] is accounted for
    /// exactly instead. See the [type documentation](Self#stack-bound).
    ///
    /// The instructions join the exception regions of the instruction before `at`, which
    /// matters when `at` starts a handler or a filter or follows a region; see
    /// [exception regions](Self#exception-regions).
    ///
    /// # Errors
    /// A rejected insertion changes nothing.
    /// - [`ErrorKind::UnknownLabel`]: `at` is not the label of an instruction of this
    ///   editor.
    /// - [`ErrorKind::SplitPrefix`]: `at` follows a prefix.
    /// - [`ErrorKind::InvalidCil`]: an instruction is a branch, a switch or a prefix, or
    ///   its operand is not the one its opcode takes.
    /// - [`ErrorKind::InvalidCilOpcode`]: an instruction has an internal or reserved
    ///   opcode.
    /// - [`ErrorKind::StackDepth`]: the stack bound would pass what a header can state.
    pub fn insert_before(
        &mut self,
        at: Label,
        instructions: impl IntoIterator<Item = Instruction>,
    ) -> Result<Vec<Label>, Error> {
        self.insert_before_with(at, InsertPolicy::DETACHED, instructions)
    }
    /// Insert nonbranch instructions before an instruction as [`Self::insert_before`]
    /// does, with a choice of what happens to the branches that go to `at` and to the
    /// exception regions that start or end there.
    ///
    /// With [`InsertPolicy::ATTACHED`] the instructions run on every path to `at`, in
    /// the exception regions that `at` is in. Nothing is moved when no instructions are
    /// given.
    ///
    /// # Errors
    /// Those of [`Self::insert_before`]. A rejected insertion changes nothing.
    pub fn insert_before_with(
        &mut self,
        at: Label,
        policy: InsertPolicy,
        instructions: impl IntoIterator<Item = Instruction>,
    ) -> Result<Vec<Label>, Error> {
        let index = self.position(at)?;
        self.editable(index)?;
        self.insert_at(index, policy, instructions)
    }
    /// Insert nonbranch instructions immediately after an instruction, including the last,
    /// and return their labels in order.
    ///
    /// Existing labels and incoming branches remain attached to their original
    /// instructions. Exception boundaries retain the same labels; an inserted block
    /// before an end boundary belongs to the preceding region. Insertion after a
    /// prefix is rejected. The stack bound grows by what the instructions push; control
    /// flow validity remains the caller's concern, in particular after the last
    /// instruction of a region or of the method, where the inserted instructions must
    /// not fall through; see [exception regions](Self#exception-regions).
    ///
    /// # Errors
    /// Those of [`Self::insert_before`], where [`ErrorKind::SplitPrefix`] means that `at`
    /// is a prefix.
    pub fn insert_after(
        &mut self,
        at: Label,
        instructions: impl IntoIterator<Item = Instruction>,
    ) -> Result<Vec<Label>, Error> {
        self.insert_after_with(at, InsertPolicy::DETACHED, instructions)
    }
    /// Insert nonbranch instructions after an instruction as [`Self::insert_after`]
    /// does, with a choice of what happens to the branches that go to the instruction
    /// after `at` and to the exception regions that start or end between the two.
    ///
    /// Inserting after an instruction is inserting before the next one, so the policy
    /// means what it means for [`Self::insert_before_with`] at the next instruction.
    /// After the last instruction of the body there are no branches to move, and
    /// [`RegionMembership::Following`] leaves the inserted code outside the regions
    /// that ran to the end of the body.
    ///
    /// # Errors
    /// Those of [`Self::insert_after`]. A rejected insertion changes nothing.
    pub fn insert_after_with(
        &mut self,
        at: Label,
        policy: InsertPolicy,
        instructions: impl IntoIterator<Item = Instruction>,
    ) -> Result<Vec<Label>, Error> {
        let index = self.position(at)? + 1;
        self.editable(index)?;
        self.insert_at(index, policy, instructions)
    }
    fn insert_at(
        &mut self,
        index: usize,
        policy: InsertPolicy,
        instructions: impl IntoIterator<Item = Instruction>,
    ) -> Result<Vec<Label>, Error> {
        let mut inserted = Vec::new();
        let mut pushes = 0usize;
        for instruction in instructions {
            validate_instruction(&instruction)?;
            if matches!(
                instruction.operand,
                Operand::InlineBrTarget(_)
                    | Operand::ShortInlineBrTarget(_)
                    | Operand::InlineSwitch(..)
            ) || instruction.opcode.opcode_kind == OpcodeKind::Prefix
            {
                return Err(ErrorKind::InvalidCil.into());
            }
            pushes = pushes.saturating_add(instruction.stack_size());
            let label = Label(self.next + inserted.len());
            inserted.push(Node {
                label,
                instruction,
                target: Target::None,
                origin: Origin::Added,
            });
        }
        self.added = self.raised(pushes, 0)?;
        let labels: Vec<Label> = inserted.iter().map(|node| node.label).collect();
        self.next += inserted.len();
        self.attach(index, labels.first().copied(), policy);
        self.nodes.splice(index..index, inserted);
        Ok(labels)
    }
    /// Move what refers to the position `index` to `first`, the first of the
    /// instructions that are about to be inserted there, as far as `policy` says.
    ///
    /// The position is that of an instruction, or of the end of the body when `index`
    /// is past the last one, which only the ends of exception regions refer to.
    fn attach(&mut self, index: usize, first: Option<Label>, policy: InsertPolicy) {
        let Some(first) = first else {
            return;
        };
        let at = self.nodes.get(index).map_or(self.end, |node| node.label);
        let moved = |label: &mut Label| {
            if *label == at {
                *label = first;
            }
        };
        match policy.incoming {
            Incoming::Keep => {}
            Incoming::Redirect => {
                for node in &mut self.nodes {
                    match &mut node.target {
                        Target::None => {}
                        Target::Branch(target) => moved(target),
                        Target::Switch(targets) => targets.iter_mut().for_each(moved),
                    }
                }
            }
        }
        match policy.regions {
            RegionMembership::Preceding => {}
            // A filter runs from its start to the start of its handler, so moving the
            // handler start ends the filter in front of the inserted code as well.
            RegionMembership::Following => {
                for region in &mut self.regions {
                    [
                        &mut region.try_start,
                        &mut region.try_end,
                        &mut region.handler_start,
                        &mut region.handler_end,
                    ]
                    .into_iter()
                    .chain(&mut region.filter)
                    .for_each(moved);
                }
            }
        }
    }
    /// Insert a probe before an instruction, as [`Self::insert_before`] inserts its
    /// instructions, and return the labels of the probe's instructions in order.
    ///
    /// The stack bound becomes large enough for the probe wherever it runs: the probes of
    /// a method together add the depth of the deepest one. See the
    /// [type documentation](Self#stack-bound).
    ///
    /// # Errors
    /// [`ErrorKind::UnknownLabel`] for a label that is not in this editor,
    /// [`ErrorKind::SplitPrefix`] for one that follows a prefix, and
    /// [`ErrorKind::StackDepth`] when the bound would pass what a header can state.
    pub fn insert_probe_before(&mut self, at: Label, probe: &Probe) -> Result<Vec<Label>, Error> {
        self.insert_probe_before_with(at, InsertPolicy::DETACHED, probe)
    }
    /// Insert a probe before an instruction as [`Self::insert_probe_before`] does, with
    /// the choices of [`Self::insert_before_with`].
    ///
    /// A probe leaves the stack as it found it, so with [`InsertPolicy::ATTACHED`] it
    /// can go in front of any instruction that does not follow a prefix: it runs
    /// whenever the instruction does, in the exception regions of the instruction.
    ///
    /// # Examples
    /// ```
    /// use clr_profiler_il::{InsertPolicy, Instruction, MethodEditor, Probe};
    ///
    /// // br.s to the ret; nop; ret
    /// let mut editor = MethodEditor::parse(&[0x12, 0x2b, 0x01, 0x00, 0x2a])?;
    /// let ret = editor.labels().last().unwrap();
    /// let probe = Probe::builder()
    ///     .instructions([Instruction::ldnull(), Instruction::pop()])?
    ///     .build()?;
    /// let inserted = editor.insert_probe_before_with(ret, InsertPolicy::ATTACHED, &probe)?;
    /// assert_eq!(editor.instruction(inserted[0]), Some(&Instruction::ldnull()));
    /// // The branch goes to the probe now: br.s; nop; ldnull; pop; ret. The code follows
    /// // a fat header of twelve bytes, because the stack bound is nine.
    /// assert_eq!(editor.emit()?[12..], [0x2b, 0x01, 0x00, 0x14, 0x26, 0x2a]);
    /// # Ok::<(), clr_profiler_il::Error>(())
    /// ```
    ///
    /// # Errors
    /// Those of [`Self::insert_probe_before`].
    pub fn insert_probe_before_with(
        &mut self,
        at: Label,
        policy: InsertPolicy,
        probe: &Probe,
    ) -> Result<Vec<Label>, Error> {
        let index = self.position(at)?;
        self.editable(index)?;
        self.insert_probe_at(index, policy, probe)
    }
    /// Insert a probe after an instruction, as [`Self::insert_after`] inserts its
    /// instructions.
    ///
    /// The stack bound and the errors are those of [`Self::insert_probe_before`].
    pub fn insert_probe_after(&mut self, at: Label, probe: &Probe) -> Result<Vec<Label>, Error> {
        self.insert_probe_after_with(at, InsertPolicy::DETACHED, probe)
    }
    /// Insert a probe after an instruction as [`Self::insert_probe_after`] does, with
    /// the choices of [`Self::insert_after_with`].
    ///
    /// # Errors
    /// Those of [`Self::insert_probe_before`].
    pub fn insert_probe_after_with(
        &mut self,
        at: Label,
        policy: InsertPolicy,
        probe: &Probe,
    ) -> Result<Vec<Label>, Error> {
        let index = self.position(at)? + 1;
        self.editable(index)?;
        self.insert_probe_at(index, policy, probe)
    }
    fn insert_probe_at(
        &mut self,
        index: usize,
        policy: InsertPolicy,
        probe: &Probe,
    ) -> Result<Vec<Label>, Error> {
        self.raised(0, probe.max_stack())?;
        self.probe = self.probe.max(probe.max_stack());
        let first = self.next;
        if !probe.instructions().is_empty() {
            self.attach(index, Some(Label(first)), policy);
        }
        let inserted = probe
            .steps()
            .enumerate()
            .map(|(i, (instruction, pops))| Node {
                label: Label(first + i),
                instruction: instruction.clone(),
                target: Target::None,
                origin: Origin::Probe(pops),
            });
        self.nodes.splice(index..index, inserted);
        self.next += probe.instructions().len();
        Ok((first..self.next).map(Label).collect())
    }
    /// What `added` becomes when plain edits add `added` more to the stack bound and a
    /// probe of depth `probe` is inserted, unless the bound would not fit a header.
    fn raised(&self, added: usize, probe: u16) -> Result<u16, Error> {
        let total = usize::from(self.max_stack)
            .saturating_add(usize::from(self.added))
            .saturating_add(added)
            .saturating_add(usize::from(self.probe.max(probe)));
        if total > usize::from(u16::MAX) {
            return Err(ErrorKind::StackDepth.into());
        }
        // The sum fits, so each part of it does.
        Ok(self.added + added as u16)
    }
    /// What removing or replacing the instruction at `index` can add to the depth of the
    /// stack after it: the values that it took.
    fn taken(&self, index: usize) -> usize {
        let node = &self.nodes[index];
        match node.origin {
            // The bound already has everything that an added instruction pushes.
            Origin::Added => 0,
            Origin::Probe(pops) => usize::from(pops),
            Origin::Stated => match node.instruction.opcode.stack_behavior_pop.size() {
                Some(pops) => pops,
                None if node.instruction.opcode == Opcode::RET => 1,
                // A call takes its arguments from a stack that the stated bound covers.
                None => usize::from(self.max_stack),
            },
        }
    }
    /// Insert a branch to `target` immediately before `at`, returning the new label.
    ///
    /// Emission widens short branches when necessary.
    ///
    /// A branch pushes nothing and the stack bound stays as it is, which is right while
    /// the target is reached with the stack depth it had before; see the
    /// [type documentation](Self#stack-bound).
    ///
    /// # Errors
    /// [`ErrorKind::UnknownLabel`] when `at` or `target` is not the label of an
    /// instruction of this editor, [`ErrorKind::SplitPrefix`] when either follows a
    /// prefix, and [`ErrorKind::InvalidCil`] when `opcode` is not a branch.
    pub fn insert_branch_before(
        &mut self,
        at: Label,
        opcode: Opcode,
        target: Label,
    ) -> Result<Label, Error> {
        let index = self.position(at)?;
        self.insert_branch_at(index, opcode, target)
    }
    /// Insert a branch to `target` immediately after `at`, including after the last
    /// instruction, returning the new label.
    ///
    /// The branch belongs to the exception regions of `at`, and branches to the
    /// instruction after `at` keep going there. The stack bound is treated as
    /// [`Self::insert_branch_before`] treats it.
    ///
    /// # Errors
    /// Those of [`Self::insert_branch_before`], where [`ErrorKind::SplitPrefix`] for
    /// `at` means that it is a prefix.
    pub fn insert_branch_after(
        &mut self,
        at: Label,
        opcode: Opcode,
        target: Label,
    ) -> Result<Label, Error> {
        let index = self.position(at)? + 1;
        self.insert_branch_at(index, opcode, target)
    }
    fn insert_branch_at(
        &mut self,
        index: usize,
        opcode: Opcode,
        target: Label,
    ) -> Result<Label, Error> {
        self.editable(index)?;
        self.targetable(target)?;
        let instruction = branch(opcode)?;
        let label = Label(self.next);
        self.next += 1;
        self.nodes.insert(
            index,
            Node {
                label,
                instruction,
                target: Target::Branch(target),
                origin: Origin::Added,
            },
        );
        Ok(label)
    }
    /// Accept a label that a branch or a switch case may go to: an instruction of this
    /// editor that does not follow a prefix.
    fn targetable(&self, target: Label) -> Result<(), Error> {
        self.editable(self.position(target)?)
    }
    /// Insert a `switch` whose cases go to `targets`, in that order, immediately before
    /// `at`, returning the new label.
    ///
    /// The `switch` takes the value on top of the stack, so one has to be there. It
    /// belongs to the exception regions of the instruction before `at`, and branches to
    /// `at` keep going there. A `switch` may have no cases. The stack bound stays as it
    /// is, as for [`Self::insert_branch_before`].
    ///
    /// # Errors
    /// [`ErrorKind::UnknownLabel`] when `at` or a target is not the label of an
    /// instruction of this editor, and [`ErrorKind::SplitPrefix`] when either follows a
    /// prefix. A rejected insertion changes nothing.
    pub fn insert_switch_before(
        &mut self,
        at: Label,
        targets: impl IntoIterator<Item = Label>,
    ) -> Result<Label, Error> {
        let index = self.position(at)?;
        self.insert_switch_at(index, targets)
    }
    /// Insert a `switch` whose cases go to `targets` immediately after `at`, returning
    /// the new label, as [`Self::insert_switch_before`] inserts one before.
    ///
    /// # Errors
    /// Those of [`Self::insert_switch_before`], where [`ErrorKind::SplitPrefix`] for
    /// `at` means that it is a prefix.
    pub fn insert_switch_after(
        &mut self,
        at: Label,
        targets: impl IntoIterator<Item = Label>,
    ) -> Result<Label, Error> {
        let index = self.position(at)? + 1;
        self.insert_switch_at(index, targets)
    }
    fn insert_switch_at(
        &mut self,
        index: usize,
        targets: impl IntoIterator<Item = Label>,
    ) -> Result<Label, Error> {
        self.editable(index)?;
        let (instruction, targets) = self.switch(targets)?;
        let label = Label(self.next);
        self.next += 1;
        self.nodes.insert(
            index,
            Node {
                label,
                instruction,
                target: Target::Switch(targets),
                origin: Origin::Added,
            },
        );
        Ok(label)
    }
    /// A `switch` with one case for each of `targets`, which all have to be instructions
    /// that a case may go to. Emission writes the displacements.
    fn switch(
        &self,
        targets: impl IntoIterator<Item = Label>,
    ) -> Result<(Instruction, Vec<Label>), Error> {
        let targets: Vec<Label> = targets.into_iter().collect();
        for target in &targets {
            self.targetable(*target)?;
        }
        let count = u32::try_from(targets.len()).map_err(|_| ErrorKind::CodeSize)?;
        // The stored operand has the length that emission lays the body out with.
        let instruction = Instruction::switch(count, vec![0; targets.len()]);
        Ok((instruction, targets))
    }
    /// Make the branch at `at` go to `target`.
    ///
    /// The stack bound stays as it is, which is right while `target` is reached with the
    /// stack depth it had before; see the [type documentation](Self#stack-bound).
    ///
    /// # Errors
    /// [`ErrorKind::UnknownLabel`] when `at` or `target` is not the label of an
    /// instruction of this editor, [`ErrorKind::NotBranch`] when `at` is not a branch,
    /// and [`ErrorKind::SplitPrefix`] when `target` follows a prefix. A rejected edit
    /// changes nothing.
    pub fn set_branch_target(&mut self, at: Label, target: Label) -> Result<(), Error> {
        let index = self.position(at)?;
        if !matches!(self.nodes[index].target, Target::Branch(_)) {
            return Err(ErrorKind::NotBranch.into());
        }
        self.targetable(target)?;
        self.nodes[index].target = Target::Branch(target);
        Ok(())
    }
    /// Give the branch at `at` another branch opcode and keep where it goes, as when a
    /// condition is inverted.
    ///
    /// Either form of the opcode can be given: emission widens a short branch when its
    /// target is out of reach. The stack bound grows by what the old branch took from
    /// the stack, because the new one may leave it there; see the
    /// [type documentation](Self#stack-bound).
    ///
    /// # Examples
    /// ```
    /// use clr_profiler_il::{MethodEditor, Opcode};
    ///
    /// // ldc.i4.0; brtrue.s to the ret; nop; ret
    /// let mut editor = MethodEditor::parse(&[0x16, 0x16, 0x2d, 0x01, 0x00, 0x2a])?;
    /// let labels: Vec<_> = editor.labels().collect();
    /// // Invert the condition and exchange the two ways out: brfalse.s to the nop, then
    /// // a br.s to the ret.
    /// editor.set_branch_opcode(labels[1], Opcode::BRFALSE_S)?;
    /// editor.set_branch_target(labels[1], labels[2])?;
    /// editor.insert_branch_after(labels[1], Opcode::BR_S, labels[3])?;
    /// // ldc.i4.0; brfalse.s over the br.s; br.s over the nop; nop; ret. The header is
    /// // a fat one of twelve bytes, because the bound grew by what brtrue.s took.
    /// assert_eq!(editor.max_stack(), 9);
    /// assert_eq!(editor.emit()?[12..], [0x16, 0x2c, 0x02, 0x2b, 0x01, 0x00, 0x2a]);
    /// # Ok::<(), clr_profiler_il::Error>(())
    /// ```
    ///
    /// # Errors
    /// [`ErrorKind::UnknownLabel`] when `at` is not the label of an instruction of this
    /// editor, [`ErrorKind::NotBranch`] when `at` is not a branch,
    /// [`ErrorKind::InvalidCil`] when `opcode` is not a branch, and
    /// [`ErrorKind::StackDepth`] when the stack bound would pass what a header can
    /// state. A rejected edit changes nothing.
    pub fn set_branch_opcode(&mut self, at: Label, opcode: Opcode) -> Result<(), Error> {
        let index = self.position(at)?;
        if !matches!(self.nodes[index].target, Target::Branch(_)) {
            return Err(ErrorKind::NotBranch.into());
        }
        let instruction = branch(opcode)?;
        self.added = self.raised(self.taken(index), 0)?;
        self.nodes[index].instruction = instruction;
        self.nodes[index].origin = Origin::Added;
        Ok(())
    }
    /// Make one case of the `switch` at `at` go to `target`. Cases are numbered from
    /// zero, as the values that select them are.
    ///
    /// # Errors
    /// [`ErrorKind::UnknownLabel`] when `at` or `target` is not the label of an
    /// instruction of this editor, [`ErrorKind::NotBranch`] when `at` is not a `switch`
    /// or has no such case, and [`ErrorKind::SplitPrefix`] when `target` follows a
    /// prefix. A rejected edit changes nothing.
    pub fn set_switch_target(
        &mut self,
        at: Label,
        case: usize,
        target: Label,
    ) -> Result<(), Error> {
        let index = self.position(at)?;
        self.targetable(target)?;
        match &mut self.nodes[index].target {
            Target::Switch(targets) if case < targets.len() => {
                targets[case] = target;
                Ok(())
            }
            _ => Err(ErrorKind::NotBranch.into()),
        }
    }
    /// Give the `switch` at `at` the cases that go to `targets`, in that order, in place
    /// of the cases it had. There can be more of them or fewer, or none.
    ///
    /// # Errors
    /// [`ErrorKind::UnknownLabel`] when `at` or a target is not the label of an
    /// instruction of this editor, [`ErrorKind::NotBranch`] when `at` is not a `switch`,
    /// and [`ErrorKind::SplitPrefix`] when a target follows a prefix. A rejected edit
    /// changes nothing.
    pub fn set_switch_targets(
        &mut self,
        at: Label,
        targets: impl IntoIterator<Item = Label>,
    ) -> Result<(), Error> {
        let index = self.position(at)?;
        if !matches!(self.nodes[index].target, Target::Switch(_)) {
            return Err(ErrorKind::NotBranch.into());
        }
        let (instruction, targets) = self.switch(targets)?;
        self.nodes[index].instruction = instruction;
        self.nodes[index].target = Target::Switch(targets);
        Ok(())
    }
    /// Make every branch and every switch case that goes to `from` go to `to`, and
    /// return how many there were.
    ///
    /// Exception regions that start or end at `from` stay there.
    ///
    /// # Errors
    /// [`ErrorKind::UnknownLabel`] when `from` or `to` is not the label of an
    /// instruction of this editor, and [`ErrorKind::SplitPrefix`] when `to` follows a
    /// prefix. A rejected edit changes nothing.
    pub fn retarget(&mut self, from: Label, to: Label) -> Result<usize, Error> {
        self.position(from)?;
        self.targetable(to)?;
        let mut moved = 0;
        let mut retargeted = |target: &mut Label| {
            if *target == from {
                *target = to;
                moved += 1;
            }
        };
        for node in &mut self.nodes {
            match &mut node.target {
                Target::None => {}
                Target::Branch(target) => retargeted(target),
                Target::Switch(targets) => targets.iter_mut().for_each(&mut retargeted),
            }
        }
        Ok(moved)
    }
    /// Replace a nonprefix instruction with a branch to `target`, keeping its label, so
    /// that what went to the instruction goes to the branch.
    ///
    /// This is how a `ret` becomes a `leave` to an epilogue that every return then goes
    /// through. The stack bound grows by what the old instruction took from the stack;
    /// see the [type documentation](Self#stack-bound).
    ///
    /// # Errors
    /// A rejected replacement changes nothing.
    /// - [`ErrorKind::UnknownLabel`]: `at` or `target` is not the label of an
    ///   instruction of this editor.
    /// - [`ErrorKind::SplitPrefix`]: `at` is a prefix or follows one, or `target`
    ///   follows one.
    /// - [`ErrorKind::InvalidCil`]: `opcode` is not a branch.
    /// - [`ErrorKind::StackDepth`]: the stack bound would pass what a header can state.
    pub fn replace_with_branch(
        &mut self,
        at: Label,
        opcode: Opcode,
        target: Label,
    ) -> Result<(), Error> {
        let index = self.position(at)?;
        self.editable(index)?;
        if self.nodes[index].instruction.opcode.opcode_kind == OpcodeKind::Prefix {
            return Err(ErrorKind::SplitPrefix.into());
        }
        self.targetable(target)?;
        let instruction = branch(opcode)?;
        self.added = self.raised(self.taken(index), 0)?;
        self.nodes[index].instruction = instruction;
        self.nodes[index].target = Target::Branch(target);
        self.nodes[index].origin = Origin::Added;
        Ok(())
    }
    /// Replace a nonprefix instruction, keeping its incoming label. Relative branches are rejected.
    ///
    /// The stack bound grows by what the old instruction took from the stack and by what
    /// the new one pushes; see the [type documentation](Self#stack-bound).
    ///
    /// # Errors
    /// A rejected replacement changes nothing.
    /// - [`ErrorKind::UnknownLabel`]: `at` is not the label of an instruction of this
    ///   editor.
    /// - [`ErrorKind::SplitPrefix`]: `at` is a prefix or follows one.
    /// - [`ErrorKind::InvalidCil`]: `instruction` is a branch, a switch or a prefix, or
    ///   its operand is not the one its opcode takes.
    /// - [`ErrorKind::InvalidCilOpcode`]: `instruction` has an internal or reserved opcode.
    /// - [`ErrorKind::StackDepth`]: the stack bound would pass what a header can state.
    pub fn replace(&mut self, at: Label, instruction: Instruction) -> Result<(), Error> {
        let index = self.position(at)?;
        self.editable(index)?;
        validate_instruction(&instruction)?;
        if self.nodes[index].instruction.opcode.opcode_kind == OpcodeKind::Prefix {
            return Err(ErrorKind::SplitPrefix.into());
        }
        if instruction.opcode.opcode_kind == OpcodeKind::Prefix
            || matches!(
                instruction.operand,
                Operand::InlineBrTarget(_)
                    | Operand::ShortInlineBrTarget(_)
                    | Operand::InlineSwitch(..)
            )
        {
            return Err(ErrorKind::InvalidCil.into());
        }
        self.added = self.raised(
            self.taken(index).saturating_add(instruction.stack_size()),
            0,
        )?;
        self.nodes[index].instruction = instruction;
        self.nodes[index].target = Target::None;
        self.nodes[index].origin = Origin::Added;
        Ok(())
    }
    /// Remove an instruction whose label is not referenced by branches, switches or EH boundaries.
    ///
    /// The stack bound grows by what the instruction took from the stack; see the
    /// [type documentation](Self#stack-bound).
    ///
    /// # Errors
    /// A rejected removal changes nothing.
    /// - [`ErrorKind::UnknownLabel`]: `at` is not the label of an instruction of this
    ///   editor.
    /// - [`ErrorKind::SplitPrefix`]: `at` is a prefix or follows one.
    /// - [`ErrorKind::InvalidCil`]: `at` is the only instruction left.
    /// - [`ErrorKind::ReferencedLabel`]: a branch, a switch or an exception region refers
    ///   to `at`.
    /// - [`ErrorKind::StackDepth`]: the stack bound would pass what a header can state.
    pub fn remove(&mut self, at: Label) -> Result<(), Error> {
        let index = self.position(at)?;
        self.editable(index)?;
        if self.nodes.len() == 1 {
            return Err(ErrorKind::InvalidCil.into());
        }
        if self.nodes[index].instruction.opcode.opcode_kind == OpcodeKind::Prefix {
            return Err(ErrorKind::SplitPrefix.into());
        }
        if self.referenced(at) {
            return Err(ErrorKind::ReferencedLabel.into());
        }
        self.added = self.raised(self.taken(index), 0)?;
        self.nodes.remove(index);
        Ok(())
    }

    /// Remove an instruction as [`Self::remove`] does, with a choice of what happens to
    /// what refers to it.
    ///
    /// With [`Incoming::Keep`] this is [`Self::remove`], which rejects an instruction
    /// that is referred to. With [`Incoming::Redirect`] the branches and switch cases
    /// that went to the instruction go to the instruction after it, and the exception
    /// regions that started or ended at the instruction start or end at the instruction
    /// after it, which is where they are once the instruction is gone.
    ///
    /// # Errors
    /// Those of [`Self::remove`]. With [`Incoming::Redirect`],
    /// [`ErrorKind::ReferencedLabel`] means that a reference cannot move: a branch or a
    /// switch case goes to the last instruction of the body, or the instruction is all
    /// there is of a protected block, a filter or a handler. A rejected removal changes
    /// nothing.
    pub fn remove_with(&mut self, at: Label, incoming: Incoming) -> Result<(), Error> {
        match incoming {
            Incoming::Keep => return self.remove(at),
            Incoming::Redirect => {}
        }
        let index = self.position(at)?;
        self.editable(index)?;
        if self.nodes.len() == 1 {
            return Err(ErrorKind::InvalidCil.into());
        }
        if self.nodes[index].instruction.opcode.opcode_kind == OpcodeKind::Prefix {
            return Err(ErrorKind::SplitPrefix.into());
        }
        let next = self.nodes.get(index + 1).map(|node| node.label);
        let targeted = self.nodes.iter().any(|n| match &n.target {
            Target::None => false,
            Target::Branch(target) => *target == at,
            Target::Switch(targets) => targets.contains(&at),
        });
        // A block that starts at the instruction and ends at the next one, or at the
        // end of the body, has nothing else in it.
        let after = next.unwrap_or(self.end);
        let emptied = self.regions.iter().any(|r| {
            (r.try_start == at && r.try_end == after)
                || (r.handler_start == at && r.handler_end == after)
                || (r.filter == Some(at) && r.handler_start == after)
        });
        if (targeted && next.is_none()) || emptied {
            return Err(ErrorKind::ReferencedLabel.into());
        }
        self.added = self.raised(self.taken(index), 0)?;
        let moved = |label: &mut Label| {
            if *label == at {
                *label = after;
            }
        };
        for node in &mut self.nodes {
            match &mut node.target {
                Target::None => {}
                Target::Branch(target) => moved(target),
                Target::Switch(targets) => targets.iter_mut().for_each(moved),
            }
        }
        for region in &mut self.regions {
            [
                &mut region.try_start,
                &mut region.try_end,
                &mut region.handler_start,
                &mut region.handler_end,
            ]
            .into_iter()
            .chain(&mut region.filter)
            .for_each(moved);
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
    /// Reject a prefix that is separated from the instruction it qualifies: one that a
    /// branch, a switch or an exception boundary lands just after, or one that ends the body.
    ///
    /// `positions` holds the byte offset of each node in the parsed input, and the failure
    /// is reported at the first byte of the prefix.
    fn validate_prefixes(&self, positions: &[usize]) -> Result<(), Error> {
        let is_prefix = |node: &Node| node.instruction.opcode.opcode_kind == OpcodeKind::Prefix;
        for (i, node) in self.nodes.iter().enumerate().skip(1) {
            if is_prefix(&self.nodes[i - 1]) && self.referenced(node.label) {
                return Err(ErrorKind::InvalidCil.at(positions[i - 1]));
            }
        }
        match self.nodes.last() {
            Some(last) if is_prefix(last) => {
                Err(ErrorKind::InvalidCil.at(positions[self.nodes.len() - 1]))
            }
            _ => Ok(()),
        }
    }
    /// Relocate branches, switches and exception regions and encode the method body.
    ///
    /// The header carries [`Self::max_stack`]; this is not a verifier. Short branches are
    /// widened where their targets moved out of range, and the header is tiny only when
    /// the body and the stack bound allow it.
    ///
    /// # Errors
    /// Returns [`ErrorKind::CodeSize`] when a size or displacement cannot be encoded, and
    /// [`ErrorKind::InvalidSectionHeader`] when an exception region no longer ends after it
    /// starts.
    pub fn emit(&self) -> Result<Vec<u8>, Error> {
        let max_stack = self.max_stack();
        let mut nodes = self.nodes.clone();
        let (offsets, size) = loop {
            let mut offsets = HashMap::with_capacity(nodes.len() + 1);
            let mut size = 0usize;
            for node in &nodes {
                offsets.insert(node.label, size);
                size = size
                    .checked_add(node.instruction.len())
                    .ok_or(ErrorKind::CodeSize)?;
            }
            offsets.insert(self.end, size);
            if size > u32::MAX as usize {
                return Err(ErrorKind::CodeSize.into());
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
                i32::try_from(offsets[label] as i64 - base as i64)
                    .map_err(|_| Error::from(ErrorKind::CodeSize))
            };
            match &node.target {
                Target::Branch(target) => {
                    let d = delta(target)?;
                    node.instruction.operand =
                        if matches!(node.instruction.operand, Operand::ShortInlineBrTarget(_)) {
                            Operand::ShortInlineBrTarget(
                                i8::try_from(d).map_err(|_| ErrorKind::CodeSize)?,
                            )
                        } else {
                            Operand::InlineBrTarget(d)
                        };
                }
                Target::Switch(targets) => {
                    node.instruction.operand = Operand::InlineSwitch(
                        u32::try_from(targets.len()).map_err(|_| ErrorKind::CodeSize)?,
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
                .checked_add(
                    self.regions
                        .len()
                        .checked_mul(24)
                        .ok_or(ErrorKind::CodeSize)?,
                )
                .ok_or(ErrorKind::CodeSize)?;
            if data_size > 0xffffff {
                return Err(ErrorKind::CodeSize.into());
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
                                .ok_or(ErrorKind::InvalidSectionHeader)?,
                        )
                        .map_err(|_| ErrorKind::CodeSize)?,
                        handler_offset: offsets[&r.handler_start] as u32,
                        handler_length: u32::try_from(
                            offsets[&r.handler_end]
                                .checked_sub(offsets[&r.handler_start])
                                .ok_or(ErrorKind::InvalidSectionHeader)?,
                        )
                        .map_err(|_| ErrorKind::CodeSize)?,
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
/// A branch with `opcode`, in the form that the opcode has. Emission writes the
/// displacement, and widens a short form whose target is out of reach.
fn branch(opcode: Opcode) -> Result<Instruction, Error> {
    let operand = match opcode.operand_params {
        OperandParams::ShortInlineBrTarget => Operand::ShortInlineBrTarget(0),
        OperandParams::InlineBrTarget => Operand::InlineBrTarget(0),
        _ => return Err(ErrorKind::InvalidCil.into()),
    };
    let instruction = Instruction { opcode, operand };
    validate_instruction(&instruction)?;
    Ok(instruction)
}
/// Reject an instruction that no method body may contain, or whose operand does not have
/// the encoding its opcode requires.
pub(crate) fn validate_instruction(instruction: &Instruction) -> Result<(), Error> {
    // The decoder keeps the internal and reserved entries of the runtime's table.
    if instruction.opcode.opcode_kind == OpcodeKind::Internal || instruction.opcode.is_reserved() {
        return Err(ErrorKind::InvalidCilOpcode.into());
    }
    let bytes = instruction.to_bytes();
    let decoded = Instruction::parse(&bytes)?;
    if decoded.len() != bytes.len() || decoded.opcode != instruction.opcode {
        return Err(ErrorKind::InvalidCil.into());
    }
    Ok(())
}
