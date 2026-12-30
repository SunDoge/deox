//! Batch debug codegen. Split only our own canonical LLVM printer output;
//! every unit is checked by LLVM before it reaches the target machine.
use crate::cache::{self, Index};
use deox::{Sources, Timer};
use std::{
    borrow::Cow,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const KIND: &str = "LLVM debug";
pub fn worker() -> Option<&'static Path> {
    let path = Path::new(option_env!("DEOX_DEBUG_WORKER")?);
    (path.is_file() && crate::link::pinned()).then_some(path)
}

// Keep small modules whole. For larger ones put main in a separate unit
// (often the largest function), then group consecutive definitions. All
// declarations and data layouts participate in each unit's content hash.
fn partition(ir: &str) -> Option<Vec<String>> {
    let mut common = String::new();
    let mut functions = vec![];
    let mut remaining = ir;
    while let Some((prefix, rest)) = remaining.split_once("define ") {
        common.push_str(prefix);
        let (sig, body) = rest.split_once(" {\n")?;
        let (body, tail) = body.split_once("\n}\n")?;
        let sig = sig.strip_prefix("internal ").unwrap_or(sig);
        functions.push((sig, body));
        remaining = tail;
    }
    common.push_str(remaining);
    let width = functions.len().div_ceil(15).max(64);
    let mut units = vec![common; 1 + functions.len().div_ceil(width)];
    for (i, (sig, body)) in functions.iter().enumerate() {
        let main = sig.contains(" @main(");
        let owner = if main { 0 } else { 1 + i / width };
        let visibility = if main { "" } else { "hidden " };
        for (j, unit) in units.iter_mut().enumerate() {
            unit.push_str(if j == owner { "define " } else { "declare " });
            unit.push_str(visibility);
            unit.push_str(sig);
            if j == owner {
                unit.push_str(" {\n");
                unit.push_str(body);
                unit.push_str("\n}");
            }
            unit.push('\n');
        }
    }
    Some(units)
}

pub fn compile(
    worker: &Path,
    sources: &Sources,
    ir: &Path,
    trace: bool,
    dir: Option<&Path>,
    timer: &mut Timer,
) -> Result<Vec<PathBuf>, String> {
    let index = dir.and_then(|d| Index::new(d, sources, trace, KIND));
    if let Some(paths) = index
        .as_ref()
        .and_then(|idx| idx.restore_all("-O0", ir, KIND, worker.as_os_str()))
    {
        timer.mark("source + object cache hit");
        return Ok(paths);
    }
    let code = sources.native_ir(timer, trace, false)?;
    let units: Vec<Cow<str>> = if code.matches("\ndefine ").take(65).count() >= 65 {
        partition(&code)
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
        let key = dir.and_then(|d| {
            let hash = blake3::hash(unit.as_bytes());
            keys.extend_from_slice(hash.as_bytes());
            cache::entry(d, KIND, worker.as_os_str(), "-O0", &hash)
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
