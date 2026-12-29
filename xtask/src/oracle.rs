// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! Independent managed-oracle assertions over CLR integration logs.
//!
//! Managed fixtures print expectations decoded with reflection or PE metadata.
//! These checks compare them with profiler observations and exact execution order.
use regex::Regex;
use serde_json::{Map, Value};
use std::{collections::BTreeSet, fmt::Debug, fs, path::Path, sync::LazyLock};

type Check<T = ()> = std::result::Result<T, String>;

/// Profilers whose CLR logs have an independent managed oracle.
pub(crate) fn covers(profiler: &str) -> bool {
    matches!(
        profiler,
        "module-profiler"
            | "entry-exit-profiler"
            | "assembly-loader-profiler"
            | "coverage-profiler"
            | "handle-profiler"
            | "eventpipe-profiler"
            | "allocation-sampling-profiler"
            | "attach-profiler"
            | "enter-leave-profiler"
            | "cpu-sampling-profiler"
    )
}

/// Read a child log as strict UTF-8 with universal newlines.
pub(crate) fn read_log(log: &Path) -> crate::Result<String> {
    let bytes = fs::read(log).map_err(|e| format!("cannot read {}: {e}", log.display()))?;
    let text = String::from_utf8(bytes)
        .map_err(|e| format!("{} is not valid UTF-8: {e}", log.display()))?;
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Check one profiler log produced in `mode` (a success run or a negative control).
pub(crate) fn verify(profiler: &str, mode: &str, output: &str) -> Check {
    match (profiler, mode) {
        ("module-profiler", "success") => module_metadata(output, true),
        ("module-profiler", "summary") => module_metadata(output, false),
        ("entry-exit-profiler", "success") => entry_exit(output, true, true),
        ("entry-exit-profiler", "hook-only" | "no-hook") => {
            let hook = mode == "hook-only";
            entry_exit(output, false, hook)?;
            absent(output, "SDK_ENTRY_EXIT_INSTRUMENTED")?;
            if !hook {
                present(output, "SDK_PROBES_UNAVAILABLE")?;
            }
            Ok(())
        }
        ("assembly-loader-profiler", _) => assembly_loader(output, LoaderMode::parse(mode)?),
        ("coverage-profiler", "success") => coverage(output),
        ("handle-profiler", "success") => handles(output, true),
        ("handle-profiler", "unprofiled") => handles(output, false),
        ("eventpipe-profiler", "success") => event_pipe(output, true),
        ("eventpipe-profiler", "unprofiled") => event_pipe(output, false),
        ("allocation-sampling-profiler", "success") => allocation_sampling(output, false),
        ("allocation-sampling-profiler", "ticks") => allocation_sampling(output, true),
        ("attach-profiler", "success") => attach(output, Attach::Loaded),
        ("attach-profiler", "unattached") => attach(output, Attach::NotAsked),
        ("attach-profiler", "refused") => attach(output, Attach::Refused),
        ("enter-leave-profiler", "success") => enter_leave(output, Some("with-info")),
        ("enter-leave-profiler", "fast") => enter_leave(output, Some("fast")),
        ("enter-leave-profiler", "unprofiled") => enter_leave(output, None),
        ("cpu-sampling-profiler", "success") => cpu_sampling(output, true),
        ("cpu-sampling-profiler", "unprofiled") => cpu_sampling(output, false),
        _ => Err(format!("no {mode:?} oracle for {profiler}")),
    }
}

fn ensure(condition: bool, message: impl FnOnce() -> String) -> Check {
    if condition { Ok(()) } else { Err(message()) }
}

fn present(output: &str, marker: &str) -> Check {
    ensure(output.contains(marker), || {
        format!("missing marker {marker:?}")
    })
}

fn absent(output: &str, marker: &str) -> Check {
    ensure(!output.contains(marker), || {
        format!("unexpected marker {marker:?}")
    })
}

fn presence(output: &str, marker: &str, expected: bool) -> Check {
    if expected {
        present(output, marker)
    } else {
        absent(output, marker)
    }
}

fn pattern(source: &str) -> Check<Regex> {
    Regex::new(source).map_err(|e| format!("invalid oracle pattern {source:?}: {e}"))
}

fn group<'h>(captures: &regex::Captures<'h>, index: usize) -> &'h str {
    captures.get(index).map_or("", |m| m.as_str())
}

/// Python `str.splitlines()` over text whose newlines were already normalized.
fn lines(output: &str) -> Vec<&str> {
    let breaks = |c: char| {
        matches!(
            c,
            '\n' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}'
        )
    };
    let mut lines: Vec<_> = output.split(breaks).collect();
    if output.is_empty() || output.ends_with(breaks) {
        lines.pop();
    }
    lines
}

/// Python `int(text, 16)` for the signed, optionally `0x`-prefixed values in logs.
fn hex(text: &str) -> Check<i64> {
    let trimmed = text.trim();
    let (negative, unsigned) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let digits = unsigned
        .strip_prefix("0x")
        .or_else(|| unsigned.strip_prefix("0X"))
        .unwrap_or(unsigned);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("invalid hexadecimal value {text:?}"));
    }
    let value = i64::from_str_radix(digits, 16)
        .map_err(|e| format!("hexadecimal value {text:?} is out of range: {e}"))?;
    Ok(if negative { -value } else { value })
}

/// Python `len(bytes.fromhex(text))`: whitespace may separate, never split, bytes.
fn hex_len(text: &str) -> Check<usize> {
    let mut count = 0;
    let mut chars = text.chars();
    while let Some(high) = chars.next() {
        if matches!(high, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c') {
            continue;
        }
        let low = chars.next();
        if !high.is_ascii_hexdigit() || !low.is_some_and(|l| l.is_ascii_hexdigit()) {
            return Err(format!("invalid instruction bytes {text:?}"));
        }
        count += 1;
    }
    Ok(count)
}

/// Python truthiness of a decoded JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) => value.as_f64().is_some_and(|n| n != 0.0),
        Some(Value::String(value)) => !value.is_empty(),
        Some(Value::Array(value)) => !value.is_empty(),
        Some(Value::Object(value)) => !value.is_empty(),
    }
}

fn excerpt(value: &impl Debug) -> String {
    let text = format!("{value:?}");
    if text.chars().count() <= 240 {
        return text;
    }
    let mut short: String = text.chars().take(240).collect();
    short.push_str("...");
    short
}

fn item<T: Debug>(value: Option<&T>) -> String {
    value.map_or_else(|| "<none>".into(), excerpt)
}

/// Compare sequences and report the first difference with both lengths.
fn same<T: PartialEq + Debug>(what: &str, observed: &[T], expected: &[T]) -> Check {
    if observed == expected {
        return Ok(());
    }
    let index = observed
        .iter()
        .zip(expected)
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| observed.len().min(expected.len()));
    Err(format!(
        "{what} differs at item {index}: observed {}, expected {} ({} observed, {} expected items)",
        item(observed.get(index)),
        item(expected.get(index)),
        observed.len(),
        expected.len()
    ))
}

