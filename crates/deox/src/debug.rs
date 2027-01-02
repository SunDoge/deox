//! Batch debug codegen. Split only our own canonical LLVM printer output;
//! every unit is checked by LLVM before it reaches the target machine.
mod pack;
use crate::link::Objects;
use crate::partition::{Mode, partition};
use crate::{
    cache::{self, Strategy},
    cli::Emit,
};
use deox_compiler::{Sources, Timer};
use std::{
    borrow::Cow,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const KIND: &str = "LLVM debug";
pub fn worker() -> Option<PathBuf> {
    crate::link::worker(option_env!("DEOX_DEBUG_WORKER")?)
}

// A single file for all IR and a pipe of ordered native object records. The worker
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
        if !crate::cache::native_object(object) {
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
    pub worker: Option<&'a Path>,
    pub dir: Option<&'a Path>,
    pub trace: bool,
    pub emit: Emit,
    pub bindings: Option<&'a mut deox_compiler::LibraryBindings>,
}

impl Codegen<'_> {
    // Once there are hundreds of small objects, the time spent visiting
    // archive members at link time dominates the saving on a one-body edit.
    const AUTO_FUNCTION_LIMIT: usize = deox_compiler::DebugGroups::LIMIT;

    fn kind(&self) -> &'static str {
        match self.emit {
            Emit::Exe => KIND,
            Emit::Staticlib => "LLVM debug staticlib",
            Emit::Obj => "LLVM debug obj",
            _ => unreachable!(),
        }
    }
    fn ir(
        &mut self,
        sources: &Sources,
        shared: Option<&cache::shared::Store>,
        groups: Option<&cache::shared::Groups>,
        timer: &mut Timer,
    ) -> Result<String, String> {
        if self.emit == Emit::Exe {
            if !self.trace
                && sources.supports_frontend_cache()
                && let Some(snapshot) = self.snapshot(sources, "dxm")
            {
                let index = shared.map(|store| store.frontend(sources.frontend_fingerprint()));
                return sources.incremental_ir(
                    timer,
                    &cache::shared::Frontend {
                        snapshot,
                        index,
                        groups,
                    },
                );
            }
            sources.native_ir(timer, self.trace, false)
        } else {
            sources.library_ir_with_bindings(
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
    fn snapshot(&self, sources: &Sources, extension: &str) -> Option<cache::Snapshot> {
        let kind = if sources.tests().is_empty() {
            self.kind()
        } else {
            "LLVM debug tests"
        };
        let tool = self.worker.unwrap_or(Path::new("clang"));
        let root = fs::canonicalize(sources.location(0).0).ok()?;
        let slot = blake3::hash(root.as_os_str().as_encoded_bytes());
        Some(cache::Snapshot {
            path: cache::entry(self.dir?, kind, tool.as_os_str(), "-O0", &slot)?
                .with_extension(extension),
            inputs: if extension == "dxm" {
                let mut key = blake3::Hasher::new();
                key.update(b"deox-frontend-v1");
                cache::file_identity(&mut key, &std::env::current_exe().ok()?)?;
                key.finalize()
            } else {
                cache::source_key(sources, self.trace, kind)?
            },
        })
    }

    // A plain Clang installation has no batch worker. Also keep automatic
    // --emit obj builds independent of ld.lld, even with the bundled worker.
    fn single(
        &mut self,
        sources: &Sources,
        ir: &Path,
        timer: &mut Timer,
    ) -> Result<PathBuf, String> {
        let obj = ir.with_extension("o");
        let key = self.snapshot(sources, "dxs");
        if let Some(bytes) = key.as_ref().and_then(cache::Snapshot::read)
            && cache::native_object(&bytes)
        {
            fs::write(&obj, bytes).map_err(|e| e.to_string())?;
            timer.mark("source + object cache hit");
            return Ok(obj);
        }
        let code = self.ir(sources, None, None, timer)?;
        if timer.enabled {
            eprintln!("debug cache: single object");
        }
        let write = if let Some(worker) = self.worker {
            let store = cache::shared::Store::open(worker, self.kind());
            let digest = blake3::hash(code.as_bytes());
            if let Some(bytes) = store.as_ref().and_then(|s| s.get(&digest)) {
                self.report(timer, 1, 0);
                fs::write(&obj, &bytes).map_err(|e| e.to_string())?;
                if let Some(k) = key {
                    let _ = k.save(&bytes);
                }
                timer.mark("global cache: 1 unit reused");
                return Ok(obj);
            }
            self.report(timer, 1, 1);
            let objects = batch(worker, ir, &[&code])?;
            fs::write(&obj, &objects[0]).map_err(|e| e.to_string())?;
            timer.mark("LLVM debug codegen");
            if let Some(s) = store {
                s.put(&digest, &objects[0]);
            }
            key.map(|k| k.save(&objects[0]))
        } else {
            self.report(timer, 1, 1);
            fs::write(ir, code).map_err(|e| e.to_string())?;
            crate::backend::clang_object(ir, &obj, "-O0", self.emit != Emit::Exe)?;
            timer.mark("LLVM codegen");
            key.map(|k| fs::read(&obj).and_then(|data| k.save(&data)))
        };
        if let Some(Err(e)) = write {
            eprintln!("object cache write skipped: {e}");
        }
        Ok(obj)
    }

    pub fn compile(
        &mut self,
        sources: &Sources,
        ir: &Path,
        strategy: Strategy,
        timer: &mut Timer,
    ) -> Result<Objects, String> {
        let Some(worker) = self
            .worker
            .filter(|_| !(strategy == Strategy::Auto && self.emit == Emit::Obj))
        else {
            return Ok(Objects::Files(vec![self.single(sources, ir, timer)?]));
        };
        if strategy != Strategy::Objects {
            let limit = if strategy == Strategy::Auto {
                Self::AUTO_FUNCTION_LIMIT
            } else {
                cache::MAX_UNITS
            };
            return self.packed(
                worker,
                sources,
                ir,
                limit,
                strategy == Strategy::Auto,
                timer,
            );
        }
        let kind = self.kind();
        let cache = cache::Units::new(
            self.dir,
            sources,
            self.trace,
            kind,
            worker.as_os_str(),
            "-O0",
        );
        if let Some(paths) = cache.restore(ir, timer) {
            return Ok(Objects::Files(paths));
        }
        let code = self.ir(sources, None, None, timer)?;
        let units: Vec<Cow<str>> = if self.emit == Emit::Exe
            && (code.matches("\ndefine ").take(65).count() >= 65
                || code.len() >= 32 * 1024 && code.contains("@std$"))
        {
            partition(&code, Mode::Debug)
                .ok_or("unexpected generated function format")?
                .into_iter()
                .map(Cow::Owned)
                .collect()
        } else {
            vec![Cow::Borrowed(&code)]
        };
        cache
            .compile(ir, &units, cache::Batch::Debug, timer, |missing| {
                batch(worker, ir, missing)
            })
            .map(Objects::Files)
    }

    pub fn library(
        &mut self,
        sources: &Sources,
        output: &Path,
        strategy: Strategy,
        timer: &mut Timer,
    ) -> Result<(), String> {
        let input = output.with_extension("ll");
        let objects = self.compile(sources, &input, strategy, timer)?;
        objects.materialize()?;
        let objects = objects.paths();
        let [obj] = objects else { unreachable!() };
        match (self.emit, crate::link::packed(objects)) {
            (Emit::Staticlib, false) => {
                let data = fs::read(obj).map_err(|e| e.to_string())?;
                fs::write(output, crate::backend::archive(&[&data])?).map_err(|e| e.to_string())?;
            }
            (Emit::Obj, true) => {
                let (linker, load) = if cfg!(target_os = "macos") {
                    ("/usr/bin/ld", &["-arch", "arm64", "-force_load"][..])
                } else {
                    ("ld.lld", &["--whole-archive"][..])
                };
                let status = Command::new(linker)
                    .arg("-r")
                    .args(load)
                    .arg(obj)
                    .arg("-o")
                    .arg(output)
                    .status()
                    .map_err(|e| format!("{linker}: {e}"))?;
                if !status.success() {
                    return Err(format!("{linker} failed ({status})"));
                }
            }
            _ => fs::rename(obj, output).map_err(|e| e.to_string())?,
        }
        Ok(())
    }
}
