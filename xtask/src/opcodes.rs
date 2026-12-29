// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

use std::collections::HashSet;
use std::fmt::Write;

const TEMPLATE: &str = include_str!("../templates/opcode.rs.in");

#[derive(Debug)]
struct Opcode {
    name: String,
    mnemonic: String,
    pop: String,
    push: String,
    operand: String,
    kind: String,
    len: u8,
    first: u8,
    second: u8,
    flow: String,
}

/// Parse the declarative OPDEF subset, not arbitrary C preprocessing or expressions.
fn parse(source: &str) -> Result<Vec<Opcode>, String> {
    let source = strip_comments(source)?;
    let mut opcodes = Vec::new();
    let mut names = HashSet::new();
    let mut encodings = HashSet::new();
    let mut record = String::new();
    let mut start = 0;
    for (line_index, line) in source.lines().enumerate() {
        let line = line.trim();
        if record.is_empty() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if !line.starts_with("OPDEF") && !line.starts_with("OPALIAS") {
                return Err(format!("line {}: unexpected declaration", line_index + 1));
            }
            start = line_index + 1;
        }
        record.push_str(line);
        record.push(' ');
        if !line.contains(')') {
            continue;
        }
        let (macro_name, fields) = record
            .split_once('(')
            .ok_or_else(|| format!("line {start}: expected macro invocation"))?;
        let fields = fields
            .trim()
            .strip_suffix(')')
            .ok_or_else(|| format!("line {start}: expected closing parenthesis"))?;
        let fields: Vec<_> = fields.split(',').map(str::trim).collect();
        match macro_name.trim() {
            "OPALIAS" if fields.len() == 3 => {
                // Aliases have no distinct encoding and were not exposed by the original API.
                identifier(fields[0]).map_err(|error| format!("line {start}: {error}"))?;
                mnemonic(fields[1]).map_err(|error| format!("line {start}: {error}"))?;
                identifier(fields[2]).map_err(|error| format!("line {start}: {error}"))?;
            }
            "OPDEF" => {
                let opcode =
                    parse_opcode(&fields).map_err(|error| format!("line {start}: {error}"))?;
                if !names.insert(opcode.name.clone()) {
                    return Err(format!("line {start}: duplicate name {}", opcode.name));
                }
                if opcode.len != 0 {
                    if !encodings.insert((opcode.len, opcode.first, opcode.second)) {
                        return Err(format!(
                            "line {start}: duplicate encoding for {}",
                            opcode.name
                        ));
                    }
                    opcodes.push(opcode);
                }
            }
            other => return Err(format!("line {start}: unsupported {other} invocation")),
        }
        record.clear();
    }
    if !record.is_empty() {
        return Err(format!("line {start}: unterminated opcode declaration"));
    }
    // from_byte returns Self, so preserve a complete table, including reserved slots.
    if (0..=255).any(|byte| !encodings.contains(&(1, 0xff, byte))) {
        return Err("expected all 256 one-byte encodings, including reserved slots".into());
    }
    opcodes.sort_by_key(|opcode| (opcode.len, opcode.first, opcode.second));
    Ok(opcodes)
}

fn parse_opcode(fields: &[&str]) -> Result<Opcode, String> {
    let [
        name,
        text,
        pop,
        push,
        operand,
        kind,
        len,
        first,
        second,
        flow,
    ] = fields
    else {
        return Err(format!("OPDEF requires 10 fields, found {}", fields.len()));
    };
    let name = identifier(name)?.to_owned();
    if name.chars().any(|ch| ch.is_ascii_lowercase()) {
        return Err(format!("OPDEF name must be uppercase: {name}"));
    }
    let mnemonic = mnemonic(text)?.to_owned();
    let pop = symbol(
        &stack_expression(pop)?,
        &[
            "Pop0",
            "Pop1",
            "VarPop",
            "PopI",
            "Pop1Pop1",
            "PopIPopI",
            "PopIPopI8",
            "PopIPopR4",
            "PopIPopR8",
            "PopRef",
            "PopRefPop1",
            "PopIPop1",
            "PopRefPopI",
            "PopRefPopIPopI",
            "PopRefPopIPopI8",
            "PopRefPopIPopR4",
            "PopRefPopIPopR8",
            "PopRefPopIPopRef",
            "PopRefPopIPop1",
            "PopIPopIPopI",
        ],
    )?;
    let push = symbol(
        &stack_expression(push)?,
        &[
            "Push0",
            "Push1",
            "PushI",
            "PushRef",
            "PushI8",
            "PushR4",
            "PushR8",
            "Push1Push1",
            "VarPush",
        ],
    )?;
    let operand = symbol(
        operand,
        &[
            "InlineNone",
            "ShortInlineVar",
            "InlineVar",
            "ShortInlineI",
            "InlineI",
            "InlineI8",
            "ShortInlineR",
            "InlineR",
            "InlineMethod",
            "InlineSig",
            "ShortInlineBrTarget",
            "InlineBrTarget",
            "InlineSwitch",
            "InlineType",
            "InlineString",
            "InlineField",
            "InlineTok",
        ],
    )?;
    let kind = symbol(
        kind.strip_prefix('I')
            .ok_or("opcode kind must start with I")?,
        &["Primitive", "Macro", "ObjModel", "Internal", "Prefix"],
    )?;
    let flow = match *flow {
        "NEXT" => "Next",
        "BREAK" => "Break",
        "RETURN" => "Return",
        "BRANCH" => "Branch",
        "COND_BRANCH" => "CondBranch",
        "CALL" => "Call",
        "THROW" => "Throw",
        "META" => "Meta",
        _ => return Err(format!("unknown control flow {flow}")),
    }
    .to_owned();
    let len = byte(len)?;
    let first = byte(first)?;
    let second = byte(second)?;
    match (len, first, second) {
        (0, 0, 0) if kind == "Internal" => {} // CLR-only pseudo instructions, never serialized.
        (1, 0xff, _) | (2, 0xfe, _) => {}
        _ => {
            return Err(format!(
                "unsupported encoding for {name}: {len}, {first:#x}, {second:#x}"
            ));
        }
    }
    Ok(Opcode {
        name,
        mnemonic,
        pop,
        push,
        operand,
        kind,
        len,
        first,
        second,
        flow,
    })
}

