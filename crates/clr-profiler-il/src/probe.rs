// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Instruction sequences whose effect on the evaluation stack is known, so that the
//! editor can raise a method's stack bound for them without analysing the method.
use crate::{editor::validate_instruction, *};

/// The calling-convention bit that says a method has a `this` argument.
const HAS_THIS: u8 = 0x20;
/// The calling-convention bit that says `this` is written out as the first parameter.
const EXPLICIT_THIS: u8 = 0x40;
/// The `ELEMENT_TYPE_VOID` tag.
const VOID: u8 = 0x01;

/// A straight-line sequence of instructions that leaves the evaluation stack as it found
/// it.
///
/// A probe takes no value that it did not push, leaves none of its own behind and
/// transfers control nowhere, so wherever [`MethodEditor::insert_probe_before`] puts it,
/// the method needs at most [`Self::max_stack`] more stack slots than before. The editor
/// raises the bound in the header by that much and no caller has to work it out.
///
/// ```
/// use clr_profiler_il::{Instruction, MethodEditor, MethodHeader, Probe, Signature, Token};
///
/// // static void Hit(int32), as its metadata signature.
/// let Signature::Method(hit) = Signature::parse(&[0x00, 0x01, 0x01, 0x08])? else {
///     unreachable!()
/// };
/// let probe = Probe::builder()
///     .instruction(Instruction::load_int32(7))?
///     .call(Instruction::call(Token::from_raw(0x0600_0002)), &hit)?
///     .build()?;
/// assert_eq!(probe.max_stack(), 1);
///
/// // A method with two locals whose header allows two stack slots: ldloc.0; ldloc.1; add; ret
/// let locals = Token::from_raw(0x1100_0001);
/// let mut body = MethodHeader::fat(false, true, 2, 4, locals).to_bytes();
/// body.extend([0x06, 0x07, 0x58, 0x2a]);
/// let mut editor = MethodEditor::parse(&body)?;
/// let add = editor.labels().nth(2).unwrap();
/// // Both operands of `add` are on the stack where the probe runs.
/// editor.insert_probe_before(add, &probe)?;
/// assert_eq!(MethodHeader::parse(&editor.emit()?)?.max_stack(), 3);
/// # Ok::<(), clr_profiler_il::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Probe {
    instructions: Vec<Instruction>,
    /// How many values each instruction takes from the stack, in the same order.
    pops: Vec<u16>,
    max_stack: u16,
}

impl Probe {
    /// Start a probe with no instructions.
    pub fn builder() -> ProbeBuilder {
        ProbeBuilder::default()
    }

    /// The instructions of the probe, in order.
    pub fn instructions(&self) -> &[Instruction] {
        &self.instructions
    }

    /// The most values that the probe has on the evaluation stack at once.
    ///
    /// The arguments of a call count until the call takes them, and its result counts
    /// from then on.
    pub fn max_stack(&self) -> u16 {
        self.max_stack
    }

    /// Each instruction with the number of values it takes from the stack.
    pub(crate) fn steps(&self) -> impl Iterator<Item = (&Instruction, u16)> {
        self.instructions.iter().zip(self.pops.iter().copied())
    }
}

/// Builds a [`Probe`] one instruction at a time and tracks the stack depth as it goes.
///
/// Each method takes the builder and returns it, so a failure ends the chain at the
/// instruction that caused it.
#[derive(Debug, Clone, Default)]
pub struct ProbeBuilder {
    instructions: Vec<Instruction>,
    pops: Vec<u16>,
    depth: u16,
    max_stack: u16,
}

impl ProbeBuilder {
    /// Add an instruction whose stack effect the opcode table gives.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidCil`] for an instruction that a probe cannot hold: a branch, a
    /// switch, `ret`, `throw`, `rethrow`, `endfinally`, `endfilter`, `jmp`, a prefix, and
    /// `localloc`, which needs an otherwise empty stack. A call is rejected the same way
    /// here, because its effect depends on a signature: add it with [`Self::call`]. An
    /// operand that the opcode does not take is also rejected.
    ///
    /// [`ErrorKind::InvalidCilOpcode`] for an internal or reserved opcode.
    ///
    /// [`ErrorKind::StackDepth`] when the instruction takes more values than the probe
    /// has pushed, or when the depth passes what a method header can state.
    pub fn instruction(self, instruction: Instruction) -> Result<Self, Error> {
        let opcode = &instruction.opcode;
        let (Some(pops), Some(pushes)) = (
            opcode.stack_behavior_pop.size(),
            opcode.stack_behavior_push.size(),
        ) else {
            // A valid opcode whose effect is not in the table: a call, or `ret`.
            validate_instruction(&instruction)?;
            return Err(ErrorKind::InvalidCil.into());
        };
        self.step(instruction, pops, pushes)
    }

