// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Metadata-aware IL listings for diagnostics. See docs/il-inspection.md for the format.
use super::{MethodInfo, ModuleMetadata};
use crate::{
    Error, Result,
    error::check,
    il::{FatSectionClause, Method, Operand, Section, Signature, TypeSignature},
    sys,
};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    fmt::Write,
    ptr,
};

impl ModuleMetadata<'_> {
    /// Produce a readable IL listing with metadata annotations for this module.
    ///
    /// Includes the method identity, max stack, local signature, instruction offsets,
    /// branch/switch destinations and indented try/catch/finally/filter/fault blocks.
    /// Block comments retain code ranges with exclusive ends. Shared try ranges
    /// open once; nested blocks close from the inside out, including at code end.
    /// Method, field, type and string operands retain their numeric tokens alongside
    /// resolved names. Generic signatures are described without loading types.
    ///
    /// # Parameters
    /// - `title`: diagnostic label, such as `"Before"` or `"After"`.
    /// - `method`: parsed original or rewritten body; tokens must belong to this
    ///   metadata scope.
    /// - `caller`: identity of the method being inspected, obtained from this module.
    ///
    /// The returned string owns its data. Native reads use the runtime operation
    /// gate; the final listing is assembled after releasing it. No assemblies are
    /// loaded and no managed code is executed. This allocates and queries metadata:
    /// use it for opt-in diagnostics in callbacks permitting blocking.
    ///
    /// # Errors and limitations
    /// Returns [`Error::Shutdown`] once shutdown begins and [`Error::InvalidInput`] for a
    /// caller from another module or code offsets exceeding `u32`.
    /// Individual invalid/unavailable tokens remain hexadecimal with an `unresolved`
    /// annotation. Diagnostic metadata reads are limited to 64 KiB signature blobs,
    /// 64 Ki UTF-16 units per name/string and bounded recursive resolution. These
    /// limits also produce annotations. Text is escaped and invalid UTF-16 replaced.
    /// Crossing/ambiguous EH ranges or boundaries outside instruction boundaries
    /// fall back to explicit clause ranges with an explanatory comment.
    /// The listing is diagnostic text, not ILAsm input or proof of valid/verifiable IL.
    /// Formatting is not a stable machine-readable protocol; use
    /// [`crate::il::decode_instructions`] for structured instruction data.
    ///
    /// ```no_run
    /// use clr_profiler::{JitContext, Result, il::Method};
    /// fn dump(ctx: &JitContext<'_>) -> Result {
    ///     let caller = ctx.method()?;
    ///     let body = Method::parse(&ctx.il_body()?)?;
    ///     let listing = ctx.metadata()?.il_listing("Before", &body, &caller)?;
    ///     println!("{listing}");
    ///     Ok(())
    /// }
    /// ```
    pub fn il_listing(&self, title: &str, method: &Method, caller: &MethodInfo) -> Result<String> {
        if caller.module_id != self.module {
            return Err(Error::InvalidInput(
                "method belongs to another metadata scope",
            ));
        }
        let clauses = clauses(method);
        let mut names = HashMap::new();
        {
            let _operation = self.runtime.operations.enter()?;
            let tokens = method
                .instructions
                .iter()
                .filter_map(|i| token(&i.operand))
                .chain(Some(method.header.local_var_sig_tok().as_raw()).filter(|&t| t != 0))
                .chain(
                    clauses
                        .iter()
                        .filter(|c| c.flag.bits() & !8 == 0)
                        .map(|c| c.class_token_or_filter_offset),
                );
            for token in tokens {
                names.entry(token).or_insert_with(|| {
                    // This private resolver never invokes user code. Its lifetime
                    // is contained by this operation guard and the module callback.
                    Resolver {
                        import: &self.import,
                        remaining: 512,
                    }
                    .name(token, 0)
                });
            }
        }
        listing(title, method, caller, &clauses, &names)
    }
}

// The listing and resolver key names by native token value: exception clauses carry
// a raw token-or-offset field and the metadata import reports raw parent tokens.
fn token(operand: &Operand) -> Option<u32> {
    match operand {
        Operand::InlineMethod(t)
        | Operand::InlineSig(t)
        | Operand::InlineType(t)
        | Operand::InlineString(t)
        | Operand::InlineField(t)
        | Operand::InlineTok(t) => Some(t.as_raw()),
        _ => None,
    }
}

