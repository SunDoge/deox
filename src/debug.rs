//! Batch debug codegen. Split only our own canonical LLVM printer output;
//! every unit is checked by LLVM before it reaches the target machine.
use crate::cache::{self, Index};
use deox::{Sources, Timer};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fmt::Write,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const KIND: &str = "LLVM debug";
pub fn worker() -> Option<&'static Path> {
    let path = Path::new(option_env!("DEOX_DEBUG_WORKER")?);
    (path.is_file() && crate::link::pinned()).then_some(path)
}

// The printer emits constants in the module header. Only copy private text
// into the units that use it. Number by first use inside each unit, so an
// extra literal in another function cannot perturb the local object key.
fn partition(ir: &str, per_fn: bool) -> Option<Vec<String>> {
    let mut header = String::new();
    let mut functions = vec![];
    let mut remaining = ir;
    while let Some((prefix, rest)) = remaining.split_once("define ") {
        header.push_str(prefix);
        let (sig, body) = rest.split_once(" {\n")?;
        let (body, tail) = body.split_once("\n}\n")?;
        let sig = sig.strip_prefix("internal ").unwrap_or(sig);
        let name = sig.split_once('@')?.1.split_once('(')?.0;
        functions.push((name, sig, body));
        remaining = tail;
    }
    header.push_str(remaining);

    // Bound both the duplicated header and the number of linker inputs.
    let count = functions.len();
    let separate = per_fn
        && count <= cache::MAX_UNITS
        && header.len().saturating_mul(count) <= 64 * 1024 * 1024;
    let width = count.div_ceil(15).max(64);
    let groups = if separate {
        count
    } else {
        1 + count.div_ceil(width)
    };
    let mut members = vec![vec![]; groups];
    let mut signatures = HashMap::new();
    for (i, (name, sig, body)) in functions.into_iter().enumerate() {
        // For a small application pulling in many std helpers, let the
        // entry point and its own functions change independently of std.
        let group = if separate {
            i
        } else if name == "main" || count <= 64 && name.starts_with("dx0$") {
            0
        } else {
            1 + i / width
        };
        members[group].push((name, sig, body));
        signatures.insert(name, (group, sig));
    }
    let mut common = String::new();
    let mut literals = HashMap::new();
    for line in header.lines() {
        if let Some(text) = line.strip_prefix("@text.") {
            let (index, definition) = text.split_once(" = ")?;
            literals.insert(index, definition);
        } else {
            writeln!(common, "{line}").ok()?;
        }
    }
    let mut units = Vec::with_capacity(groups);
    for (group, entries) in members.into_iter().enumerate() {
        if entries.is_empty() {
            continue;
        }
        let mut unit = common.clone();
        let mut declarations = String::new();
        let mut seen = HashSet::new();
        let mut local = HashMap::new();
        for (name, sig, body) in entries {
            let visibility = if name == "main" { "" } else { "hidden " };
            writeln!(unit, "define {visibility}{sig} {{").ok()?;
            let mut chunks = body.split('@');
            unit.push_str(chunks.next()?);
            for reference in chunks {
                let symbol = reference.split(['(', ' ', ',', '\n', ')', '}']).next()?;
                if let Some(index) = symbol.strip_prefix("text.") {
                    let next = local.len();
                    let id = match local.entry(index) {
                        std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                        std::collections::hash_map::Entry::Vacant(e) => {
                            writeln!(declarations, "@text.{next} = {}", literals.get(index)?)
                                .ok()?;
                            *e.insert(next)
                        }
                    };
                    write!(unit, "@text.{id}{}", &reference[symbol.len()..]).ok()?;
                } else {
                    if let Some(&(owner, signature)) = signatures.get(symbol)
                        && owner != group
                        && seen.insert(symbol)
                    {
                        writeln!(declarations, "declare hidden {signature}").ok()?;
                    }
                    unit.push('@');
                    unit.push_str(reference);
                }
            }
            unit.push_str("\n}\n");
        }
        unit.push_str(&declarations);
        units.push(unit);
    }
    Some(units)
}

pub fn compile(
    worker: &Path,
    sources: &Sources,
    ir: &Path,
    trace: bool,
    dir: Option<&Path>,
    per_fn: bool,
    timer: &mut Timer,
) -> Result<Vec<PathBuf>, String> {
    let kind = if per_fn { "LLVM debug function" } else { KIND };
    let entries = dir.and_then(|d| cache::Entries::new(d, kind, worker.as_os_str(), "-O0"));
    let index = dir
        .filter(|_| entries.is_some())
        .and_then(|d| Index::new(d, sources, trace, kind));
    if let Some(entries) = &entries
        && let Some(paths) = index.as_ref().and_then(|idx| idx.restore_all(ir, entries))
    {
        timer.mark("source + object cache hit");
        return Ok(paths);
    }
    let code = sources.native_ir(timer, trace, false)?;
    let units: Vec<Cow<str>> = if per_fn
        || code.matches("\ndefine ").take(65).count() >= 65
        || code.len() >= 32 * 1024 && code.contains("@std$")
    {
        partition(&code, per_fn)
            .ok_or("unexpected generated function format")?
            .into_iter()
            .map(Cow::Owned)
            .collect()
    } else {
        vec![Cow::Borrowed(&code)]
    };
    let mut paths = vec![];
    let mut keys = vec![];
    let mut missing = vec![];
    let mut cmd = Command::new(worker);
    for (i, unit) in units.iter().enumerate() {
        let obj = ir.with_extension(format!("{i}.o"));
        paths.push(obj.clone());
        let key = entries.as_ref().map(|e| {
            let hash = blake3::hash(unit.as_bytes());
            keys.extend_from_slice(hash.as_bytes());
            e.entry(&hash)
        });
        if key.as_ref().is_some_and(|k| cache::restore(k, &obj)) {
            continue;
        }
        let input = ir.with_extension(format!("{i}.ll"));
        fs::write(&input, unit.as_bytes()).map_err(|e| e.to_string())?;
        cmd.arg(input).arg(&obj);
        missing.push((key, obj));
    }
    if timer.enabled {
        eprintln!(
            "debug units: {} reused, {} compiled",
            units.len() - missing.len(),
            missing.len()
        )
    }
    if missing.is_empty() {
        timer.mark("object cache hit");
    } else {
        let status = cmd
            .status()
            .map_err(|e| format!("LLVM debug worker: {e}"))?;
        if !status.success() {
            return Err(format!("LLVM debug worker failed ({status})"));
        }
        timer.mark("LLVM debug codegen");
        for (key, obj) in missing {
            if let Some(k) = key
                && let Err(e) = fs::read(obj).and_then(|data| cache::publish(&k, &data))
            {
                eprintln!("cache write skipped: {e}");
            }
        }
    }
    if let Some(idx) = index {
        idx.save_keys(&keys)
    }
    Ok(paths)
}