    /// Add instructions whose stack effects the opcode table gives, as
    /// [`Self::instruction`] does for each one.
    pub fn instructions(
        self,
        instructions: impl IntoIterator<Item = Instruction>,
    ) -> Result<Self, Error> {
        instructions.into_iter().try_fold(self, Self::instruction)
    }

    /// Add a `call`, `callvirt`, `newobj` or `calli` to a method with the given signature.
    ///
    /// The call takes one value for each parameter, one for `this` when the signature has
    /// it and does not list it among the parameters, and one more for the function pointer
    /// of `calli`. It pushes its result unless it returns `void`. `newobj` takes the
    /// parameters only and pushes the new object.
    ///
    /// The signature is trusted: it has to be the signature of the method that the
    /// instruction's token names, such as the blob the method was defined or imported
    /// with, parsed by [`Signature::parse`]. With another one the depth is wrong, and the
    /// runtime rejects a method whose stack outgrows the bound in its header.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidCil`] when the instruction is not one of the four calls or its
    /// operand is not a token.
    ///
    /// [`ErrorKind::InvalidSignature`] for a signature that says too little: a vararg
    /// call, whose argument count is a property of each call site, a property signature,
    /// and a `newobj` signature that is not a constructor's (an instance method that
    /// returns `void`).
    ///
    /// [`ErrorKind::StackDepth`] when the call takes more values than the probe has
    /// pushed, or when the depth passes what a method header can state.
    pub fn call(
        self,
        instruction: Instruction,
        signature: &MethodSignature,
    ) -> Result<Self, Error> {
        let opcode = instruction.opcode;
        let function_pointer = if opcode == Opcode::CALLI {
            1
        } else if opcode == Opcode::CALL || opcode == Opcode::CALLVIRT || opcode == Opcode::NEWOBJ {
            0
        } else {
            validate_instruction(&instruction)?;
            return Err(ErrorKind::InvalidCil.into());
        };
        let convention = signature.calling_convention;
        // Default, C, stdcall, thiscall, fastcall and unmanaged have a fixed argument list.
        if !matches!(convention & 0x0f, 0..=4 | 9) || signature.sentinel.is_some() {
            return Err(ErrorKind::InvalidSignature.into());
        }
        let this = convention & HAS_THIS != 0 && convention & EXPLICIT_THIS == 0;
        let returns = !is_void(&signature.return_type);
        let parameters = signature.parameters.len();
        let (pops, pushes) = if opcode == Opcode::NEWOBJ {
            if !this || returns {
                return Err(ErrorKind::InvalidSignature.into());
            }
            (parameters, 1)
        } else {
            (
                parameters + usize::from(this) + function_pointer,
                usize::from(returns),
            )
        };
        self.step(instruction, pops, pushes)
    }

    /// Finish the probe.
    ///
    /// # Errors
    /// [`ErrorKind::StackDepth`] when the instructions leave a value on the stack.
    pub fn build(self) -> Result<Probe, Error> {
        if self.depth != 0 {
            return Err(ErrorKind::StackDepth.into());
        }
        Ok(Probe {
            instructions: self.instructions,
            pops: self.pops,
            max_stack: self.max_stack,
        })
    }

    fn step(mut self, instruction: Instruction, pops: usize, pushes: usize) -> Result<Self, Error> {
        validate_instruction(&instruction)?;
        if !falls_through(&instruction.opcode) {
            return Err(ErrorKind::InvalidCil.into());
        }
        // The values an instruction takes have to be the probe's own.
        let pops = u16::try_from(pops)
            .ok()
            .filter(|pops| *pops <= self.depth)
            .ok_or(ErrorKind::StackDepth)?;
        let depth = usize::from(self.depth - pops) + pushes;
        self.depth = u16::try_from(depth).map_err(|_| ErrorKind::StackDepth)?;
        self.max_stack = self.max_stack.max(self.depth);
        self.instructions.push(instruction);
        self.pops.push(pops);
        Ok(self)
    }
}

/// Whether control always goes from this instruction to the one after it, wherever in a
/// method the instruction is.
fn falls_through(opcode: &Opcode) -> bool {
    match opcode.control_flow {
        // `jmp` is a call in the table and leaves the method. `localloc` falls through
        // only when nothing else is on the stack, which a probe cannot know.
        ControlFlow::Next | ControlFlow::Break | ControlFlow::Call => {
            *opcode != Opcode::JMP && *opcode != Opcode::LOCALLOC
        }
        ControlFlow::Return
        | ControlFlow::Branch
        | ControlFlow::CondBranch
        | ControlFlow::Throw
        | ControlFlow::Meta => false,
    }
}

/// Whether a return type is `void`, which custom modifiers may precede.
fn is_void(return_type: &TypeSignature) -> bool {
    match return_type {
        TypeSignature::Modifier { element, .. } => is_void(element),
        other => *other == TypeSignature::Primitive(VOID),
    }
}