// Normalize small/fat encodings without changing the source method or its headers.
fn clauses(method: &Method) -> Vec<FatSectionClause> {
    let mut result = Vec::new();
    for section in &method.sections {
        match section {
            Section::FatSection(_, entries) => {
                result.extend(entries.iter().map(|c| FatSectionClause {
                    flag: c.flag,
                    try_offset: c.try_offset,
                    try_length: c.try_length,
                    handler_offset: c.handler_offset,
                    handler_length: c.handler_length,
                    class_token_or_filter_offset: c.class_token_or_filter_offset,
                }))
            }
            Section::SmallSection(_, entries) => {
                result.extend(entries.iter().map(|c| FatSectionClause {
                    flag: c.flag,
                    try_offset: c.try_offset.into(),
                    try_length: c.try_length.into(),
                    handler_offset: c.handler_offset.into(),
                    handler_length: c.handler_length.into(),
                    class_token_or_filter_offset: c.class_token_or_filter_offset,
                }))
            }
        }
    }
    result
}

fn annotated(token: u32, names: &HashMap<u32, String>) -> String {
    format!(
        "0x{token:08x} /* {} */",
        names.get(&token).map_or("unresolved", String::as_str)
    )
}

fn destination(base: u32, delta: i32) -> String {
    let target = i64::from(base) + i64::from(delta);
    if target < 0 {
        format!("IL_<negative:{target}>")
    } else {
        format!("IL_{target:04x}")
    }
}

struct ExceptionBlock {
    start: u32,
    end: u32,
    heading: String,
}

// Build a lexical layout only when each region can be represented faithfully by
// balanced braces. Clause order need not be source order. Multiple catches share
// one try range, while each handler retains its own metadata annotation.
fn exception_blocks(
    clauses: &[FatSectionClause],
    offsets: &[u32],
    names: &HashMap<u32, String>,
) -> Option<Vec<ExceptionBlock>> {
    let mut blocks = Vec::new();
    let mut tries = HashSet::new();
    for clause in clauses {
        let try_end = clause.try_offset.checked_add(clause.try_length)?;
        if tries.insert((clause.try_offset, try_end)) {
            blocks.push(ExceptionBlock {
                start: clause.try_offset,
                end: try_end,
                heading: ".try".into(),
            });
        }
        let mut heading = match clause.flag.bits() & !8 {
            0 => format!(
                ".catch {}",
                annotated(clause.class_token_or_filter_offset, names)
            ),
            1 => {
                blocks.push(ExceptionBlock {
                    start: clause.class_token_or_filter_offset,
                    end: clause.handler_offset,
                    heading: ".filter".into(),
                });
                ".handler".into()
            }
            2 => ".finally".into(),
            4 => ".fault".into(),
            _ => return None,
        };
        if clause.flag.bits() & 8 != 0 {
            heading.push_str(" /* duplicated */");
        }
        blocks.push(ExceptionBlock {
            start: clause.handler_offset,
            end: clause.handler_offset.checked_add(clause.handler_length)?,
            heading,
        });
    }
    // Open the outermost region first when several start at the same offset.
    blocks.sort_by_key(|block| (block.start, Reverse(block.end)));
    let mut stack: Vec<&ExceptionBlock> = Vec::new();
    for block in &blocks {
        if block.start >= block.end
            || offsets.binary_search(&block.start).is_err()
            || offsets.binary_search(&block.end).is_err()
        {
            return None;
        }
        while stack.last().is_some_and(|outer| outer.end <= block.start) {
            stack.pop();
        }
        if stack.last().is_some_and(|outer| {
            block.end > outer.end || (block.start == outer.start && block.end == outer.end)
        }) {
            // Partially overlapping intervals, or different blocks with identical
            // ranges, cannot be represented unambiguously as lexical nesting.
            return None;
        }
        stack.push(block);
    }
    Some(blocks)
}

fn write_block_boundaries(
    output: &mut String,
    offset: u32,
    blocks: &[ExceptionBlock],
    next_block: &mut usize,
    ends: &mut Vec<u32>,
) {
    // Ends are exclusive: close before opening another block at this boundary.
    while ends.last() == Some(&offset) {
        ends.pop();
        writeln!(output, "{:indent$}}}", "", indent = 2 * (ends.len() + 1)).unwrap();
    }
    while let Some(block) = blocks
        .get(*next_block)
        .filter(|block| block.start == offset)
    {
        writeln!(
            output,
            "{:indent$}{} {{ // IL_{:04x} to IL_{:04x}",
            "",
            block.heading,
            block.start,
            block.end,
            indent = 2 * (ends.len() + 1),
        )
        .unwrap();
        ends.push(block.end);
        *next_block += 1;
    }
}

