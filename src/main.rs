mod backend;
mod cache;
mod cli;
mod debug;
mod link;
mod toolchain;
use backend::Backend;
use cli::Emit;
use deox::{Timer, compile_with};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let command = cli::Cli::parse().command;
    let (src, timings, trace) = match &command {
        cli::Command::Build(b) => (&b.file, b.timings, b.test_trace),
        cli::Command::Check(c) => (&c.file, c.timings, c.test_trace),
    };
    let src = src.as_str();
    let bytes = fs::read(src)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| format!("{src}: E0001 invalid UTF-8 at byte {}", e.valid_up_to()))?;
    let mut timer = Timer::new(timings);
    if let cli::Command::Check(c) = &command {
        let warnings = if c.borrow {
            deox::check_borrows(text, src, &mut timer, trace)?
        } else {
            deox::check_source(text, src, &mut timer, trace)?
        };
        if !warnings.is_empty() {
            if c.strict {
                return Err(warnings.into());
            }
            eprintln!("{warnings}")
        }
        return Ok(());
    }
    let cli::Command::Build(b) = &command else {
        unreachable!()
    };
    let output = b.output.clone();
    let cache = &b.cache_dir;
    let default_backend = b.backend.is_none();
    let backend = b.backend.unwrap_or(Backend::Llvm);
    let opt = if b.level == Some(2) { "-O2" } else { "-O0" };
    let emit = b.emit.unwrap_or(Emit::Exe);
    if b.sanitize.is_some() && (emit != Emit::Exe || backend != Backend::Llvm) {
        return Err("--sanitize requires an LLVM executable build".into());
    }
    if !b.link.is_empty() && emit != Emit::Exe {
        return Err("--link requires executable output".into());
    }
    let library = matches!(emit, Emit::Obj | Emit::Staticlib);
    if library && (trace || backend != Backend::Llvm) {
        return Err("library output requires LLVM without --test-trace".into());
    }
    let inputs = b
        .link
        .iter()
        .map(fs::canonicalize)
        .collect::<Result<Vec<_>, _>>()?;
    let options = backend::Link {
        trace,
        inputs: &inputs,
    };
    let emit_code = |timer: &mut Timer| {
        if emit == Emit::Rust {
            deox::Sources::load(src, text)?.rust_bindings(timer, trace)
        } else if emit == Emit::LlvmIr {
            deox::Sources::load(src, text)?.llvm_ir(timer, trace)
        } else {
            compile_with(text, src, true, timer, trace)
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
            Emit::Obj => "deox.o",
            _ => "a.out",
        })
    });
    if dest.canonicalize().ok() == Some(fs::canonicalize(src)?) {
        return Err("output would overwrite source".into());
    }
    let dir = dest
        .parent()
        .unwrap_or(Path::new("."))
        .join(format!(".deox-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let tmp = Scratch(dir);
    let file = tmp.0.join("output");
    if dest.canonicalize().is_ok_and(|d| inputs.contains(&d)) {
        return Err("output would overwrite link input".into());
    }
    if library {
        let ir = tmp.0.join("module.ll");
        fs::write(
            &ir,
            deox::Sources::load(src, text)?.native_ir(&mut timer, trace, true)?,
        )?;
        backend::library(&ir, &file, opt, emit == Emit::Staticlib)?;
        timer.mark("library");
    } else if emit == Emit::Exe {
        let ir = tmp.0.join("module.ll");
        let sources = deox::Sources::load(src, text)?;
        if let Some(mode) = b.sanitize {
            let code = if mode.lifetime() {
                sources.lifetime_ir(&mut timer, trace)?
            } else {
                sources.native_ir(&mut timer, trace, false)?
            };
            backend::sanitized(mode, code, &ir, &file, opt, options)?;
            timer.mark("instrumentation + codegen + link");
        } else if default_backend
            && opt == "-O0"
            && let Some(worker) = debug::worker()
        {
            let objects =
                debug::compile(worker, &sources, &ir, trace, cache.as_deref(), &mut timer)?;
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
    fs::rename(file, dest)?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
