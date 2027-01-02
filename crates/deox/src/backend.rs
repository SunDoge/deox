use crate::link::Objects;
use ar_archive_writer::{
    ArchiveKind, DEFAULT_OBJECT_READER, NewArchiveMember, write_archive_to_stream,
};
use deox_compiler::Timer;
use std::{
    env,
    ffi::OsString,
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Copy, PartialEq, Eq, usage_rs::ValueEnum)]
pub enum Backend {
    Llvm,
    Auto,
    Tpde,
}

fn opt_command() -> Command {
    let mut tool = Command::new("opt");
    // Debian versioned installations may not have an unversioned opt.
    if !env::split_paths(&env::var_os("PATH").unwrap_or_default()).any(|p| p.join("opt").is_file())
    {
        for version in (19..=23).rev() {
            let name = format!("opt-{version}");
            if env::split_paths(&env::var_os("PATH").unwrap_or_default())
                .any(|p| p.join(&name).is_file())
            {
                tool = Command::new(name);
                break;
            }
        }
    }
    tool
}
fn tpde_path() -> OsString {
    if let Some(path) = env::var_os("DEOX_TPDE_LLC") {
        return path;
    }
    if let Ok(exe) = env::current_exe()
        && let Some(root) = exe.parent().and_then(Path::parent)
    {
        let path = root.join("tpde-build/tpde-llvm/tpde-llc");
        if path.is_file() {
            return path.into_os_string();
        }
    }
    "tpde-llc".into()
}
fn verify(ir: &Path, opt: &str) -> Result<PathBuf, String> {
    let mut cmd = opt_command();
    let input = if opt != "-O0" {
        let optimized = ir.with_extension("optimized.ll");
        cmd.arg(format!("-passes=verify,default<{}>,verify", &opt[1..]))
            .args(["-S", "-o"])
            .arg(&optimized);
        optimized
    } else {
        cmd.args(["-passes=verify", "-disable-output"]);
        ir.to_path_buf()
    };
    let result = cmd
        .arg(ir)
        .output()
        .map_err(|e| format!("LLVM verifier unavailable: {e}"))?;
    if !result.status.success() {
        return Err(format!(
            "invalid LLVM IR: {}",
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    Ok(input)
}
fn tpde(ir: &Path, obj: &Path) -> Result<(), String> {
    if !cfg!(all(target_arch = "x86_64", target_os = "linux")) {
        return Err("unsupported host target".into());
    }
    let exe = tpde_path();
    let result = Command::new(&exe)
        .arg("-o")
        .arg(obj)
        .arg(ir)
        .output()
        .map_err(|e| format!("{exe:?}: {e}"))?;
    if result.status.success() && obj.is_file() {
        return Ok(());
    }
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    let detail = stdout
        .lines()
        .chain(stderr.lines())
        .find(|l| l.contains("instruction"))
        .or_else(|| stderr.lines().next())
        .unwrap_or("no object produced");
    Err(format!("tpde-llc ({}): {detail}", result.status))
}
fn clang(cmd: &mut Command) -> Result<(), String> {
    let status = cmd.status().map_err(|e| format!("clang: {e}"))?;
    if !status.success() {
        return Err(format!("clang failed ({status})"));
    }
    Ok(())
}
pub fn clang_object(ir: &Path, obj: &Path, opt: &str, pic: bool) -> Result<(), String> {
    let mut cc = Command::new("clang");
    cc.args(["-Wno-override-module", opt]);
    if pic {
        cc.arg("-fPIC");
    }
    clang(cc.args(["-x", "ir", "-c"]).arg(ir).arg("-o").arg(obj))
}
pub fn archive(objects: &[&[u8]]) -> Result<Vec<u8>, String> {
    let mut output = Cursor::new(Vec::new());
    let members = objects
        .iter()
        .enumerate()
        .map(|(i, &obj)| NewArchiveMember::new(obj, &DEFAULT_OBJECT_READER, format!("unit{i}.o")))
        .collect::<Vec<_>>();
    let kind = if cfg!(target_os = "macos") {
        ArchiveKind::Darwin
    } else {
        ArchiveKind::Gnu
    };
    write_archive_to_stream(&mut output, &members, kind, false, None)
        .map_err(|e| format!("LLVM object archive: {e}"))?;
    Ok(output.into_inner())
}

pub fn library(
    sources: &deox_compiler::Sources,
    output: &Path,
    opt: &str,
    archive_output: bool,
    dir: Option<&Path>,
    bindings: Option<&mut deox_compiler::LibraryBindings>,
    timer: &mut Timer,
) -> Result<(), String> {
    let ir = output.with_extension("ll");
    let obj = output.with_extension("o");
    let kind = if archive_output {
        "LLVM PIC staticlib"
    } else {
        "LLVM PIC object"
    };
    let entries = dir.and_then(|d| crate::cache::Entries::new(d, kind, "clang".as_ref(), opt));
    let index = dir
        .filter(|_| entries.is_some())
        .and_then(|d| crate::cache::Index::new(d, sources, false, kind));
    if let Some(entries) = entries
        && let Some(digest) = index.as_ref().and_then(|i| i.digest())
        && crate::cache::restore(&entries.entry(&digest), &obj)
    {
        timer.mark("source + object cache hit");
    } else {
        let code = sources.library_ir_with_bindings(timer, archive_output, bindings)?;
        fs::write(&ir, &code).map_err(|e| e.to_string())?;
        let objects = crate::cache::Objects {
            dir,
            opt,
            obj: &obj,
        };
        objects.codegen(kind, "clang".as_ref(), &ir, timer, || {
            clang_object(&ir, &obj, opt, true)
        })?;
        if let Some(index) = index {
            index.save(&code);
        }
    }
    if !archive_output {
        return fs::rename(obj, output).map_err(|e| e.to_string());
    }
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        let data = fs::read(obj).map_err(|e| e.to_string())?;
        fs::write(output, archive(&[&data])?).map_err(|e| e.to_string())?;
    } else {
        let status = Command::new("llvm-ar")
            .arg("rcs")
            .arg(output)
            .arg(obj)
            .status()
            .map_err(|e| format!("llvm-ar: {e}"))?;
        if !status.success() {
            return Err(format!("llvm-ar failed ({status})"));
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub struct Link<'a> {
    pub previous: Option<&'a Path>,
    pub trace: bool,
    pub inputs: &'a crate::cli::Libraries,
    pub entry: &'a Path,
    pub mode: &'a str,
}

impl Link<'_> {
    // Never send linker options through a shell. Put search paths before
    // archives, then resolve library names in the requested order.
    pub fn append(self, cmd: &mut Command) {
        for dir in &self.inputs.lib_dir {
            cmd.arg("-L").arg(dir);
        }
        for dir in &self.inputs.framework_dir {
            cmd.arg("-F").arg(dir);
        }
        cmd.args(&self.inputs.link);
        for lib in &self.inputs.lib {
            cmd.arg(format!("-l{lib}"));
        }
        for name in &self.inputs.framework {
            cmd.arg("-framework").arg(name);
        }
    }
}

fn optimize_unit(input: &Path, code: &str) -> Result<Vec<u8>, String> {
    fs::write(input, code).map_err(|e| e.to_string())?;
    let result = Command::new("clang")
        .args(["-Wno-override-module", "-O2", "-x", "ir", "-c"])
        .arg(input)
        .args(["-o", "-"])
        .output()
        .map_err(|e| format!("clang: {e}"))?;
    if !result.status.success() || result.stdout.is_empty() {
        return Err(format!(
            "clang failed ({}): {}",
            result.status,
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    Ok(result.stdout)
}

// On Darwin the Clang driver also discovers the SDK and deployment target.
// For a single uncached module pay that startup cost only once. Keep trace
// sources and external link inputs on the separate compilation path.
fn combined(dir: Option<&Path>, options: Link) -> bool {
    cfg!(target_os = "macos") && dir.is_none() && !options.trace && options.inputs.is_empty()
}

fn compile_and_link(
    ir: &Path,
    output: &Path,
    opt: &str,
    options: Link,
    timer: &mut Timer,
) -> Result<(), String> {
    let mut cc = Command::new("clang");
    cc.args(["-Wno-override-module", opt]).arg(ir);
    link_inputs(&mut cc, ir, options)?;
    clang(cc.arg("-o").arg(output))?;
    timer.mark("LLVM codegen + link");
    Ok(())
}

pub fn optimized(
    sources: &deox_compiler::Sources,
    ir: &Path,
    output: &Path,
    options: Link,
    dir: Option<&Path>,
    requested: Option<usize>,
    timer: &mut Timer,
) -> Result<(), String> {
    use crate::partition::{Mode, partition};
    use std::thread;
    let jobs =
        requested.unwrap_or_else(|| thread::available_parallelism().map_or(1, |n| n.get().min(12)));
    // Explicit and automatic requests can have the same upper bound while
    // producing different partitions. A source hit skips IR generation.
    let policy = if requested.is_some() {
        "explicit"
    } else {
        "auto"
    };
    let cache = crate::cache::Units::new(
        dir,
        sources,
        options.trace,
        &format!("LLVM optimized {policy} {jobs}"),
        "clang".as_ref(),
        "-O2",
    );
    if let Some(paths) = cache.restore(ir, timer) {
        return link(ir, &Objects::Files(paths), output, options, dir, timer);
    }
    let code = sources.native_ir(timer, options.trace, false)?;
    let count = if requested.is_some() {
        jobs
    } else {
        jobs.min(code.len().div_ceil(1024 * 1024))
    };
    if count == 1 && combined(dir, options) {
        fs::write(ir, code).map_err(|e| e.to_string())?;
        return compile_and_link(ir, output, "-O2", options, timer);
    }
    let units = if count > 1 {
        let units = partition(&code, Mode::Optimized(count))
            .ok_or("unexpected generated function format")?;
        drop(code);
        units
    } else {
        vec![code]
    };
    let objects = cache.compile(
        ir,
        &units,
        crate::cache::Batch::Optimized,
        timer,
        |missing| {
            if let [unit] = missing {
                return Ok(vec![optimize_unit(ir, unit)?]);
            }
            thread::scope(|scope| {
                let mut tasks = vec![];
                for (i, unit) in missing.iter().enumerate() {
                    let path = ir.with_extension(format!("{i}.ll"));
                    let task = thread::Builder::new()
                        .spawn_scoped(scope, move || optimize_unit(&path, unit))
                        .map_err(|e| format!("LLVM codegen: {e}"))?;
                    tasks.push(task);
                }
                tasks
                    .into_iter()
                    .map(|handle| handle.join().map_err(|_| "LLVM thread failed")?)
                    .collect()
            })
        },
    )?;
    link(ir, &Objects::Files(objects), output, options, dir, timer)
}

pub fn build(
    backend: Backend,
    ir: &Path,
    output: &Path,
    opt: &str,
    options: Link,
    cache: Option<&Path>,
    timer: &mut Timer,
) -> Result<(), String> {
    let obj = ir.with_extension("o");
    let objects = crate::cache::Objects {
        dir: cache,
        opt,
        obj: &obj,
    };
    let mut llvm = backend == Backend::Llvm;
    if !llvm {
        let checked = verify(ir, opt)?;
        timer.mark("LLVM verify + optimize");
        match objects.codegen("TPDE codegen", &tpde_path(), &checked, timer, || {
            tpde(&checked, &obj)
        }) {
            Ok(()) => (),
            Err(e) if backend == Backend::Auto => {
                eprintln!("backend fallback tpde -> llvm: {e}");
                timer.mark("TPDE attempt");
                llvm = true
            }
            Err(e) => return Err(e),
        }
    }
    if llvm {
        if combined(cache, options) {
            return compile_and_link(ir, output, opt, options, timer);
        }
        objects.codegen(
            "LLVM codegen",
            std::ffi::OsStr::new("clang"),
            ir,
            timer,
            || clang_object(ir, &obj, opt, false),
        )?;
    }
    link(
        ir,
        &Objects::Files(vec![obj]),
        output,
        options,
        cache,
        timer,
    )
}

pub fn link(
    ir: &Path,
    objects: &Objects,
    output: &Path,
    options: Link,
    cache: Option<&Path>,
    timer: &mut Timer,
) -> Result<(), String> {
    if !options.trace
        && options.inputs.is_empty()
        && let Some(result) = crate::link::direct(
            objects,
            output,
            cache,
            options.entry,
            options.mode,
            options.previous,
        )
    {
        if result? {
            timer.mark("executable cache hit")
        }
        timer.mark("link");
        return Ok(());
    }
    objects.materialize()?;
    let objects = objects.paths();
    let mut cc = Command::new("clang");
    if cfg!(target_os = "macos") && crate::link::packed(objects) {
        cc.args(["-Xlinker", "-force_load", "-Xlinker"])
            .arg(&objects[0]);
    } else if crate::link::packed(objects) {
        cc.arg("-Wl,--whole-archive")
            .args(objects)
            .arg("-Wl,--no-whole-archive");
    } else {
        cc.args(objects);
    }
    link_inputs(&mut cc, ir, options)?;
    clang(cc.arg("-o").arg(output))?;
    timer.mark("link");
    Ok(())
}
fn link_inputs(cc: &mut Command, ir: &Path, options: Link) -> Result<(), String> {
    if options.trace {
        let runtime = ir.with_extension("trace.c");
        fs::write(&runtime, include_str!("../../../tests/trace.c")).map_err(|e| e.to_string())?;
        cc.arg(runtime);
    }
    if !options.inputs.is_empty() {
        // Rust staticlibs can place many function sections in a single
        // archive member. Retain debug info for reachable code, and discard
        // unreferenced sections at the final native ELF link.
        if cfg!(target_os = "linux")
            && options
                .inputs
                .link
                .iter()
                .any(|p| p.extension().is_some_and(|s| s == "a"))
        {
            cc.arg("-Wl,--gc-sections");
        }
        // Native system libraries and local cdylibs may use newer glibc
        // symbols than the compatibility sysroot bundled with Pixi.
        if cfg!(target_os = "linux")
            && (!options.inputs.lib.is_empty()
                || options.inputs.link.iter().any(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.ends_with(".so") || n.contains(".so."))
                }))
            && crate::link::pinned()
        {
            cc.arg("--sysroot=/");
        }
        options.append(cc);
        if cfg!(target_os = "linux") && !options.inputs.link.is_empty() {
            cc.args(["-ldl", "-lpthread", "-lm", "-lrt", "-lutil"]);
            return Ok(());
        }
    }
    if cfg!(target_os = "linux") {
        cc.arg("-lpthread");
    }
    if !cfg!(windows) {
        cc.arg("-lm");
    }
    Ok(())
}

// Instrumented objects require compiler-rt and their own IR attributes.
// Keep them outside the ordinary object, source-index and executable caches.
pub fn sanitized(
    mode: crate::cli::Sanitize,
    code: String,
    ir: &Path,
    output: &Path,
    opt: &str,
    options: Link,
) -> Result<(), String> {
    use crate::cli::Sanitize::*;
    let mut cc = Command::new("clang");
    cc.args(["-Wno-override-module", opt, "-fno-omit-frame-pointer", "-g"]);
    let attr = match mode {
        Address | All => {
            cc.arg("-fsanitize=address");
            Some("sanitize_address")
        }
        Leak => {
            cc.arg("-fsanitize=leak");
            None
        }
        Memory => {
            cc.args(["-fsanitize=memory", "-fPIE", "-pie"]);
            Some("sanitize_memory")
        }
        Thread => {
            cc.arg("-fsanitize=thread");
            Some("sanitize_thread")
        }
        Undefined => {
            cc.args(["-fsanitize=undefined", "-fno-sanitize-recover=undefined"]);
            None
        }
        Lifetime | Borrow => None,
    };
    let mut module = String::with_capacity(code.len());
    for line in code.lines() {
        if let Some(attr) = attr
            && line.starts_with("define ")
            && let Some(sig) = line.strip_suffix(" {")
        {
            module.push_str(sig);
            module.push(' ');
            module.push_str(attr);
            module.push_str(" {\n");
        } else {
            module.push_str(line);
            module.push('\n');
        }
    }
    fs::write(ir, module).map_err(|e| e.to_string())?;
    cc.arg(ir);
    if mode.lifetime() {
        let runtime = ir.with_extension("lifetime.c");
        fs::write(&runtime, include_str!("../../../lib/lifetime.c")).map_err(|e| e.to_string())?;
        cc.arg(runtime);
        if mode == Borrow {
            cc.arg("-DDX_BORROW");
        }
    }
    link_inputs(&mut cc, ir, options)?;
    clang(cc.arg("-o").arg(output))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_ir_is_fatal_even_in_auto() {
        let dir = env::temp_dir().join(format!("dx-bad-ir-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let ir = dir.join("input.ll");
        let output = dir.join("bad");
        fs::write(&ir, "define i32 @main(){ret i1 false}").unwrap();
        let error = build(
            Backend::Auto,
            &ir,
            &output,
            "-O0",
            Link {
                previous: None,
                trace: false,
                inputs: &Default::default(),
                entry: &ir,
                mode: "-O0",
            },
            None,
            &mut Timer::new(false),
        )
        .unwrap_err();
        assert!(error.contains("invalid LLVM IR"), "{error}");
        assert!(!output.exists());
        fs::remove_dir_all(dir).unwrap()
    }
}
