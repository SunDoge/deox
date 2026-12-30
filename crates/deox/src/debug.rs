//! Batch debug codegen. Split only our own canonical LLVM printer output;
//! every unit is checked by LLVM before it reaches the target machine.
mod pack;
mod partition;
use crate::{
    cache::{self, Index},
    cli::Emit,
};
use deox_compiler::{Sources, Timer};
use partition::partition;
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

// A single file for all IR and a pipe of ordered ELF records. The worker
// does not publish results until all modules have passed verification.
fn batch(worker: &Path, path: &Path, missing: &[&str]) -> Result<Vec<Vec<u8>>, String> {
    if missing.is_empty() {
        return Ok(vec![]);
    }
    let mut input = Vec::with_capacity(missing.iter().map(|unit| unit.len() + 9).sum());
    for unit in missing {
        input.extend_from_slice(&(unit.len() as u64).to_ne_bytes());
        input.extend_from_slice(unit.as_bytes());
        input.push(0);
    }
    fs::write(path, input).map_err(|e| e.to_string())?;
    let output = Command::new(worker)
        .arg(path)
        .output()
        .map_err(|e| format!("LLVM debug worker: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "LLVM debug worker failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let mut data = output.stdout.as_slice();
    let mut result = Vec::with_capacity(missing.len());
    let bad = "invalid LLVM debug worker output";
    for _ in missing {
        let (len, rest) = data.split_first_chunk::<8>().ok_or(bad)?;
        let (object, rest) = rest
            .split_at_checked(u64::from_ne_bytes(*len) as usize)
            .ok_or(bad)?;
        if !object.starts_with(b"\x7fELF") {
            return Err(bad.into());
        }
        result.push(object.to_vec());
        data = rest;
    }
    if !data.is_empty() {
        return Err(bad.into());
    }
    Ok(result)
}

pub struct Codegen<'a> {
    pub worker: &'a Path,
    pub dir: Option<&'a Path>,
    pub trace: bool,
    pub emit: Emit,
    pub bindings: Option<&'a mut String>,
}

impl Codegen<'_> {
    fn kind(&self) -> &'static str {
        match self.emit {
            Emit::Exe => KIND,
            Emit::Staticlib => "LLVM debug staticlib",
            Emit::Obj => "LLVM debug obj",
            _ => unreachable!(),
        }
    }
    fn ir(&mut self, sources: &Sources, timer: &mut Timer) -> Result<String, String> {
        if self.emit == Emit::Exe {
            sources.native_ir(timer, self.trace, false)
        } else {
            sources.library_ir(
                timer,
                self.emit == Emit::Staticlib,
                self.bindings.as_deref_mut(),
            )
        }
    }
    fn report(&self, timer: &Timer, total: usize, missing: usize) {
        if timer.enabled {
            eprintln!(
                "debug units: {} reused, {} compiled",
                total - missing,
                missing
            )
        }
    }
    pub fn compile(
        &mut self,
        sources: &Sources,
        ir: &Path,
        per_fn: bool,
        timer: &mut Timer,
    ) -> Result<Vec<PathBuf>, String> {
        if per_fn {
            return Ok(vec![self.packed(sources, ir, timer)?]);
        }
        let kind = self.kind();
        let entries = self
            .dir
            .and_then(|d| cache::Entries::new(d, kind, self.worker.as_os_str(), "-O0"));
        let index = self
            .dir
            .filter(|_| entries.is_some())
            .and_then(|d| Index::new(d, sources, self.trace, kind));
        if let Some(entries) = &entries
            && let Some(paths) = index.as_ref().and_then(|idx| idx.restore_all(ir, entries))
        {
            timer.mark("source + object cache hit");
            return Ok(paths);
        }
        let code = self.ir(sources, timer)?;
        let units: Vec<Cow<str>> = if self.emit == Emit::Exe
            && (code.matches("\ndefine ").take(65).count() >= 65
                || code.len() >= 32 * 1024 && code.contains("@std$"))
        {
            partition(&code, false)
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
        let mut jobs = vec![];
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
            missing.push(unit.as_ref());
            jobs.push((key, obj));
        }
        self.report(timer, units.len(), missing.len());
        if missing.is_empty() {
            timer.mark("object cache hit");
        } else {
            let data = batch(self.worker, ir, &missing)?;
            timer.mark("LLVM debug codegen");
            for ((key, obj), data) in jobs.into_iter().zip(data) {
                fs::write(obj, &data).map_err(|e| e.to_string())?;
                if let Some(k) = key
                    && let Err(e) = cache::publish(&k, &data)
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

    pub fn library(
        &mut self,
        sources: &Sources,
        output: &Path,
        per_fn: bool,
        timer: &mut Timer,
    ) -> Result<(), String> {
        let input = output.with_extension("ll");
        let objects = self.compile(sources, &input, per_fn, timer)?;
        let [obj] = objects.as_slice() else {
            unreachable!()
        };
        match (self.emit, per_fn) {
            (Emit::Staticlib, false) => {
                let data = fs::read(obj).map_err(|e| e.to_string())?;
                fs::write(output, crate::backend::archive(&[&data])?).map_err(|e| e.to_string())?;
            }
            (Emit::Obj, true) => {
                let status = Command::new("ld.lld")
                    .args(["-r", "--whole-archive"])
                    .arg(obj)
                    .arg("-o")
                    .arg(output)
                    .status()
                    .map_err(|e| format!("ld.lld: {e}"))?;
                if !status.success() {
                    return Err(format!("ld.lld failed ({status})"));
                }
            }
            _ => fs::rename(obj, output).map_err(|e| e.to_string())?,
        }
        Ok(())
    }
}
