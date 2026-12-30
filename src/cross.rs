//! Zig owns cross codegen, the target libc/sysroot, archiving and linking.
//! Never send foreign objects to the host debug worker or native linker.
use crate::{backend::Link, cache, cli::Emit};
use deox::{Sources, Timer, target::Target};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub struct Cross<'a> {
    pub target: Target,
    pub zig: PathBuf,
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
            format!(
                "cannot run {}: {e}. Install Zig or set --zig / DEOX_ZIG",
                self.zig.display()
            )
        })?;
        if !status.success() {
            return Err(format!(
                "Zig failed for {} ({status}): {cmd:?}",
                self.target.zig
            ));
        }
        Ok(())
    }

    fn object(&self, sources: &Sources, obj: &Path, timer: &mut Timer) -> Result<(), String> {
        let role = match self.emit {
            Emit::Obj => "object",
            Emit::Staticlib => "library",
            Emit::Exe => "program",
            _ => unreachable!(),
        };
        // Mise and other wrappers may keep the same inode across Zig updates.
        let cache = self.cache.and_then(|dir| {
            let version = Command::new(&self.zig).arg("version").output().ok()?;
            if !version.status.success() {
                return None;
            }
            let kind = format!(
                "zig-cc-v1:{}:{}:{}:{:?}",
                self.target.zig,
                role,
                String::from_utf8_lossy(&version.stdout).trim(),
                env::var_os("ZIG_LIB_DIR")
            );
            let index = cache::Index::new(dir, sources, self.link.trace, &kind)?;
            Some((dir, kind, index))
        });
        let key = |hash: &blake3::Hash| {
            let (dir, kind, _) = cache.as_ref()?;
            cache::entry(dir, kind, self.zig.as_os_str(), self.opt, hash)
        };
        if let Some((_, _, index)) = &cache
            && let Some(entry) = index.digest().as_ref().and_then(key)
            && let Some(data) = cache::read_entry(&entry)
        {
            fs::write(obj, data).map_err(|e| e.to_string())?;
            timer.mark("Zig source + object cache hit");
            return Ok(());
        }
        let code = if self.emit == Emit::Obj {
            sources.llvm_ir(timer, self.link.trace)?
        } else {
            sources.native_ir(
                timer,
                self.link.trace,
                self.emit == Emit::Staticlib || self.target.web(),
            )?
        };
        let hash = cache.as_ref().map(|_| blake3::hash(code.as_bytes()));
        let entry = hash.as_ref().and_then(key);
        if let Some(data) = entry.as_deref().and_then(cache::read_entry) {
            fs::write(obj, data).map_err(|e| e.to_string())?;
            timer.mark("Zig object cache hit");
        } else {
            let ir = obj.with_extension("ll");
            fs::write(&ir, code).map_err(|e| e.to_string())?;
            let mut cc = self.cc();
            cc.args(["-Wno-override-module", self.opt, "-c"]);
            if self.emit != Emit::Exe && !self.target.windows() && !self.target.wasm() {
                cc.arg("-fPIC");
            }
            self.run(cc.arg(ir).arg("-o").arg(obj))?;
            timer.mark("Zig codegen");
            if let Some(entry) = entry
                && let Err(e) = fs::read(obj).and_then(|bytes| cache::publish(&entry, &bytes))
            {
                eprintln!("Zig object cache write skipped: {e}");
            }
        }
        if let (Some((_, _, index)), Some(hash)) = (cache, hash) {
            index.save_keys(hash.as_bytes());
        }
        Ok(())
    }
    pub fn build(&self, sources: &Sources, output: &Path, timer: &mut Timer) -> Result<(), String> {
        let obj = output.with_file_name(if self.target.windows() {
            "module.obj"
        } else {
            "module.o"
        });
        self.object(sources, &obj, timer)?;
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
                        .arg(obj),
                )?;
                timer.mark("Zig archive");
            }
            Emit::Exe => {
                let mut cc = self.cc();
                cc.arg(self.opt).arg(obj);
                if self.target.web() {
                    let runtime = output.with_file_name("wasm.c");
                    fs::write(&runtime, include_str!("../lib/wasm.c"))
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
                    fs::write(&trace, include_str!("../tests/trace.c"))
                        .map_err(|e| e.to_string())?;
                    cc.arg(trace);
                }
                cc.args(self.link.inputs);
                if self.target.linux() && !self.link.inputs.is_empty() {
                    cc.args(["-ldl", "-lpthread", "-lm", "-lrt", "-lutil"]);
                }
                self.run(cc.arg("-o").arg(output))?;
                timer.mark("Zig link");
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}
