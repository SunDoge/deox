mod backend;
mod cache;
mod cli;
mod cross;
mod debug;
mod formatter;
mod headers;
mod link;
mod navigation;
mod packages;
mod partition;
mod project;
mod runner;
mod size;
mod toolchain;
use backend::Backend;
use cli::Emit;
use deox_compiler::Timer;
use snafu::{ResultExt, Snafu};
use std::{
    fs,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
#[derive(Debug, Snafu)]
enum FileError {
    #[snafu(display("cannot read {}: {source}", path.display()))]
    ReadSource { path: PathBuf, source: io::Error },
    #[snafu(display("{}: E0001 invalid UTF-8 at byte {}", path.display(), source.utf8_error().valid_up_to()))]
    Encoding {
        path: PathBuf,
        source: std::string::FromUtf8Error,
    },
    #[snafu(display("cannot resolve --link {}: {source}", path.display()))]
    LinkInput { path: PathBuf, source: io::Error },
    #[snafu(display("cannot resolve {flag} {}: {source}", path.display()))]
    SearchDir {
        flag: &'static str,
        path: PathBuf,
        source: io::Error,
    },
    #[snafu(display("cannot write {}: {source}", path.display()))]
    Output { path: PathBuf, source: io::Error },
}

fn read_source(path: &str) -> Result<String, FileError> {
    let bytes = fs::read(path).context(ReadSourceSnafu { path })?;
    String::from_utf8(bytes).context(EncodingSnafu { path })
}

impl cli::Libraries {
    fn resolve(
        &self,
        target: Option<deox_compiler::target::Target>,
        sources: &deox_compiler::Sources,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let mut inputs = self.clone();
        for link in sources.native_libraries() {
            inputs.lib.extend_from_slice(&link.libraries);
            inputs.lib_dir.extend_from_slice(&link.library_dirs);
        }
        inputs.validated(target)
    }
    fn validated(
        &self,
        target: Option<deox_compiler::target::Target>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        if !(self.framework.is_empty() && self.framework_dir.is_empty())
            && !target.unwrap_or(deox_compiler::target::HOST).macos()
        {
            return Err("--framework and --framework-dir require a macOS target".into());
        }
        for (flag, names) in [("--lib", &self.lib), ("--framework", &self.framework)] {
            for name in names {
                if name.is_empty()
                    || !name.bytes().enumerate().all(|(i, b)| {
                        b.is_ascii_alphanumeric()
                            || b == b'_'
                            || (i > 0 && matches!(b, b'.' | b'-' | b'+'))
                    })
                {
                    return Err(format!(
                        "invalid {flag} name {name:?}, use --link for a file path"
                    )
                    .into());
                }
            }
        }
        let link = self
            .link
            .iter()
            .map(|path| fs::canonicalize(path).context(LinkInputSnafu { path }))
            .collect::<Result<Vec<_>, _>>()?;
        fn directories(
            paths: &[PathBuf],
            flag: &'static str,
        ) -> Result<Vec<PathBuf>, Box<dyn std::error::Error>> {
            let mut dirs = Vec::with_capacity(paths.len());
            for path in paths {
                let dir = fs::canonicalize(path).context(SearchDirSnafu { path, flag })?;
                if !dir.is_dir() {
                    return Err(format!("{flag} is not a directory: {}", path.display()).into());
                }
                dirs.push(dir);
            }
            Ok(dirs)
        }
        Ok(Self {
            link,
            lib_dir: directories(&self.lib_dir, "--lib-dir")?,
            framework_dir: directories(&self.framework_dir, "--framework-dir")?,
            lib: self.lib.clone(),
            framework: self.framework.clone(),
        })
    }
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(
    command: cli::Command,
    diagnostics: Option<deox_compiler::diagnostics::Diagnostics>,
) -> Result<(), Box<dyn std::error::Error>> {
    let (src, timings, trace) = match &command {
        cli::Command::Init(i) => return project::init(i),
        cli::Command::Run(_) => unreachable!("run commands are handled by main"),
        cli::Command::Query(q) => return navigation::query(q),
        cli::Command::Lsp => return navigation::lsp::run(),
        cli::Command::Fmt(f) => return formatter::run(f),
        cli::Command::Size(s) => return Ok(size::report(s)?),
        cli::Command::Test(t) => return runner::run(t),
        cli::Command::Cache(c) => return Ok(cache::manage(c)?),
        cli::Command::Clean(c) => return Ok(cache::clean(c)?),
        cli::Command::Add(a) => return Ok(packages::add(a)?),
        cli::Command::Fetch(f) => return Ok(packages::fetch(f)?),
        cli::Command::Update(u) => return Ok(packages::update(u)?),
        cli::Command::Targets => {
            println!("{:<25} Rust", "Zig");
            for t in deox_compiler::target::TARGETS {
                println!("{:<25} {}", t.zig, t.rust);
            }
            return Ok(());
        }
        cli::Command::Build(b) => (&b.file, b.timings, b.test_trace),
        cli::Command::Check(c) => (&c.file, c.timings, c.test_trace),
    };
    let src = src.as_str();
    let text = if matches!(&command, cli::Command::Check(c) if c.stdin) {
        io::read_to_string(io::stdin().lock())?
    } else {
        read_source(src)?
    };
    let mut timer = Timer::new(timings);
    let (requested, format) = match &command {
        cli::Command::Build(b) => (b.target.as_deref(), b.emit.unwrap_or(Emit::Exe)),
        cli::Command::Check(c) => (c.target.as_deref(), Emit::Mir),
        _ => unreachable!(),
    };
    let target = requested
        .or_else(|| {
            matches!(format, Emit::Wasm | Emit::Js | Emit::Ts).then_some("wasm32-freestanding")
        })
        .filter(|&t| t != "native")
        .map(deox_compiler::target::Target::parse)
        .transpose()?;
    if format == Emit::Wasm && !target.is_some_and(|t| t.wasm()) {
        return Err("--emit wasm requires a wasm32 target".into());
    }
    if matches!(format, Emit::Js | Emit::Ts) && !target.is_some_and(|t| t.web()) {
        return Err("JS/TS bindings require wasm32-freestanding".into());
    }
    let (debug, all, std_dir) = match &command {
        cli::Command::Check(c) => (
            c.profile.as_deref() != Some("release"),
            c.all,
            c.std_dir.as_deref(),
        ),
        cli::Command::Build(b) => (
            b.profile
                .as_deref()
                .map_or(matches!(b.level.as_deref(), None | Some("0")), |p| {
                    p == "debug"
                }),
            false,
            b.std_dir.as_deref(),
        ),
        _ => unreachable!(),
    };
    let load = |cache: Option<&Path>, policy: &cli::Policy| {
        packages::Resolver::new(policy, target, cache, timings)
            .load(
                src,
                &text,
                deox_compiler::SourceOptions {
                    debug,
                    all,
                    std_dir,
                    diagnostics: diagnostics.clone(),
                    ..Default::default()
                },
            )
            .map(|s| {
                if let Some(t) = target {
                    s.with_target(t)
                } else {
                    s
                }
            })
    };
    if let cli::Command::Check(c) = &command {
        let warnings = load(c.cache.headers(false)?.as_deref(), &c.policy)?
            .check(&mut timer, trace, c.borrow)?;
        if !warnings.is_empty() {
            if c.strict {
                return Err(warnings.into());
            }
            if !c.json {
                eprintln!("{warnings}")
            }
        }
        return Ok(());
    }
    let cli::Command::Build(b) = &command else {
        unreachable!()
    };
    if b.zig.is_some() && target.is_none() {
        return Err("--zig requires an explicit non-native --target".into());
    }
    if target.is_some() && (b.backend == Some(Backend::Tpde) || b.sanitize.is_some()) {
        return Err("Zig --target builds do not support TPDE or --sanitize".into());
    }
    if target.is_some_and(|t| t.web()) && trace {
        return Err("freestanding wasm has no --test-trace runtime".into());
    }
    let output = b.output.clone();
    let headers = b.cache.headers(b.function_cache)?;
    let default_backend = b.backend.is_none();
    let backend = b.backend.unwrap_or(Backend::Llvm);
    let opt = match b.level.as_deref() {
        Some("2") => "-O2",
        Some("s") => "-Os",
        Some("z") => "-Oz",
        _ => "-O0",
    };
    let emit = if format == Emit::Wasm {
        Emit::Exe
    } else {
        format
    };
    let optimized = backend == Backend::Llvm
        && target.is_none()
        && opt == "-O2"
        && emit == Emit::Exe
        && b.sanitize.is_none();
    if let Some(n) = b.codegen_units
        && (!optimized || !(1..=24).contains(&n))
    {
        return Err(
            "--codegen-units requires 1–24 and a native -O2 LLVM executable without --sanitize"
                .into(),
        );
    }
    let native_debug = default_backend
        && target.is_none()
        && opt == "-O0"
        && b.sanitize.is_none()
        && matches!(emit, Emit::Exe | Emit::Obj | Emit::Staticlib);
    let worker = native_debug.then(debug::worker).flatten();
    if b.function_cache && (b.cache.cache_dir.is_none() || worker.is_none()) {
        return Err(
            "--function-cache requires --cache-dir and the native Pixi debug backend or bundled LLVM worker at -O0".into(),
        );
    }
    if b.sanitize.is_some() && (emit != Emit::Exe || backend != Backend::Llvm) {
        return Err("--sanitize requires an LLVM executable build".into());
    }
    if !b.libraries.is_empty() && emit != Emit::Exe {
        return Err(
            "link options require executable output (--link, --lib, --lib-dir or --framework)"
                .into(),
        );
    }
    let library = matches!(emit, Emit::Obj | Emit::Staticlib);
    if b.rust_bindings.is_some() && (!library || target.is_some()) {
        return Err("--rust-bindings requires native --emit obj or --emit staticlib".into());
    }
    if library && (trace || backend != Backend::Llvm) {
        return Err("library output requires LLVM without --test-trace".into());
    }
    let sources = load(headers.as_deref(), &b.policy)?;
    let plan = b
        .cache
        .plan(&sources, native_debug && debug, b.function_cache, timings);
    let cache = &plan.dir;
    let debug_codegen = worker.is_some() || plan.strategy == cache::Strategy::Auto;
    let inputs = b.libraries.resolve(target, &sources)?;
    let emit_code = |timer: &mut Timer| {
        if emit == Emit::Rust {
            sources.rust_bindings(timer, trace)
        } else if emit == Emit::LlvmIr {
            sources.llvm_ir(timer, trace)
        } else {
            if matches!(emit, Emit::Js | Emit::Ts) {
                sources.web_bindings(timer, emit == Emit::Ts)
            } else {
                sources.mir(timer, trace)
            }
        }
    };
    if !library && emit != Emit::Exe && output.is_none() {
        let code = emit_code(&mut timer)?;
        io::stdout().write_all(code.as_bytes())?;
        return Ok(());
    }
    let dest = output.unwrap_or_else(|| {
        PathBuf::from(match emit {
            Emit::Staticlib => "libdeox.a",
            Emit::Exe if target.is_some_and(|t| t.wasm()) => "a.wasm",
            Emit::Exe if target.unwrap_or(deox_compiler::target::HOST).windows() => "a.exe",
            Emit::Obj if target.unwrap_or(deox_compiler::target::HOST).windows() => "deox.obj",
            Emit::Obj => "deox.o",
            _ => "a.out",
        })
    });
    let options = backend::Link {
        previous: (plan.strategy == cache::Strategy::Auto).then_some(dest.as_path()),
        trace,
        inputs: &inputs,
        entry: Path::new(src),
        mode: opt,
    };
    if dest.canonicalize().ok() == Some(fs::canonicalize(src)?) {
        return Err("output would overwrite source".into());
    }
    if dest.is_dir() {
        return Err("output path is a directory".into());
    }
    if let Some(path) = &b.rust_bindings {
        let normalized = |p: &Path| -> io::Result<PathBuf> {
            let parent = p
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            Ok(parent.canonicalize()?.join(
                p.file_name()
                    .ok_or_else(|| io::Error::other("missing filename"))?,
            ))
        };
        if path.is_dir()
            || normalized(path).context(OutputSnafu { path })?
                == normalized(&dest).context(OutputSnafu { path: &dest })?
            || path.canonicalize().ok() == Some(fs::canonicalize(src)?)
        {
            return Err("--rust-bindings requires a distinct output file".into());
        }
    }
    let dir = dest
        .parent()
        .unwrap_or(Path::new("."))
        .join(format!(".deox-{}", std::process::id()));
    fs::create_dir(&dir).context(OutputSnafu { path: &dest })?;
    let tmp = Scratch(dir);
    let file = tmp.0.join("output");
    if dest.canonicalize().is_ok_and(|d| inputs.link.contains(&d)) {
        return Err("output would overwrite link input".into());
    }
    if let Some(target) = target
        && (library || emit == Emit::Exe)
    {
        let zig = b
            .zig
            .clone()
            .or_else(|| std::env::var_os("DEOX_ZIG").map(PathBuf::from));
        cross::Cross {
            target,
            wasm_worker: zig.is_none() && target.wasm(),
            zig: zig.unwrap_or_else(|| "zig".into()),
            emit,
            opt,
            cache: cache.as_deref(),
            link: options,
        }
        .build(&sources, &file, &mut timer)?;
    } else if library {
        let mut bindings = b.rust_bindings.as_ref().map(|_| String::new());
        if debug_codegen {
            let mut codegen = debug::Codegen {
                worker: worker.as_deref(),
                emit,
                trace,
                dir: cache.as_deref(),
                bindings: bindings.as_mut(),
            };
            codegen.library(&sources, &file, plan.strategy, &mut timer)?;
        } else {
            backend::library(
                &sources,
                &file,
                opt,
                emit == Emit::Staticlib,
                cache.as_deref(),
                bindings.as_mut(),
                &mut timer,
            )?;
        }
        timer.mark("library");
        if let (Some(dest), Some(bindings)) = (&b.rust_bindings, bindings) {
            let data = cache::bindings(&sources, bindings, cache.as_deref(), &mut timer)?;
            // The generated Rust file may live on another filesystem.
            // Stage beside its destination so rename stays atomic.
            let parent = dest.parent().unwrap_or(Path::new("."));
            let staging = parent.join(format!(".deox-bindings-{}", std::process::id()));
            fs::create_dir(&staging).context(OutputSnafu { path: dest })?;
            let sidecar = Scratch(staging);
            let staged = sidecar.0.join("bindings.rs");
            fs::write(&staged, data).context(OutputSnafu { path: dest })?;
            fs::rename(staged, dest).context(OutputSnafu { path: dest })?;
        }
    } else if emit == Emit::Exe {
        let ir = tmp.0.join("module.ll");
        if let Some(mode) = b.sanitize {
            let code = if mode.lifetime() {
                sources.lifetime_ir(&mut timer, trace)?
            } else {
                sources.native_ir(&mut timer, trace, false)?
            };
            backend::sanitized(mode, code, &ir, &file, opt, options)?;
            timer.mark("instrumentation + codegen + link");
        } else if debug_codegen {
            let mut codegen = debug::Codegen {
                worker: worker.as_deref(),
                emit,
                trace,
                dir: cache.as_deref(),
                bindings: None,
            };
            if cache.is_some() && !trace && inputs.is_empty() {
                link::prefetch();
            }
            let objects = codegen.compile(&sources, &ir, plan.strategy, &mut timer)?;
            backend::link(&ir, &objects, &file, options, cache.as_deref(), &mut timer)?;
        } else if optimized {
            let objects = backend::optimized(
                &sources,
                &ir,
                trace,
                cache.as_deref(),
                b.codegen_units,
                &mut timer,
            )?;
            backend::link(&ir, &objects, &file, options, cache.as_deref(), &mut timer)?;
        } else {
            let index = cache
                .as_deref()
                .filter(|_| backend == Backend::Llvm)
                .and_then(|d| cache::Index::new(d, &sources, trace, "clang"));
            let obj = ir.with_extension("o");
            if index.as_ref().is_some_and(|k| k.restore(opt, &obj)) {
                timer.mark("source + object cache hit");
                backend::link(&ir, &[obj], &file, options, cache.as_deref(), &mut timer)?;
            } else {
                let code = sources.native_ir(&mut timer, trace, false)?;
                fs::write(&ir, &code)?;
                backend::build(
                    backend,
                    &ir,
                    &file,
                    opt,
                    options,
                    cache.as_deref(),
                    &mut timer,
                )?;
                if let Some(k) = index {
                    k.save(&code)
                }
            }
        }
    } else {
        let code = emit_code(&mut timer)?;
        fs::write(&file, code)?
    }
    fs::rename(file, &dest).context(OutputSnafu { path: &dest })?;
    Ok(())
}

fn main() -> ExitCode {
    let command = cli::Cli::parse().command;
    if matches!(&command, cli::Command::Check(c) if c.json) {
        use deox_compiler::diagnostics::{Diagnostic, Diagnostics};
        let sink = Diagnostics::default();
        let result = run(command, Some(sink.clone()));
        let mut diagnostics = sink.take();
        if let Err(err) = &result
            && diagnostics.is_empty()
        {
            diagnostics.push(Diagnostic::unlocated(&err.to_string()));
        }
        let success = result.is_ok();
        println!(
            "{}",
            serde_json::json!({"success": success, "diagnostics": diagnostics})
        );
        return if success {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    let result = match command {
        cli::Command::Run(r) => project::execute(r),
        other => run(other, None).map(|()| ExitCode::SUCCESS),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            if io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
                for line in e.to_string().lines() {
                    if line.starts_with("help: ") {
                        eprintln!("\x1b[36m{line}\x1b[0m");
                    } else if line.contains(": E0") || line.trim() == "^" {
                        eprintln!("\x1b[1;31m{line}\x1b[0m");
                    } else {
                        eprintln!("{line}");
                    }
                }
            } else {
                eprintln!("{e}");
            }
            ExitCode::FAILURE
        }
    }
}