fn listing(
    title: &str,
    method: &Method,
    caller: &MethodInfo,
    clauses: &[FatSectionClause],
    names: &HashMap<u32, String>,
) -> Result<String> {
    let mut output = format!(
        "{} {}::{} (0x{:08x})\n.maxstack {}\n",
        title.escape_debug(),
        caller.type_name.escape_debug(),
        caller.name.escape_debug(),
        caller.token,
        method.header.max_stack()
    );
    let locals = method.header.local_var_sig_tok().as_raw();
    if locals != 0 {
        // Writing to a String cannot fail.
        writeln!(output, ".locals {}", annotated(locals, names)).unwrap();
    }
    let mut offsets = vec![0u32];
    for instruction in &method.instructions {
        let next = offsets
            .last()
            .unwrap()
            .checked_add(
                u32::try_from(instruction.len())
                    .map_err(|_| Error::InvalidInput("IL code size exceeds u32"))?,
            )
            .ok_or(Error::InvalidInput("IL code size exceeds u32"))?;
        offsets.push(next);
    }
    let blocks = exception_blocks(clauses, &offsets, names);
    let mut next_block = 0;
    let mut ends = Vec::new();
    for (index, instruction) in method.instructions.iter().enumerate() {
        let offset = offsets[index];
        let next = offsets[index + 1];
        write_block_boundaries(
            &mut output,
            offset,
            blocks.as_deref().unwrap_or_default(),
            &mut next_block,
            &mut ends,
        );
        write!(
            output,
            "{:indent$}IL_{offset:04x}: {}",
            "",
            instruction.opcode.name,
            indent = 2 * (ends.len() + 1)
        )
        .unwrap();
        let operand = if let Some(t) = token(&instruction.operand) {
            annotated(t, names)
        } else {
            match &instruction.operand {
                Operand::InlineNone => String::new(),
                Operand::ShortInlineVar(n) => n.to_string(),
                Operand::InlineVar(n) => n.to_string(),
                Operand::ShortInlineI(n) => n.to_string(),
                Operand::InlineI(n) => n.to_string(),
                Operand::InlineI8(n) => n.to_string(),
                Operand::ShortInlineR(n) => format!("{n:?}"),
                Operand::InlineR(n) => format!("{n:?}"),
                Operand::ShortInlineBrTarget(n) => destination(next, (*n).into()),
                Operand::InlineBrTarget(n) => destination(next, *n),
                Operand::InlineSwitch(count, targets) => {
                    let labels = targets
                        .iter()
                        .map(|n| destination(next, *n))
                        .collect::<Vec<_>>()
                        .join(", ");
                    if *count as usize != targets.len() {
                        format!("({labels}) /* invalid switch count {count} */")
                    } else {
                        format!("({labels})")
                    }
                }
                _ => unreachable!("token operands handled above"),
            }
        };
        if !operand.is_empty() {
            write!(output, " {operand}").unwrap();
        }
        output.push('\n');
    }
    let offset = *offsets.last().unwrap();
    write_block_boundaries(
        &mut output,
        offset,
        blocks.as_deref().unwrap_or_default(),
        &mut next_block,
        &mut ends,
    );
    writeln!(output, "  IL_{offset:04x}: // end of code").unwrap();
    if blocks.is_none() {
        output.push_str(
            "// EH ranges cannot form nested instruction-aligned blocks; raw clauses follow.\n",
        );
        write_clause_ranges(&mut output, clauses, names);
    }
    Ok(output)
}

fn write_clause_ranges(
    output: &mut String,
    clauses: &[FatSectionClause],
    names: &HashMap<u32, String>,
) {
    for c in clauses {
        let kind = match c.flag.bits() & !8 {
            0 => format!("catch {}", annotated(c.class_token_or_filter_offset, names)),
            1 => format!("filter IL_{:04x}", c.class_token_or_filter_offset),
            2 => "finally".into(),
            4 => "fault".into(),
            flags => format!("invalid clause flags 0x{flags:02x}"),
        };
        writeln!(
            output,
            ".try IL_{:04x} to IL_{:04x} {kind} handler IL_{:04x} to IL_{:04x}{}",
            c.try_offset,
            u64::from(c.try_offset) + u64::from(c.try_length),
            c.handler_offset,
            u64::from(c.handler_offset) + u64::from(c.handler_length),
            if c.flag.bits() & 8 != 0 {
                " /* duplicated */"
            } else {
                ""
            }
        )
        .unwrap();
    }
}

const MAX_METADATA: usize = 65_536;
/// The listing reads at most `MAX_METADATA` bytes of a signature blob.
const BLOB_TOO_LONG: Error = Error::Unsupported("metadata blob longer than the IL listing limit");
/// The listing reads at most `MAX_METADATA` UTF-16 units of a name or string.
const TEXT_TOO_LONG: Error = Error::Unsupported("metadata text longer than the IL listing limit");
/// The reported text length kept growing across the bounded retries.
const TEXT_CHANGED: Error = Error::InvalidNativeData("metadata text changed size between reads");

