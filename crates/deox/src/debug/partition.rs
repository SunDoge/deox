//! Split only Deox's canonical LLVM output. Internal functions need hidden
//! cross-unit linkage. External names must keep their original C visibility.
use crate::cache;
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
};

struct Function<'a> {
    name: &'a str,
    signature: &'a str,
    body: &'a str,
    internal: bool,
}

struct Declaration {
    group: usize,
    signature: String,
    internal: bool,
}

fn symbol(signature: &str) -> Option<&str> {
    Some(signature.split_once('@')?.1.split_once('(')?.0)
}

// Number named record types by first use, including nested layouts. Changing
// an unrelated record must not invalidate the whole module. LLVM identifiers
// for value registers never begin with %S followed by a digit.
fn layouts(unit: String, types: &HashMap<&str, &str>) -> Option<String> {
    if types.is_empty() {
        return Some(unit);
    }
    let mut ids = HashMap::new();
    let mut pending = vec![];
    let mut body = String::with_capacity(unit.len());
    let mut definitions = String::new();
    let mut line = unit.as_str();
    let mut i = 0;
    loop {
        let output = if i == 0 { &mut body } else { &mut definitions };
        let mut parts = line.split("%S");
        output.push_str(parts.next()?);
        for part in parts {
            let n = part.bytes().take_while(u8::is_ascii_digit).count();
            let (id, tail) = part.split_at(n);
            if id.is_empty() {
                output.push_str("%S");
            } else {
                let definition = *types.get(id)?;
                let next = pending.len();
                let index = ids.entry(id.parse::<usize>().ok()?).or_insert_with(|| {
                    pending.push(definition);
                    next
                });
                write!(output, "%S{index}").ok()?;
            }
            output.push_str(tail);
        }
        let Some(&definition) = pending.get(i) else {
            break;
        };
        if i > 0 {
            definitions.push('\n');
        }
        write!(definitions, "%S{i} = type ").ok()?;
        line = definition;
        i += 1;
    }
    if definitions.is_empty() {
        return Some(body);
    }
    definitions.push('\n');
    definitions.push_str(&body);
    Some(definitions)
}

pub(super) fn partition(ir: &str, per_fn: bool) -> Option<Vec<String>> {
    let mut header = String::new();
    let mut functions = vec![];
    let mut remaining = ir;
    while let Some((prefix, rest)) = remaining.split_once("define ") {
        header.push_str(prefix);
        let (sig, body) = rest.split_once(" {\n")?;
        let (body, tail) = body.split_once("\n}\n")?;
        let signature = sig.strip_prefix("internal ").unwrap_or(sig);
        functions.push(Function {
            name: symbol(signature)?,
            signature,
            body,
            internal: signature != sig,
        });
        remaining = tail;
    }
    header.push_str(remaining);
    let count = functions.len();
    if count == 0 {
        return Some(vec![ir.to_owned()]);
    }

    // Two independently compiled libraries can contain identical private
    // function names. Give them disjoint names even if linked together.
    let mut exports = functions
        .iter()
        .filter(|f| !f.internal && f.name != "main")
        .map(|f| f.name)
        .collect::<Vec<_>>();
    let prefix = if exports.is_empty() {
        String::new()
    } else {
        exports.sort_unstable();
        format!(
            "__dx.{}.",
            &blake3::hash(exports.join("\0").as_bytes()).to_hex()[..32]
        )
    };

    let separate = per_fn && count <= cache::MAX_UNITS;
    let width = count.div_ceil(15).max(64);
    let groups = if separate {
        count
    } else {
        1 + count.div_ceil(width)
    };
    let mut members = vec![vec![]; groups];
    let mut signatures = HashMap::with_capacity(count);
    for (i, f) in functions.iter().enumerate() {
        let group = if separate {
            i
        } else if f.name == "main" || count <= 64 && f.name.starts_with("dx0$") {
            0
        } else {
            1 + i / width
        };
        members[group].push(f);
        let signature = if f.internal {
            let (ty, rest) = f.signature.split_once('@')?;
            format!("hidden {ty}@{prefix}{rest}")
        } else {
            f.signature.to_owned()
        };
        signatures.insert(
            f.name,
            Declaration {
                group,
                signature,
                internal: f.internal,
            },
        );
    }
    let mut common = String::new();
    let mut literals = HashMap::new();
    let mut types = HashMap::new();
    let mut buffer = None;
    let mut externs = HashMap::new();
    for line in header.lines() {
        if let Some(text) = line.strip_prefix("@text.") {
            let (index, definition) = text.split_once(" = ")?;
            literals.insert(index, definition);
        } else if let Some(record) = line.strip_prefix("%S") {
            let (id, definition) = record.split_once(" = type ")?;
            types.insert(id, definition);
        } else if line.starts_with("%dx.buffer = type ") {
            buffer = Some(line);
        } else if line.starts_with("declare ") {
            externs.insert(symbol(line)?, line);
        } else if !line.is_empty() && !line.starts_with(';') {
            writeln!(common, "{line}").ok()?;
        }
    }
    let mut units = Vec::with_capacity(groups);
    let mut used = 0;
    for (group, entries) in members.into_iter().enumerate() {
        if entries.is_empty() {
            continue;
        }
        let mut unit = common.clone();
        let mut declarations = String::new();
        let mut seen = HashSet::new();
        let mut local = HashMap::new();
        for f in entries {
            writeln!(unit, "define {} {{", signatures[f.name].signature).ok()?;
            let mut chunks = f.body.split('@');
            unit.push_str(chunks.next()?);
            for reference in chunks {
                let name = reference.split(['(', ' ', ',', '\n', ')', '}']).next()?;
                if let Some(index) = name.strip_prefix("text.") {
                    let next = local.len();
                    if !local.contains_key(index) {
                        writeln!(declarations, "@text.{next} = {}", literals.get(index)?).ok()?;
                    }
                    let id = local.entry(index).or_insert(next);
                    write!(unit, "@text.{id}{}", &reference[name.len()..]).ok()?;
                } else {
                    unit.push('@');
                    if let Some(target) = signatures.get(name) {
                        if target.group != group && seen.insert(name) {
                            writeln!(declarations, "declare {}", target.signature).ok()?;
                        }
                        if target.internal {
                            unit.push_str(&prefix);
                        }
                    } else if let Some(external) = externs.get(name)
                        && seen.insert(name)
                    {
                        writeln!(declarations, "{external}").ok()?;
                    }
                    unit.push_str(reference);
                }
            }
            unit.push_str("\n}\n");
        }
        unit.push_str(&declarations);
        if let Some(layout) = buffer
            && unit.contains("%dx.buffer")
        {
            // GEP needs a sized element type at the point of parsing.
            unit.insert_str(0, &format!("{layout}\n"));
        }
        let unit = layouts(unit, &types)?;
        used += unit.len();
        if separate && used > ir.len().saturating_add(64 * 1024 * 1024) {
            return partition(ir, false);
        }
        units.push(unit);
    }
    Some(units)
}