fn identifier(value: &str) -> Result<&str, String> {
    let name = value
        .strip_prefix("CEE_")
        .ok_or_else(|| format!("invalid opcode name {value}"))?;
    if name.is_empty()
        || !name.starts_with(|ch: char| ch.is_ascii_alphabetic())
        || !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return Err(format!("invalid opcode name {value}"));
    }
    Ok(name)
}

fn mnemonic(value: &str) -> Result<&str, String> {
    let text = value
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))
        .ok_or_else(|| format!("expected quoted mnemonic, found {value}"))?;
    if text.is_empty()
        || !text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "._".contains(ch))
    {
        return Err(format!("unsupported mnemonic {value}"));
    }
    Ok(text)
}

fn symbol(value: &str, allowed: &[&str]) -> Result<String, String> {
    if allowed.contains(&value) {
        Ok(value.to_owned())
    } else {
        Err(format!("unknown opcode field {value}"))
    }
}

fn stack_expression(value: &str) -> Result<String, String> {
    let mut joined = String::new();
    for part in value.split('+').map(str::trim) {
        if part.is_empty() || !part.chars().all(|ch| ch.is_ascii_alphanumeric()) {
            return Err(format!("invalid stack expression {value}"));
        }
        joined.push_str(part);
    }
    Ok(joined)
}

fn byte(value: &str) -> Result<u8, String> {
    let parsed = match value {
        "MOOT" => return Ok(0),
        "STP1" => return Ok(0xfe),
        "REFPRE" => return Ok(0xff),
        _ => match value
            .strip_prefix("0x")
            .or_else(|| value.strip_prefix("0X"))
        {
            Some(hex) => u8::from_str_radix(hex, 16),
            None => value.parse(),
        },
    };
    parsed.map_err(|_| format!("invalid byte {value}"))
}

fn strip_comments(source: &str) -> Result<String, String> {
    let mut result = String::with_capacity(source.len());
    let mut chars = source.trim_start_matches('\u{feff}').chars().peekable();
    let mut quoted = false;
    while let Some(ch) = chars.next() {
        if ch == '"' {
            quoted = !quoted;
        }
        if !quoted && ch == '/' && chars.peek() == Some(&'/') {
            for next in chars.by_ref() {
                if next == '\n' {
                    result.push('\n');
                    break;
                }
            }
        } else if !quoted && ch == '/' && chars.peek() == Some(&'*') {
            chars.next();
            result.push(' ');
            let mut closed = false;
            while let Some(next) = chars.next() {
                if next == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    closed = true;
                    break;
                }
                if next == '\n' {
                    result.push('\n');
                }
            }
            if !closed {
                return Err("unterminated block comment".into());
            }
        } else {
            result.push(ch);
        }
    }
    if quoted {
        return Err("unterminated quoted mnemonic".into());
    }
    Ok(result)
}

