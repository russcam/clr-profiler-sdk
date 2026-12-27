// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Compare named CLR profiling constants with a supplied or pinned corprof.idl.
//!
//! The JSON report lists incorrect and missing values. This read-only audit does
//! not regenerate declarations or modify the vendor pin.
use super::text::{Ordered, line_number, read_text, squash, uncomment};
use crate::Result;
use std::{collections::HashMap, path::Path};

/// The report and whether any value is missing or incorrect.
pub(crate) struct Audit {
    pub(crate) report: String,
    pub(crate) differences: bool,
}

/// Python 3 hard keywords and singleton constants, which are not usable names.
const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

/// Parse an unsigned Python integer literal (`0x`, `0o`, `0b`, decimal, `_` separators).
pub(super) fn parse_int(literal: &str) -> Option<i128> {
    let (radix, digits) = match literal.get(..2).map(str::to_ascii_lowercase).as_deref() {
        Some("0x") => (16, &literal[2..]),
        Some("0o") => (8, &literal[2..]),
        Some("0b") => (2, &literal[2..]),
        _ => (10, literal),
    };
    let underscores_valid = if radix == 10 {
        !digits.starts_with('_') && !digits.ends_with('_') && !digits.contains("__")
    } else {
        // The prefix may be followed by one separator: 0x_ff is valid Python.
        let rest = digits.strip_prefix('_').unwrap_or(digits);
        !rest.is_empty() && !rest.starts_with('_') && !rest.ends_with('_') && !rest.contains("__")
    };
    let cleaned: String = digits.chars().filter(|&digit| digit != '_').collect();
    if !underscores_valid
        || cleaned.is_empty()
        || !cleaned.chars().all(|digit| digit.is_digit(radix))
        // Decimal literals cannot have leading zeros unless the value is zero.
        || (radix == 10 && cleaned.starts_with('0') && cleaned.chars().any(|digit| digit != '0'))
    {
        return None;
    }
    i128::from_str_radix(&cleaned, radix).ok()
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Integer(i128),
    Name(String),
    Symbol(char),
}

fn tokens(expression: &str) -> std::result::Result<Vec<Token>, String> {
    let characters: Vec<(usize, char)> = expression.char_indices().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while let Some(&(start, character)) = characters.get(index) {
        index += 1;
        if character == ' ' {
            continue;
        }
        // Python comments run to the end of the line; squashed input is one line.
        if character == '#' {
            break;
        }
        if matches!(character, '(' | ')' | '|' | '-') {
            tokens.push(Token::Symbol(character));
            continue;
        }
        let word = |character: char| character.is_alphanumeric() || character == '_';
        if !word(character) {
            return Err(format!(
                "unsupported syntax {character:?} in {expression:?}"
            ));
        }
        // Numbers absorb adjacent identifier characters and dots so Rust suffixes
        // such as 1u32 or floats fail exactly as Python's tokenizer rejects them.
        let numeric = character.is_ascii_digit();
        while characters
            .get(index)
            .is_some_and(|&(_, next)| word(next) || (numeric && next == '.'))
        {
            index += 1;
        }
        let end = characters
            .get(index)
            .map_or(expression.len(), |&(end, _)| end);
        let text = &expression[start..end];
        if numeric {
            tokens.push(Token::Integer(parse_int(text).ok_or_else(|| {
                format!("invalid integer literal {text:?} in {expression:?}")
            })?));
        } else if KEYWORDS.contains(&text) {
            return Err(format!("unsupported name {text:?} in {expression:?}"));
        } else {
            tokens.push(Token::Name(text.to_string()));
        }
    }
    Ok(tokens)
}

struct Parser<'a> {
    tokens: Vec<Token>,
    position: usize,
    names: &'a HashMap<String, i128>,
}

