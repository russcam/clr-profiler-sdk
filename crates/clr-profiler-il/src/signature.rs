// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Bounded ECMA-335 signature parsing and encoding. Token existence and generic
//! constraints require metadata resolution and are intentionally outside this module.
use crate::{Error, ErrorKind, Token, compress_data, uncompress_data};

/// The deepest nesting of types that a signature may have here.
const DEPTH: usize = 64;
/// The tag of a local-variable signature.
const LOCALS: u8 = 7;
/// The `ELEMENT_TYPE_VOID` tag.
const VOID: u8 = 0x01;
/// The most locals that a signature may state (ECMA-335 II.23.2.6).
const MOST_LOCALS: usize = 0xfffe;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
/// An owned type expression decoded from an ECMA-335 signature.
///
/// Tokens are decoded to full metadata tokens but are not resolved against a module.
pub enum TypeSignature {
    /// A primitive `ELEMENT_TYPE_*` tag, including `VOID` where the parser permits it.
    Primitive(u8),
    /// A class or value type identified by a decoded TypeDef, TypeRef or TypeSpec token.
    Class {
        /// Whether the signature uses `ELEMENT_TYPE_VALUETYPE` rather than `CLASS`.
        value_type: bool,
        /// Decoded metadata token, meaningful only in the signature's metadata scope.
        token: Token,
    },
    /// An unmanaged pointer to the enclosed type.
    Pointer(Box<Self>),
    /// A managed by-reference type.
    ByRef(Box<Self>),
    /// A single-dimensional, zero-based array (`SZARRAY`).
    Vector(Box<Self>),
    /// A general array with an explicit rank and optional dimension bounds.
    Array {
        /// The enclosed element type.
        element: Box<Self>,
        /// Number of array dimensions.
        rank: u32,
        /// Sizes of the leading dimensions whose sizes are specified.
        sizes: Vec<u32>,
        /// Signed lower bounds of the leading dimensions with explicit bounds.
        lower_bounds: Vec<i32>,
    },
    /// A reference to a type (`VAR`) or method (`MVAR`) generic parameter.
    GenericParameter {
        /// True for a method parameter, false for a type parameter.
        method: bool,
        /// Zero-based index in the relevant generic parameter list.
        index: u32,
    },
    /// A generic type instantiated with the supplied type arguments.
    GenericInstance {
        /// Whether the signature uses `ELEMENT_TYPE_VALUETYPE` rather than `CLASS`.
        value_type: bool,
        /// Decoded metadata token, meaningful only in the signature's metadata scope.
        token: Token,
        /// Type arguments in generic parameter order.
        arguments: Vec<Self>,
    },
    /// A function pointer carrying its calling convention and method signature.
    FunctionPointer(Box<MethodSignature>),
    /// A required or optional custom modifier applied to a type expression.
    Modifier {
        /// True for `CMOD_REQD`, false for `CMOD_OPT`.
        required: bool,
        /// Decoded metadata token, meaningful only in the signature's metadata scope.
        token: Token,
        /// The enclosed element type.
        element: Box<Self>,
    },
    /// A pinned local variable type.
    Pinned(Box<Self>),
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
/// An owned method or function-pointer signature, without metadata or stack verification.
pub struct MethodSignature {
    /// Raw calling convention byte, including generic, `HASTHIS` and `EXPLICITTHIS` bits.
    pub calling_convention: u8,
    /// Number of generic method parameters, or zero for a nongeneric signature.
    pub generic_parameters: u32,
    /// Return type, which may be the primitive `VOID` tag.
    pub return_type: TypeSignature,
    /// Parameter types in declaration order; the implicit `this` is not included.
    pub parameters: Vec<TypeSignature>,
    /// Index of the first optional vararg parameter when a sentinel is present.
    pub sentinel: Option<usize>,
}
impl MethodSignature {
    /// Whether the method returns nothing: its return type is `void`, which custom
    /// modifiers may precede.
    ///
    /// ```
    /// use clr_profiler_il::Signature;
    /// // static void (), and static int32 ()
    /// let Signature::Method(nothing) = Signature::parse(&[0x00, 0x00, 0x01])? else {
    ///     unreachable!()
    /// };
    /// let Signature::Method(number) = Signature::parse(&[0x00, 0x00, 0x08])? else {
    ///     unreachable!()
    /// };
    /// assert!(nothing.returns_void() && !number.returns_void());
    /// # Ok::<(), clr_profiler_il::Error>(())
    /// ```
    pub fn returns_void(&self) -> bool {
        let mut return_type = &self.return_type;
        while let TypeSignature::Modifier { element, .. } = return_type {
            return_type = element;
        }
        *return_type == TypeSignature::Primitive(VOID)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
/// An owned top-level metadata signature. Use [`Self::parse`] to decode an entire blob.
pub enum Signature {
    /// A method definition, reference, call-site or function-pointer signature.
    Method(MethodSignature),
    /// A field signature containing one field type.
    Field(TypeSignature),
    /// A local-variable signature in local slot order.
    Locals(Vec<TypeSignature>),
    /// Type arguments of an instantiated generic method (`MethodSpec`).
    MethodInstantiation(Vec<TypeSignature>),
}
impl Signature {
    /// Parse the entire blob, rejecting trailing bytes, truncation and nesting >64.
    ///
    /// This checks binary structure, not token existence or CLR type compatibility.
    /// Malformed input returns [`ErrorKind::InvalidSignature`] with the offset at which
    /// decoding stopped, which is at or just after the element that could not be decoded.
    ///
    /// ```
    /// use clr_profiler_il::{Signature, TypeSignature};
    /// let Signature::Method(method) = Signature::parse(&[0x00, 0x00, 0x08])? else {
    ///     unreachable!()
    /// };
    /// assert!(method.parameters.is_empty());
    /// assert_eq!(method.return_type, TypeSignature::Primitive(0x08)); // Int32
    /// # Ok::<(), clr_profiler_il::Error>(())
    /// ```
    pub fn parse(blob: &[u8]) -> Result<Self, Error> {
        let mut reader = Reader { blob, position: 0 };
        let tag = reader.byte()?;
        let value = match tag {
            6 => Self::Field(reader.ty(0, false, false)?),
            LOCALS => {
                let count = reader.count()?;
                Self::Locals(reader.types(count, 0, true)?)
            }
            10 => {
                let count = reader.count()?;
                Self::MethodInstantiation(reader.types(count, 0, false)?)
            }
            _ => Self::Method(reader.method(tag, 0)?),
        };
        if reader.position != blob.len() {
            return Err(reader.invalid());
        }
        Ok(value)
    }

    /// Encode the signature as the blob that [`Self::parse`] reads it from.
    ///
    /// Every number is written in its shortest form, as compilers write it. A blob that
    /// was parsed is therefore encoded as it was unless it spent more bytes on a number
    /// than the number needs, and it always parses as the same signature.
    ///
    /// ```
    /// use clr_profiler_il::{MethodSignature, Signature, TypeSignature};
    /// // static void (int32)
    /// let method = Signature::Method(MethodSignature {
    ///     calling_convention: 0x00,
    ///     generic_parameters: 0,
    ///     return_type: TypeSignature::Primitive(0x01),
    ///     parameters: vec![TypeSignature::Primitive(0x08)],
    ///     sentinel: None,
    /// });
    /// assert_eq!(method.to_bytes()?, [0x00, 0x01, 0x01, 0x08]);
    /// # Ok::<(), clr_profiler_il::Error>(())
    /// ```
    ///
    /// # Errors
    /// [`ErrorKind::InvalidSignature`] for a value that [`Self::parse`] returns for no
    /// blob. The fields are public, so a value can say what no signature does: a
    /// primitive tag that is not one, a token of a table that a signature cannot name,
    /// `void` as a parameter, a pinned type outside a local-variable signature, a number
    /// too large for its encoding, or types nested more deeply than the parser reads.
    pub fn to_bytes(&self) -> Result<Vec<u8>, Error> {
        let mut writer = Writer { blob: Vec::new() };
        match self {
            Self::Method(method) => writer.method(method, 0)?,
            Self::Field(field) => {
                writer.blob.push(6);
                writer.ty(field, 0)?;
            }
            Self::Locals(types) => {
                writer.blob.push(LOCALS);
                writer.types(types, 0)?;
            }
            Self::MethodInstantiation(types) => {
                writer.blob.push(10);
                writer.types(types, 0)?;
            }
        }
        // The parser says what a signature is, so that the two cannot disagree: a value
        // is one when its encoding reads back as the value.
        if Self::parse(&writer.blob).as_ref() != Ok(self) {
            return Err(ErrorKind::InvalidSignature.into());
        }
        Ok(writer.blob)
    }
}

/// The local-variable signature of a method body, to which locals can be added.
///
/// A method body names the types of its locals with the token of a signature in its
/// header. Code that needs a local of its own in an existing body has to give the body a
/// new signature: that of the body with the local after it, so that the locals of the
/// body keep their indices. This type builds that blob. Defining a token for it is a
/// metadata operation, and [`MethodEditor::set_local_signature`] gives the body the
/// token.
///
/// The types of the existing locals are kept byte for byte and never encoded again.
///
/// Whether the runtime clears a local before the method starts is a flag of the body
/// and not of the signature: see [`MethodEditor::initializes_locals`]. A local that is
/// read before it is written needs the flag, or code that writes to it first.
///
/// ```
/// use clr_profiler_il::{LocalSignature, Signature, TypeSignature};
///
/// // The locals of a body: one int32.
/// let mut locals = LocalSignature::parse(&[0x07, 0x01, 0x08])?;
/// // static string (), the signature of the method that the body belongs to.
/// let Signature::Method(method) = Signature::parse(&[0x00, 0x00, 0x0e])? else {
///     unreachable!()
/// };
/// // A local to hold what the method returns, and one more int64.
/// assert_eq!(locals.push_result(&method)?, Some(1));
/// assert_eq!(locals.push(&TypeSignature::Primitive(0x0a))?, 2);
/// assert_eq!(locals.to_bytes(), [0x07, 0x03, 0x08, 0x0e, 0x0a]);
/// # Ok::<(), clr_profiler_il::Error>(())
/// ```
///
/// [`MethodEditor::set_local_signature`]: crate::MethodEditor::set_local_signature
/// [`MethodEditor::initializes_locals`]: crate::MethodEditor::initializes_locals
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct LocalSignature {
    count: usize,
    /// The encoded types of the locals, one after another.
    types: Vec<u8>,
}

impl LocalSignature {
    /// The signature of a body that has no locals.
    pub fn new() -> Self {
        Self::default()
    }

    /// Read the local-variable signature of a body from its blob.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidSignature`] for a blob that [`Signature::parse`] rejects, for
    /// a signature of another kind, and for one with more locals than an instruction
    /// can name.
    pub fn parse(blob: &[u8]) -> Result<Self, Error> {
        let Signature::Locals(locals) = Signature::parse(blob)? else {
            return Err(ErrorKind::InvalidSignature.at(0));
        };
        if locals.len() > MOST_LOCALS {
            return Err(ErrorKind::InvalidSignature.at(1));
        }
        // The blob parsed, so the count follows the tag.
        let (_, counted) = uncompress_data(&blob[1..]).ok_or(ErrorKind::InvalidSignature.at(1))?;
        Ok(Self {
            count: locals.len(),
            types: blob[1 + counted..].to_vec(),
        })
    }

    /// How many locals the signature has.
    pub fn len(&self) -> usize {
        self.count
    }

    /// Whether the signature has no locals.
    ///
    /// A body without locals names no signature: do not define a token for an empty
    /// one.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Add a local of the given type after the others, and return its index, which is
    /// what `ldloc`, `stloc` and `ldloca` name it by.
    ///
    /// Tokens in the type have to be tokens of the module that the body is in.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidSignature`] when the type is not one that a local can have,
    /// as [`Signature::to_bytes`] describes, or when the signature is full.
    pub fn push(&mut self, local: &TypeSignature) -> Result<u16, Error> {
        if self.count >= MOST_LOCALS {
            return Err(ErrorKind::InvalidSignature.into());
        }
        let mut writer = Writer {
            blob: vec![LOCALS, 1],
        };
        // A local is one level down from its signature, where the parser reads it.
        writer.ty(local, 1)?;
        match Signature::parse(&writer.blob) {
            Ok(Signature::Locals(read)) if read.as_slice() == std::slice::from_ref(local) => {}
            _ => return Err(ErrorKind::InvalidSignature.into()),
        }
        self.types.extend_from_slice(&writer.blob[2..]);
        self.count += 1;
        // The count is at most `MOST_LOCALS`, so the index fits.
        Ok((self.count - 1) as u16)
    }

    /// Add a local that can hold what a method returns, and return its index: `None`,
    /// and no local, for a method that returns nothing.
    ///
    /// This is the local that [`MethodEditor::wrap_in_try_finally`] needs. `method` has
    /// to be the signature of the method that the body belongs to, so that the tokens
    /// and the generic parameters in its return type mean the same in the body.
    ///
    /// # Errors
    /// Those of [`Self::push`].
    ///
    /// [`MethodEditor::wrap_in_try_finally`]: crate::MethodEditor::wrap_in_try_finally
    pub fn push_result(&mut self, method: &MethodSignature) -> Result<Option<u16>, Error> {
        if method.returns_void() {
            return Ok(None);
        }
        self.push(&method.return_type).map(Some)
    }

    /// Encode the signature as a blob to define a token for.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut blob = vec![LOCALS];
        // No more than `MOST_LOCALS` locals are accepted, which a count can state.
        blob.extend(compress_data(self.count as u32).unwrap_or_default());
        blob.extend_from_slice(&self.types);
        blob
    }
}

/// Writes what [`Reader`] reads, element for element.
struct Writer {
    blob: Vec<u8>,
}
impl Writer {
    fn unsigned(&mut self, value: u32) -> Result<(), Error> {
        let bytes = compress_data(value).ok_or(ErrorKind::InvalidSignature)?;
        self.blob.extend(bytes);
        Ok(())
    }
    fn count(&mut self, count: usize) -> Result<(), Error> {
        self.unsigned(u32::try_from(count).map_err(|_| ErrorKind::InvalidSignature)?)
    }
    /// A signed integer: its two's complement in 7, 14 or 29 bits, rotated left by one
    /// so that the sign is the lowest bit, in one, two or four bytes (ECMA-335 II.23.2).
    fn signed(&mut self, value: i32) -> Result<(), Error> {
        let (bits, width) = match value {
            -0x40..=0x3f => (6, 1),
            -0x2000..=0x1fff => (13, 2),
            -0x1000_0000..=0x0fff_ffff => (28, 4),
            _ => return Err(ErrorKind::InvalidSignature.into()),
        };
        let rotated = ((value as u32) & ((1 << bits) - 1)) << 1 | u32::from(value < 0);
        // The width says how many bits the reader takes the sign from, so it is the
        // width of the range and not the shortest that holds the rotated number.
        match width {
            1 => self.blob.push(rotated as u8),
            2 => self
                .blob
                .extend([0x80 | (rotated >> 8) as u8, rotated as u8]),
            _ => self.blob.extend([
                0xc0 | (rotated >> 24) as u8,
                (rotated >> 16) as u8,
                (rotated >> 8) as u8,
                rotated as u8,
            ]),
        }
        Ok(())
    }
    /// A TypeDef, TypeRef or TypeSpec token as a coded index.
    fn token(&mut self, token: Token) -> Result<(), Error> {
        let tag = match token.table() {
            0x02 => 0,
            0x01 => 1,
            0x1b => 2,
            _ => return Err(ErrorKind::InvalidSignature.into()),
        };
        self.unsigned((token.as_raw() & 0x00ff_ffff) << 2 | tag)
    }
    fn types(&mut self, types: &[TypeSignature], depth: usize) -> Result<(), Error> {
        self.count(types.len())?;
        types.iter().try_for_each(|ty| self.ty(ty, depth + 1))
    }
    fn method(&mut self, method: &MethodSignature, depth: usize) -> Result<(), Error> {
        if depth > DEPTH {
            return Err(ErrorKind::InvalidSignature.into());
        }
        self.blob.push(method.calling_convention);
        if method.calling_convention & 0x10 != 0 {
            self.unsigned(method.generic_parameters)?;
        }
        self.count(method.parameters.len())?;
        self.ty(&method.return_type, depth + 1)?;
        for (index, parameter) in method.parameters.iter().enumerate() {
            if method.sentinel == Some(index) {
                self.blob.push(0x41);
            }
            self.ty(parameter, depth + 1)?;
        }
        Ok(())
    }
    fn ty(&mut self, ty: &TypeSignature, depth: usize) -> Result<(), Error> {
        // The reader stops here too, and a value can be nested without end.
        if depth > DEPTH {
            return Err(ErrorKind::InvalidSignature.into());
        }
        match ty {
            TypeSignature::Primitive(tag) => self.blob.push(*tag),
            TypeSignature::Class { value_type, token } => {
                self.blob.push(if *value_type { 0x11 } else { 0x12 });
                self.token(*token)?;
            }
            TypeSignature::Pointer(element) => {
                self.blob.push(0x0f);
                self.ty(element, depth + 1)?;
            }
            TypeSignature::ByRef(element) => {
                self.blob.push(0x10);
                self.ty(element, depth + 1)?;
            }
            TypeSignature::Vector(element) => {
                self.blob.push(0x1d);
                self.ty(element, depth + 1)?;
            }
            TypeSignature::Array {
                element,
                rank,
                sizes,
                lower_bounds,
            } => {
                self.blob.push(0x14);
                self.ty(element, depth + 1)?;
                self.unsigned(*rank)?;
                self.count(sizes.len())?;
                sizes.iter().try_for_each(|size| self.unsigned(*size))?;
                self.count(lower_bounds.len())?;
                lower_bounds
                    .iter()
                    .try_for_each(|bound| self.signed(*bound))?;
            }
            TypeSignature::GenericParameter { method, index } => {
                self.blob.push(if *method { 0x1e } else { 0x13 });
                self.unsigned(*index)?;
            }
            TypeSignature::GenericInstance {
                value_type,
                token,
                arguments,
            } => {
                self.blob.push(0x15);
                self.blob.push(if *value_type { 0x11 } else { 0x12 });
                self.token(*token)?;
                self.types(arguments, depth)?;
            }
            TypeSignature::FunctionPointer(method) => {
                self.blob.push(0x1b);
                self.method(method, depth + 1)?;
            }
            TypeSignature::Modifier {
                required,
                token,
                element,
            } => {
                self.blob.push(if *required { 0x1f } else { 0x20 });
                self.token(*token)?;
                self.ty(element, depth + 1)?;
            }
            TypeSignature::Pinned(element) => {
                self.blob.push(0x45);
                self.ty(element, depth + 1)?;
            }
        }
        Ok(())
    }
}
struct Reader<'a> {
    blob: &'a [u8],
    position: usize,
}
impl Reader<'_> {
    /// A signature failure at the offset where decoding stopped.
    fn invalid(&self) -> Error {
        ErrorKind::InvalidSignature.at(self.position)
    }
    fn byte(&mut self) -> Result<u8, Error> {
        let value = *self.blob.get(self.position).ok_or(self.invalid())?;
        self.position += 1;
        Ok(value)
    }
    fn unsigned(&mut self) -> Result<u32, Error> {
        let (value, bytes) = uncompress_data(&self.blob[self.position..]).ok_or(self.invalid())?;
        self.position += bytes;
        Ok(value)
    }
    fn signed(&mut self) -> Result<i32, Error> {
        let start = self.position;
        let value = self.unsigned()?;
        let bits = match self.position - start {
            1 => 6,
            2 => 13,
            4 => 28,
            _ => return Err(self.invalid()),
        };
        let decoded = (value >> 1) as i32;
        Ok(if value & 1 == 0 {
            decoded
        } else {
            decoded | (!0i32 << bits)
        })
    }
    fn count(&mut self) -> Result<usize, Error> {
        let count = self.unsigned()? as usize;
        if count > self.blob.len() - self.position {
            return Err(self.invalid());
        }
        Ok(count)
    }
    fn token(&mut self) -> Result<Token, Error> {
        let coded = self.unsigned()?;
        let table = match coded & 3 {
            0 => 0x02000000,
            1 => 0x01000000,
            2 => 0x1b000000,
            _ => return Err(self.invalid()),
        };
        let rid = coded >> 2;
        if rid == 0 || rid > 0xffffff {
            return Err(self.invalid());
        }
        Ok(Token::from_raw(table | rid))
    }
    fn types(
        &mut self,
        count: usize,
        depth: usize,
        local: bool,
    ) -> Result<Vec<TypeSignature>, Error> {
        (0..count)
            .map(|_| self.ty(depth + 1, false, local))
            .collect()
    }
    fn method(&mut self, convention: u8, depth: usize) -> Result<MethodSignature, Error> {
        if depth > DEPTH
            || convention & 0x80 != 0
            || !matches!(convention & 15, 0..=5 | 8 | 9 | 11)
            || convention & 0x40 != 0 && convention & 0x20 == 0
        {
            return Err(self.invalid());
        }
        let generic_parameters = if convention & 0x10 != 0 {
            self.unsigned()?
        } else {
            0
        };
        let count = self.count()?;
        let return_type = self.ty(depth + 1, true, false)?;
        let mut parameters = Vec::new();
        let mut sentinel = None;
        for index in 0..count {
            if self.blob.get(self.position) == Some(&0x41) {
                if sentinel.is_some() || !matches!(convention & 15, 5 | 11) {
                    return Err(self.invalid());
                }
                self.position += 1;
                sentinel = Some(index);
            }
            parameters.push(self.ty(depth + 1, false, false)?);
        }
        Ok(MethodSignature {
            calling_convention: convention,
            generic_parameters,
            return_type,
            parameters,
            sentinel,
        })
    }
    fn ty(&mut self, depth: usize, allow_void: bool, local: bool) -> Result<TypeSignature, Error> {
        if depth > DEPTH {
            return Err(self.invalid());
        }
        let tag = self.byte()?;
        Ok(match tag {
            VOID if allow_void => TypeSignature::Primitive(tag),
            2..=14 | 0x16 | 0x18 | 0x19 | 0x1c => TypeSignature::Primitive(tag),
            0x0f => TypeSignature::Pointer(Box::new(self.ty(depth + 1, true, false)?)),
            0x10 => TypeSignature::ByRef(Box::new(self.ty(depth + 1, false, false)?)),
            0x11 | 0x12 => TypeSignature::Class {
                value_type: tag == 0x11,
                token: self.token()?,
            },
            0x13 | 0x1e => TypeSignature::GenericParameter {
                method: tag == 0x1e,
                index: self.unsigned()?,
            },
            0x1d => TypeSignature::Vector(Box::new(self.ty(depth + 1, false, false)?)),
            0x14 => {
                let element = Box::new(self.ty(depth + 1, false, false)?);
                let rank = self.unsigned()?;
                if rank == 0 {
                    return Err(self.invalid());
                }
                let n = self.count()?;
                if n > rank as usize {
                    return Err(self.invalid());
                }
                let sizes = (0..n).map(|_| self.unsigned()).collect::<Result<_, _>>()?;
                let n = self.count()?;
                if n > rank as usize {
                    return Err(self.invalid());
                }
                let lower_bounds = (0..n).map(|_| self.signed()).collect::<Result<_, _>>()?;
                TypeSignature::Array {
                    element,
                    rank,
                    sizes,
                    lower_bounds,
                }
            }
            0x15 => {
                let kind = self.byte()?;
                if !matches!(kind, 0x11 | 0x12) {
                    return Err(self.invalid());
                }
                let token = self.token()?;
                let n = self.count()?;
                TypeSignature::GenericInstance {
                    value_type: kind == 0x11,
                    token,
                    arguments: self.types(n, depth, false)?,
                }
            }
            0x1b => {
                let convention = self.byte()?;
                TypeSignature::FunctionPointer(Box::new(self.method(convention, depth + 1)?))
            }
            0x1f | 0x20 => {
                let token = self.token()?;
                TypeSignature::Modifier {
                    required: tag == 0x1f,
                    token,
                    element: Box::new(self.ty(depth + 1, allow_void, local)?),
                }
            }
            0x45 if local => TypeSignature::Pinned(Box::new(self.ty(depth + 1, false, false)?)),
            _ => return Err(self.invalid()),
        })
    }
}