// All native reads below are private and run only inside the il_listing gate.
struct Resolver<'a> {
    import: &'a sys::IMetaDataImport2,
    remaining: usize,
}
impl Resolver<'_> {
    fn name(&mut self, token: u32, depth: usize) -> String {
        if depth >= 32 || self.remaining == 0 {
            return format!("0x{token:08x} unresolved: resolution limit");
        }
        self.remaining -= 1;
        self.resolve(token, depth + 1)
            .unwrap_or_else(|e| format!("0x{token:08x} unresolved: {e}"))
    }

    fn resolve(&mut self, token: u32, depth: usize) -> Result<String> {
        // SAFETY: the callback and operation guard keep this import live.
        if unsafe { self.import.IsValidToken(token) } == 0 || token & 0x00ff_ffff == 0 {
            return Err(Error::InvalidInput("invalid metadata token"));
        }
        let mut parent = 0;
        let mut blob = ptr::null();
        let mut length = 0;
        match token >> 24 {
            0x02 => {
                let mut flags = 0;
                let name = read_text(true, |buffer, capacity, count| {
                    // SAFETY: validated TypeDef; initialized output slots and buffer of capacity units.
                    check(unsafe {
                        self.import.GetTypeDefProps(
                            token,
                            buffer,
                            capacity,
                            count,
                            &mut flags,
                            ptr::null_mut(),
                        )
                    })
                })?;
                if flags & 7 >= 2 {
                    // SAFETY: valid nested TypeDef and writable enclosing-token output.
                    check(unsafe { self.import.GetNestedClassProps(token, &mut parent) })?;
                    Ok(format!(
                        "{}/{}",
                        self.name(parent, depth),
                        name.escape_debug()
                    ))
                } else {
                    Ok(name.escape_debug().to_string())
                }
            }
            0x01 => {
                let name = read_text(true, |buffer, capacity, count| {
                    // SAFETY: validated TypeRef and initialized scope/name outputs.
                    check(unsafe {
                        self.import
                            .GetTypeRefProps(token, &mut parent, buffer, capacity, count)
                    })
                })?;
                if parent >> 24 == 0x01 {
                    Ok(format!(
                        "{}/{}",
                        self.name(parent, depth),
                        name.escape_debug()
                    ))
                } else {
                    Ok(name.escape_debug().to_string())
                }
            }
            0x04 | 0x06 | 0x0a => {
                let name = read_text(true, |buffer, capacity, count| {
                    // SAFETY: dispatch uses the validated token's exact table. Every
                    // requested output is writable; optional outputs are null. Blobs
                    // are copied below before leaving this guarded metadata scope.
                    check(unsafe {
                        match token >> 24 {
                            0x04 => self.import.GetFieldProps(
                                token,
                                &mut parent,
                                buffer,
                                capacity,
                                count,
                                ptr::null_mut(),
                                &mut blob,
                                &mut length,
                                ptr::null_mut(),
                                ptr::null_mut(),
                                ptr::null_mut(),
                            ),
                            0x06 => self.import.GetMethodProps(
                                token,
                                &mut parent,
                                buffer,
                                capacity,
                                count,
                                ptr::null_mut(),
                                &mut blob,
                                &mut length,
                                ptr::null_mut(),
                                ptr::null_mut(),
                            ),
                            _ => self.import.GetMemberRefProps(
                                token,
                                &mut parent,
                                buffer,
                                capacity,
                                count,
                                &mut blob,
                                &mut length,
                            ),
                        }
                    })
                })?;
                // SAFETY: successful metadata query returns this live signature blob.
                let signature = unsafe { copy_blob(blob, length) }?;
                Ok(format!(
                    "{}::{} {}",
                    self.name(parent, depth),
                    name.escape_debug(),
                    self.signature(&signature, depth)
                ))
            }
            0x11 | 0x1b | 0x2b => {
                // SAFETY: exact validated signature/TypeSpec/MethodSpec token and
                // initialized native output slots; borrowed blob is copied immediately.
                check(unsafe {
                    match token >> 24 {
                        0x11 => self.import.GetSigFromToken(token, &mut blob, &mut length),
                        0x1b => self
                            .import
                            .GetTypeSpecFromToken(token, &mut blob, &mut length),
                        _ => self.import.GetMethodSpecProps(
                            token,
                            &mut parent,
                            &mut blob,
                            &mut length,
                        ),
                    }
                })?;
                // SAFETY: successful query returned a blob in this live metadata scope.
                let bytes = unsafe { copy_blob(blob, length) }?;
                match token >> 24 {
                    0x1b => {
                        // A TypeSpec contains a type expression without a signature
                        // header. FIELD adds that header for the bounded parser.
                        let mut field = vec![6];
                        field.extend_from_slice(&bytes);
                        Ok(self.signature(&field, depth))
                    }
                    0x2b => Ok(format!(
                        "{} {}",
                        self.name(parent, depth),
                        self.signature(&bytes, depth)
                    )),
                    _ => Ok(format!(
                        "{}; sig: {}",
                        self.signature(&bytes, depth),
                        hex(&bytes)
                    )),
                }
            }
            0x70 => read_text(false, |buffer, capacity, count| {
                // SAFETY: validated user-string token; initialized writable UTF16
                // storage. GetUserString's length excludes a terminator and can
                // contain NUL, so the length is used instead of scanning for NUL.
                check(unsafe { self.import.GetUserString(token, buffer, capacity, count) })
            })
            .map(|value| format!("{value:?}")),
            0x1a => read_text(true, |buffer, capacity, count| {
                // SAFETY: validated ModuleRef and initialized name/count storage.
                check(unsafe {
                    self.import
                        .GetModuleRefProps(token, buffer, capacity, count)
                })
            })
            .map(|name| name.escape_debug().to_string()),
            _ => Err(Error::Unsupported("diagnostic token kind")),
        }
    }

    fn signature(&mut self, bytes: &[u8], depth: usize) -> String {
        match Signature::parse(bytes) {
            Ok(Signature::Method(m)) => format!(
                "({}) -> {}",
                self.types(&m.parameters, depth),
                self.ty(&m.return_type, depth)
            ),
            Ok(Signature::Field(t)) => self.ty(&t, depth),
            Ok(Signature::Locals(types)) => format!(
                "({})",
                types
                    .iter()
                    .enumerate()
                    .map(|(i, t)| format!("[{i}] {}", self.ty(t, depth)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Ok(Signature::MethodInstantiation(types)) => format!("<{}>", self.types(&types, depth)),
            Err(_) => format!("unresolved signature: {}", hex(bytes)),
        }
    }
    fn types(&mut self, types: &[TypeSignature], depth: usize) -> String {
        types
            .iter()
            .map(|t| self.ty(t, depth))
            .collect::<Vec<_>>()
            .join(", ")
    }
    fn ty(&mut self, ty: &TypeSignature, depth: usize) -> String {
        if depth >= 32 || self.remaining == 0 {
            return "<resolution limit>".into();
        }
        self.remaining -= 1;
        let depth = depth + 1;
        match ty {
            TypeSignature::Primitive(tag) => match tag {
                1 => "void",
                2 => "bool",
                3 => "char",
                4 => "int8",
                5 => "uint8",
                6 => "int16",
                7 => "uint16",
                8 => "int32",
                9 => "uint32",
                10 => "int64",
                11 => "uint64",
                12 => "float32",
                13 => "float64",
                14 => "string",
                22 => "typedref",
                24 => "native int",
                25 => "native uint",
                28 => "object",
                _ => return format!("ELEMENT_TYPE_0x{tag:02x}"),
            }
            .into(),
            TypeSignature::Class { token, .. } => self.name(token.as_raw(), depth),
            TypeSignature::Pointer(t) => format!("{}*", self.ty(t, depth)),
            TypeSignature::ByRef(t) => format!("{}&", self.ty(t, depth)),
            TypeSignature::Vector(t) => format!("{}[]", self.ty(t, depth)),
            TypeSignature::Array {
                element,
                rank,
                sizes,
                lower_bounds,
            } => format!(
                "{}[rank={rank}, sizes={sizes:?}, lower={lower_bounds:?}]",
                self.ty(element, depth)
            ),
            TypeSignature::GenericParameter { method, index } => {
                format!("{}{index}", if *method { "!!" } else { "!" })
            }
            TypeSignature::GenericInstance {
                token, arguments, ..
            } => format!(
                "{}<{}>",
                self.name(token.as_raw(), depth),
                self.types(arguments, depth)
            ),
            TypeSignature::FunctionPointer(m) => format!(
                "methodptr ({}) -> {}",
                self.types(&m.parameters, depth),
                self.ty(&m.return_type, depth)
            ),
            TypeSignature::Modifier {
                required,
                token,
                element,
            } => format!(
                "{} mod{}({})",
                self.ty(element, depth),
                if *required { "req" } else { "opt" },
                self.name(token.as_raw(), depth)
            ),
            TypeSignature::Pinned(t) => format!("{} pinned", self.ty(t, depth)),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::new();
    for byte in bytes {
        write!(text, "{byte:02x}").unwrap();
    }
    text
}

// Caller must supply the pointer/length from a successful live metadata query.
unsafe fn copy_blob(pointer: *const u8, length: u32) -> Result<Vec<u8>> {
    let length = length as usize;
    if length == 0 {
        return Ok(Vec::new());
    }
    if pointer.is_null() {
        return Err(Error::InvalidNativeData("metadata blob pointer is null"));
    }
    if length > MAX_METADATA {
        return Err(BLOB_TOO_LONG);
    }
    // SAFETY: caller guarantees the returned metadata blob is readable for length
    // bytes through this copy. u8 has alignment 1; length is bounded above.
    Ok(unsafe { std::slice::from_raw_parts(pointer, length) }.to_vec())
}

fn read_text(
    terminated: bool,
    mut query: impl FnMut(*mut u16, u32, *mut u32) -> Result,
) -> Result<String> {
    let mut buffer = vec![0; 256];
    for attempt in 0..2 {
        let mut length = 0;
        query(buffer.as_mut_ptr(), buffer.len() as u32, &mut length)?;
        let length = length as usize;
        if length <= buffer.len() {
            let text = &buffer[..length];
            let text = if terminated {
                text.strip_suffix(&[0]).unwrap_or(text)
            } else {
                text
            };
            return Ok(String::from_utf16_lossy(text));
        }
        if length > MAX_METADATA {
            return Err(TEXT_TOO_LONG);
        }
        if attempt != 0 {
            return Err(TEXT_CHANGED);
        }
        buffer
            .try_reserve_exact(length - buffer.len())
            .map_err(|_| Error::native(sys::E_OUTOFMEMORY))?;
        buffer.resize(length, 0);
    }
    Err(TEXT_CHANGED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::il::*;
    use crate::{Error, ModuleId, Token};

    fn caller() -> MethodInfo {
        MethodInfo {
            module_id: ModuleId::from_raw(1),
            token: Token::from_raw(0x0600_0001),
            name: "Target".into(),
            type_name: "Example.Program".into(),
            signature: vec![0, 0, 1],
        }
    }

    #[test]
    fn branch_switch_and_prefix_offsets_use_code_bytes() {
        // volatile.; ldsfld; switch(IL_0014, IL_0007); br.s IL_0000; ret
        let mut body = vec![94, 0xfe, 0x13, 0x7e, 1, 0, 0, 4, 0x45, 2, 0, 0, 0];
        body.extend(0i32.to_le_bytes());
        body.extend((-13i32).to_le_bytes());
        body.extend([0x2b, 0xea, 0x2a]);
        let method = Method::parse(&body).unwrap();
        let names = HashMap::from([(0x0400_0001, "Example.Program::Count int32".into())]);
        let text = listing("Before", &method, &caller(), &[], &names).unwrap();
        assert!(text.starts_with("Before Example.Program::Target (0x06000001)\n.maxstack 8"));
        assert!(text.contains("IL_0000: volatile."));
        assert!(text.contains("IL_0002: ldsfld 0x04000001 /* Example.Program::Count int32 */"));
        assert!(text.contains("IL_0007: switch (IL_0014, IL_0007)"));
        assert!(text.contains("IL_0014: br.s IL_0000"));
        assert!(text.contains("IL_0017: // end of code"));
        assert_eq!(destination(2, -5), "IL_<negative:-3>");
    }

    #[test]
    fn all_operand_kinds_are_readable_and_missing_tokens_survive() {
        let mut method = Method::parse(&[6, 0x2a]).unwrap();
        let instructions = [
            (Opcode::NOP, Operand::InlineNone),
            (Opcode::LDARG_S, Operand::ShortInlineVar(255)),
            (Opcode::LDARG, Operand::InlineVar(300)),
            (
                Opcode::LDC_I4_S,
                Operand::ShortInlineI(SingleByte::Signed(-10)),
            ),
            (
                Opcode::UNALIGNED,
                Operand::ShortInlineI(SingleByte::Unsigned(4)),
            ),
            (Opcode::LDC_I4, Operand::InlineI(-1234)),
            (Opcode::LDC_I8, Operand::InlineI8(i64::MIN)),
            (Opcode::LDC_R4, Operand::ShortInlineR(1.5)),
            (Opcode::LDC_R8, Operand::InlineR(-2.5)),
            (
                Opcode::CALL,
                Operand::InlineMethod(Token::from_raw(0x0a00_0001)),
            ),
            (
                Opcode::CALLI,
                Operand::InlineSig(Token::from_raw(0x1100_0001)),
            ),
            (
                Opcode::BOX,
                Operand::InlineType(Token::from_raw(0x0100_0001)),
            ),
            (
                Opcode::LDSTR,
                Operand::InlineString(Token::from_raw(0x7000_0001)),
            ),
            (
                Opcode::LDSFLD,
                Operand::InlineField(Token::from_raw(0x0400_0001)),
            ),
            (
                Opcode::LDTOKEN,
                Operand::InlineTok(Token::from_raw(0x0200_0001)),
            ),
            (Opcode::BR, Operand::InlineBrTarget(0)),
            (Opcode::SWITCH, Operand::InlineSwitch(2, vec![0])),
        ];
        method.instructions = instructions
            .into_iter()
            .map(|(opcode, operand)| Instruction { opcode, operand })
            .collect();
        let names = HashMap::from([(0x7000_0001, format!("{:?}", "a\0\n\"🦀"))]);
        let text = listing("After", &method, &caller(), &[], &names).unwrap();
        for expected in [
            "ldarg.s 255",
            "ldarg 300",
            "ldc.i4.s -10",
            "unaligned. 4",
            "ldc.i4 -1234",
            "ldc.i8 -9223372036854775808",
            "ldc.r4 1.5",
            "ldc.r8 -2.5",
            "call 0x0a000001 /* unresolved */",
            "calli 0x11000001",
            "box 0x01000001",
            r#""a\0\n\"🦀""#,
            "ldsfld 0x04000001",
            "ldtoken 0x02000001",
            "invalid switch count 2",
        ] {
            assert!(text.contains(expected), "missing {expected}: {text}");
        }
    }

    #[test]
    fn unrepresentable_small_and_fat_regions_retain_all_raw_clause_information() {
        let mut method = Method::parse(&[6, 0x2a]).unwrap();
        method.header = MethodHeader::fat(true, true, 3, 1, Token::from_raw(0x1100_0001));
        let flags = [0, 1, 2, 4, 8];
        method.sections.push(Section::SmallSection(
            SmallSectionHeader {
                is_eh_table: true,
                more_sects: true,
                data_size: 64,
            },
            flags
                .into_iter()
                .map(|flag| SmallSectionClause {
                    flag: CorExceptionFlag::from_bits_retain(flag),
                    try_offset: 0,
                    try_length: 4,
                    handler_offset: 8,
                    handler_length: 2,
                    class_token_or_filter_offset: if flag == 1 { 4 } else { 0x0100_0001 },
                })
                .collect(),
        ));
        let normalized = clauses(&method);
        let names = HashMap::from([
            (0x0100_0001, "System.Exception".into()),
            (0x1100_0001, "([0] int32); sig: 070108".into()),
        ]);
        let small = listing("EH", &method, &caller(), &normalized, &names).unwrap();
        assert!(small.contains("// EH ranges cannot form nested instruction-aligned blocks"));
        assert_eq!(small.matches(".try IL_0000 to IL_0004").count(), 5);
        for expected in [
            "catch 0x01000001 /* System.Exception */",
            "filter IL_0004",
            "finally",
            "fault",
            "handler IL_0008 to IL_000a",
            "/* duplicated */",
            ".locals 0x11000001 /* ([0] int32); sig: 070108 */",
        ] {
            assert!(small.contains(expected), "missing {expected}: {small}");
        }
        method.sections = vec![Section::FatSection(
            FatSectionHeader {
                is_eh_table: true,
                more_sects: false,
                data_size: 124,
            },
            normalized,
        )];
        assert_eq!(
            listing("EH", &method, &caller(), &clauses(&method), &names).unwrap(),
            small
        );
    }

    fn nop_method(length: u8) -> Method {
        let mut bytes = vec![0; usize::from(length) + 1];
        bytes[0] = (length << 2) | 2;
        Method::parse(&bytes).unwrap()
    }

    fn clause(
        flags: u8,
        protected: std::ops::Range<u32>,
        handler: std::ops::Range<u32>,
        token: u32,
    ) -> FatSectionClause {
        FatSectionClause {
            flag: CorExceptionFlag::from_bits_retain(flags),
            try_offset: protected.start,
            try_length: protected.end - protected.start,
            handler_offset: handler.start,
            handler_length: handler.end - handler.start,
            class_token_or_filter_offset: token,
        }
    }

    #[test]
    fn nested_catches_share_one_try_and_finally_closes_at_code_end() {
        let method = nop_method(10);
        let clauses = [
            clause(8, 1..3, 5..7, 0x0100_0002),
            clause(2, 0..7, 7..10, 0),
            clause(0, 1..3, 3..5, 0x0100_0001),
        ];
        let names = HashMap::from([
            (0x0100_0001, "System.ArgumentException".into()),
            (0x0100_0002, "System.Exception".into()),
        ]);
        let text = listing("EH", &method, &caller(), &clauses, &names).unwrap();
        assert_eq!(
            text,
            concat!(
                "EH Example.Program::Target (0x06000001)\n.maxstack 8\n",
                "  .try { // IL_0000 to IL_0007\n",
                "    IL_0000: nop\n",
                "    .try { // IL_0001 to IL_0003\n",
                "      IL_0001: nop\n",
                "      IL_0002: nop\n",
                "    }\n",
                "    .catch 0x01000001 /* System.ArgumentException */ { // IL_0003 to IL_0005\n",
                "      IL_0003: nop\n",
                "      IL_0004: nop\n",
                "    }\n",
                "    .catch 0x01000002 /* System.Exception */ /* duplicated */ { // IL_0005 to IL_0007\n",
                "      IL_0005: nop\n",
                "      IL_0006: nop\n",
                "    }\n",
                "  }\n",
                "  .finally { // IL_0007 to IL_000a\n",
                "    IL_0007: nop\n",
                "    IL_0008: nop\n",
                "    IL_0009: nop\n",
                "  }\n",
                "  IL_000a: // end of code\n",
            )
        );
        // EH table order does not determine brace order or change indentation.
        let reversed: Vec<_> = clauses.into_iter().rev().collect();
        assert_eq!(
            listing("EH", &method, &caller(), &reversed, &names).unwrap(),
            text
        );
    }

    #[test]
    fn filter_and_fault_handle_simultaneous_open_and_close_boundaries() {
        let method = nop_method(12);
        let clauses = [clause(1, 0..2, 4..10, 2), clause(4, 0..10, 10..12, 0)];
        let text = listing("EH", &method, &caller(), &clauses, &HashMap::new()).unwrap();
        assert!(text.contains(
            "  .try { // IL_0000 to IL_000a\n    .try { // IL_0000 to IL_0002\n      IL_0000: nop"
        ));
        assert!(text.contains("    }\n    .filter { // IL_0002 to IL_0004\n      IL_0002: nop"));
        assert!(text.contains("    }\n    .handler { // IL_0004 to IL_000a\n      IL_0004: nop"));
        assert!(text.contains("    }\n  }\n  .fault { // IL_000a to IL_000c\n    IL_000a: nop"));
        assert!(text.ends_with("    IL_000b: nop\n  }\n  IL_000c: // end of code\n"));
    }

    #[test]
    fn crossing_ambiguous_empty_overflowing_and_unaligned_regions_fall_back_without_braces() {
        let method = nop_method(12);
        let cases = [
            vec![clause(2, 0..5, 5..8, 0), clause(4, 2..6, 8..12, 0)], // crossing
            vec![clause(0, 0..4, 4..8, 1), clause(0, 0..4, 4..8, 2)],  // same handler
            vec![clause(2, 0..0, 4..8, 0)],
            vec![clause(2, 0..4, 4..13, 0)], // outside code
            vec![clause(3, 0..4, 4..8, 0)],  // invalid kind
            vec![FatSectionClause {
                handler_length: u32::MAX,
                ..clause(2, 0..4, 4..8, 0)
            }],
            vec![clause(1, 0..4, 4..8, 9)], // reversed filter range
        ];
        for clauses in cases {
            let text = listing("EH", &method, &caller(), &clauses, &HashMap::new()).unwrap();
            assert!(text.contains("raw clauses follow."), "{text}");
            assert!(!text.contains('{'), "{text}");
            assert_eq!(text.matches(": nop").count(), 12);
        }
        // ldc.i4 spans offsets 0..5; offset 1 is inside its operand, not a boundary.
        let method = Method::parse(&[26, 0x20, 0, 0, 0, 0, 0x2a]).unwrap();
        let text = listing(
            "EH",
            &method,
            &caller(),
            &[clause(2, 0..1, 1..6, 0)],
            &HashMap::new(),
        )
        .unwrap();
        assert!(text.contains("raw clauses follow."));
        assert!(!text.contains('{'));
    }

    #[test]
    fn text_reads_resize_once_preserve_nuls_and_escape_at_rendering() {
        let original = format!("{}\0🦀\n", "x".repeat(300));
        let units: Vec<_> = original.encode_utf16().collect();
        let mut attempts = 0;
        let result = read_text(false, |buffer, capacity, count| {
            attempts += 1;
            // SAFETY: read_text supplies capacity initialized units and a count slot;
            // the source has the min length copied, with no overlapping storage.
            unsafe {
                *count = units.len() as u32;
                ptr::copy_nonoverlapping(
                    units.as_ptr(),
                    buffer,
                    units.len().min(capacity as usize),
                );
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(attempts, 2);
        assert_eq!(result, original);
        let result = read_text(true, |buffer, _, count| {
            // SAFETY: helper provides at least 256 initialized units and a count slot.
            unsafe {
                *buffer = 0xd800;
                *buffer.add(1) = 0;
                *count = 2;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(result, "�");
        assert_eq!(
            read_text(false, |_, capacity, count| {
                // SAFETY: helper provides writable count storage.
                unsafe {
                    *count = capacity + 1;
                }
                Ok(())
            }),
            Err(TEXT_CHANGED)
        );
        assert_eq!(
            read_text(false, |_, _, count| {
                // SAFETY: helper provides writable count storage.
                unsafe {
                    *count = MAX_METADATA as u32 + 1;
                }
                Ok(())
            }),
            Err(TEXT_TOO_LONG)
        );
        assert_eq!(
            read_text(false, |_, _, _| Err(Error::native(-1))),
            Err(Error::native(-1))
        );
    }
}
