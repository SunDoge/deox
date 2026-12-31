//! Split only Deox's canonical LLVM output. Internal functions referenced
//! across units need hidden linkage. Keep the original C visibility of exports.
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
    hidden: bool,
    import: Option<usize>,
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

#[derive(Clone, Copy)]
pub enum Mode {
    Debug,
    Function { limit: usize },
    Optimized(usize),
}

fn reference_name(reference: &str) -> &str {
    reference
        .split(['(', ' ', ',', '\n', ')', '}'])
        .next()
        .unwrap()
}

struct Placement {
    group: usize,
    shared: bool,
    importable: bool,
}

// A source-order split would put most call sites in different units from
// their callees. Walk the call graph in first-use order so LLVM can inline
// within a subtree. Include address-taken functions and break cycles without
// relying on the host stack. IR bytes approximate the optimization cost.
fn optimized_groups(functions: &[Function<'_>], groups: usize) -> Vec<Placement> {
    let ids: HashMap<_, _> = functions
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name, i))
        .collect();
    let refs: Vec<_> = functions
        .iter()
        .map(|f| {
            f.body
                .split('@')
                .skip(1)
                .filter_map(|r| ids.get(reference_name(r)).copied())
                .collect::<Vec<_>>()
        })
        .collect();
    let total = functions.iter().map(|f| f.body.len() + 1).sum::<usize>();
    let width = total.div_ceil(groups);
    let mut group = vec![usize::MAX; functions.len()];
    let mut pending = Vec::new();
    let mut used = 0;
    for root in ids
        .get("main")
        .copied()
        .into_iter()
        .chain(0..functions.len())
    {
        pending.push(root);
        while let Some(i) = pending.pop() {
            if group[i] != usize::MAX {
                continue;
            }
            group[i] = used / width;
            used += functions[i].body.len() + 1;
            pending.extend(refs[i].iter().rev());
        }
    }
    let mut shared = vec![false; functions.len()];
    let mut uses = vec![0usize; functions.len()];
    for (i, targets) in refs.iter().enumerate() {
        for &j in targets {
            uses[j] += 1;
            if group[i] != group[j] {
                shared[j] = true;
            }
        }
    }
    // A small shared helper often wraps another helper, e.g. Vec::push
    // calls try_push, which calls reserve. Follow a bounded number of
    // levels. Every symbol an imported body can reference must also be
    // visible outside its original unit, even when that symbol is too
    // large to import or the caller has run out of import budget.
    let mut importable = vec![false; functions.len()];
    pending.extend((0..functions.len()).filter(|&i| shared[i] && uses[i] > 1));
    for _ in 0..3 {
        let mut next = vec![];
        for i in pending.drain(..) {
            let f = &functions[i];
            if importable[i]
                || !f.internal
                || f.body.len() > 2048
                || f.body.contains("@text.")
                || f.signature.contains(" noinline")
            {
                continue;
            }
            importable[i] = true;
            for &j in &refs[i] {
                shared[j] = true;
                next.push(j);
            }
        }
        pending = next;
    }
    (0..functions.len())
        .map(|i| Placement {
            group: group[i],
            shared: shared[i],
            importable: importable[i],
        })
        .collect()
}

pub fn partition(ir: &str, mode: Mode) -> Option<Vec<String>> {
    partition_dirty(ir, mode, 0)
}