impl Parser<'_> {
    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.position).cloned();
        self.position += 1;
        token
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position)
    }

    /// `or := unary ('|' unary)*`
    fn or(&mut self) -> std::result::Result<i128, String> {
        let mut value = self.unary()?;
        while self.peek() == Some(&Token::Symbol('|')) {
            self.position += 1;
            value |= self.unary()?;
        }
        Ok(value)
    }

    /// `unary := '-' unary | INTEGER | NAME | '(' or ')'`
    fn unary(&mut self) -> std::result::Result<i128, String> {
        match self.next() {
            Some(Token::Symbol('-')) => self
                .unary()?
                .checked_neg()
                .ok_or_else(|| "integer overflow".to_string()),
            Some(Token::Integer(value)) => Ok(value),
            Some(Token::Name(name)) => self
                .names
                .get(&name)
                .copied()
                .ok_or_else(|| format!("unknown name {name}")),
            Some(Token::Symbol('(')) => {
                let value = self.or()?;
                match self.next() {
                    Some(Token::Symbol(')')) => Ok(value),
                    other => Err(format!("expected ')', found {other:?}")),
                }
            }
            other => Err(format!("unexpected {other:?}")),
        }
    }
}

/// Evaluate the expression subset the audit accepts: integer literals, known
/// names, unary minus, bitwise OR and parentheses; everything else is an error.
fn value(expression: &str, names: &HashMap<String, i128>) -> std::result::Result<i128, String> {
    let mut parser = Parser {
        tokens: tokens(&squash(expression))?,
        position: 0,
        names,
    };
    let value = parser.or()?;
    match parser.peek() {
        None => Ok(value),
        Some(token) => Err(format!("unexpected {token:?} in {expression:?}")),
    }
}

/// Python `hex()`.
fn hex(value: i128) -> String {
    if value < 0 {
        format!("-0x{:x}", value.unsigned_abs())
    } else {
        format!("{value:#x}")
    }
}