pub fn generate(source: &str) -> Result<String, String> {
    let opcodes = parse(source)?;
    let mut lookups = String::from(
        "    /// Look up a single-byte table entry, including reserved encodings.\n    /// This is not instruction validation; `0xFE` requires [`Self::from_byte_pair`].\n    pub fn from_byte(byte: u8) -> Self {\n        match byte {\n",
    );
    let mut constants = String::new();
    for opcode in &opcodes {
        if opcode.len == 1 {
            writeln!(
                lookups,
                "            0x{:02X} => Self::{},",
                opcode.second, opcode.name
            )
            .unwrap();
        }
        writeln!(
            constants,
            "    /// `{}` opcode with a [`OperandParams::{}`] operand, from the pinned `opcode.def` table.",
            opcode.mnemonic, opcode.operand
        )
        .unwrap();
        if opcode.name.starts_with("UNUSED") || opcode.kind == "Internal" {
            writeln!(constants, "    /// Reserved/internal table entry; its presence does not make it valid executable IL.").unwrap();
        }
        // Writing to a String cannot fail; formatting errors are not input errors.
        writeln!(constants,
            "    pub const {}: Self = Self::new(\n        {:?}, {}, {}, {}, {}, {}, 0x{:02X}, 0x{:02X}, {},\n    );",
            opcode.name, opcode.mnemonic, opcode.pop, opcode.push, opcode.operand,
            opcode.kind, opcode.len, opcode.first, opcode.second, opcode.flow).unwrap();
    }
    lookups.push_str("        }\n    }\n    /// Look up a two-byte entry, including reserved encodings in the table.\n    /// Returns [`ErrorKind::InvalidCilOpcode`] for pairs absent from the table.\n    pub fn from_byte_pair(pair: (u8, u8)) -> Result<Self, Error> {\n        match pair {\n");
    for opcode in &opcodes {
        if opcode.len == 2 {
            writeln!(
                lookups,
                "            (0x{:02X}, 0x{:02X}) => Ok(Self::{}),",
                opcode.first, opcode.second, opcode.name
            )
            .unwrap();
        }
    }
    lookups
        .push_str("            _ => Err(ErrorKind::InvalidCilOpcode.into()),\n        }\n    }\n");
    Ok(TEMPLATE
        .replace("{{LOOKUPS}}", &lookups)
        .replace("{{OPCODES}}", &constants))
}

#[cfg(test)]
mod tests {
    use super::*;
    const SOURCE: &str = include_str!("../vendor/opcode.def");

    #[test]
    fn official_table_keeps_reserved_slots_and_excludes_pseudo_opcodes() {
        let opcodes = parse(SOURCE).unwrap();
        assert_eq!(opcodes.len(), 291);
        assert_eq!(opcodes.iter().filter(|opcode| opcode.len == 1).count(), 256);
        assert!(!opcodes.iter().any(|opcode| opcode.name == "ILLEGAL"));
        let find = |name| opcodes.iter().find(|opcode| opcode.name == name).unwrap();
        assert_eq!(find("STELEM_REF").pop, "PopRefPopIPopRef");
        assert_eq!(find("DUP").push, "Push1Push1");
        assert_eq!(find("CALLI").push, "VarPush");
        assert_eq!(find("SWITCH").operand, "InlineSwitch");
        assert_eq!(find("CONSTRAINED").kind, "Prefix");
        assert_eq!(find("UNUSED69").second, 0x19);
        // `Opcode::is_reserved` in the template goes by the mnemonic, which the table
        // gives to its reserved entries and to nothing else.
        for opcode in &opcodes {
            assert_eq!(
                opcode.name.starts_with("UNUSED"),
                opcode.mnemonic == "unused",
                "{}",
                opcode.name
            );
        }
    }

    #[test]
    fn formatting_comments_and_order_do_not_change_output() {
        let modified = SOURCE
            .replace("OPDEF(", "OPDEF (\n /* fields */ ")
            .replace("Pop1+Pop1", "Pop1 + Pop1")
            .replace('\n', "\r\n");
        assert_eq!(generate(SOURCE).unwrap(), generate(&modified).unwrap());
        let reordered = SOURCE
            .lines()
            .filter(|line| line.starts_with("OPDEF("))
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(generate(SOURCE).unwrap(), generate(&reordered).unwrap());
    }

    #[test]
    fn malformed_or_changed_contracts_are_rejected() {
        for (from, to, message) in [
            ("CEE_BREAK,", "CEE_NOP,", "duplicate name"),
            ("0x01,    BREAK", "0x00,    BREAK", "duplicate encoding"),
            ("Pop0,", "PopFuture,", "unknown opcode field"),
            ("Pop1+Pop1", "Pop1++Pop1", "invalid stack expression"),
            ("CEE_NOP,", "CEE_match,", "must be uppercase"),
            ("IPrimitive,", "IFuture,", "unknown opcode field"),
            ("0xFF,    0x00", "0x100,    0x00", "invalid byte"),
            ("0xFF,    0x00", "0xFE,    0x00", "unsupported encoding"),
            ("NEXT)", "UNKNOWN)", "unknown control flow"),
            ("\"nop\"", "nop", "expected quoted mnemonic"),
            ("Pop0,", "", "requires 10 fields"),
        ] {
            let error = generate(&SOURCE.replacen(from, to, 1)).unwrap_err();
            assert!(error.contains(message), "{from} -> {to}: {error}");
        }
        assert!(generate("").unwrap_err().contains("all 256"));
        assert!(generate("OPDEF(").unwrap_err().contains("unterminated"));
        assert!(
            generate("/* unfinished")
                .unwrap_err()
                .contains("unterminated")
        );
        assert!(
            generate("OPDEF(\"unfinished")
                .unwrap_err()
                .contains("unterminated")
        );
    }
}
