//! Direct LLVM/LLD for wasm32. Zig provides system libraries and fallback codegen.
//! Never send foreign objects to the host debug worker or native linker.
use crate::{backend::Link, cache, cli::Emit};
use deox_compiler::{Sources, Timer, target::Target};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub struct Cross<'a> {
    pub target: Target,
    pub zig: PathBuf,
    pub wasm_worker: bool,
    pub emit: Emit,
    pub opt: &'a str,
    pub cache: Option<&'a Path>,
    pub link: Link<'a>,
}

impl Cross<'_> {
    fn cc(&self) -> Command {
        let mut cmd = Command::new(&self.zig);
        cmd.args(["cc", "-target", self.target.zig]);
        cmd
    }
    fn run(&self, cmd: &mut Command) -> Result<(), String> {
        let status = cmd.status().map_err(|e| {
            let hint = if self.wasm_worker && self.worker().is_none() {
                "Install Zig or the matching optional Deox Wasm component"
            } else {
                "Install Zig or set --zig / DEOX_ZIG"
            };
            format!("cannot run {}: {e}. {hint}", self.zig.display())
        })?;
        if !status.success() {
            return Err(format!(
                "Zig failed for {} ({status}): {cmd:?}",
                self.target.zig
            ));
        }
        Ok(())
    }

    fn worker(&self) -> Option<PathBuf> {
        if !self.wasm_worker {
            return None;
        }
        let path = crate::link::worker(option_env!("DEOX_WASM_WORKER")?)?;
        path.with_file_name("wasm-runtime.o")
            .is_file()
            .then_some(path)
    }

    fn runtime(&self) -> &'static [&'static str] {
        if self.target.web() {
            &["wasm-runtime.o"]
        } else {
            crate::toolchain::WASI_RUNTIME
        }
    }

    fn direct_link(&self, worker: &Path) -> bool {
        if self.emit != Emit::Exe || self.link.trace {
            return false;
        }
        if !self.target.web()
            && (option_env!("DEOX_WASI_RUNTIME").is_none()
                || env::var_os("ZIG_LIB_DIR").is_some()
                || !self.link.inputs.is_empty())
        {
            return false;
        }
        self.runtime()
            .iter()
            .all(|name| worker.with_file_name(name).is_file())
    }

    fn compile(
        &self,
        sources: &Sources,
        obj: &Path,
        worker: Option<&Path>,
        wasm_output: Option<&Path>,
        bindings: &mut deox_compiler::LibraryBindings,
        timer: &mut Timer,
    ) -> Result<(), String> {
        // Cache the linked Wasm module only if all inputs are compiler-owned.
        // Otherwise cache the object and always repeat the link.
        let final_output = wasm_output.filter(|_| self.link.inputs.is_empty());
        let artifact = final_output.unwrap_or(obj);
        let tool = worker.unwrap_or(&self.zig);
        let role = match self.emit {
            Emit::Obj => "object",
            Emit::Staticlib => "library",
            Emit::Exe => "program",
            _ => unreachable!(),
        };
        // Mise and other wrappers may keep the same inode across Zig updates.
        let cache = self.cache.and_then(|dir| {
            let kind = if let Some(worker) = worker {
                let runtime = if final_output.is_some() {
                    let mut h = blake3::Hasher::new();
                    for name in self.runtime() {
                        cache::file_identity(&mut h, &worker.with_file_name(name))?;
                    }
                    Some(h.finalize())
                } else {
                    None
                };
                format!("llvm-wasm-v1:{}:{role}:{runtime:?}", self.target.zig)
            } else {
                let version = Command::new(&self.zig).arg("version").output().ok()?;
                if !version.status.success() {
                    return None;
                }
                format!(
                    "zig-cc-v1:{}:{}:{}:{:?}",
                    self.target.zig,
                    role,
                    String::from_utf8_lossy(&version.stdout).trim(),
                    env::var_os("ZIG_LIB_DIR")
                )
            };
            let index = cache::Index::new(dir, sources, self.link.trace, &kind)?;
            Some((dir, kind, index))
        });
        let key = |hash: &blake3::Hash| {
            let (dir, kind, _) = cache.as_ref()?;
            cache::entry(dir, kind, tool.as_os_str(), self.opt, hash)
        };
        let restore = |data: Vec<u8>, source_hit: bool, timer: &mut Timer| -> Result<(), String> {
            fs::write(artifact, data).map_err(|e| e.to_string())?;
            timer.mark(match (worker, final_output, source_hit) {
                (_, Some(_), _) => "Wasm module cache hit",
                (Some(_), _, true) => "Wasm source + object cache hit",
                (Some(_), _, false) => "Wasm object cache hit",
                (None, _, true) => "Zig source + object cache hit",
                (None, _, false) => "Zig object cache hit",
            });
            if let (Some(worker), Some(output), None) = (worker, wasm_output, final_output) {
                self.wasm(worker, None, obj, Some(output), timer)?;
            }
            Ok(())
        };
        let cached = cache
            .as_ref()
            .and_then(|(_, _, idx)| idx.digest())
            .as_ref()
            .and_then(key)
            .as_deref()
            .and_then(cache::read_entry);
        if let Some(data) = cached {
            return restore(data, true, timer);
        }
        let code = if matches!(self.emit, Emit::Obj | Emit::Staticlib) {
            sources.library_ir_with_bindings(timer, self.emit == Emit::Staticlib, Some(bindings))?
        } else {
            sources.native_ir(timer, self.link.trace, self.target.web())?
        };
        let hash = cache.as_ref().map(|_| blake3::hash(code.as_bytes()));
        let entry = hash.as_ref().and_then(key);
        if let Some(data) = entry.as_deref().and_then(cache::read_entry) {
            restore(data, false, timer)?;
        } else {
            let ir = obj.with_extension("ll");
            fs::write(&ir, code).map_err(|e| e.to_string())?;
            if let Some(worker) = worker {
                self.wasm(worker, Some(&ir), obj, wasm_output, timer)?;
            } else {
                let mut cc = self.cc();
                cc.args(["-Wno-override-module", self.opt, "-c"]);
                if self.emit != Emit::Exe && !self.target.windows() && !self.target.wasm() {
                    cc.arg("-fPIC");
                }
                self.run(cc.arg(ir).arg("-o").arg(obj))?;
                timer.mark("Zig codegen");
            }
            if let Some(entry) = entry
                && let Err(e) = fs::read(artifact).and_then(|bytes| cache::publish(&entry, &bytes))
            {
                eprintln!("cross cache write skipped: {e}");
            }
        }
        if let (Some((_, _, index)), Some(hash)) = (cache, hash) {
            index.save_keys(hash.as_bytes());
        }
        Ok(())
    }
    fn wasm(
        &self,
        worker: &Path,
        ir: Option<&Path>,
        obj: &Path,
        output: Option<&Path>,
        timer: &mut Timer,
    ) -> Result<(), String> {
        let mut cmd = Command::new(worker);
        if let Some(ir) = ir {
            cmd.arg(self.opt).arg(ir).arg(obj);
        }
        if let Some(output) = output {
            cmd.args(["wasm-ld", "--threads=1", "--export-memory", "--stack-first"]);
            if self.target.web() {
                cmd.args(["--no-entry", "-z", "stack-size=1048576"]);
            } else {
                cmd.args(["--entry", "_start", "-z", "stack-size=16777216"]);
            }
            if matches!(self.opt, "-Os" | "-Oz") {
                cmd.arg("-s");
            }
            cmd.arg(obj).args(
                self.runtime()
                    .iter()
                    .map(|name| worker.with_file_name(name)),
            );
            self.link.append(&mut cmd);
            cmd.arg("-o").arg(output);
        }
        let status = cmd.status().map_err(|e| format!("LLVM wasm: {e}"))?;
        if !status.success() {
            return Err(format!("LLVM wasm failed ({status})"));
        }
        timer.mark(match (ir, output) {
            (Some(_), Some(_)) => "LLVM wasm + LLD",
            (None, _) => "LLD wasm",
            _ => "LLVM wasm",
        });
        Ok(())
    }

    pub fn build(
        &self,
        sources: &Sources,
        output: &Path,
        bindings: &mut deox_compiler::LibraryBindings,
        timer: &mut Timer,
    ) -> Result<(), String> {
        let obj = output.with_file_name(if self.target.windows() {
            "module.obj"
        } else {
            "module.o"
        });
        let worker = self.worker();
        let worker = worker.as_deref();
        let wasm_output = worker.filter(|path| self.direct_link(path)).map(|_| output);
        self.compile(sources, &obj, worker, wasm_output, bindings, timer)?;
        if wasm_output.is_some() {
            return Ok(());
        }
        let net = if (self.target.macos() || self.target.windows())
            && self.emit != Emit::Obj
            && sources.uses_std_net()
        {
            let source = output.with_file_name("net_port.c");
            let object = source.with_extension("o");
            fs::write(&source, include_bytes!("../../../lib/net_port.c"))
                .map_err(|e| e.to_string())?;
            self.run(
                self.cc()
                    .args(["-O2", "-c"])
                    .arg(source)
                    .arg("-o")
                    .arg(&object),
            )?;
            Some(object)
        } else {
            None
        };
        match self.emit {
            Emit::Obj => fs::rename(obj, output).map_err(|e| e.to_string())?,
            Emit::Staticlib => {
                let format = if self.target.macos() {
                    "--format=darwin"
                } else if self.target.windows() {
                    "--format=coff"
                } else {
                    "--format=gnu"
                };
                self.run(
                    Command::new(&self.zig)
                        .args(["ar", format, "rcs"])
                        .arg(output)
                        .arg(obj)
                        .args(&net),
                )?;
                timer.mark("Zig archive");
            }
            Emit::Exe => {
                let mut cc = self.cc();
                cc.arg(self.opt).arg(obj).args(&net);
                if net.is_some() && self.target.windows() {
                    cc.arg("-lws2_32");
                }
                if self.target.web() {
                    let runtime = output.with_file_name("wasm.c");
                    fs::write(&runtime, include_str!("../../../lib/wasm.c"))
                        .map_err(|e| e.to_string())?;
                    cc.args([
                        "-nostdlib",
                        "-fno-builtin",
                        "-fno-stack-protector",
                        "-fno-sanitize=all",
                        "-Wl,--no-entry",
                        "-Wl,--export-memory",
                    ])
                    .arg(runtime);
                }
                if self.target.wasm() && matches!(self.opt, "-Os" | "-Oz") {
                    cc.arg("-s");
                }
                if self.link.trace {
                    let trace = output.with_file_name("trace.c");
                    fs::write(&trace, include_str!("../../../tests/trace.c"))
                        .map_err(|e| e.to_string())?;
                    cc.arg(trace);
                }
                self.link.append(&mut cc);
                if self.target.linux() && !self.link.inputs.link.is_empty() {
                    cc.args(["-ldl", "-lpthread", "-lm", "-lrt", "-lutil"]);
                } else if self.target.linux() {
                    cc.args(["-lm", "-lpthread"]);
                }
                self.run(cc.arg("-o").arg(output))?;
                timer.mark("Zig link");
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}