/// A JSON value with insertion-ordered objects, printed like Python's
/// `json.dumps(value, indent=2)`.
enum Json {
    Integer(i128),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

fn json_string(text: &str) -> String {
    let mut output = String::from('"');
    for character in text.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\u{8}' => output.push_str("\\b"),
            '\u{c}' => output.push_str("\\f"),
            character if character.is_ascii() && !character.is_ascii_control() => {
                output.push(character);
            }
            '\u{7f}' => output.push(character),
            character => {
                let mut units = [0; 2];
                for unit in character.encode_utf16(&mut units) {
                    output.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    output.push('"');
    output
}

impl Json {
    fn write(&self, output: &mut String, level: usize) {
        let indent = |level: usize| "  ".repeat(level);
        match self {
            Json::Integer(value) => output.push_str(&value.to_string()),
            Json::String(text) => output.push_str(&json_string(text)),
            Json::Array(items) if items.is_empty() => output.push_str("[]"),
            Json::Object(entries) if entries.is_empty() => output.push_str("{}"),
            Json::Array(items) => {
                output.push('[');
                for (index, item) in items.iter().enumerate() {
                    output.push_str(if index == 0 { "\n" } else { ",\n" });
                    output.push_str(&indent(level + 1));
                    item.write(output, level + 1);
                }
                output.push('\n');
                output.push_str(&indent(level));
                output.push(']');
            }
            Json::Object(entries) => {
                output.push('{');
                for (index, (key, item)) in entries.iter().enumerate() {
                    output.push_str(if index == 0 { "\n" } else { ",\n" });
                    output.push_str(&indent(level + 1));
                    output.push_str(&json_string(key));
                    output.push_str(": ");
                    item.write(output, level + 1);
                }
                output.push('\n');
                output.push_str(&indent(level));
                output.push('}');
            }
        }
    }
}

struct Incorrect {
    enumeration: String,
    rust: i128,
    native: i128,
    native_line: usize,
    rust_line: usize,
}

/// Audit Rust constants in clr-profiler-sys against the enums in `idl`.
pub(crate) fn audit(root: &Path, idl: &Path) -> Result<Audit> {
    let source = read_text(idl)?;
    let clean = uncomment(&source);
    let rust_path = root.join("crates/clr-profiler-sys/src/ffi.rs");
    let rust = read_text(&rust_path)?;
    let mut enums: Ordered<String, Ordered<String, i128>> = Ordered::default();
    let mut native = HashMap::new();
    for declared in
        regex!(r"(?s)typedef\s+enum\s*(\w*)\s*\{([^{}]*)\}\s*(\w+)\s*;").captures_iter(&clean)
    {
        let mut entries = Ordered::default();
        let mut number: i128 = -1;
        for entry in declared[2].split(',') {
            let entry = super::text::strip(entry);
            if entry.is_empty() {
                continue;
            }
            let (name, expression) = match entry.split_once('=') {
                Some((name, expression)) => (super::text::strip(name), Some(expression)),
                None => (entry, None),
            };
            number = match expression {
                Some(expression) => value(expression, &native)
                    .map_err(|error| format!("{}: {name}: {error}", idl.display()))?,
                None => number.checked_add(1).ok_or("enum value overflow")?,
            };
            native.insert(name.to_string(), number);
            entries.insert(name.to_string(), number);
        }
        enums.insert(declared[3].to_string(), entries);
    }
    let mut actual = HashMap::new();
    for constant in
        regex!(r"(?s)(?:pub\s+)?const\s+(\w+)\s*(?::[^=;]+)?\s*=\s*(.*?);").captures_iter(&rust)
    {
        let name = &constant[1];
        let expression = regex!(r"(?:Self|COR_PRF_HIGH_MONITOR)::").replace_all(&constant[2], "");
        let expression = regex!(r"\.bits(?:\(\))?").replace_all(&expression, "");
        let expression = regex!(r"Self\((.*?)\)").replace_all(&expression, "${1}");
        match value(&expression, &actual) {
            Ok(number) => {
                actual.insert(name.to_string(), number);
            }
            Err(error) if native.contains_key(name) => {
                return Err(format!("{}: {name}: {error}", rust_path.display()).into());
            }
            Err(_) => {}
        }
    }
    let mut missing: Ordered<String, Vec<(String, i128)>> = Ordered::default();
    let mut incorrect: Ordered<String, Incorrect> = Ordered::default();
    for (enumeration, entries) in enums.iter() {
        for (name, &expected) in entries.iter() {
            match actual.get(name) {
                None => missing
                    .get_or_default(enumeration.clone())
                    .push((name.clone(), expected)),
                Some(&rust_value) if rust_value != expected => {
                    let native_offset = source
                        .find(name.as_str())
                        .ok_or_else(|| format!("{name} not found in {}", idl.display()))?;
                    let rust_offset = rust
                        .find(&format!("const {name}"))
                        .ok_or_else(|| format!("const {name} not found in ffi.rs"))?;
                    incorrect.insert(
                        name.clone(),
                        Incorrect {
                            enumeration: enumeration.clone(),
                            rust: rust_value,
                            native: expected,
                            native_line: line_number(&source, native_offset),
                            rust_line: line_number(&rust, rust_offset),
                        },
                    );
                }
                Some(_) => {}
            }
        }
    }
    let missing_count = missing
        .iter()
        .map(|(_, values)| values.len())
        .sum::<usize>();
    let differences = !missing.is_empty() || !incorrect.is_empty();
    let report = Json::Object(vec![
        ("enum_count".into(), Json::Integer(enums.len() as i128)),
        (
            "native_value_count".into(),
            Json::Integer(native.len() as i128),
        ),
        ("missing_count".into(), Json::Integer(missing_count as i128)),
        (
            "missing".into(),
            Json::Object(
                missing
                    .iter()
                    .map(|(enumeration, values)| {
                        let values = values
                            .iter()
                            .map(|(name, value)| {
                                Json::Array(vec![Json::String(name.clone()), Json::Integer(*value)])
                            })
                            .collect();
                        (enumeration.clone(), Json::Array(values))
                    })
                    .collect(),
            ),
        ),
        (
            "incorrect".into(),
            Json::Object(
                incorrect
                    .iter()
                    .map(|(name, entry)| {
                        let fields = vec![
                            ("enum".into(), Json::String(entry.enumeration.clone())),
                            ("rust".into(), Json::String(hex(entry.rust))),
                            ("native".into(), Json::String(hex(entry.native))),
                            (
                                "native_line".into(),
                                Json::Integer(entry.native_line as i128),
                            ),
                            ("rust_line".into(), Json::Integer(entry.rust_line as i128)),
                        ];
                        (name.clone(), Json::Object(fields))
                    })
                    .collect(),
            ),
        ),
    ]);
    let mut text = String::new();
    report.write(&mut text, 0);
    text.push('\n');
    Ok(Audit {
        report: text,
        differences,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> HashMap<String, i128> {
        HashMap::from([("A".to_string(), 0x10), ("B".to_string(), 0x01)])
    }

    #[test]
    fn evaluator_accepts_the_python_subset() {
        let names = names();
        assert_eq!(value("0x0000_0010", &names), Ok(16));
        assert_eq!(value("A | B", &names), Ok(0x11));
        assert_eq!(value("( A |\n 0b100 ) | 0o7", &names), Ok(0x17));
        assert_eq!(value("-1", &names), Ok(-1));
        assert_eq!(value("- -A", &names), Ok(0x10));
        assert_eq!(value("-A | B", &names), Ok(-0x10 | 0x01));
        assert_eq!(value("0", &names), Ok(0));
        assert_eq!(value("00", &names), Ok(0));
        assert_eq!(value("0x_1", &names), Ok(1));
        assert_eq!(value("match", &HashMap::from([("match".into(), 3)])), Ok(3));
        assert_eq!(value("A # | C", &names), Ok(0x10));
    }

    #[test]
    fn evaluator_rejects_everything_python_rejects() {
        let names = names();
        for expression in [
            "C", "1u32", "0x1u32", "01", "1_", "1__0", "0x", "1.0", "1e3", "A + B", "A & B",
            "1 << 2", "!0", "~A", "+A", "(A", "A)", "A B", "A::B", "COR(A)", "u32::MAX", "True",
            "None", "", "A,", "\"A\"",
        ] {
            assert!(value(expression, &names).is_err(), "{expression}");
        }
    }

    #[test]
    fn hex_and_json_match_python() {
        assert_eq!(hex(0), "0x0");
        assert_eq!(hex(0xeef8cc00), "0xeef8cc00");
        assert_eq!(hex(-1), "-0x1");
        let mut text = String::new();
        Json::Object(vec![
            ("empty".into(), Json::Object(Vec::new())),
            (
                "list".into(),
                Json::Array(vec![Json::Array(vec![
                    Json::String("a\"é".into()),
                    Json::Integer(-1),
                ])]),
            ),
            ("none".into(), Json::Array(Vec::new())),
        ])
        .write(&mut text, 0);
        assert_eq!(
            text,
            "{\n  \"empty\": {},\n  \"list\": [\n    [\n      \"a\\\"\\u00e9\",\n      -1\n    ]\n  ],\n  \"none\": []\n}"
        );
    }

    #[test]
    fn audit_reports_missing_and_incorrect_values_with_lines() {
        let scratch = crate::process::Scratch::new(&std::env::temp_dir()).unwrap();
        let root = scratch.path();
        std::fs::create_dir_all(root.join("crates/clr-profiler-sys/src")).unwrap();
        std::fs::write(
            root.join("crates/clr-profiler-sys/src/ffi.rs"),
            "impl X {\n    pub const FIRST: Self = Self(0x1);\n    pub const SECOND: Self = Self(Self::FIRST.bits() | 0x4);\n}\nconst OTHER: u32 = 1u32;\n",
        )
        .unwrap();
        let idl = root.join("test.idl");
        std::fs::write(
            &idl,
            "typedef enum {\n  FIRST = 0x1, // one\n  SECOND = FIRST | 0x2,\n  THIRD\n} Example;\n",
        )
        .unwrap();
        let audit = audit(root, &idl).unwrap();
        assert!(audit.differences);
        assert_eq!(
            audit.report,
            "{\n  \"enum_count\": 1,\n  \"native_value_count\": 3,\n  \"missing_count\": 1,\n  \"missing\": {\n    \"Example\": [\n      [\n        \"THIRD\",\n        4\n      ]\n    ]\n  },\n  \"incorrect\": {\n    \"SECOND\": {\n      \"enum\": \"Example\",\n      \"rust\": \"0x5\",\n      \"native\": \"0x3\",\n      \"native_line\": 3,\n      \"rust_line\": 3\n    }\n  }\n}\n"
        );
    }
}