pub fn partition_dirty(ir: &str, mode: Mode, skip: u64) -> Option<Vec<String>> {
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

    // Give hidden definitions a namespace even in an executable. For
    // example a private helper called "read" must not override libc's
    // read() in a C object, or collide with a helper in a linked library.
    let mut exports = functions
        .iter()
        .filter(|f| !f.internal)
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

    let separate = matches!(mode, Mode::Function { limit } if count <= limit);
    let groups = match mode {
        Mode::Optimized(n) => n.min(count),
        Mode::Function { .. } if separate => count,
        _ => deox_compiler::DebugGroups::count(count),
    };
    let optimized =
        matches!(mode, Mode::Optimized(_)).then(|| optimized_groups(&functions, groups));
    let mut members = vec![vec![]; groups];
    let mut signatures = HashMap::with_capacity(count);
    for (i, f) in functions.iter().enumerate() {
        let group = if let Some(plan) = &optimized {
            plan[i].group
        } else if separate {
            i
        } else {
            // MIR discovery interleaves runs of tiny destructors with runs
            // of much larger methods. Stripe instead of slicing contiguous
            // ranges. Editing one body still leaves other units unchanged.
            deox_compiler::DebugGroups::group(f.name, i, count)
        };
        members[group].push(i);
        let hidden = f.internal && optimized.as_ref().is_none_or(|plan| plan[i].shared);
        let signature = if hidden {
            let (ty, rest) = f.signature.split_once('@')?;
            format!("hidden {ty}@{prefix}{rest}")
        } else if f.internal {
            format!("internal {}", f.signature)
        } else {
            f.signature.to_owned()
        };
        signatures.insert(
            f.name,
            Declaration {
                group,
                signature,
                hidden,
                import: optimized
                    .as_ref()
                    .and_then(|plan| plan[i].importable.then_some(i)),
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
    let build = |group: usize, mut entries: Vec<usize>| -> Option<String> {
        if skip != 0 && skip & (1 << group) != 0 {
            return Some(String::new());
        }
        let mut unit = common.clone();
        let mut declarations = String::new();
        let mut seen = HashSet::new();
        let mut local = HashMap::new();
        // Expose shared tiny helpers to the inliner without duplicating
        // their machine code or changing function pointer identity. Only
        // the owning unit emits the hidden definition. Bound extra IR.
        let mut budget = 64 * 1024;
        let mut next_function = 0;
        while let Some(&id) = entries.get(next_function) {
            let f = &functions[id];
            next_function += 1;
            let decl = &signatures[f.name];
            let linkage = if decl.group == group {
                ""
            } else {
                "available_externally "
            };
            writeln!(unit, "define {linkage}{} {{", decl.signature).ok()?;
            let mut chunks = f.body.split('@');
            unit.push_str(chunks.next()?);
            for reference in chunks {
                let name = reference_name(reference);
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
                            if let Some(i) = target.import
                                && let size = functions[i].body.len() + target.signature.len()
                                && size <= budget
                            {
                                budget -= size;
                                entries.push(i);
                            } else {
                                writeln!(declarations, "declare {}", target.signature).ok()?;
                            }
                        }
                        if target.hidden {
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
        layouts(unit, &types)
    };
    // Each partition owns its symbol renumbering. Retain deterministic
    // group order regardless of worker scheduling. Single-body rebuilds
    // and per-function mode avoid spawning threads.
    if !separate && ir.len() >= 4 * 1024 * 1024 && groups >= 4 && skip == 0 {
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
        if workers > 1 {
            return std::thread::scope(|scope| {
                let width = groups.div_ceil(workers);
                let mut tasks = Vec::new();
                let build = &build;
                let mut units = Vec::with_capacity(groups);
                for (batch, chunk) in members.chunks(width).enumerate() {
                    let run = move || {
                        chunk
                            .iter()
                            .enumerate()
                            .filter(|(_, fs)| !fs.is_empty())
                            .map(|(i, fs)| build(batch * width + i, fs.clone()))
                            .collect::<Option<Vec<_>>>()
                    };
                    tasks.push(std::thread::Builder::new().spawn_scoped(scope, run).ok()?);
                }
                for task in tasks {
                    units.extend(task.join().ok()??);
                }
                Some(units)
            });
        }
    }
    let mut units = Vec::with_capacity(groups);
    let mut used = 0;
    for (group, entries) in members.into_iter().enumerate() {
        if entries.is_empty() {
            continue;
        }
        let unit = build(group, entries)?;
        used += unit.len();
        if separate && used > ir.len().saturating_add(64 * 1024 * 1024) {
            return partition(ir, Mode::Debug);
        }
        units.push(unit);
    }
    Some(units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_helpers_have_one_owner_and_bounded_inline_bodies() {
        let source = format!(
            "define i32 @main() {{
  ; {}
  %a = call i32 @shared(i32 10)
  %b = call i32 @shared(i32 %a)
  ret i32 %b
}}
define internal i32 @shared(i32 %x) {{
  %a = call i32 @middle(i32 %x)
  ret i32 %a
}}
define internal i32 @middle(i32 %x) {{
  %a = call i32 @bottom(i32 %x)
  ret i32 %a
}}
define internal i32 @bottom(i32 %x) {{
  %a = call i32 @last(i32 %x)
  ret i32 %a
}}
define internal i32 @last(i32 %x) {{
  %a = add i32 %x, 16
  ret i32 %a
}}
",
            "x".repeat(512)
        );
        let units = partition(&source, Mode::Optimized(2)).unwrap();
        assert_eq!(units.len(), 2);
        assert_eq!(
            units[0]
                .matches("define available_externally hidden")
                .count(),
            3
        );
        assert!(
            units[0]
                .lines()
                .any(|s| s.starts_with("declare hidden ") && s.contains(".last("))
        );
        assert_eq!(units[1].matches("define hidden ").count(), 4);
        assert!(!units[1].contains("available_externally"));
        let blocked = source.replace("@shared(i32 %x) {", "@shared(i32 %x) noinline {");
        let units = partition(&blocked, Mode::Optimized(2)).unwrap();
        assert!(!units[0].contains("available_externally"));
        assert!(units[0].contains("declare hidden"));
    }
}