fn object_difference(observed: &Map<String, Value>, expected: &Map<String, Value>) -> String {
    let keys: BTreeSet<_> = observed.keys().chain(expected.keys()).collect();
    keys.into_iter()
        .filter(|key| observed.get(*key) != expected.get(*key))
        .map(|key| {
            format!(
                "{key}: observed {}, expected {}",
                item(observed.get(key)),
                item(expected.get(key))
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Parse `key=value` fields of a native assembly snapshot line like the oracle JSON.
fn fields(line: &str) -> Check<Map<String, Value>> {
    static FIELD: LazyLock<Check<Regex>> =
        LazyLock::new(|| pattern(r#"(\w+)=("[^"]*"|\[[^\]]*\]|\S+)"#));
    let regex = FIELD.as_ref().map_err(Clone::clone)?;
    let mut values = Map::new();
    for captures in regex.captures_iter(line) {
        values.insert(
            group(&captures, 1).to_owned(),
            Value::String(group(&captures, 2).to_owned()),
        );
    }
    values.remove("module");
    let inner = |text: &str| {
        let mut chars = text.chars();
        chars.next();
        chars.next_back();
        chars.as_str().to_owned()
    };
    for (name, value) in &mut values {
        let Value::String(text) = value else {
            continue;
        };
        match name.as_str() {
            "name" | "culture" => *text = inner(text),
            "public_key" | "key" | "hash" => *text = inner(text).replace(", ", ""),
            "token" | "flags" | "hash_algorithm" => {
                *value = Value::from(hex(text).map_err(|e| format!("{name} in {line:?}: {e}"))?);
            }
            _ => {}
        }
    }
    Ok(values)
}

/// Lines matching `(?m)^{prefix}.+$`: the prefix plus at least one character.
fn records<'h>(output: &'h str, prefix: &str) -> Vec<&'h str> {
    output
        .split('\n')
        .filter(|line| {
            line.strip_prefix(prefix)
                .is_some_and(|rest| !rest.is_empty())
        })
        .collect()
}

/// Compare full manifests and reference rows to independent managed PE decoding.
fn assembly_metadata(output: &str) -> Check {
    let expected = lines(output)
        .into_iter()
        .filter_map(|line| line.strip_prefix("ASSEMBLY_EXPECTED="))
        .map(|json| {
            serde_json::from_str::<Value>(json)
                .map_err(|e| format!("invalid ASSEMBLY_EXPECTED JSON: {e}"))
        })
        .collect::<Check<Vec<_>>>()?;
    ensure(expected.len() == 3, || {
        format!(
            "missing assembly metadata expectations: observed {} ASSEMBLY_EXPECTED lines, expected 3",
            expected.len()
        )
    })?;
    present(output, "ASSEMBLY_METADATA_UNLOADED=1")?;
    let scope = pattern(r#"SDK_METADATA module=(\S+) name="[^"]+" mvid=(\S+)"#)?;
    let scopes: Vec<_> = scope
        .captures_iter(output)
        .map(|c| (group(&c, 1), group(&c, 2).to_lowercase()))
        .collect();
    for assembly in &expected {
        let object = assembly
            .as_object()
            .ok_or("ASSEMBLY_EXPECTED is not a JSON object")?;
        let name = object
            .get("name")
            .map_or_else(String::new, Value::to_string);
        let mvid = object
            .get("mvid")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("ASSEMBLY_EXPECTED for {name} has no string mvid"))?;
        let references = object
            .get("references")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("ASSEMBLY_EXPECTED for {name} has no references array"))?;
        let manifest: Map<String, Value> = object
            .iter()
            .filter(|(key, _)| !matches!(key.as_str(), "mvid" | "references"))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let modules: Vec<_> = scopes
            .iter()
            .filter(|(_, value)| value == mvid)
            .map(|(module, _)| *module)
            .collect();
        ensure(!modules.is_empty(), || {
            format!("no callback metadata for assembly {name} (mvid {mvid})")
        })?;
        for module in modules {
            let manifests = records(output, &format!("SDK_ASSEMBLY module={module} "));
            ensure(manifests.len() == 1, || {
                format!(
                    "expected one SDK_ASSEMBLY line for module {module} ({name}), observed {}",
                    manifests.len()
                )
            })?;
            let observed = fields(manifests[0])?;
            ensure(observed == manifest, || {
                format!(
                    "assembly manifest of {name} (module {module}) differs from managed PE decoding: {}",
                    object_difference(&observed, &manifest)
                )
            })?;
            let rows = records(output, &format!("SDK_ASSEMBLY_REF module={module} "));
            let count = references.len();
            let summary = format!("SDK_ASSEMBLY_REFS module={module} count={count}");
            ensure(output.split('\n').any(|line| line == summary), || {
                format!(
                    "missing {summary:?} for {name}; managed PE decoding found {count} \
                         references, the profiler printed {} rows",
                    rows.len()
                )
            })?;
            let mut keyed = rows
                .into_iter()
                .map(|row| {
                    let fields = fields(row)?;
                    let token = fields
                        .get("token")
                        .and_then(Value::as_i64)
                        .ok_or_else(|| format!("SDK_ASSEMBLY_REF has no token: {row:?}"))?;
                    Ok((token, fields))
                })
                .collect::<Check<Vec<_>>>()?;
            keyed.sort_by_key(|(token, _)| *token);
            ensure(keyed.len() == count, || {
                format!(
                    "observed {} SDK_ASSEMBLY_REF rows for module {module} ({name}), expected {count} from managed PE decoding",
                    keyed.len()
                )
            })?;
            for (index, ((_, observed), expected)) in keyed.iter().zip(references).enumerate() {
                let expected = expected
                    .as_object()
                    .ok_or("assembly reference expectation is not a JSON object")?;
                ensure(observed == expected, || {
                    format!(
                        "assembly reference {index} of {name} (module {module}) differs from managed PE decoding: {}",
                        object_difference(observed, expected)
                    )
                })?;
            }
        }
    }
    // Require buffers, all key kinds, and more than one enumeration batch.
    let synthetic = &expected[2];
    let culture = synthetic.get("culture");
    ensure(culture.and_then(Value::as_str) == Some("en-US"), || {
        format!(
            "synthetic assembly culture: observed {}, expected \"en-US\"",
            item(culture)
        )
    })?;
    let name = synthetic
        .get("name")
        .and_then(Value::as_str)
        .ok_or("synthetic assembly has no name")?;
    let units = name.encode_utf16().count() * 2;
    ensure(units > 400, || {
        format!("synthetic assembly name is {units} UTF-16 bytes, expected more than 400")
    })?;
    let references = synthetic
        .get("references")
        .and_then(Value::as_array)
        .ok_or("synthetic assembly has no references")?;
    for row in references {
        let length = row
            .get("name")
            .and_then(Value::as_str)
            .map_or(0, |name| name.chars().count());
        ensure(length > 300, || {
            format!("synthetic reference name has {length} characters, expected more than 300")
        })?;
    }
    ensure(references.len() == 70, || {
        format!(
            "synthetic assembly has {} references, expected 70",
            references.len()
        )
    })?;
    let kinds: BTreeSet<_> = references
        .iter()
        .map(|row| match row.get("key_kind") {
            Some(Value::String(kind)) => kind.clone(),
            other => item(other),
        })
        .collect();
    let expected_kinds: BTreeSet<_> = ["none", "token", "public_key"].map(String::from).into();
    ensure(kinds == expected_kinds, || {
        format!("synthetic reference key kinds: observed {kinds:?}, expected {expected_kinds:?}")
    })?;
    ensure(references.iter().all(|row| truthy(row.get("hash"))), || {
        "every synthetic reference needs a non-empty hash".into()
    })?;
    let signed = &expected[1];
    ensure(
        truthy(signed.get("public_key")) && !truthy(signed.get("references")),
        || {
            format!(
                "second assembly needs a public key and no references: public_key {}, references {}",
                item(signed.get("public_key")),
                item(signed.get("references"))
            )
        },
    )
}

/// Compare native snapshots to reflection from the independently executing fixture.
fn module_metadata(output: &str, details: bool) -> Check {
    assembly_metadata(output)?;
    let expected = pattern(
        r"MODULE_EXPECTED name=(\S+) mvid=(\S+) metadata_version=(\S+) token=(\S+) types=(\d+)",
    )?;
    let expected = expected
        .captures(output)
        .ok_or("missing managed module metadata expectations (MODULE_EXPECTED)")?;
    let (name, mvid, version, token, count) = (
        group(&expected, 1),
        group(&expected, 2).to_lowercase(),
        group(&expected, 3),
        group(&expected, 4),
        group(&expected, 5),
    );
    let observed = pattern(
        r#"SDK_METADATA module=(\S+) name="([^"]+)" mvid=(\S+) metadata_version="([^"]+)" token=(\S+)"#,
    )?;
    let module = observed
        .captures_iter(output)
        .find(|c| {
            group(c, 2) == name
                && group(c, 3).to_lowercase() == mvid
                && group(c, 4) == version
                && group(c, 5) == token
        })
        .map(|c| group(&c, 1))
        .ok_or_else(|| {
            format!(
                "no native metadata snapshot matches managed reflection: {}",
                group(&expected, 0)
            )
        })?;
    let escaped = regex::escape(module);
    ensure(
        pattern(&format!(
            r#"SDK_MODULE id={escaped} name="{}" path=".+""#,
            regex::escape(name)
        ))?
        .is_match(output),
        || format!("missing SDK_MODULE id={module} name=\"{name}\" with a path"),
    )?;
    if !details {
        return ensure(
            !output.contains("SDK_TYPE ") && !output.contains("SDK_METHOD "),
            || "summary mode must not list SDK_TYPE or SDK_METHOD details".into(),
        );
    }
    let types = pattern(&format!(
        r#"SDK_TYPE module={escaped} token=(\S+) name="([^"]+)" attributes=(\S+)"#
    ))?;
    let types: Vec<_> = types
        .captures_iter(output)
        .map(|c| (group(&c, 1), group(&c, 2), group(&c, 3)))
        .collect();
    let count: usize = count
        .parse()
        .map_err(|e| format!("invalid MODULE_EXPECTED type count {count:?}: {e}"))?;
    ensure(types.len() == count, || {
        format!(
            "module {module} lists {} SDK_TYPE rows, managed reflection found {count} types",
            types.len()
        )
    })?;
    let expected_type = pattern(r"TYPE_EXPECTED name=(\S+) token=(\S+) attributes=(\S+)")?;
    let expected_type = expected_type
        .captures(output)
        .ok_or("missing managed type metadata expectation (TYPE_EXPECTED)")?;
    let (type_name, type_token, attributes) = (
        group(&expected_type, 1),
        group(&expected_type, 2),
        group(&expected_type, 3),
    );
    ensure(types.contains(&(type_token, type_name, attributes)), || {
        format!("no SDK_TYPE row matches {}", group(&expected_type, 0))
    })?;
    let expected_method = pattern(r"METHOD_EXPECTED name=(\S+) token=(\S+)")?;
    let expected_method = expected_method
        .captures(output)
        .ok_or("missing managed method metadata expectation (METHOD_EXPECTED)")?;
    let (method, method_token) = (group(&expected_method, 1), group(&expected_method, 2));
    ensure(
        pattern(&format!(
            r#"SDK_METHOD module={escaped} token={} type="{}" name="{}" signature=\[00, 00, 08\]"#,
            regex::escape(method_token),
            regex::escape(type_name),
            regex::escape(method)
        ))?
        .is_match(output),
        || {
            format!(
                "no SDK_METHOD row for {type_name}::{method} ({method_token}) with signature [00, 00, 08] in module {module}"
            )
        },
    )
}

type IlRow = (String, String, String);

/// Assert exact managed execution order, not just the presence of probe logs.
fn entry_exit(output: &str, profiled: bool, hook: bool) -> Check {
    if hook {
        present(
            output,
            "DYNAMIC_PROBES_READY dynamic=True methods=2 module=",
        )?;
    } else {
        absent(output, "DYNAMIC_PROBES_READY")?;
    }
    if profiled {
        present(
            output,
            "SDK_PROBE_MODULE name=Sdk.DynamicProbes version=1.0.0.0",
        )?;
        let rewritten: Vec<_> = pattern(r"SDK_ENTRY_EXIT_INSTRUMENTED returns=(\d+)")?
            .captures_iter(output)
            .map(|c| group(&c, 1).to_owned())
            .collect();
        ensure(
            !rewritten.is_empty()
                && rewritten
                    .iter()
                    .all(|count| count.parse::<u64>().is_ok_and(|n| n >= 2)),
            || {
                format!(
                    "every SDK_ENTRY_EXIT_INSTRUMENTED needs returns>=2; observed {rewritten:?}"
                )
            },
        )?;
    }
    let mut expected = Vec::new();
    for (value, result) in [
        (-1, Some(-10)),
        (0, Some(11)),
        (1, Some(13)),
        (2, Some(17)),
        (3, Some(19)),
        (4, Some(23)),
        (5, Some(29)),
        (6, Some(31)),
        (-2, None),
        (-3, None),
    ] {
        expected.push(format!("CALL value={value}"));
        if profiled {
            expected.push("PROBE_ENTER".into());
        }
        expected.push(format!("BODY value={value}"));
        // -1 returns and -3 throws in front of the fixture's protected region.
        if value != -1 && value != -3 {
            expected.push(format!("FINALLY value={value}"));
        }
        // Exit runs however the method ends, after the handlers of the method itself.
        if profiled {
            expected.push("PROBE_EXIT".into());
        }
        match result {
            None => expected.push(format!("THROW value={value}")),
            Some(result) => expected.push(format!("RETURN value={value} result={result}")),
        }
    }
    let observed: Vec<String> = lines(output)
        .into_iter()
        .filter(|line| {
            ["CALL ", "BODY ", "FINALLY ", "RETURN ", "THROW ", "PROBE_"]
                .iter()
                .any(|prefix| line.starts_with(prefix))
        })
        .map(String::from)
        .collect();
    same("entry/exit execution order", &observed, &expected)?;
    present(output, "ENTRY_EXIT_RESULT sum=133 finally=8")?;
    let expected_il: Vec<IlRow> = pattern(r"IL_EXPECTED offset=(\S+) opcode=(\S+) bytes=(\S+)")?
        .captures_iter(output)
        .map(|c| {
            (
                group(&c, 1).to_owned(),
                group(&c, 2).to_owned(),
                group(&c, 3).to_owned(),
            )
        })
        .collect();
    ensure(!expected_il.is_empty(), || {
        "missing managed IL oracle (IL_EXPECTED)".into()
    })?;
    let decoded: Vec<(String, IlRow)> =
        pattern(r"SDK_IL phase=(\S+) offset=(\S+) opcode=(\S+) operand=.*? bytes=\[([^\]]*)\]")?
            .captures_iter(output)
            .map(|c| {
                (
                    group(&c, 1).to_owned(),
                    (
                        group(&c, 2).to_owned(),
                        group(&c, 3).to_owned(),
                        group(&c, 4).replace(", ", ""),
                    ),
                )
            })
            .collect();
    if !profiled {
        return ensure(decoded.is_empty(), || {
            format!(
                "uninstrumented controls must not dump rewritten IL; observed {} SDK_IL rows",
                decoded.len()
            )
        });
    }
    let rows = |phase: &str| -> Vec<IlRow> {
        decoded
            .iter()
            .filter(|(p, _)| p == phase)
            .map(|(_, row)| row.clone())
            .collect()
    };
    let before = rows("before");
    same(
        "decoded original IL (SDK_IL phase=before) versus managed IL_EXPECTED",
        &before,
        &expected_il,
    )?;
    let after = rows("after");
    // Enter, a leave behind each store that took the place of a ret, Exit and its
    // endfinally, and the load and the ret that every path leaves the method by.
    let count = |rows: &[IlRow], name: &str| rows.iter().filter(|row| row.1 == name).count();
    let returns = count(&before, "ret");
    ensure(after.len() == before.len() + returns + 5, || {
        format!(
            "expected an entry call, a wrapped body and one way out: {} rewritten instructions for {} original instructions with {returns} returns",
            after.len(),
            before.len()
        )
    })?;
    ensure(
        count(&after, "ret") == 1 && after.last().is_some_and(|row| row.1 == "ret"),
        || {
            format!(
                "rewritten IL must return from its last instruction only; observed {} returns and a last instruction of {}",
                count(&after, "ret"),
                item(after.last())
            )
        },
    )?;
    ensure(
        count(&after, "endfinally") == count(&before, "endfinally") + 1,
        || "rewritten IL must have one more finally handler than the original".into(),
    )?;
    let mut expected_offset = 0;
    for (offset, opcode, data) in &after {
        let actual = hex(offset)?;
        ensure(actual == expected_offset, || {
            format!(
                "rewritten {opcode} at {offset} is not contiguous: expected offset 0x{expected_offset:04x}"
            )
        })?;
        expected_offset += i64::try_from(hex_len(data)?).map_err(|e| e.to_string())?;
    }
    ensure(
        after
            .first()
            .is_some_and(|(offset, opcode, _)| offset == "0x0000" && opcode == "call"),
        || {
            format!(
                "rewritten IL must start with the entry call at 0x0000; observed {}",
                item(after.first())
            )
        },
    )?;
    ensure(
        before.iter().any(|(_, opcode, _)| opcode == "switch"),
        || "original IL must contain the switch instruction".into(),
    )?;
    let listings: Vec<_> = pattern(
        r"(?s)(Before|After) EntryExitFixture\.Program::Target \(0x[0-9a-f]+\)\n(.*?)\n\n",
    )?
    .captures_iter(output)
    .map(|c| (group(&c, 1), group(&c, 2)))
    .collect();
    let phases: Vec<_> = listings.iter().map(|(phase, _)| *phase).collect();
    same("IL listing phases", &phases, &["Before", "After"])?;
    for ((phase, listing), rows) in listings.iter().zip([&before, &after]) {
        il_listing(phase, listing, rows)?;
    }
    // The rewritten body has the locals of the original and one more, an int32 for the
    // value that Target returns, under a signature token of its own.
    let locals =
        pattern(r"(?m)^\.locals (0x11[0-9a-f]{6}) .*; sig: 07([0-9a-f]{2})([0-9a-f]*) \*/$")?;
    let signature = |listing: &str| -> Check<(String, i64, String)> {
        let c = locals
            .captures(listing)
            .ok_or("a listing lacks its .locals line")?;
        Ok((
            group(&c, 1).to_owned(),
            hex(group(&c, 2))?,
            group(&c, 3).to_owned(),
        ))
    };
    let (original, wrapped) = (signature(listings[0].1)?, signature(listings[1].1)?);
    ensure(
        wrapped.0 != original.0
            && wrapped.1 == original.1 + 1
            && wrapped.2 == original.2.clone() + "08",
        || {
            format!(
                "After listing must add one int32 local under a new token: {original:?} became {wrapped:?}"
            )
        },
    )?;
    wrapped_body(listings[1].1, original.1)
}

/// Assert the shape that wrapping gives the rewritten body: Enter in front of a
/// protected block that starts right after it, a finally handler that is the Exit call
/// and nothing else, and the load of local `result` and the ret after the handler.
fn wrapped_body(listing: &str, result: i64) -> Check {
    let load = if result < 4 {
        format!(r"ldloc\.{result}")
    } else {
        format!("ldloc\\.s {result}")
    };
    let shape = pattern(&format!(
        r"(?m)^  IL_0000: call 0x[0-9a-f]+ /\* Sdk\.DynamicProbes\.Hooks::Enter \(\) -> void \*/\n  \.try \{{ // IL_0005 to IL_([0-9a-f]+)\n(?s:.*?)\n  \}}\n  \.finally \{{ // IL_([0-9a-f]+) to IL_([0-9a-f]+)\n    IL_([0-9a-f]+): call 0x[0-9a-f]+ /\* Sdk\.DynamicProbes\.Hooks::Exit \(\) -> void \*/\n    IL_[0-9a-f]+: endfinally\n  \}}\n  IL_([0-9a-f]+): {load}\n  IL_[0-9a-f]+: ret\n  IL_[0-9a-f]+: // end of code$"
    ))?;
    let c = shape.captures(listing).ok_or(
        "After listing is not Enter, a protected block, a finally handler of Exit alone, and one load and ret",
    )?;
    let offsets = (1..=5)
        .map(|index| hex(group(&c, index)))
        .collect::<Check<Vec<_>>>()?;
    ensure(
        offsets[0] == offsets[1] && offsets[1] == offsets[3] && offsets[2] == offsets[4],
        || {
            format!(
                "After listing must end the protected block where the handler starts and return right after the handler; observed offsets {offsets:x?}"
            )
        },
    )
}

/// Match a readable listing with independently checked structured rows.
///
/// Diagnostic formatting is deliberately not a public serialization protocol.
fn il_listing(phase: &str, listing: &str, rows: &[IlRow]) -> Check {
    let printed = pattern(r"(?m)^ +IL_([0-9a-f]+): ([^\s/]+)")?
        .captures_iter(listing)
        .map(|c| Ok((hex(group(&c, 1))?, group(&c, 2).to_owned())))
        .collect::<Check<Vec<_>>>()?;
    let structured = rows
        .iter()
        .map(|(offset, opcode, _)| Ok((hex(offset)?, opcode.clone())))
        .collect::<Check<Vec<_>>>()?;
    same(
        &format!("{phase} listing instructions versus structured SDK_IL rows"),
        &printed,
        &structured,
    )?;
    ensure(
        pattern(r"(?m)^\.maxstack [1-9]\d*$")?.is_match(listing),
        || format!("{phase} listing lacks a positive .maxstack line"),
    )?;
    // The original body has the first local signature of the module.
    let locals = if phase == "Before" {
        ".locals 0x11000001"
    } else {
        ".locals 0x11"
    };
    ensure(
        listing.contains(locals) && listing.contains("; sig: "),
        || format!("{phase} listing lacks the {locals} signature"),
    )?;
    for name in [
        "\"BODY value=\"",
        "\"FINALLY value=\"",
        "\"expected\"",
        "System.Console::WriteLine",
        "EntryExitFixture.Program::finallyCount",
        "DefaultInterpolatedStringHandler::AppendFormatted",
        "<int32>",
    ] {
        ensure(listing.contains(name), || {
            format!("{phase} listing does not resolve {name}")
        })?;
    }
    ensure(!listing.contains("unresolved"), || {
        format!("{phase} listing contains unresolved tokens")
    })?;
    let offsets = rows
        .iter()
        .map(|(offset, _, _)| hex(offset))
        .collect::<Check<BTreeSet<_>>>()?;
    let (last_offset, _, last_bytes) = rows
        .last()
        .ok_or_else(|| format!("{phase} has no structured IL rows"))?;
    let code_end =
        hex(last_offset)? + i64::try_from(hex_len(last_bytes)?).map_err(|e| e.to_string())?;
    for region in ["try", "finally"] {
        ensure(
            pattern(&format!(
                r"(?m)^  \.{region} \{{ // IL_[0-9a-f]+ to IL_[0-9a-f]+$"
            ))?
            .is_match(listing),
            || format!("{phase} listing lacks a top-level .{region} region"),
        )?;
    }
    let opening = pattern(r"^( +)\.(?:try|finally) \{ // IL_([0-9a-f]+) to IL_([0-9a-f]+)$")?;
    let closing = pattern(r"^( +)\}$")?;
    let instruction = pattern(r"^( +)IL_([0-9a-f]+): ")?;
    let mut regions: Vec<(i64, i64)> = Vec::new();
    let mut region_count = 0;
    let indent = |line: &str, observed: usize, depth: usize| {
        ensure(observed == 2 * (depth + 1), || {
            format!(
                "{phase} listing indents {observed} spaces at region depth {depth}, expected {}: {line:?}",
                2 * (depth + 1)
            )
        })
    };
    for line in lines(listing) {
        if let Some(c) = opening.captures(line) {
            indent(line, group(&c, 1).len(), regions.len())?;
            regions.push((hex(group(&c, 2))?, hex(group(&c, 3))?));
            region_count += 1;
        } else if let Some(c) = closing.captures(line) {
            ensure(regions.pop().is_some(), || {
                format!("{phase} listing closes a region that was never opened: {line:?}")
            })?;
            indent(line, group(&c, 1).len(), regions.len())?;
        } else if let Some(c) = instruction.captures(line) {
            indent(line, group(&c, 1).len(), regions.len())?;
            let offset = hex(group(&c, 2))?;
            for (start, end) in &regions {
                ensure(*start <= offset && offset < *end, || {
                    format!(
                        "{phase} listing places IL_{offset:04x} inside region IL_{start:04x} to IL_{end:04x}: {line:?}"
                    )
                })?;
            }
        }
    }
    // The try and the finally of the fixture, and around them those of the rewrite.
    let expected_regions = if phase == "Before" { 2 } else { 4 };
    ensure(
        region_count == expected_regions && regions.is_empty(),
        || {
            format!(
                "{phase} listing has {region_count} regions with {} left open, expected {expected_regions} balanced regions",
                regions.len()
            )
        },
    )?;
    for target in pattern(r"IL_([0-9a-f]+)")?.captures_iter(listing) {
        let label = group(&target, 1);
        let offset = hex(label)?;
        ensure(offsets.contains(&offset) || offset == code_end, || {
            format!(
                "{phase} listing references IL_{label}, which is neither an instruction nor the code end IL_{code_end:04x}"
            )
        })?;
    }
    if phase == "Before" {
        absent(listing, "Sdk.DynamicProbes.Hooks::")
    } else {
        let enter = listing
            .matches("Sdk.DynamicProbes.Hooks::Enter () -> void")
            .count();
        let exit = listing
            .matches("Sdk.DynamicProbes.Hooks::Exit () -> void")
            .count();
        ensure(enter == 1 && exit == 1, || {
            format!("{phase} listing calls Enter {enter} and Exit {exit} times, expected 1 and 1")
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoaderMode {
    Success,
    Missing,
    MissingType,
    Throw,
    Race,
    Unprofiled,
}
impl LoaderMode {
    fn parse(mode: &str) -> Check<Self> {
        Ok(match mode {
            "success" => Self::Success,
            "missing" => Self::Missing,
            "missing-type" => Self::MissingType,
            "throw" => Self::Throw,
            "race" => Self::Race,
            "unprofiled" => Self::Unprofiled,
            _ => return Err(format!("no {mode:?} oracle for assembly-loader-profiler")),
        })
    }
}

/// The numbers after `name=` in `line`, which `separator` parts.
fn counts(line: &str, name: &str, separator: char) -> Check<Vec<u64>> {
    let field = line
        .split(' ')
        .find_map(|field| field.strip_prefix(name)?.strip_prefix('='))
        .ok_or_else(|| format!("{line:?} has no {name}"))?;
    field
        .split(separator)
        .map(|count| {
            count
                .parse()
                .map_err(|_| format!("{name} of {line:?} is not a list of counts"))
        })
        .collect()
}

/// What the runtime of the attach fixture was asked for.
#[derive(Clone, Copy, PartialEq)]
enum Attach {
    /// The attach example twice: one that detaches, then one that stays.
    Loaded,
    /// Nothing: the fixture runs without a profiler.
    NotAsked,
    /// A profiler that does not attach, which the runtime turns away each time.
    Refused,
}

/// Dynamic attach and detach: the fixture throws some marker exceptions, and then
/// twice says that it is ready, waits, allocates and throws some more. The driver
/// asks the runtime for a profiler each time that the fixture is ready, and prints
/// the answer.
///
/// The first profiler is asked to detach when it has seen the exceptions of a round.
/// It sees exactly those, and samples of what was allocated before them, stops its
/// session, asks to be detached, is told that it is, and is released. The fixture
/// then waits for its library to be unloaded, which Windows does at once. The second
/// profiler is attached to the same process after that, sees exactly the exceptions
/// of the second round and stays until the fixture exits.
///
/// A fixture without a profiler, and one whose runtime turns the profiler away, run
/// as the fixture does alone.
///
/// The fixture allocates 20 MB in each round and the runtime samples once in every
/// 100 KB on average, so some 200 samples are expected and none is not a matter of
/// chance.
fn attach(output: &str, mode: Attach) -> Check {
    const ROUNDS: usize = 2;
    let all = |prefix: &str| -> Vec<(usize, &str)> {
        output
            .lines()
            .enumerate()
            .filter(|(_, line)| line.starts_with(prefix))
            .collect()
    };
    let exactly = |prefix: &str, count: usize| -> Check<Vec<(usize, &str)>> {
        let found = all(prefix);
        ensure(found.len() == count, || {
            format!(
                "expected exactly {count} {prefix} lines, not {}",
                found.len()
            )
        })?;
        Ok(found)
    };
    let number = |line: &str, name: &str| -> Check<u64> {
        match counts(line, name, ',')?[..] {
            [count] => Ok(count),
            _ => Err(format!("{name} of {line:?} is not one count")),
        }
    };
    let says = |line: &str, field: &str| line.split(' ').any(|part| part == field);
    let ascending = |lines: &[usize]| lines.windows(2).all(|pair| pair[0] < pair[1]);

    // The fixture: ready, then at work, twice.
    let ready = exactly(crate::attach::READY, ROUNDS)?;
    let rounds = exactly("ATTACH_ROUND ", ROUNDS)?;
    let (finished, fixture) = exactly("ATTACH_FIXTURE ", 1)?[0];
    ensure(
        number(fixture, "before")? > 0 && number(fixture, "rounds")? == ROUNDS as u64,
        || format!("the fixture did not throw first and then run its rounds: {fixture:?}"),
    )?;
    ensure(
        ascending(&[ready[0].0, rounds[0].0, ready[1].0, rounds[1].0, finished]),
        || "the fixture was not ready before each of its rounds".into(),
    )?;
    let mut after = 0;
    let mut libraries = Vec::new();
    for (index, (_, round)) in rounds.iter().enumerate() {
        ensure(
            says(ready[index].1, &format!("round={}", index + 1))
                && says(round, &format!("round={}", index + 1)),
            || format!("the rounds of the fixture are out of order: {round:?}"),
        )?;
        after = number(round, "after")?;
        ensure(
            after > 0 && number(round, "allocated")? >= 10_000_000,
            || format!("the fixture threw or allocated too little in a round: {round:?}"),
        )?;
        libraries.push(number(round, "profiler_libraries")?);
    }
    let answers = all(crate::attach::RESPONSE);
    if mode != Attach::Loaded {
        // Nothing of a profiler ran, and the fixture never waited for an unload.
        absent(output, "SDK_")?;
        absent(output, crate::attach::UNLOADED)?;
        if mode == Attach::NotAsked {
            ensure(answers.is_empty(), || {
                "the runtime answered a request that was not made".to_owned()
            })?;
            return ensure(libraries == [0, 0], || {
                format!("a profiler library is loaded without a request: {libraries:?}")
            });
        }
        // CORPROF_E_PROFILER_NOT_ATTACHABLE, each time while the fixture waited.
        ensure(
            answers.len() == ROUNDS
                && answers
                    .iter()
                    .all(|(_, answer)| says(answer, "hresult=0x80131368")),
            || format!("the runtime did not turn the profiler away as not attachable: {answers:?}"),
        )?;
        ensure(
            ascending(&[
                ready[0].0,
                answers[0].0,
                rounds[0].0,
                ready[1].0,
                answers[1].0,
                rounds[1].0,
            ]),
            || "the runtime did not answer while the fixture waited".into(),
        )?;
        // Windows unloads the library at once; elsewhere it may stay mapped.
        return ensure(
            libraries
                .iter()
                .all(|count| *count == 0 || (!cfg!(windows) && *count == 1)),
            || format!("the library of the profiler that was turned away stayed: {libraries:?}"),
        );
    }

    // The runtime attached both profilers while the fixture waited.
    ensure(
        answers.len() == ROUNDS
            && answers
                .iter()
                .all(|(_, answer)| says(answer, "hresult=0x00000000")),
        || format!("the runtime did not attach both profilers: {answers:?}"),
    )?;
    ensure(
        ascending(&[
            ready[0].0,
            answers[0].0,
            rounds[0].0,
            ready[1].0,
            answers[1].0,
            rounds[1].0,
        ]),
        || "the runtime did not answer while the fixture waited".into(),
    )?;

    // Each profiler was created for attach and told that the attach was complete
    // before the fixture went on. The fixture is let go only after the runtime has
    // answered, so the runtime answered after it told the profiler. The line of an
    // answer is where the driver had read to when the answer came, which can be
    // before what the profiler had printed by then.
    let initialized = exactly("SDK_INITIALIZED ", ROUNDS)?;
    let completed = exactly("SDK_ATTACH_COMPLETE", ROUNDS)?;
    let (requested, request) = exactly("SDK_DETACH_REQUESTED ", 1)?[0];
    let (detached, first) = exactly("SDK_DETACHED ", 1)?[0];
    let (released, _) = exactly(crate::attach::RELEASED, 1)?[0];
    let (unloaded, unload) = exactly(crate::attach::UNLOADED, 1)?[0];
    let (stopped, second) = exactly("SDK_SHUTDOWN ", 1)?[0];
    for ((_, profiler), detach_after) in initialized.iter().zip([
        format!("detach_after=Some({after})"),
        "detach_after=None".to_owned(),
    ]) {
        ensure(
            says(profiler, "attached=true")
                && says(profiler, &detach_after)
                && says(profiler, "startup_only_refused=true")
                && says(profiler, "session=true"),
            || format!("a profiler was not initialized for attach as asked: {profiler:?}"),
        )?;
    }
    ensure(
        ascending(&[ready[0].0, initialized[0].0, completed[0].0, rounds[0].0]),
        || "the first profiler was not attached while the fixture waited".into(),
    )?;

    // The first profiler stopped its session and asked to be detached after the
    // attach, the runtime told it and released it, and the fixture waited for the
    // library to go, all before the second profiler was attached.
    ensure(
        says(request, "stopped=Some(Ok(()))") && says(request, "requested=Ok(())"),
        || format!("the first profiler could not ask to be detached: {request:?}"),
    )?;
    ensure(
        ascending(&[
            completed[0].0,
            requested,
            detached,
            released,
            unloaded,
            initialized[1].0,
            completed[1].0,
            rounds[1].0,
            finished,
            stopped,
        ]) && ready[1].0 < unloaded,
        || "the first profiler was not gone before the second was attached".into(),
    )?;
    let gone = number(unload, "profiler_libraries")?;
    ensure(gone == 0 || (!cfg!(windows) && gone == 1), || {
        format!("the library of the detached profiler stayed: {unload:?}")
    })?;
    ensure(libraries[1] == 1, || {
        format!(
            "the library of the second profiler is not loaded: {:?}",
            rounds[1].1
        )
    })?;

    // Each profiler saw the exceptions of its own round and nothing of what came
    // before it was attached, completed its attach once, and was delivered samples
    // of what its round allocated: at most one for each 80 bytes.
    for (name, counts) in [("first", first), ("second", second)] {
        let (markers, exceptions) = (number(counts, "markers")?, number(counts, "exceptions")?);
        ensure(markers == after && exceptions >= markers, || {
            format!("the {name} profiler saw {markers} of the {after} exceptions of its round")
        })?;
        ensure(number(counts, "attach_completions")? == 1, || {
            format!("the attach of the {name} profiler was not completed exactly once")
        })?;
        let samples = number(counts, "samples")?;
        ensure(samples > 0 && samples <= 20_000_000 / 80, || {
            format!("the session of the {name} profiler delivered {samples} samples")
        })?;
    }
    Ok(())
}

/// Enter and leave hooks: the fixture calls each function of one type a known number
/// of times, and says how often. The profiler has the runtime compile the functions
/// of that type, and of a type that the fixture emits, with calls of its hooks, and
/// counts the calls for each function.
///
/// A function that returns calls the enter and the leave hook once for each call. One
/// that an exception leaves calls no leave hook, and one that leaves by a tail call
/// calls the tail-call hook in its place. A function of any other type calls no hook.
/// The fixture also checks the results of its calls, which a hook that disturbed a
/// register would change.
///
/// `path` is how the profiler says that the code reaches its hooks: through a helper
/// of the runtime, or by itself through the stubs of the SDK, with the same counts.
/// Without a profiler there is none.
fn enter_leave(output: &str, path: Option<&str>) -> Check {
    let line = |prefix: &str| -> Check<&str> {
        let mut found = output.lines().filter(|line| line.starts_with(prefix));
        match (found.next(), found.next()) {
            (Some(line), None) => Ok(line),
            _ => Err(format!("expected exactly one {prefix} line")),
        }
    };
    let number = |line: &str, name: &str| -> Check<u64> {
        match counts(line, name, ',')?[..] {
            [count] => Ok(count),
            _ => Err(format!("{name} of {line:?} is not one count")),
        }
    };
    let fixture = line("ENTER_LEAVE_FIXTURE ")?;
    ensure(fixture.ends_with(" results_ok=True"), || {
        format!("the calls of the fixture returned something else: {fixture:?}")
    })?;
    let called = |name: &str| -> Check<u64> {
        let calls = number(fixture, name)?;
        ensure(calls > 0, || format!("the fixture made no {name} calls")).map(|()| calls)
    };
    let (thrown, throwing, tail) = (called("thrown")?, called("throwing")?, called("tail")?);
    ensure(thrown < throwing, || {
        format!("the fixture threw from every call: {fixture:?}")
    })?;
    called("unhooked")?;
    let Some(path) = path else {
        return absent(output, "SDK_");
    };
    // What each function of the two types calls: the enter, leave and tail-call hooks.
    let expected = [
        ("EnterLeaveWork.Add", [called("add")?, called("add")?, 0]),
        ("EnterLeaveWork.Mix", [called("mix")?, called("mix")?, 0]),
        ("EnterLeaveWork.Wide", [called("wide")?, called("wide")?, 0]),
        (
            "EnterLeaveWork.Split",
            [called("split")?, called("split")?, 0],
        ),
        (
            "EnterLeaveWork.Scale",
            [called("scale")?, called("scale")?, 0],
        ),
        (
            "EnterLeaveWork.Halve",
            [called("halve")?, called("halve")?, 0],
        ),
        (
            "EnterLeaveWork.Catching",
            [called("catching")?, called("catching")?, 0],
        ),
        ("EnterLeaveWork.Throwing", [throwing, throwing - thrown, 0]),
        (
            "EnterLeaveWork.Descend",
            [called("descend")?, called("descend")?, 0],
        ),
        ("EnterLeaveEmitted.TailCaller", [tail, 0, tail]),
        ("EnterLeaveEmitted.TailTarget", [tail, tail, 0]),
    ];
    let hooks: Vec<&str> = output
        .lines()
        .filter(|line| line.starts_with("SDK_HOOKS "))
        .collect();
    for (function, calls) in expected {
        let field = format!("function={function}");
        let mut found = hooks
            .iter()
            .filter(|line| line.split(' ').any(|part| part == field));
        let (Some(counted), None) = (found.next(), found.next()) else {
            return Err(format!("expected exactly one SDK_HOOKS line of {function}"));
        };
        let seen = [
            number(counted, "enter")?,
            number(counted, "leave")?,
            number(counted, "tail_call")?,
        ];
        ensure(seen == calls, || {
            format!("{function} called its hooks {seen:?} times, expected {calls:?}")
        })?;
    }
    ensure(hooks.len() == expected.len(), || {
        format!(
            "{} functions called the hooks, expected {}",
            hooks.len(),
            expected.len()
        )
    })?;
    let started = line("SDK_INITIALIZED ")?;
    ensure(started.ends_with(&format!(" path={path}")), || {
        format!("the profiler did not set its hooks on the {path} path: {started:?}")
    })?;
    let summary = line("SDK_SHUTDOWN ")?;
    ensure(number(summary, "hooked")? == expected.len() as u64, || {
        format!("the profiler hooked other functions: {summary:?}")
    })?;
    // The functions of the fixture's program and of the framework that were compiled.
    ensure(number(summary, "skipped")? > 0, || {
        format!("the profiler was asked about no other function: {summary:?}")
    })?;
    ensure(number(summary, "stray")? == 0, || {
        format!("a function that the profiler left alone called a hook: {summary:?}")
    })
}

/// Allocation sampling: the fixture allocates a known number of objects of two types,
/// one on the small object heap and one on the large, and says how many bytes the
/// runtime counted for each, which does not come from events. The profiler says what
/// the samples that name each type add up to.
///
/// A randomized sample is a matter of chance. With some 1500 samples of the small type
/// and some 300 of the large, the estimate is within 3 percent of the truth two times
/// in three, and a fifth away from it is eight standard deviations: a bound that a
/// correct reader does not fail and that a wrong field or a wrong weight does not meet.
/// The ticks are not chance, and get the same bound.
fn allocation_sampling(output: &str, ticks: bool) -> Check {
    let line = |prefix: &str| -> Check<&str> {
        let mut found = output.lines().filter(|line| line.starts_with(prefix));
        match (found.next(), found.next()) {
            (Some(line), None) => Ok(line),
            _ => Err(format!("expected exactly one {prefix} line")),
        }
    };
    let number = |line: &str, name: &str| -> Check<u64> {
        match counts(line, name, ',')?[..] {
            [count] => Ok(count),
            _ => Err(format!("{name} of {line:?} is not one count")),
        }
    };
    let says = |line: &str, field: &str| line.split(' ').any(|part| part == field);
    present(output, "SDK_INITIALIZED")?;
    present(output, "event_pipe=true")?;
    present(
        output,
        if ticks {
            "sampling=ticks"
        } else {
            "sampling=randomized"
        },
    )?;
    let fixture = line("ALLOCATION_FIXTURE ")?;
    for (name, kind) in [("small", "kinds=SMALL"), ("large", "kinds=LARGE")] {
        let objects = number(fixture, name)?;
        let bytes = number(fixture, &format!("{name}_bytes"))?;
        ensure(objects > 0 && bytes >= objects, || {
            format!("the fixture allocated nothing of the {name} type: {fixture:?}")
        })?;
        let samples = line(&format!("SDK_ALLOCATION_SAMPLES type={name} "))?;
        // Every sample of a type is on the heap of the type and names one class.
        ensure(
            number(samples, "samples")? > 0
                && says(samples, kind)
                && number(samples, "other_classes")? == 0,
            || format!("{samples:?} is not samples of one {name} type"),
        )?;
        // The objects of a type have one size, which the collector may pad by a few
        // bytes on the large object heap: the size times the number of objects is
        // what the runtime counted, to one part in a thousand.
        let (smallest, largest) = (number(samples, "smallest")?, number(samples, "largest")?);
        ensure(
            smallest <= largest
                && (smallest * objects) as f64 >= bytes as f64 * 0.999
                && (largest * objects) as f64 <= bytes as f64 * 1.001,
            || format!("the sizes of {samples:?} are not those of {fixture:?}"),
        )?;
        let estimated = number(samples, "estimated")? as f64;
        ensure(
            estimated >= bytes as f64 * 0.8 && estimated <= bytes as f64 * 1.2,
            || format!("{samples:?} does not estimate the {bytes} bytes of {fixture:?}"),
        )?;
    }
    // The runtime writes one kind of sample or the other, and each was read.
    let total = line("SDK_SHUTDOWN ")?;
    let (randomized, ticked) = (number(total, "randomized")?, number(total, "ticks")?);
    ensure(
        number(total, "errors")? == 0
            && if ticks {
                randomized == 0 && ticked > 0
            } else {
                randomized > 0 && ticked == 0
            },
        || format!("{total:?} is not the samples that were asked for"),
    )?;
    let counted: u64 = ["small", "large", "other"]
        .iter()
        .map(|name| {
            line(&format!("SDK_ALLOCATION_SAMPLES type={name} "))
                .and_then(|samples| number(samples, "samples"))
        })
        .sum::<Check<u64>>()?;
    ensure(counted == randomized + ticked, || {
        format!("the samples by type do not add up to {total:?}")
    })
}

/// Thread samples: the fixture says how long one thread spent the processor in one
/// function while another waited, and the profiler says what the samples of the
/// runtime found.
///
/// The number of samples depends on the machine, so the bounds on it are loose. What
/// the samples say does not: the function that spends the processor is the one that
/// the most samples find a thread running in, its caller is in every one of those
/// stacks, and the thread that waits is found waiting.
fn cpu_sampling(output: &str, profiled: bool) -> Check {
    let line = |prefix: &str| -> Check<&str> {
        let mut found = output.lines().filter(|line| line.starts_with(prefix));
        match (found.next(), found.next()) {
            (Some(line), None) => Ok(line),
            _ => Err(format!("expected exactly one {prefix} line")),
        }
    };
    let number = |line: &str, name: &str| -> Check<u64> {
        match counts(line, name, ',')?[..] {
            [count] => Ok(count),
            _ => Err(format!("{name} of {line:?} is not one count")),
        }
    };
    let fixture = line("CPU_SAMPLING_FIXTURE ")?;
    let (spun, asked) = (number(fixture, "spin_ms")?, number(fixture, "asked_ms")?);
    ensure(
        asked > 0 && spun >= asked && fixture.ends_with(" checksum_ok=True"),
        || format!("the fixture did not spin for the time that it was asked to: {fixture:?}"),
    )?;
    if !profiled {
        return absent(output, "SDK_");
    }
    present(output, "SDK_INITIALIZED")?;
    present(output, "event_pipe=true")?;

    let function = |name: &str| -> Check<(u64, u64, u64)> {
        let samples = line(&format!("SDK_CPU_SAMPLES function=CpuSamplingWork.{name} "))?;
        let (own, total, waiting) = (
            number(samples, "own")?,
            number(samples, "total")?,
            number(samples, "waiting")?,
        );
        ensure(own <= total && waiting <= total, || {
            format!("{samples:?} counts a sample more than once")
        })?;
        Ok((own, total, waiting))
    };
    let (spin, spin_total, _) = function("Spin")?;
    let (drive, drive_total, _) = function("Drive")?;
    let (idle, idle_total, idle_waiting) = function("Idle")?;

    // The runtime sleeps for a millisecond between two rounds of samples, so there is
    // at most one round for each millisecond, and a machine that is busy takes fewer.
    ensure(spin >= 50 && spin <= spun * 2, || {
        format!("{spin} samples do not show {spun} ms in the function that spins")
    })?;
    let top = line("SDK_CPU_TOP ")?;
    ensure(
        top == format!("SDK_CPU_TOP function=CpuSamplingWork.Spin own={spin}"),
        || format!("the function that spins is not where the processor went: {top:?}"),
    )?;
    // The caller is in the stack of every sample that the function that spins is in,
    // and is itself where the thread is for an instant at most.
    ensure(
        drive_total >= spin_total && spin_total >= spin && drive * 20 <= spin,
        || {
            format!(
                "the caller of the function that spins is not in its stacks: {drive_total} of {spin_total}"
            )
        },
    )?;
    // The thread that waits is sampled as often as the one that runs, is found
    // outside managed code, and takes none of the processor.
    ensure(
        idle_total >= 50 && idle_waiting * 10 >= idle_total * 9 && idle * 20 <= spin,
        || format!("the thread that waits was not found waiting: {idle_waiting} of {idle_total}"),
    )?;

    let total = line("SDK_SHUTDOWN ")?;
    let count = |name: &str| number(total, name);
    let (samples, frames) = (count("samples")?, count("frames")?);
    ensure(
        count("errors")? == 0
            && count("threads")? >= 2
            && count("managed")? + count("external")? <= samples
            && samples >= spin_total + idle_total,
        || format!("{total:?} is not the samples of two threads"),
    )?;
    // Every sample is delivered by the one sampling thread of the runtime, while the
    // runtime says that it is suspended.
    ensure(
        count("deliverers")? == 1 && count("suspended")? == samples && count("running")? == 0,
        || format!("{total:?} has samples from outside a suspension of the sampling thread"),
    )?;
    // A stack has at least one frame and at most the 100 that the runtime keeps, and
    // its frames are in functions. A stack that is read past its end is mostly words
    // that are in no function.
    ensure(
        frames >= samples && frames <= samples * 100 && count("unresolved")? * 2 <= frames,
        || format!("{total:?} has stacks that are not made of frames"),
    )
}

/// Branch coverage: the profiler says which instructions it gave edge probes and how it
/// numbered the edges, the fixture says how often each numbered edge was taken, and the
/// fixture also says how often its source goes each way, which it works out from its
/// inputs and not from the probes.
///
/// The compiler decides which way of a condition is the branch and which is the way
/// on, so the two counts of a conditional branch are compared without their order. A
/// switch has its cases in the order of the source.
fn coverage(output: &str) -> Check {
    let line = |prefix: &str| -> Check<&str> {
        let mut found = output.lines().filter(|line| line.starts_with(prefix));
        match (found.next(), found.next()) {
            (Some(line), None) => Ok(line),
            _ => Err(format!("expected exactly one {prefix} line")),
        }
    };
    let expected = line("COVERAGE_EXPECTED ")?;
    let pair = |name: &str| -> Check<Vec<u64>> {
        let mut pair = counts(expected, name, '/')?;
        ensure(pair.len() == 2, || {
            format!("{name} of {expected:?} is not two counts")
        })?;
        pair.sort_unstable();
        Ok(pair)
    };
    let mut conditions = vec![pair("loop")?, pair("condition")?];
    conditions.sort();
    let cases = counts(expected, "cases", ',')?;
    let [default] = counts(expected, "default", ',')?[..] else {
        return Err(format!("default of {expected:?} is not one count"));
    };

    // The sites, with edges numbered from zero without a gap, in the order of the body.
    let site =
        pattern(r"^SDK_COVERAGE_SITE offset=0x([0-9a-f]{4}) opcode=(\S+) edges=(\d+)\.\.(\d+)$")?;
    let mut sites = Vec::new();
    for line in output
        .lines()
        .filter(|line| line.starts_with("SDK_COVERAGE_SITE"))
    {
        let c = site
            .captures(line)
            .ok_or_else(|| format!("malformed site line {line:?}"))?;
        let number = |index| {
            group(&c, index)
                .parse::<usize>()
                .map_err(|_| format!("malformed site line {line:?}"))
        };
        sites.push((hex(group(&c, 1))?, group(&c, 2), number(3)?..number(4)?));
    }
    let mut next = 0;
    let mut offset = -1;
    for (at, opcode, edges) in &sites {
        ensure(
            edges.start == next && edges.len() >= 2 && *at > offset,
            || {
                format!(
                    "site {opcode} at 0x{at:04x} has edges {edges:?} after edge {next} and offset 0x{offset:04x}"
                )
            },
        )?;
        (next, offset) = (edges.end, *at);
    }
    let summary = line("SDK_COVERAGE_INSTRUMENTED ")?;
    ensure(
        counts(summary, "sites", ',')? == [sites.len() as u64]
            && counts(summary, "edges", ',')? == [next as u64],
        || {
            format!(
                "{summary:?} does not count {} sites and {next} edges",
                sites.len()
            )
        },
    )?;

    // How often each edge was taken; an edge that was never taken is not listed.
    let listed = line("COVERAGE_EDGE_HITS=")?;
    let mut hits = vec![0_u64; next];
    for entry in listed["COVERAGE_EDGE_HITS=".len()..]
        .split(',')
        .filter(|entry| !entry.is_empty())
    {
        let taken = entry.split_once(':').and_then(|(edge, count)| {
            Some((edge.parse::<usize>().ok()?, count.parse::<u64>().ok()?))
        });
        let Some((edge, count)) = taken else {
            return Err(format!("malformed edge count {entry:?}"));
        };
        *hits
            .get_mut(edge)
            .ok_or_else(|| format!("edge {edge} was counted and no site has it"))? = count;
    }

    let (switches, branches): (Vec<_>, Vec<_>) =
        sites.iter().partition(|(_, opcode, _)| *opcode == "switch");
    let [(_, _, edges)] = switches[..] else {
        return Err(format!(
            "expected one switch site, observed {}",
            switches.len()
        ));
    };
    // The way on is first: the switch takes no case.
    let taken = &hits[edges.clone()];
    ensure(taken[0] == default && taken[1..] == cases[..], || {
        format!(
            "the switch took no case {} times and its cases {:?}, expected {default} and {cases:?}",
            taken[0],
            &taken[1..]
        )
    })?;
    let mut observed = Vec::new();
    for (at, opcode, edges) in branches {
        ensure(edges.len() == 2, || {
            format!("branch {opcode} at 0x{at:04x} has {} edges", edges.len())
        })?;
        let mut pair = hits[edges.clone()].to_vec();
        pair.sort_unstable();
        observed.push(pair);
    }
    observed.sort();
    ensure(observed == conditions, || {
        format!(
            "the conditional branches went their two ways {observed:?} times, expected {conditions:?}"
        )
    })
}

/// Loading comes from injected IL: the fixture has no helper reference or hook.
/// The handle example against what the fixture saw of its own objects.
///
/// The fixture refers to its objects only weakly, so the ones that outlive a collection
/// are the ones that a handle of the profiler keeps: every strongly held and pinned one,
/// until the profiler destroys its handles, and none without a profiler.
fn handles(output: &str, profiled: bool) -> Check {
    let line = |prefix: &str| -> Check<&str> {
        let mut found = output.lines().filter(|line| line.starts_with(prefix));
        match (found.next(), found.next()) {
            (Some(line), None) => Ok(line),
            _ => Err(format!("expected exactly one {prefix} line")),
        }
    };
    // How many of the objects that a line counts under a name are alive, and of how many.
    let alive = |line: &str, name: &str| -> Check<(u64, u64)> {
        match counts(line, name, '/')?[..] {
            [alive, all] if alive <= all && all > 0 => Ok((alive, all)),
            _ => Err(format!("{name} of {line:?} is not a count of some objects")),
        }
    };
    let number = |line: &str, name: &str| -> Check<u64> {
        match counts(line, name, ',')?[..] {
            [count] => Ok(count),
            _ => Err(format!("{name} of {line:?} is not one count")),
        }
    };
    let held = line("HANDLE_FIXTURE_HELD ")?;
    let released = line("HANDLE_FIXTURE_RELEASED ")?;
    let (weak, strong, pinned) = (
        alive(held, "weak")?,
        alive(held, "strong")?,
        alive(held, "pinned")?,
    );
    let after = (alive(released, "strong")?, alive(released, "pinned")?);
    ensure(after.0.0 == 0 && after.1.0 == 0, || {
        format!("objects outlived the handles of the profiler: {released:?}")
    })?;
    if !profiled {
        absent(output, "SDK_")?;
        return ensure(weak.0 == 0 && strong.0 == 0 && pinned.0 == 0, || {
            format!("objects outlived a collection without a profiler: {held:?}")
        });
    }
    ensure(
        weak.0 == 0 && strong.0 == strong.1 && pinned.0 == pinned.1,
        || format!("the handles did not hold what their kinds say: {held:?}"),
    )?;

    // The profiler saw the same through its handles, and read every live object again.
    let seen = line("SDK_HANDLES_HELD ")?;
    for (name, expected) in [("weak", weak), ("strong", strong), ("pinned", pinned)] {
        ensure(alive(seen, name)? == expected, || {
            format!("{seen:?} differs from {held:?} in {name}")
        })?;
    }
    ensure(
        number(seen, "same")? == strong.0 + pinned.0 && number(seen, "pinned_moved")? == 0,
        || format!("{seen:?} did not read each live object where its handle says"),
    )?;
    present(output, "SDK_INITIALIZED")?;
    present(output, "object_handles=true")?;

    // The thread of the profiler destroyed every handle, used one of its own until
    // shutdown, and only until then. The runtime reported handles, and none of them from
    // inside a call that made one.
    let shutdown = line("SDK_SHUTDOWN ")?;
    ensure(
        number(shutdown, "destroyed")? == weak.1 + strong.1 + pinned.1
            && number(shutdown, "errors")? == 0,
        || format!("{shutdown:?} is not every handle of {held:?}"),
    )?;
    ensure(
        number(shutdown, "polls")? > 0
            && shutdown.contains(" watched_alive=true ")
            && shutdown.contains(" after_shutdown=Shutdown ")
            && number(shutdown, "notified")? > 0
            && number(shutdown, "reentered")? == 0,
        || format!("{shutdown:?} is not a handle that was used until shutdown and refused after"),
    )
}

/// The EventPipe example against what the fixture wrote and read.
///
/// The fixture writes events from an event source of its own, which a session of the
/// profiler listens to. For each one that reaches it the profiler writes two events of
/// its own provider, which the fixture reads through a session on the diagnostics port
/// of the runtime, with the reader that `dotnet-trace` uses, and compares value by value
/// with what it wrote. The profiler also listens to its own provider, and is told
/// nothing of it.
fn event_pipe(output: &str, profiled: bool) -> Check {
    let line = |prefix: &str| -> Check<&str> {
        let mut found = output.lines().filter(|line| line.starts_with(prefix));
        match (found.next(), found.next()) {
            (Some(line), None) => Ok(line),
            _ => Err(format!("expected exactly one {prefix} line")),
        }
    };
    let number = |line: &str, name: &str| -> Check<u64> {
        match counts(line, name, ',')?[..] {
            [count] => Ok(count),
            _ => Err(format!("{name} of {line:?} is not one count")),
        }
    };
    let says = |line: &str, field: &str| line.split(' ').any(|part| part == field);
    let wrote = line("EVENTPIPE_FIXTURE_WROTE ")?;
    let stopped = line("EVENTPIPE_FIXTURE_STOPPED ")?;
    let read = line("EVENTPIPE_FIXTURE_READ ")?;
    let (work, sum) = (number(wrote, "work")?, number(wrote, "sum")?);
    ensure(work > 0 && number(stopped, "late")? > 0, || {
        format!("the fixture wrote no events: {wrote:?} {stopped:?}")
    })?;
    // The reader of the fixture ran to its end, and every event that it read is one
    // that the example writes, with the values that it writes.
    ensure(
        says(read, "failure=none")
            && number(read, "mismatched")? == 0
            && number(read, "other")? == 0,
        || format!("the reader of the fixture did not read what the example writes: {read:?}"),
    )?;
    // Nothing listens to the source of the fixture once the session is gone.
    ensure(says(stopped, "stopped=True"), || {
        format!("the source of the fixture is still listened to: {stopped:?}")
    })?;
    // The session of the example asks for one keyword at one level.
    ensure(
        says(wrote, "quiet=False") && says(wrote, "chatty=False"),
        || format!("the source of the fixture is listened to for more than was asked: {wrote:?}"),
    )?;
    if !profiled {
        absent(output, "SDK_")?;
        return ensure(
            says(wrote, "listened=False")
                && number(read, "echo")? == 0
                && number(read, "parts")? == 0
                && number(read, "beats")? == 0,
            || format!("events were listened to or read without a profiler: {wrote:?} {read:?}"),
        );
    }
    present(output, "SDK_INITIALIZED")?;
    present(output, "event_pipe=true")?;
    ensure(says(wrote, "listened=True"), || {
        format!("the session of the profiler did not listen to the fixture: {wrote:?}")
    })?;

    // Every event that the fixture wrote while the session ran reached the profiler,
    // with its values and its name, and none of the ones after: the late ones would
    // add to the count and to the sum.
    let delivered = line("SDK_EVENTPIPE_DELIVERED ")?;
    ensure(
        number(delivered, "work")? == work
            && number(delivered, "sum")? == sum
            && number(delivered, "named")? == work
            && number(delivered, "stops")? == 1
            && number(delivered, "errors")? == 0,
        || format!("{delivered:?} is not what {wrote:?} says was written"),
    )?;
    // The profiler was told of no event of its own provider, though it listens to it,
    // and of nothing that it did not ask for but the runtime's own events.
    ensure(
        number(delivered, "own")? == 0 && number(delivered, "other")? == 0,
        || format!("{delivered:?} has events that the profiler must not be told of"),
    )?;
    number(delivered, "runtime")?;
    let providers = line("SDK_EVENTPIPE_PROVIDERS ")?;
    ensure(
        number(providers, "created")? > 0
            && says(providers, "fixture=true")
            && says(providers, "own=false"),
        || format!("{providers:?} is not the source of the fixture and not the profiler's own"),
    )?;

    // The reader got both events of the example for every event of the fixture, and
    // some of the events of the thread of the example, which was still writing when
    // the reader stopped.
    let written = line("SDK_SHUTDOWN ")?;
    ensure(
        number(written, "echo")? == work
            && number(read, "echo")? == work
            && number(read, "parts")? == work
            && number(read, "sum")? == sum,
        || format!("{read:?} is not what {written:?} says was written for {wrote:?}"),
    )?;
    let beats = (number(read, "beats")?, number(written, "beats")?);
    ensure(beats.0 > 0 && beats.0 <= beats.1, || {
        format!("{read:?} did not read some of the beats of {written:?}")
    })?;
    ensure(says(stopped, "read=True"), || {
        format!("the reader did not see the events in time: {stopped:?}")
    })?;
    // The thread of the example stopped the session, wrote without an error until
    // shutdown, and was refused after.
    ensure(
        number(written, "errors")? == 0
            && says(written, "stopped=Ok(())")
            && says(written, "after_shutdown=Shutdown"),
        || {
            format!(
                "{written:?} is not a session that was stopped and an event that was refused after shutdown"
            )
        },
    )
}

fn assembly_loader(output: &str, mode: LoaderMode) -> Check {
    use LoaderMode::{MissingType, Race, Success, Throw, Unprofiled};
    present(output, "APPLICATION_BEGIN no_startup_hook=True")?;
    let lines = lines(output);
    let barriers = lines
        .iter()
        .filter(|line| **line == "LOAD_BARRIER_ORIGINAL")
        .count();
    let expected_barriers = if mode == Race { 32 } else { 18 };
    ensure(barriers == expected_barriers, || {
        format!("observed {barriers} LOAD_BARRIER_ORIGINAL lines, expected {expected_barriers}")
    })?;
    let loaded = matches!(mode, Success | Race | Throw | MissingType);
    let active = matches!(mode, Success | Race);
    present(
        output,
        &format!(
            "ASSEMBLY_LOADER_RESULT sum=129 helper_loaded={}",
            if loaded { "True" } else { "False" }
        ),
    )?;
    let attempts = output.matches("HELPER_BOOTSTRAP_ATTEMPT=1").count();
    let expected_attempts = usize::from(matches!(mode, Success | Race | Throw));
    ensure(attempts == expected_attempts, || {
        format!(
            "observed {attempts} HELPER_BOOTSTRAP_ATTEMPT=1 markers, expected {expected_attempts}"
        )
    })?;
    absent(output, "HELPER_BOOTSTRAP_ATTEMPT=2")?;
    presence(output, "HELPER_INITIALIZED", active)?;
    presence(output, "SDK_HELPER_MODULE name=Sdk.LoadedProbes", loaded)?;
    if mode != Unprofiled {
        for marker in [
            "SDK_LOADER_DEFINED",
            if mode == Race {
                "SDK_LOADER_DEFERRED"
            } else {
                "SDK_LOADER_INJECTED method=Main"
            },
            "SDK_LOADER_INJECTED method=TriggerLoad",
            "LOADER_METHODS count=2 noinline=True",
            "SDK_SHUTDOWN",
        ] {
            present(output, marker)?;
        }
        presence(output, "SDK_LOADED_PROBES_INSTRUMENTED", loaded)?;
        for marker in [
            "Loader __ClrProfilerSdk.AssemblyLoader::TryLoad",
            "Loader __ClrProfilerSdk.AssemblyLoader::Load",
            "System.Reflection.Assembly::LoadFrom",
            "System.Reflection.Assembly::CreateInstance",
        ] {
            present(output, marker)?;
        }
        ensure(
            pattern(r"\.catch .*System\.Exception.*\{")?.is_match(output),
            || "loader listing lacks a System.Exception catch region".into(),
        )?;
        absent(output, "unresolved")?;
    }
    if mode == Success {
        let initialized = lines
            .iter()
            .position(|line| *line == "HELPER_INITIALIZED")
            .ok_or("missing a HELPER_INITIALIZED line")?;
        let begin = lines
            .iter()
            .position(|line| line.starts_with("APPLICATION_BEGIN "))
            .ok_or("missing an APPLICATION_BEGIN line")?;
        ensure(initialized < begin, || {
            format!(
                "HELPER_INITIALIZED (line {}) must precede APPLICATION_BEGIN (line {})",
                initialized + 1,
                begin + 1
            )
        })?;
    }
    let mut expected = Vec::new();
    for value in 1..4 {
        expected.push(format!("TARGET_CALL value={value}"));
        if active {
            expected.push("LOADED_PROBE_ENTER".into());
        }
        expected.push(format!("TARGET_BODY value={value}"));
        if active {
            expected.push("LOADED_PROBE_EXIT".into());
        }
        expected.push(format!("TARGET_RETURN value={value} result={}", value + 41));
    }
    let actual: Vec<String> = lines
        .iter()
        .filter(|line| line.starts_with("TARGET_") || line.starts_with("LOADED_PROBE_"))
        .map(|line| (*line).to_owned())
        .collect();
    same("loaded probe execution order", &actual, &expected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fmt::Write as _;

    fn rejects(profiler: &str, mode: &str, output: &str, needle: &str) {
        let error = verify(profiler, mode, output).expect_err("oracle must reject the output");
        assert!(error.contains(needle), "{needle:?} not in {error:?}");
    }

    fn byte_list(hex: &str) -> String {
        (0..hex.len())
            .step_by(2)
            .map(|i| &hex[i..i + 2])
            .collect::<Vec<_>>()
            .join(", ")
    }

    #[derive(Clone, Copy)]
    enum Item {
        Op(&'static str, &'static str, &'static str),
        Label(&'static str),
        Open(&'static str),
        Close,
    }

    /// Lay out instructions, returning structured rows and a readable listing with the
    /// given line for the locals.
    fn method(items: &[Item], locals: &str) -> (Vec<IlRow>, String) {
        let mut offset = 0;
        let mut labels = Vec::new();
        let mut regions = Vec::new();
        let mut open = Vec::new();
        for (index, item) in items.iter().enumerate() {
            match item {
                Item::Op(_, bytes, _) => offset += bytes.len() / 2,
                Item::Label(name) => labels.push((*name, offset)),
                Item::Open(_) => open.push((index, offset)),
                Item::Close => {
                    let (index, start) = open.pop().unwrap();
                    regions.push((index, start, offset));
                }
            }
        }
        labels.push(("end", offset));
        let resolve = |text: &str| {
            let mut text = text.to_owned();
            for (name, offset) in &labels {
                text = text.replace(&format!("@{name}"), &format!("IL_{offset:04x}"));
            }
            text
        };
        let mut listing = format!(".maxstack 3\n{locals}\n");
        let (mut rows, mut offset, mut depth) = (Vec::new(), 0, 1);
        for (index, item) in items.iter().enumerate() {
            let indent = "  ".repeat(depth);
            match item {
                Item::Op(opcode, bytes, text) => {
                    writeln!(
                        listing,
                        "{indent}IL_{offset:04x}: {opcode}{}",
                        resolve(text)
                    )
                    .unwrap();
                    rows.push((
                        format!("0x{offset:04x}"),
                        (*opcode).to_owned(),
                        (*bytes).to_owned(),
                    ));
                    offset += bytes.len() / 2;
                }
                Item::Label(_) => {}
                Item::Open(kind) => {
                    let (_, start, end) = regions.iter().find(|r| r.0 == index).unwrap();
                    writeln!(
                        listing,
                        "{indent}.{kind} {{ // IL_{start:04x} to IL_{end:04x}"
                    )
                    .unwrap();
                    depth += 1;
                }
                Item::Close => {
                    depth -= 1;
                    writeln!(listing, "{}}}", "  ".repeat(depth)).unwrap();
                }
            }
        }
        write!(listing, "  IL_{offset:04x}: // end of code").unwrap();
        (rows, listing)
    }

    /// The locals line of the fixture's method, and of the method with one more int32.
    const LOCALS: [&str; 2] = [
        ".locals 0x11000001 /* ([0] int32, [1] int32, [2] int32); sig: 0703080808 */",
        ".locals 0x11000004 /* ([0] int32, [1] int32, [2] int32, [3] int32); sig: 070408080808 */",
    ];

    fn target(rewritten: bool) -> Vec<Item> {
        use Item::{Close, Label, Op, Open};
        // What takes the place of a ret: the store of the result and a leave.
        let returned = |items: &mut Vec<Item>| {
            if rewritten {
                items.extend([Op("stloc.3", "0d", ""), Op("leave.s", "de00", " @done")]);
            } else {
                items.push(Op("ret", "2a", ""));
            }
        };
        let mut items = Vec::new();
        if rewritten {
            items.push(Op(
                "call",
                "2832000006",
                " 0x0a000032 /* Sdk.DynamicProbes.Hooks::Enter () -> void */",
            ));
            items.push(Open("try"));
        }
        items.extend([
            Op("ldstr", "7201000070", " 0x70000001 /* \"BODY value=\" */"),
            Op("call", "280100002b", " 0x2b000001 /* System.Runtime.CompilerServices.DefaultInterpolatedStringHandler::AppendFormatted (!!0) -> void <int32> */"),
            Op("call", "281100000a", " 0x0a000011 /* System.Console::WriteLine (string) -> void */"),
            Op("ldarg.0", "02", ""),
            Op("brtrue.s", "2d01", " @body"),
        ]);
        returned(&mut items);
        items.extend([
            Label("body"),
            Op("ldarg.0", "02", ""),
            Op("switch", "450100000000000000", " (@try)"),
            Open("try"),
            Label("try"),
            Op("ldstr", "7219000070", " 0x70000019 /* \"expected\" */"),
            Op("leave.s", "de0b", " @leave"),
            Close,
            Open("finally"),
            Op(
                "ldstr",
                "722b000070",
                " 0x7000002b /* \"FINALLY value=\" */",
            ),
            Op(
                "ldsflda",
                "7f01000004",
                " 0x04000001 /* EntryExitFixture.Program::finallyCount int32 */",
            ),
            Op("endfinally", "dc", ""),
            Close,
            Label("leave"),
        ]);
        returned(&mut items);
        if rewritten {
            items.extend([
                Close,
                Open("finally"),
                Op(
                    "call",
                    "2833000006",
                    " 0x0a000033 /* Sdk.DynamicProbes.Hooks::Exit () -> void */",
                ),
                Op("endfinally", "dc", ""),
                Close,
                Label("done"),
                Op("ldloc.3", "09", ""),
                Op("ret", "2a", ""),
            ]);
        }
        items
    }

    fn entry_exit_output(profiled: bool, hook: bool) -> String {
        let mut out = String::from("SDK_INITIALIZED runtime=10.0.0\n");
        if profiled {
            out += "SDK_PROBE_MODULE name=Sdk.DynamicProbes version=1.0.0.0\n";
        }
        if hook {
            out += "DYNAMIC_PROBES_READY dynamic=True methods=2 module=RefEmit_InMemoryManifestModule\n";
        } else if profiled {
            unreachable!("the success run always has the startup hook");
        } else {
            out += "SDK_PROBES_UNAVAILABLE\n";
        }
        let (before, before_listing) = method(&target(false), LOCALS[0]);
        let (after, after_listing) = method(&target(true), LOCALS[1]);
        for (offset, opcode, bytes) in &before {
            writeln!(
                out,
                "IL_EXPECTED offset={offset} opcode={opcode} bytes={bytes}"
            )
            .unwrap();
        }
        for (value, result) in [
            (-1, Some(-10)),
            (0, Some(11)),
            (1, Some(13)),
            (2, Some(17)),
            (3, Some(19)),
            (4, Some(23)),
            (5, Some(29)),
            (6, Some(31)),
            (-2, None),
            (-3, None),
        ] {
            writeln!(out, "CALL value={value}").unwrap();
            if profiled {
                out += "PROBE_ENTER\n";
            }
            writeln!(out, "BODY value={value}").unwrap();
            if profiled && value == -1 {
                writeln!(
                    out,
                    "Before EntryExitFixture.Program::Target (0x06000001)\n{before_listing}\n"
                )
                .unwrap();
                writeln!(
                    out,
                    "After EntryExitFixture.Program::Target (0x06000001)\n{after_listing}\n"
                )
                .unwrap();
                for (phase, rows) in [("before", &before), ("after", &after)] {
                    for (offset, opcode, bytes) in rows {
                        writeln!(out, "SDK_IL phase={phase} offset={offset} opcode={opcode} operand=InlineNone bytes=[{}]", byte_list(bytes)).unwrap();
                    }
                }
                out += "SDK_ENTRY_EXIT_INSTRUMENTED returns=2\n";
            }
            if value != -1 && value != -3 {
                writeln!(out, "FINALLY value={value}").unwrap();
            }
            if profiled {
                out += "PROBE_EXIT\n";
            }
            match result {
                Some(result) => writeln!(out, "RETURN value={value} result={result}").unwrap(),
                None => writeln!(out, "THROW value={value}").unwrap(),
            }
        }
        out + "ENTRY_EXIT_RESULT sum=133 finally=8\nSDK_SHUTDOWN\n"
    }

    #[test]
    fn entry_exit_checks_execution_order_listings_and_controls() {
        let success = entry_exit_output(true, true);
        verify("entry-exit-profiler", "success", &success).unwrap();
        verify(
            "entry-exit-profiler",
            "hook-only",
            &entry_exit_output(false, true),
        )
        .unwrap();
        verify(
            "entry-exit-profiler",
            "no-hook",
            &entry_exit_output(false, false),
        )
        .unwrap();

        let swapped = success.replacen(
            "PROBE_ENTER\nBODY value=1\n",
            "BODY value=1\nPROBE_ENTER\n",
            1,
        );
        rejects(
            "entry-exit-profiler",
            "success",
            &swapped,
            "entry/exit execution order differs at item 12: observed \"BODY value=1\", expected \"PROBE_ENTER\"",
        );
        let missing_probe = success.replacen("PROBE_EXIT\n", "", 1);
        rejects(
            "entry-exit-profiler",
            "success",
            &missing_probe,
            "entry/exit execution order differs",
        );

        // The first instruction inside the try region must be indented four spaces.
        let try_line = success
            .lines()
            .find(|line| line.contains("ldstr 0x70000019"))
            .unwrap();
        let shallow = success.replacen(try_line, &try_line[2..], 1);
        rejects(
            "entry-exit-profiler",
            "success",
            &shallow,
            "Before listing indents 2 spaces at region depth 1, expected 4",
        );
        let unbalanced = success.replacen("\n  }\n  .finally", "\n  .finally", 1);
        rejects(
            "entry-exit-profiler",
            "success",
            &unbalanced,
            "Before listing",
        );

        let one_exit = success.replacen("Hooks::Exit () -> void", "Hooks::Gone () -> void", 1);
        rejects(
            "entry-exit-profiler",
            "success",
            &one_exit,
            "After listing calls Enter 1 and Exit 0 times, expected 1 and 1",
        );
        // Exit has to run when the method throws, in and out of its own handlers.
        for thrown in ["-2", "-3"] {
            let silent = success.replacen(
                &format!("PROBE_EXIT\nTHROW value={thrown}\n"),
                &format!("THROW value={thrown}\n"),
                1,
            );
            assert_ne!(silent, success);
            rejects(
                "entry-exit-profiler",
                "success",
                &silent,
                &format!("observed \"THROW value={thrown}\", expected \"PROBE_EXIT\""),
            );
        }
        // The rewritten body: its own local signature, one way out, and a handler that
        // is Exit and nothing else right in front of it.
        let same_locals = success.replacen(LOCALS[1], LOCALS[0], 1);
        rejects(
            "entry-exit-profiler",
            "success",
            &same_locals,
            "After listing must add one int32 local under a new token",
        );
        // In the listing and in the structured rows, which have to agree.
        let other_local = success
            .replacen("IL_003f: ldloc.3", "IL_003f: ldloc.2", 1)
            .replacen(
                "offset=0x003f opcode=ldloc.3",
                "offset=0x003f opcode=ldloc.2",
                1,
            );
        assert_ne!(other_local, success);
        rejects(
            "entry-exit-profiler",
            "success",
            &other_local,
            "After listing is not Enter, a protected block, a finally handler of Exit alone",
        );
        let early = success.replacen(
            "SDK_IL phase=after offset=0x0017 opcode=stloc.3",
            "SDK_IL phase=after offset=0x0017 opcode=ret",
            1,
        );
        assert_ne!(early, success);
        rejects(
            "entry-exit-profiler",
            "success",
            &early,
            "rewritten IL must return from its last instruction only; observed 2 returns",
        );

        let gap = success.replacen(
            "SDK_IL phase=after offset=0x0005",
            "SDK_IL phase=after offset=0x0006",
            1,
        );
        rejects(
            "entry-exit-profiler",
            "success",
            &gap,
            "is not contiguous: expected offset 0x0005",
        );
        let dangling = success.replacen(" (IL_001d)", " (IL_001c)", 1);
        assert_ne!(dangling, success);
        rejects(
            "entry-exit-profiler",
            "success",
            &dangling,
            "Before listing references IL_001c",
        );
        let stale_oracle = success.replacen(
            "IL_EXPECTED offset=0x0000 opcode=ldstr",
            "IL_EXPECTED offset=0x0000 opcode=ldsfld",
            1,
        );
        rejects(
            "entry-exit-profiler",
            "success",
            &stale_oracle,
            "versus managed IL_EXPECTED differs at item 0",
        );
        rejects(
            "entry-exit-profiler",
            "success",
            &success.replace("ENTRY_EXIT_RESULT", "ENTRY_EXIT_TOTAL"),
            "missing marker \"ENTRY_EXIT_RESULT sum=133 finally=8\"",
        );

        let control = entry_exit_output(false, true) + "SDK_ENTRY_EXIT_INSTRUMENTED returns=2\n";
        rejects(
            "entry-exit-profiler",
            "hook-only",
            &control,
            "unexpected marker \"SDK_ENTRY_EXIT_INSTRUMENTED\"",
        );
        rejects(
            "entry-exit-profiler",
            "hook-only",
            &success,
            "entry/exit execution order differs",
        );
        rejects(
            "entry-exit-profiler",
            "no-hook",
            &entry_exit_output(false, true),
            "unexpected marker \"DYNAMIC_PROBES_READY\"",
        );
        rejects(
            "entry-exit-profiler",
            "summary",
            &success,
            "no \"summary\" oracle",
        );
    }

    fn loader_output(mode: LoaderMode) -> String {
        use LoaderMode::{MissingType, Race, Success, Throw, Unprofiled};
        let loaded = matches!(mode, Success | Race | Throw | MissingType);
        let active = matches!(mode, Success | Race);
        let mut out = String::new();
        if active {
            out += "HELPER_INITIALIZED\n";
        }
        out += "APPLICATION_BEGIN no_startup_hook=True\n";
        out += &"LOAD_BARRIER_ORIGINAL\n".repeat(if mode == Race { 32 } else { 18 });
        if matches!(mode, Success | Race | Throw) {
            out += "HELPER_BOOTSTRAP_ATTEMPT=1\n";
        }
        if loaded {
            out += "SDK_HELPER_MODULE name=Sdk.LoadedProbes\n";
        }
        if mode != Unprofiled {
            out += "SDK_LOADER_DEFINED\n";
            out += if mode == Race {
                "SDK_LOADER_DEFERRED\n"
            } else {
                "SDK_LOADER_INJECTED method=Main\n"
            };
            out += "SDK_LOADER_INJECTED method=TriggerLoad\nLOADER_METHODS count=2 noinline=True\n";
            out += "Loader __ClrProfilerSdk.AssemblyLoader::TryLoad (0x06000001)\n  IL_0000: call 0x0a000001 /* System.Reflection.Assembly::LoadFrom (string) -> System.Reflection.Assembly */\n  .catch 0x01000002 /* System.Exception */ { // IL_0005 to IL_0007\n  }\n\n";
            out += "Loader __ClrProfilerSdk.AssemblyLoader::Load (0x06000002)\n  IL_0000: callvirt 0x0a000003 /* System.Reflection.Assembly::CreateInstance (string) -> object */\n\n";
            if loaded {
                out += "SDK_LOADED_PROBES_INSTRUMENTED\n";
            }
        }
        for value in 1..4 {
            writeln!(out, "TARGET_CALL value={value}").unwrap();
            if active {
                out += "LOADED_PROBE_ENTER\n";
            }
            writeln!(out, "TARGET_BODY value={value}").unwrap();
            if active {
                out += "LOADED_PROBE_EXIT\n";
            }
            writeln!(out, "TARGET_RETURN value={value} result={}", value + 41).unwrap();
        }
        writeln!(
            out,
            "ASSEMBLY_LOADER_RESULT sum=129 helper_loaded={}",
            if loaded { "True" } else { "False" }
        )
        .unwrap();
        if mode != Unprofiled {
            out += "SDK_SHUTDOWN\n";
        }
        out
    }

    #[test]
    fn assembly_loader_modes_require_their_exact_outcomes() {
        let modes = [
            "success",
            "missing",
            "missing-type",
            "throw",
            "race",
            "unprofiled",
        ];
        for mode in modes {
            let output = loader_output(LoaderMode::parse(mode).unwrap());
            verify("assembly-loader-profiler", mode, &output).unwrap();
            // Like the managed oracle, the unprofiled control does not require the
            // absence of profiler markers, so a missing-helper run also satisfies it.
            for other in modes
                .iter()
                .filter(|other| **other != mode && (mode, **other) != ("missing", "unprofiled"))
            {
                assert!(
                    verify("assembly-loader-profiler", other, &output).is_err(),
                    "{mode} output must not satisfy {other}"
                );
            }
        }
        let success = loader_output(LoaderMode::Success);
        let swapped = success.replacen(
            "LOADED_PROBE_ENTER\nTARGET_BODY value=2\n",
            "TARGET_BODY value=2\nLOADED_PROBE_ENTER\n",
            1,
        );
        rejects(
            "assembly-loader-profiler",
            "success",
            &swapped,
            "loaded probe execution order differs at item 6: observed \"TARGET_BODY value=2\", expected \"LOADED_PROBE_ENTER\"",
        );
        let late = success.replacen(
            "HELPER_INITIALIZED\nAPPLICATION_BEGIN no_startup_hook=True\n",
            "APPLICATION_BEGIN no_startup_hook=True\nHELPER_INITIALIZED\n",
            1,
        );
        rejects(
            "assembly-loader-profiler",
            "success",
            &late,
            "HELPER_INITIALIZED (line 2) must precede APPLICATION_BEGIN (line 1)",
        );
        rejects(
            "assembly-loader-profiler",
            "success",
            &success.replace("SDK_LOADER_INJECTED method=TriggerLoad\n", ""),
            "missing marker \"SDK_LOADER_INJECTED method=TriggerLoad\"",
        );
        rejects(
            "assembly-loader-profiler",
            "success",
            &(success.clone() + "HELPER_BOOTSTRAP_ATTEMPT=1\n"),
            "observed 2 HELPER_BOOTSTRAP_ATTEMPT=1 markers, expected 1",
        );
        rejects(
            "assembly-loader-profiler",
            "success",
            &success.replacen("LOAD_BARRIER_ORIGINAL\n", "", 1),
            "observed 17 LOAD_BARRIER_ORIGINAL lines, expected 18",
        );
        rejects(
            "assembly-loader-profiler",
            "success",
            &success.replace("System.Exception", "System.Object"),
            "System.Exception catch region",
        );
        rejects(
            "assembly-loader-profiler",
            "success",
            &(success.clone() + "token unresolved\n"),
            "unexpected marker \"unresolved\"",
        );
        rejects(
            "assembly-loader-profiler",
            "missing",
            &loader_output(LoaderMode::Throw),
            "helper_loaded=False",
        );
        rejects(
            "assembly-loader-profiler",
            "sometimes",
            &success,
            "no \"sometimes\" oracle",
        );
    }

    fn assembly(
        name: &str,
        mvid: &str,
        public_key: &str,
        culture: &str,
        references: Vec<Value>,
    ) -> Value {
        json!({"mvid": mvid, "token": 0x2000_0001, "name": name, "version": "1.2.3.4", "culture": culture,
               "public_key": public_key, "hash_algorithm": 0x8004, "flags": if public_key.is_empty() { 0 } else { 1 },
               "references": references})
    }

    fn reference(token: u32, name: &str, kind: &str, key: &str, culture: &str) -> Value {
        json!({"token": token, "name": name, "version": "1.2.3.0", "culture": culture, "key_kind": kind,
               "key": key, "hash": format!("80{:02x}ff", token & 0xff), "flags": u32::from(kind == "public_key")})
    }

    fn module_output(details: bool) -> String {
        let synthetic_name = format!(
            "AssemblyMetadata_{}.resources",
            "\u{e9}\u{1f980}".repeat(60)
        );
        let synthetic_references = (0..70)
            .map(|i| {
                let (kind, key) = match i % 3 {
                    0 => ("none", String::new()),
                    1 => ("public_key", "0024000004800000".into()),
                    _ => ("token", format!("01020304050607{i:02x}")),
                };
                reference(
                    0x2300_0001 + i,
                    &format!("{synthetic_name}{}{i}", "R".repeat(300)),
                    kind,
                    &key,
                    if i % 2 == 0 { "" } else { "fr-FR" },
                )
            })
            .collect();
        let assemblies = [
            (
                "0x100",
                "RuntimeFixture.dll",
                assembly(
                    "RuntimeFixture",
                    "aaaaaaaa-0000-4000-8000-000000000001",
                    "",
                    "",
                    vec![
                        reference(
                            0x2300_0001,
                            "System.Runtime",
                            "token",
                            "b03f5f7f11d50a3a",
                            "",
                        ),
                        reference(
                            0x2300_0002,
                            "System.Console",
                            "token",
                            "b03f5f7f11d50a3a",
                            "",
                        ),
                    ],
                ),
            ),
            (
                "0x200",
                "System.Private.CoreLib.dll",
                assembly(
                    "System.Private.CoreLib",
                    "bbbbbbbb-0000-4000-8000-000000000002",
                    "00240000048000009400",
                    "",
                    vec![],
                ),
            ),
            (
                "0x300",
                "AssemblyMetadataFixture.dll",
                assembly(
                    &synthetic_name,
                    "13036265-225d-49b3-a71a-9d76eab39a44",
                    "",
                    "en-US",
                    synthetic_references,
                ),
            ),
        ];
        let mut out = String::from("SDK_INITIALIZED runtime=10.0.0\n");
        for (module, scope, expected) in &assemblies {
            let text = |key: &str| expected[key].as_str().unwrap().to_owned();
            let number = |key: &str| expected[key].as_u64().unwrap();
            writeln!(out, "SDK_MODULE id={module} name=\"{scope}\" path=\"C:\\\\runtime\\\\{scope}\" base=0x7ff0 assembly=1").unwrap();
            writeln!(out, "SDK_METADATA module={module} name=\"{scope}\" mvid={} metadata_version=\"v4.0.30319\" token=0x00000001", text("mvid").to_uppercase()).unwrap();
            writeln!(out, "SDK_ASSEMBLY module={module} token=0x{:08x} name=\"{}\" version={} culture=\"{}\" public_key=[{}] hash_algorithm=0x{:08x} flags=0x{:08x}",
                number("token"), text("name"), text("version"), text("culture"), byte_list(&text("public_key")), number("hash_algorithm"), number("flags")).unwrap();
            let references = expected["references"].as_array().unwrap();
            writeln!(
                out,
                "SDK_ASSEMBLY_REFS module={module} count={}",
                references.len()
            )
            .unwrap();
            // Native enumeration order need not follow tokens; the oracle sorts rows.
            for row in references.iter().rev() {
                let text = |key: &str| row[key].as_str().unwrap().to_owned();
                writeln!(out, "SDK_ASSEMBLY_REF module={module} token=0x{:08x} name=\"{}\" version={} culture=\"{}\" key_kind={} key=[{}] hash=[{}] flags=0x{:08x}",
                    row["token"].as_u64().unwrap(), text("name"), text("version"), text("culture"), text("key_kind"), byte_list(&text("key")), byte_list(&text("hash")), row["flags"].as_u64().unwrap()).unwrap();
            }
        }
        if details {
            out += "SDK_TYPE module=0x100 token=0x02000001 name=\"<Module>\" attributes=0x00000000 extends=0x00000000\n";
            out += "SDK_TYPE module=0x100 token=0x02000002 name=\"RuntimeFixture.Program\" attributes=0x00100180 extends=0x01000001\n";
            out += "SDK_METHOD module=0x100 token=0x06000001 type=\"RuntimeFixture.Program\" name=\"Target\" signature=[00, 00, 08]\n";
        }
        for (_, _, expected) in &assemblies {
            writeln!(out, "ASSEMBLY_EXPECTED={expected}").unwrap();
        }
        out += "ASSEMBLY_METADATA_UNLOADED=1\n";
        out += "MODULE_EXPECTED name=RuntimeFixture.dll mvid=aaaaaaaa-0000-4000-8000-000000000001 metadata_version=v4.0.30319 token=0x00000001 types=2\n";
        out += "TYPE_EXPECTED name=RuntimeFixture.Program token=0x02000002 attributes=0x00100180\n";
        out += "METHOD_EXPECTED name=Target token=0x06000001\nSDK_SHUTDOWN modules=3\n";
        out
    }

    #[test]
    fn module_metadata_compares_manifests_references_and_details() {
        let details = module_output(true);
        let summary = module_output(false);
        verify("module-profiler", "success", &details).unwrap();
        verify("module-profiler", "summary", &summary).unwrap();
        rejects(
            "module-profiler",
            "summary",
            &details,
            "summary mode must not list SDK_TYPE or SDK_METHOD details",
        );
        rejects(
            "module-profiler",
            "success",
            &summary,
            "module 0x100 lists 0 SDK_TYPE rows, managed reflection found 2 types",
        );

        let dropped = details
            .lines()
            .filter(|line| !line.starts_with("SDK_ASSEMBLY_REF module=0x300 token=0x23000005 "))
            .collect::<Vec<_>>()
            .join("\n");
        rejects(
            "module-profiler",
            "summary",
            &dropped,
            "observed 69 SDK_ASSEMBLY_REF rows for module 0x300",
        );
        let miscounted = details.replace(
            "SDK_ASSEMBLY_REFS module=0x100 count=2",
            "SDK_ASSEMBLY_REFS module=0x100 count=3",
        );
        rejects(
            "module-profiler",
            "summary",
            &miscounted,
            "missing \"SDK_ASSEMBLY_REFS module=0x100 count=2\" for \"RuntimeFixture\"",
        );
        let flags = details.replace(
            "hash_algorithm=0x00008004 flags=0x00000001",
            "hash_algorithm=0x00008004 flags=0x00000003",
        );
        rejects(
            "module-profiler",
            "summary",
            &flags,
            "assembly manifest of \"System.Private.CoreLib\" (module 0x200) differs from managed PE decoding: flags: observed Number(3), expected Number(1)",
        );
        let hash = details.replace("hash=[80, 02, ff]", "hash=[80, 02, fe]");
        rejects(
            "module-profiler",
            "summary",
            &hash,
            "assembly reference 1 of \"RuntimeFixture\" (module 0x100) differs from managed PE decoding: hash: observed String(\"8002fe\"), expected String(\"8002ff\")",
        );
        let culture = details
            .replace("culture=\"en-US\"", "culture=\"en-GB\"")
            .replace("\"culture\":\"en-US\"", "\"culture\":\"en-GB\"");
        rejects(
            "module-profiler",
            "summary",
            &culture,
            "synthetic assembly culture: observed String(\"en-GB\"), expected \"en-US\"",
        );
        let unloaded = details.replace(
            "ASSEMBLY_METADATA_UNLOADED=1",
            "ASSEMBLY_METADATA_UNLOADED=0",
        );
        rejects(
            "module-profiler",
            "success",
            &unloaded,
            "missing marker \"ASSEMBLY_METADATA_UNLOADED=1\"",
        );
        let mvid = details.replace(
            "mvid=AAAAAAAA-0000-4000-8000-000000000001",
            "mvid=AAAAAAAA-0000-4000-8000-000000000009",
        );
        rejects(
            "module-profiler",
            "success",
            &mvid,
            "no callback metadata for assembly \"RuntimeFixture\"",
        );
        let method = details.replace("signature=[00, 00, 08]", "signature=[00, 01, 08, 08]");
        rejects(
            "module-profiler",
            "success",
            &method,
            "no SDK_METHOD row for RuntimeFixture.Program::Target",
        );
        let attributes = details.replace(
            "TYPE_EXPECTED name=RuntimeFixture.Program token=0x02000002 attributes=0x00100180",
            "TYPE_EXPECTED name=RuntimeFixture.Program token=0x02000002 attributes=0x00100181",
        );
        rejects(
            "module-profiler",
            "success",
            &attributes,
            "no SDK_TYPE row matches TYPE_EXPECTED",
        );
        rejects(
            "module-profiler",
            "success",
            &details.replace("MODULE_EXPECTED", "MODULE_SKIPPED"),
            "missing managed module metadata expectations",
        );
    }

    #[test]
    fn parsing_helpers_follow_the_python_oracle() {
        assert_eq!(lines("a\nb\n"), ["a", "b"]);
        assert_eq!(lines("a\n\nb"), ["a", "", "b"]);
        assert_eq!(lines("a\x0cb\u{2028}"), ["a", "b"]);
        assert!(lines("").is_empty());
        assert_eq!(hex("0x0000"), Ok(0));
        assert_eq!(hex("00bd"), Ok(0xbd));
        assert_eq!(hex("-0X10"), Ok(-16));
        assert!(hex("0x").is_err() && hex("0xg1").is_err() && hex("").is_err());
        assert_eq!(hex_len("2800000a"), Ok(4));
        assert_eq!(hex_len(" 28 00\t0a "), Ok(3));
        assert!(hex_len("280").is_err() && hex_len("2 8").is_err() && hex_len("zz").is_err());
        let parsed = fields(r#"SDK_ASSEMBLY_REF module=0x1 token=0x23000002 name="a b=c" culture="" key=[01, ab] hash=[] flags=0x00000001 version=1.0.0.0"#).unwrap();
        assert_eq!(
            Value::Object(parsed),
            json!({"token": 0x2300_0002, "name": "a b=c", "culture": "", "key": "01ab", "hash": "", "flags": 1, "version": "1.0.0.0"})
        );
        assert!(
            fields("SDK_ASSEMBLY token=0xzz")
                .unwrap_err()
                .contains("token")
        );
        assert!(
            truthy(Some(&json!("x")))
                && !truthy(Some(&json!("")))
                && !truthy(Some(&json!([])))
                && !truthy(None)
        );
    }

    #[test]
    fn logs_are_strict_utf8_with_universal_newlines() {
        let scratch = crate::process::Scratch::new(&std::env::temp_dir()).unwrap();
        let log = scratch.path().join("child.log");
        fs::write(&log, b"one\r\ntwo\rthree\n").unwrap();
        assert_eq!(read_log(&log).unwrap(), "one\ntwo\nthree\n");
        fs::write(&log, b"bad \xff byte\n").unwrap();
        assert!(
            read_log(&log)
                .unwrap_err()
                .to_string()
                .contains("not valid UTF-8")
        );
        assert!(covers("entry-exit-profiler") && !covers("minimal-profiler"));
    }

    #[test]
    fn handles_hold_what_their_kinds_say_until_they_are_destroyed() {
        let success = "\
SDK_INITIALIZED runtime=10.0.16 object_handles=true
HANDLE_FIXTURE_HELD weak=0/4 strong=4/4 pinned=4/4
SDK_HANDLES_HELD weak=0/4 strong=4/4 pinned=4/4 same=8 pinned_moved=0 strong_moved=4
HANDLE_FIXTURE_RELEASED strong=0/4 pinned=0/4
SDK_SHUTDOWN destroyed=12 errors=0 polls=20 watched_alive=true after_shutdown=Shutdown notified=89 reentered=0
";
        verify("handle-profiler", "success", success).unwrap();
        // A strongly held object may stay where it was.
        let unmoved = success.replace("strong_moved=4", "strong_moved=0");
        verify("handle-profiler", "success", &unmoved).unwrap();
        for (from, to, needle) in [
            // What the fixture saw of its own objects.
            (
                "HELD weak=0/4",
                "HELD weak=1/4",
                "did not hold what their kinds say",
            ),
            (
                "HELD weak=0/4 strong=4/4",
                "HELD weak=0/4 strong=3/4",
                "did not hold",
            ),
            (
                "pinned=4/4\nSDK_HANDLES_HELD",
                "pinned=0/4\nSDK_HANDLES_HELD",
                "did not hold",
            ),
            (
                "RELEASED strong=0/4",
                "RELEASED strong=1/4",
                "outlived the handles",
            ),
            (
                "pinned=0/4\nSDK_SHUTDOWN",
                "pinned=4/4\nSDK_SHUTDOWN",
                "outlived the handles",
            ),
            (
                "HELD weak=0/4",
                "HELD weak=0/0",
                "is not a count of some objects",
            ),
            (
                "HELD weak=0/4",
                "HELD weak=5/4",
                "is not a count of some objects",
            ),
            // What the profiler saw through its handles.
            (
                "HELD weak=0/4 strong=4/4 pinned=4/4 same",
                "HELD weak=0/4 strong=4/4 pinned=3/4 same",
                "in pinned",
            ),
            (
                "HELD weak=0/4 strong=4/4 pinned=4/4 same",
                "HELD weak=1/4 strong=4/4 pinned=4/4 same",
                "in weak",
            ),
            ("same=8", "same=7", "did not read each live object"),
            (
                "pinned_moved=0",
                "pinned_moved=1",
                "did not read each live object",
            ),
            ("destroyed=12", "destroyed=11", "is not every handle"),
            ("errors=0", "errors=1", "is not every handle"),
            (
                "object_handles=true",
                "object_handles=false",
                "object_handles=true",
            ),
            // The handle on the thread of the profiler, and the reports of the runtime.
            ("polls=20", "polls=0", "used until shutdown"),
            (
                "watched_alive=true",
                "watched_alive=false",
                "used until shutdown",
            ),
            (
                "after_shutdown=Shutdown",
                "after_shutdown=none",
                "used until shutdown",
            ),
            ("notified=89", "notified=0", "used until shutdown"),
            ("reentered=0", "reentered=13", "used until shutdown"),
            (
                "SDK_SHUTDOWN destroyed",
                "SDK_STOPPED destroyed",
                "exactly one SDK_SHUTDOWN",
            ),
        ] {
            assert!(success.contains(from), "{from:?}");
            rejects(
                "handle-profiler",
                "success",
                &success.replacen(from, to, 1),
                needle,
            );
        }

        // Without a profiler nothing holds the objects, and nothing is printed for one.
        let unprofiled = "\
HANDLE_FIXTURE_HELD weak=0/4 strong=0/4 pinned=0/4
HANDLE_FIXTURE_RELEASED strong=0/4 pinned=0/4
";
        verify("handle-profiler", "unprofiled", unprofiled).unwrap();
        rejects(
            "handle-profiler",
            "unprofiled",
            &unprofiled.replace(
                "strong=0/4 pinned=0/4\nHANDLE_FIXTURE_RELEASED",
                "strong=4/4 pinned=0/4\nHANDLE_FIXTURE_RELEASED",
            ),
            "outlived a collection without a profiler",
        );
        rejects("handle-profiler", "unprofiled", success, "SDK_");
        rejects("handle-profiler", "success", unprofiled, "did not hold");
    }

    #[test]
    fn attach_sees_only_what_is_thrown_after_the_runtime_loaded_the_profiler() {
        const ANSWER: &str = "ATTACH_RESPONSE hresult=0x00000000\n";
        const INITIALIZED: &str = "SDK_INITIALIZED runtime=10.0.16 attached=true";
        const WORK: &str = "after=5 allocated=20000000";
        let success = format!(
            "ATTACH_READY pid=4242 round=1\n\
             {INITIALIZED} detach_after=Some(5) startup_only_refused=true session=true\n\
             SDK_ATTACH_COMPLETE\n\
             {ANSWER}\
             SDK_DETACH_REQUESTED stopped=Some(Ok(())) requested=Ok(())\n\
             ATTACH_ROUND round=1 {WORK} profiler_libraries=1\n\
             ATTACH_READY pid=4242 round=2\n\
             SDK_DETACHED exceptions=5 markers=5 attach_completions=1 samples=190\n\
             SDK_RELEASED\n\
             ATTACH_UNLOADED profiler_libraries=0\n\
             {INITIALIZED} detach_after=None startup_only_refused=true session=true\n\
             SDK_ATTACH_COMPLETE\n\
             {ANSWER}\
             ATTACH_ROUND round=2 {WORK} profiler_libraries=1\n\
             ATTACH_FIXTURE before=3 rounds=2\n\
             SDK_SHUTDOWN exceptions=6 markers=5 attach_completions=1 samples=201\n"
        );
        verify("attach-profiler", "success", &success).unwrap();
        // The driver can print an answer before it has read what the profiler printed
        // while the runtime attached it, and the first profiler can ask to be detached
        // after the fixture has said that its round is over.
        let early = success.replacen(
            &format!("SDK_ATTACH_COMPLETE\n{ANSWER}"),
            &format!("{ANSWER}SDK_ATTACH_COMPLETE\n"),
            1,
        );
        assert_ne!(early, success);
        verify("attach-profiler", "success", &early).unwrap();
        let request = "SDK_DETACH_REQUESTED stopped=Some(Ok(())) requested=Ok(())\n";
        let ready = "ATTACH_READY pid=4242 round=2\n";
        let late = success
            .replace(request, "")
            .replace(ready, &format!("{ready}{request}"));
        assert_ne!(late, success);
        verify("attach-profiler", "success", &late).unwrap();

        let unfinished = success
            .replacen("SDK_ATTACH_COMPLETE\n", "", 1)
            .replace("SDK_DETACHED", "SDK_ATTACH_COMPLETE\nSDK_DETACHED");
        let not_gone = success
            .replace("SDK_RELEASED\n", "")
            .replace("ATTACH_FIXTURE", "SDK_RELEASED\nATTACH_FIXTURE");
        for (changed, needle) in [
            // What each profiler saw.
            (
                success.replacen("markers=5", "markers=8", 1),
                "first profiler saw 8 of the 5",
            ),
            (
                success.replace("exceptions=6 markers=5", "exceptions=6 markers=4"),
                "second profiler saw 4",
            ),
            (
                success.replace("exceptions=5", "exceptions=4"),
                "first profiler saw 5 of the 5",
            ),
            (
                success.replace("samples=190", "samples=0"),
                "first profiler delivered 0 samples",
            ),
            (
                success.replace("samples=201", "samples=900000"),
                "second profiler delivered 900000",
            ),
            (
                success.replacen("attach_completions=1", "attach_completions=0", 1),
                "first profiler was not completed",
            ),
            // How each profiler was loaded.
            (
                success.replacen("attached=true", "attached=false", 1),
                "not initialized for attach as asked",
            ),
            (
                success.replace("detach_after=Some(5)", "detach_after=None"),
                "not initialized for attach as asked",
            ),
            (
                success.replace("detach_after=None", "detach_after=Some(5)"),
                "not initialized for attach as asked",
            ),
            (
                success.replacen("refused=true", "refused=false", 1),
                "not initialized for attach as asked",
            ),
            (
                success.replace(
                    "=None startup_only_refused=true session=true",
                    "=None startup_only_refused=true session=false",
                ),
                "not initialized for attach as asked",
            ),
            (
                success.replacen("0x00000000", "0x80131368", 1),
                "did not attach both",
            ),
            (success.replacen(ANSWER, "", 1), "did not attach both"),
            (
                unfinished,
                "first profiler was not attached while the fixture waited",
            ),
            // The detach.
            (
                success.replace("stopped=Some(Ok(()))", "stopped=Some(Err(Shutdown))"),
                "could not ask to be detached",
            ),
            (
                success.replace("requested=Ok(())", "requested=Err(Shutdown)"),
                "could not ask to be detached",
            ),
            (
                success.replace("SDK_DETACHED", "SDK_NOT_DETACHED"),
                "exactly 1 SDK_DETACHED",
            ),
            (
                success.replace("SDK_RELEASED\n", ""),
                "exactly 1 SDK_RELEASED",
            ),
            (
                success.replace("ATTACH_UNLOADED profiler_libraries=0\n", ""),
                "exactly 1 ATTACH_UNLOADED",
            ),
            (
                success.replace(
                    "UNLOADED profiler_libraries=0",
                    "UNLOADED profiler_libraries=2",
                ),
                "detached profiler stayed",
            ),
            (not_gone, "not gone before the second was attached"),
            (
                success.replace(
                    "round=2 after=5 allocated=20000000 profiler_libraries=1",
                    "round=2 after=5 allocated=20000000 profiler_libraries=0",
                ),
                "second profiler is not loaded",
            ),
            // The fixture.
            (
                success.replace("before=3", "before=0"),
                "did not throw first",
            ),
            (
                success.replace("rounds=2", "rounds=1"),
                "did not throw first",
            ),
            (
                success.replace("ATTACH_READY pid=4242 round=2\n", ""),
                "exactly 2 ATTACH_READY",
            ),
            (
                success.replace(
                    "round=2 after=5 allocated=20000000",
                    "round=2 after=5 allocated=2000",
                ),
                "too little in a round",
            ),
            (
                success.replace("ATTACH_ROUND round=2", "ATTACH_ROUND round=3"),
                "out of order",
            ),
        ] {
            assert_ne!(changed, success, "{needle}");
            let error = verify("attach-profiler", "success", &changed).expect_err(needle);
            assert!(error.contains(needle), "{needle}: {error}");
        }

        // Without a request there is no profiler, no library and no answer.
        let alone = format!(
            "ATTACH_READY pid=4242 round=1\n\
             ATTACH_ROUND round=1 {WORK} profiler_libraries=0\n\
             ATTACH_READY pid=4242 round=2\n\
             ATTACH_ROUND round=2 {WORK} profiler_libraries=0\n\
             ATTACH_FIXTURE before=3 rounds=2\n"
        );
        verify("attach-profiler", "unattached", &alone).unwrap();
        assert!(verify("attach-profiler", "unattached", &success).is_err());
        assert!(verify("attach-profiler", "success", &alone).is_err());
        let loaded = alone.replacen("libraries=0", "libraries=1", 1);
        assert!(verify("attach-profiler", "unattached", &loaded).is_err());

        // A profiler that does not attach is turned away each time, and none of it runs.
        let no = "ATTACH_RESPONSE hresult=0x80131368\n";
        let refused = alone.replace("ATTACH_ROUND", &format!("{no}ATTACH_ROUND"));
        verify("attach-profiler", "refused", &refused).unwrap();
        assert!(verify("attach-profiler", "refused", &alone).is_err());
        assert!(verify("attach-profiler", "refused", &success).is_err());
        assert!(verify("attach-profiler", "unattached", &refused).is_err());
        let failed = refused.replacen("0x80131368", "0x80004005", 1);
        assert!(
            verify("attach-profiler", "refused", &failed)
                .unwrap_err()
                .contains("not attachable")
        );
        let once = refused.replacen(no, "", 1);
        assert!(verify("attach-profiler", "refused", &once).is_err());
        let ran = refused.replace("ATTACH_FIXTURE", "SDK_INITIALIZED\nATTACH_FIXTURE");
        assert!(verify("attach-profiler", "refused", &ran).is_err());
        let kept = refused.replacen("libraries=0", "libraries=2", 1);
        assert!(verify("attach-profiler", "refused", &kept).is_err());
    }

    #[test]
    fn enter_leave_hooks_count_each_way_into_and_out_of_a_function() {
        const FIXTURE: &str = "ENTER_LEAVE_FIXTURE add=1000 mix=1000 wide=1000 split=1000 \
                               scale=1000 halve=1000 catching=400 throwing=400 thrown=100 \
                               descend=1025 tail=300 unhooked=1000 results_ok=True\n";
        let success = format!(
            "SDK_INITIALIZED runtime=10.0.16 hooks=enter,leave,tail_call path=with-info\n\
             {FIXTURE}\
             SDK_HOOKS function=EnterLeaveEmitted.TailCaller enter=300 leave=0 tail_call=300\n\
             SDK_HOOKS function=EnterLeaveEmitted.TailTarget enter=300 leave=300 tail_call=0\n\
             SDK_HOOKS function=EnterLeaveWork.Add enter=1000 leave=1000 tail_call=0\n\
             SDK_HOOKS function=EnterLeaveWork.Catching enter=400 leave=400 tail_call=0\n\
             SDK_HOOKS function=EnterLeaveWork.Descend enter=1025 leave=1025 tail_call=0\n\
             SDK_HOOKS function=EnterLeaveWork.Halve enter=1000 leave=1000 tail_call=0\n\
             SDK_HOOKS function=EnterLeaveWork.Mix enter=1000 leave=1000 tail_call=0\n\
             SDK_HOOKS function=EnterLeaveWork.Scale enter=1000 leave=1000 tail_call=0\n\
             SDK_HOOKS function=EnterLeaveWork.Split enter=1000 leave=1000 tail_call=0\n\
             SDK_HOOKS function=EnterLeaveWork.Wide enter=1000 leave=1000 tail_call=0\n\
             SDK_HOOKS function=EnterLeaveWork.Throwing enter=400 leave=300 tail_call=0\n\
             SDK_SHUTDOWN hooked=11 skipped=809 compiled_again=2 stray=0\n"
        );
        verify("enter-leave-profiler", "success", &success).unwrap();
        for (from, to, needle) in [
            // What the fixture did.
            (
                "results_ok=True",
                "results_ok=False",
                "returned something else",
            ),
            ("thrown=100", "thrown=400", "threw from every call"),
            ("thrown=100", "thrown=0", "no thrown calls"),
            ("tail=300", "tail=0", "no tail calls"),
            ("unhooked=1000", "unhooked=0", "no unhooked calls"),
            // What the hooks counted.
            (
                "Add enter=1000",
                "Add enter=999",
                "EnterLeaveWork.Add called its hooks [999, 1000, 0]",
            ),
            (
                "Mix enter=1000 leave=1000",
                "Mix enter=1000 leave=0",
                "EnterLeaveWork.Mix",
            ),
            (
                "Throwing enter=400 leave=300",
                "Throwing enter=400 leave=400",
                "expected [400, 300, 0]",
            ),
            (
                "Catching enter=400 leave=400",
                "Catching enter=400 leave=300",
                "EnterLeaveWork.Catching",
            ),
            (
                "Descend enter=1025",
                "Descend enter=25",
                "EnterLeaveWork.Descend",
            ),
            (
                "leave=0 tail_call=300",
                "leave=300 tail_call=0",
                "expected [300, 0, 300]",
            ),
            (
                "TailTarget enter=300 leave=300 tail_call=0",
                "TailTarget enter=300 leave=300 tail_call=300",
                "EnterLeaveEmitted.TailTarget",
            ),
            // Which functions called them.
            (
                "SDK_HOOKS function=EnterLeaveWork.Mix",
                "SDK_HOOKS function=EnterLeaveWork.Max",
                "exactly one SDK_HOOKS line of EnterLeaveWork.Mix",
            ),
            (
                "SDK_SHUTDOWN",
                "SDK_HOOKS function=EnterLeaveOther.Unhooked enter=1000 leave=1000 tail_call=0\nSDK_SHUTDOWN",
                "12 functions called the hooks",
            ),
            (
                "Halve enter=1000 leave=1000",
                "Halve enter=1000 leave=999",
                "EnterLeaveWork.Halve",
            ),
            ("Wide enter=1000", "Wide enter=0", "EnterLeaveWork.Wide"),
            ("wide=1000", "wide=0", "no wide calls"),
            // How the code reaches the hooks.
            ("path=with-info", "path=fast", "on the with-info path"),
            (
                "SDK_SHUTDOWN",
                "SDK_HOOKS function=EnterLeaveWork.Add enter=1000 leave=1000 tail_call=0\nSDK_SHUTDOWN",
                "exactly one SDK_HOOKS line of EnterLeaveWork.Add",
            ),
            ("hooked=11", "hooked=12", "hooked other functions"),
            ("skipped=809", "skipped=0", "asked about no other function"),
            ("stray=0", "stray=3", "left alone called a hook"),
            (
                "SDK_INITIALIZED",
                "SDK_STARTED",
                "exactly one SDK_INITIALIZED",
            ),
            ("SDK_SHUTDOWN", "SDK_STOPPED", "exactly one SDK_SHUTDOWN"),
        ] {
            let changed = success.replacen(from, to, 1);
            assert_ne!(changed, success, "{from}");
            rejects("enter-leave-profiler", "success", &changed, needle);
        }

        // The same counts on the fast path, when the profiler says that it took it.
        let fast = success.replace("path=with-info", "path=fast");
        verify("enter-leave-profiler", "fast", &fast).unwrap();
        rejects("enter-leave-profiler", "fast", &success, "on the fast path");
        let lost = fast.replace("Split enter=1000 leave=1000", "Split enter=1000 leave=0");
        rejects(
            "enter-leave-profiler",
            "fast",
            &lost,
            "EnterLeaveWork.Split",
        );

        // Without a profiler the fixture runs alone and gets the same results.
        verify("enter-leave-profiler", "unprofiled", FIXTURE).unwrap();
        rejects("enter-leave-profiler", "unprofiled", &success, "SDK_");
        rejects(
            "enter-leave-profiler",
            "success",
            FIXTURE,
            "exactly one SDK_HOOKS line",
        );
        let wrong = FIXTURE.replace("results_ok=True", "results_ok=False");
        rejects(
            "enter-leave-profiler",
            "unprofiled",
            &wrong,
            "returned something else",
        );
    }

    #[test]
    fn allocation_sampling_compares_the_estimates_with_what_the_runtime_counted() {
        let success = "\
SDK_INITIALIZED runtime=10.0.16 event_pipe=true sampling=randomized
ALLOCATION_FIXTURE small=2000000 small_bytes=160000000 large=400 large_bytes=64009600
SDK_ALLOCATION_SAMPLES type=small samples=1539 estimated=157655160 smallest=80 largest=80 kinds=SMALL stacks=0 other_classes=0
SDK_ALLOCATION_SAMPLES type=large samples=316 estimated=63973884 smallest=160024 largest=160024 kinds=LARGE stacks=0 other_classes=0
SDK_ALLOCATION_SAMPLES type=other samples=9 estimated=924226 smallest=32 largest=4752 kinds=SMALL stacks=0 other_classes=4
SDK_SHUTDOWN randomized=1864 ticks=0 passed_over=1 errors=0
";
        verify("allocation-sampling-profiler", "success", success).unwrap();
        // Ticks are written for every object of the large object heap, with the
        // padding of the collector in the size.
        let ticks = "\
SDK_INITIALIZED runtime=11.0.1 event_pipe=true sampling=ticks
ALLOCATION_FIXTURE small=2000000 small_bytes=160000000 large=400 large_bytes=64009600
SDK_ALLOCATION_SAMPLES type=small samples=1502 estimated=160039584 smallest=80 largest=80 kinds=SMALL stacks=0 other_classes=0
SDK_ALLOCATION_SAMPLES type=large samples=401 estimated=64169624 smallest=160032 largest=160056 kinds=LARGE stacks=0 other_classes=0
SDK_ALLOCATION_SAMPLES type=other samples=5 estimated=534984 smallest=32 largest=96 kinds=SMALL stacks=0 other_classes=4
SDK_SHUTDOWN randomized=0 ticks=1908 passed_over=597 errors=0
";
        verify("allocation-sampling-profiler", "ticks", ticks).unwrap();
        // Each mode is the samples that it asks for and not the others.
        for (mode, log) in [("ticks", success), ("success", ticks)] {
            let error = verify("allocation-sampling-profiler", mode, log).unwrap_err();
            assert!(error.contains("missing marker"), "{error}");
        }

        for (from, to, needle) in [
            // An estimate that is a fifth away from what was allocated, either way.
            (
                "estimated=157655160",
                "estimated=127999999",
                "does not estimate",
            ),
            (
                "estimated=157655160",
                "estimated=192000001",
                "does not estimate",
            ),
            ("estimated=63973884", "estimated=0", "does not estimate"),
            // A size that is not the size of the objects of the fixture.
            ("smallest=80 largest=80", "smallest=72 largest=80", "sizes"),
            ("smallest=80 largest=80", "smallest=80 largest=88", "sizes"),
            (
                "smallest=160024 largest=160024",
                "smallest=160024 largest=170024",
                "sizes",
            ),
            // Samples on another heap, of two classes, or none at all.
            (
                "kinds=LARGE",
                "kinds=SMALL,LARGE",
                "not samples of one large type",
            ),
            (
                "largest=80 kinds=SMALL",
                "largest=80 kinds=LARGE",
                "not samples of one small type",
            ),
            (
                "stacks=0 other_classes=0\nSDK_ALLOCATION_SAMPLES type=large",
                "stacks=0 other_classes=1\nSDK_ALLOCATION_SAMPLES type=large",
                "not samples of one small type",
            ),
            ("samples=316", "samples=0", "not samples of one large type"),
            // A fixture that allocated nothing proves nothing.
            ("small=2000000", "small=0", "allocated nothing"),
            // Samples of the other kind, samples that could not be read, and samples
            // that were read and not counted.
            (
                "randomized=1864 ticks=0",
                "randomized=1863 ticks=1",
                "not the samples that were asked for",
            ),
            (
                "errors=0",
                "errors=1",
                "not the samples that were asked for",
            ),
            ("samples=9", "samples=8", "do not add up"),
            ("event_pipe=true", "event_pipe=false", "event_pipe=true"),
            (
                "SDK_SHUTDOWN randomized",
                "SDK_SHUTDOWNS randomized",
                "exactly one SDK_SHUTDOWN",
            ),
        ] {
            assert!(success.contains(from), "{from:?} is not in the log");
            let error = verify(
                "allocation-sampling-profiler",
                "success",
                &success.replace(from, to),
            )
            .unwrap_err();
            assert!(error.contains(needle), "{from:?} to {to:?}: {error}");
        }
    }

    #[test]
    fn cpu_sampling_finds_the_function_that_spends_the_processor() {
        let success = "\
SDK_INITIALIZED runtime=10.0.16 event_pipe=true
CPU_SAMPLING_FIXTURE spin_ms=1200 asked_ms=1200 checksum_ok=True
SDK_CPU_TOP function=CpuSamplingWork.Spin own=781
SDK_CPU_SAMPLES function=CpuSamplingWork.Drive own=0 total=783 waiting=2
SDK_CPU_SAMPLES function=CpuSamplingWork.Idle own=0 total=784 waiting=784
SDK_CPU_SAMPLES function=CpuSamplingWork.Spin own=781 total=783 waiting=2
SDK_SHUTDOWN samples=1756 managed=814 external=942 frames=7162 unresolved=202 threads=2 deliverers=1 suspended=1756 running=0 functions=182 passed_over=1 errors=0
";
        verify("cpu-sampling-profiler", "success", success).unwrap();
        let unprofiled = "CPU_SAMPLING_FIXTURE spin_ms=1201 asked_ms=1200 checksum_ok=True\n";
        verify("cpu-sampling-profiler", "unprofiled", unprofiled).unwrap();
        let error = verify("cpu-sampling-profiler", "unprofiled", success).unwrap_err();
        assert!(error.contains("SDK_"), "{error}");
        let error = verify("cpu-sampling-profiler", "success", unprofiled).unwrap_err();
        assert!(error.contains("SDK_INITIALIZED"), "{error}");

        for (from, to, needle) in [
            ("spin_ms=1200", "spin_ms=1100", "did not spin"),
            ("checksum_ok=True", "checksum_ok=False", "did not spin"),
            // Too few samples to say anything, and more than the runtime can take.
            (
                "Spin own=781\nSDK_CPU_SAMPLES",
                "Spin own=49\nSDK_CPU_SAMPLES",
                "not where the processor went",
            ),
            (
                "Spin own=781 total=783",
                "Spin own=49 total=783",
                "do not show",
            ),
            (
                "Spin own=781 total=783",
                "Spin own=2401 total=2783",
                "do not show",
            ),
            // Another function has more samples of its own.
            (
                "TOP function=CpuSamplingWork.Spin own=781",
                "TOP function=unnamed own=900",
                "not where the processor went",
            ),
            // A stack of the function that spins without its caller.
            (
                "Drive own=0 total=783",
                "Drive own=0 total=782",
                "not in its stacks",
            ),
            (
                "Drive own=0 total=783",
                "Drive own=40 total=783",
                "not in its stacks",
            ),
            // A thread that waits and is found running, or not found.
            (
                "Idle own=0 total=784 waiting=784",
                "Idle own=0 total=784 waiting=700",
                "not found waiting",
            ),
            (
                "Idle own=0 total=784 waiting=784",
                "Idle own=40 total=784 waiting=744",
                "not found waiting",
            ),
            (
                "Idle own=0 total=784 waiting=784",
                "Idle own=0 total=49 waiting=49",
                "not found waiting",
            ),
            ("waiting=784", "waiting=785", "more than once"),
            ("threads=2", "threads=1", "not the samples of two threads"),
            ("errors=0", "errors=1", "not the samples of two threads"),
            (
                "samples=1756",
                "samples=1566",
                "not the samples of two threads",
            ),
            // A sample from another thread, or from outside a suspension.
            ("deliverers=1", "deliverers=2", "outside a suspension"),
            (
                "suspended=1756 running=0",
                "suspended=1755 running=1",
                "outside a suspension",
            ),
            // Stacks that were read past their end: eight times as long, and mostly
            // words that are in no function.
            (
                "frames=7162 unresolved=202",
                "frames=57296 unresolved=50336",
                "not made of frames",
            ),
            ("frames=7162", "frames=1755", "not made of frames"),
            ("frames=7162", "frames=175601", "not made of frames"),
            (
                "SDK_CPU_TOP function",
                "SDK_CPU_TOPS function",
                "exactly one SDK_CPU_TOP",
            ),
        ] {
            assert!(success.contains(from), "{from:?} is not in the log");
            let error = verify(
                "cpu-sampling-profiler",
                "success",
                &success.replace(from, to),
            )
            .unwrap_err();
            assert!(error.contains(needle), "{from:?} to {to:?}: {error}");
        }
    }

    #[test]
    fn event_pipe_compares_what_was_written_delivered_and_read() {
        let success = "\
SDK_INITIALIZED runtime=10.0.16 event_pipe=true
EVENTPIPE_FIXTURE_WROTE work=64 sum=2080 listened=True quiet=False chatty=False
EVENTPIPE_FIXTURE_STOPPED read=True stopped=True late=8
EVENTPIPE_FIXTURE_READ echo=64 sum=2080 parts=64 beats=166 runtime=2 other=0 mismatched=0 names=1:Echo,2:Beat,3:Parts failure=none
SDK_EVENTPIPE_PROVIDERS created=5 fixture=true own=false
SDK_EVENTPIPE_DELIVERED work=64 sum=2080 named=64 stops=1 own=0 runtime=1 other=0 errors=0
SDK_SHUTDOWN echo=64 beats=434 errors=0 stopped=Ok(()) after_shutdown=Shutdown
";
        verify("eventpipe-profiler", "success", success).unwrap();
        // The runtime's own events come when sessions stop, which is a matter of timing.
        let quiet = success.replace("runtime=1 other", "runtime=0 other");
        verify("eventpipe-profiler", "success", &quiet).unwrap();
        for (from, to, needle) in [
            // What the fixture's reader made of the events of the example.
            (
                "failure=none",
                "failure=IOException: closed",
                "did not read what the example writes",
            ),
            (
                "mismatched=0",
                "mismatched=1",
                "did not read what the example writes",
            ),
            (
                "runtime=2 other=0",
                "runtime=2 other=1",
                "did not read what the example writes",
            ),
            ("READ echo=64", "READ echo=63", "is not what"),
            ("parts=64", "parts=63", "is not what"),
            (
                "READ echo=64 sum=2080",
                "READ echo=64 sum=2079",
                "is not what",
            ),
            ("beats=166", "beats=0", "did not read some of the beats"),
            ("beats=166", "beats=435", "did not read some of the beats"),
            (
                "STOPPED read=True",
                "STOPPED read=False",
                "did not see the events in time",
            ),
            // What the session of the example listened to.
            ("listened=True", "listened=False", "did not listen"),
            ("quiet=False", "quiet=True", "more than was asked"),
            ("chatty=False", "chatty=True", "more than was asked"),
            (
                "stopped=True late",
                "stopped=False late",
                "still listened to",
            ),
            ("late=8", "late=0", "wrote no events"),
            ("WROTE work=64", "WROTE work=0", "wrote no events"),
            // What reached the profiler.
            ("DELIVERED work=64", "DELIVERED work=72", "is not what"),
            (
                "DELIVERED work=64 sum=2080",
                "DELIVERED work=64 sum=2081",
                "is not what",
            ),
            ("named=64", "named=0", "is not what"),
            ("stops=1", "stops=0", "is not what"),
            ("other=0 errors=0", "other=0 errors=1", "is not what"),
            ("own=0", "own=64", "must not be told of"),
            (
                "runtime=1 other=0",
                "runtime=1 other=3",
                "must not be told of",
            ),
            (
                "runtime=1 other",
                "runtime=some other",
                "is not a list of counts",
            ),
            (
                "fixture=true",
                "fixture=false",
                "is not the source of the fixture",
            ),
            ("own=false", "own=true", "is not the source of the fixture"),
            ("created=5", "created=0", "is not the source of the fixture"),
            // What the example wrote and what its thread did.
            ("SHUTDOWN echo=64", "SHUTDOWN echo=63", "is not what"),
            (
                "beats=434 errors=0",
                "beats=434 errors=2",
                "was stopped and an event that was refused",
            ),
            (
                "stopped=Ok(())",
                "stopped=Err(Shutdown)",
                "was stopped and an event that was refused",
            ),
            (
                "stopped=Ok(())",
                "stopped=none",
                "was stopped and an event that was refused",
            ),
            (
                "after_shutdown=Shutdown",
                "after_shutdown=none",
                "was stopped and an event that was refused",
            ),
            ("event_pipe=true", "event_pipe=false", "event_pipe=true"),
            (
                "SDK_SHUTDOWN echo",
                "SDK_SHUTDOWNS echo",
                "exactly one SDK_SHUTDOWN",
            ),
            (
                "EVENTPIPE_FIXTURE_READ",
                "EVENTPIPE_FIXTURE_RED",
                "exactly one EVENTPIPE_FIXTURE_READ",
            ),
        ] {
            assert!(success.contains(from), "{from:?} is not in the log");
            rejects(
                "eventpipe-profiler",
                "success",
                &success.replacen(from, to, 1),
                needle,
            );
        }

        // Without a profiler nothing listens to the fixture, and nothing writes to the
        // provider that it reads.
        let unprofiled = "\
EVENTPIPE_FIXTURE_WROTE work=64 sum=2080 listened=False quiet=False chatty=False
EVENTPIPE_FIXTURE_STOPPED read=True stopped=True late=8
EVENTPIPE_FIXTURE_READ echo=0 sum=0 parts=0 beats=0 runtime=1 other=0 mismatched=0 names= failure=none
";
        verify("eventpipe-profiler", "unprofiled", unprofiled).unwrap();
        for (from, to) in [
            ("listened=False", "listened=True"),
            ("echo=0", "echo=1"),
            ("parts=0", "parts=1"),
            ("beats=0", "beats=1"),
        ] {
            rejects(
                "eventpipe-profiler",
                "unprofiled",
                &unprofiled.replacen(from, to, 1),
                "without a profiler",
            );
        }
        rejects("eventpipe-profiler", "unprofiled", success, "SDK_");
        rejects(
            "eventpipe-profiler",
            "success",
            unprofiled,
            "SDK_INITIALIZED",
        );
    }

    #[test]
    fn coverage_compares_edge_counts_with_what_the_fixture_expects() {
        let success = "\
SDK_COVERAGE_SITE offset=0x0018 opcode=blt.s edges=0..2
SDK_COVERAGE_SITE offset=0x001d opcode=ble.s edges=2..4
SDK_COVERAGE_SITE offset=0x002c opcode=switch edges=4..8
SDK_COVERAGE_INSTRUMENTED methods=9 string=70000904 sites=3 edges=8
COVERAGE_HITS=8 FINALLY_COUNT=8 SUM=180
COVERAGE_EXPECTED loop=7/8 condition=3/5 cases=2,0,1 default=5
COVERAGE_EDGE_HITS=0:8,1:7,2:3,3:5,4:5,5:2,7:1
";
        verify("coverage-profiler", "success", success).unwrap();
        // The compiler may turn either condition round.
        let turned = success.replace("0:8,1:7,2:3,3:5", "0:7,1:8,2:5,3:3");
        verify("coverage-profiler", "success", &turned).unwrap();
        for (from, to, needle) in [
            // A way that was not counted, and one that was counted for another.
            (
                "0:8,1:7",
                "0:8",
                "went their two ways [[0, 8], [3, 5]] times",
            ),
            (
                "2:3,3:5",
                "2:5,3:5",
                "went their two ways [[5, 5], [7, 8]] times",
            ),
            ("0:8,1:7,2:3,3:5", "0:8,1:3,2:7,3:5", "went their two ways"),
            // The cases are in the order of the source, after the way on.
            (
                "5:2,7:1",
                "5:1,7:2",
                "its cases [1, 0, 2], expected 5 and [2, 0, 1]",
            ),
            ("4:5,5:2", "4:2,5:5", "took no case 2 times"),
            ("5:2,7:1", "5:2,6:1,7:1", "its cases [2, 1, 1]"),
            // Edges that no site has, and sites that the summary does not count.
            ("7:1", "7:1,8:1", "edge 8 was counted and no site has it"),
            ("7:1", "7:one", "malformed edge count \"7:one\""),
            (
                "edges=8\n",
                "edges=9\n",
                "does not count 3 sites and 8 edges",
            ),
            ("sites=3", "sites=2", "does not count 3 sites and 8 edges"),
            // Sites out of order, with a gap, with one edge, and of the wrong kinds.
            ("edges=2..4", "edges=3..4", "has edges 3..4 after edge 2"),
            (
                "offset=0x001d",
                "offset=0x0010",
                "after edge 2 and offset 0x0018",
            ),
            ("edges=4..8", "edges=4..5", "has edges 4..5 after edge 4"),
            (
                "opcode=switch",
                "opcode=beq",
                "expected one switch site, observed 0",
            ),
            (
                "opcode=ble.s",
                "opcode=switch",
                "expected one switch site, observed 2",
            ),
            ("offset=0x0018", "offset=24", "malformed site line"),
            // What the fixture expects has to be there, once and whole.
            ("loop=7/8", "loop=7", "loop of"),
            ("cases=2,0,1", "cases=2,,1", "is not a list of counts"),
            (" default=5", "", "has no default"),
            (
                "COVERAGE_EXPECTED",
                "COVERAGE_UNEXPECTED",
                "expected exactly one COVERAGE_EXPECTED",
            ),
            (
                "COVERAGE_EDGE_HITS=",
                "COVERAGE_EDGES=",
                "expected exactly one COVERAGE_EDGE_HITS=",
            ),
        ] {
            let broken = success.replacen(from, to, 1);
            assert_ne!(broken, success, "{from}");
            rejects("coverage-profiler", "success", &broken, needle);
        }
        // Without probes nothing is counted, which is not what the fixture expects.
        let unprofiled = "\
COVERAGE_EXPECTED loop=7/8 condition=3/5 cases=2,0,1 default=5
COVERAGE_EDGE_HITS=
";
        rejects(
            "coverage-profiler",
            "success",
            unprofiled,
            "SDK_COVERAGE_INSTRUMENTED",
        );
        assert!(covers("coverage-profiler"));
        assert!(verify("coverage-profiler", "summary", success).is_err());
    }
}
