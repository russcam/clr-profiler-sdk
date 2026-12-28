// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Bounded ECMA-335 signature parsing. Token existence and generic constraints
//! require metadata resolution and are intentionally outside this parser.
use crate::{Error, ErrorKind, Token, uncompress_data};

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
            7 => {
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
        if depth > 64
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
        if depth > 64 {
            return Err(self.invalid());
        }
        let tag = self.byte()?;
        Ok(match tag {
            1 if allow_void => TypeSignature::Primitive(tag),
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
