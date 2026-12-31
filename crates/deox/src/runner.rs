use crate::{Scratch, backend, cache, cli, debug};
use deox_compiler::Timer;
use std::{fs, process::Command};

pub fn run(t: &cli::Test) -> Result<(), Box<dyn std::error::Error>> {
    let mut timer = Timer::new(t.timings);
    let text = crate::read_source(&t.file)?;
    let debug = t.profile.as_deref() != Some("release");
    let headers = t.cache.headers(t.function_cache)?;
    let src = crate::packages::Resolver::new(&t.policy, None, headers.as_deref(), t.timings).load(
        &t.file,
        &text,
        deox_compiler::SourceOptions {
            debug,
            testing: true,
            std_dir: t.std_dir.as_deref(),
            ..Default::default()
        },
    )?;
    let tests = src
        .tests()
        .iter()
        .enumerate()
        .filter(|(_, case)| t.filter.as_ref().is_none_or(|f| case.name.contains(f)))
        .collect::<Vec<_>>();
    if t.list {
        for (_, case) in tests {
            println!("{}", case.name);
        }
        return Ok(());
    }
    if tests.is_empty() {
        return Err("no matching tests".into());
    }
    let dir = std::env::temp_dir().join(format!("deox-tests-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let tmp = Scratch(dir);
    let ir = tmp.0.join("test.ll");
    let exe = tmp.0.join("run");
    let inputs = t.libraries.resolve(None, &src)?;
    let link = backend::Link {
        previous: None,
        trace: false,
        inputs: &inputs,
        entry: t.file.as_ref(),
        mode: "test",
    };
    let worker = t.sanitize.is_none().then(debug::worker).flatten();
    if t.function_cache && (t.cache.cache_dir.is_none() || worker.is_none()) {
        return Err("--function-cache requires --cache-dir and the native Pixi debug backend or bundled LLVM worker without --sanitize".into());
    }
    let plan = t.cache.plan(
        &src,
        debug && t.sanitize.is_none(),
        t.function_cache,
        t.timings,
    );
    let cache = plan.dir.as_deref();
    if let Some(mode) = t.sanitize {
        let code = if mode.lifetime() {
            src.lifetime_ir(&mut timer, false)?
        } else {
            src.native_ir(&mut timer, false, false)?
        };
        backend::sanitized(mode, code, &ir, &exe, "-O0", link)?;
    } else if worker.is_some() || plan.strategy == cache::Strategy::Auto {
        let mut codegen = debug::Codegen {
            worker: worker.as_deref(),
            dir: cache,
            emit: crate::cli::Emit::Exe,
            trace: false,
            bindings: None,
        };
        let objects = codegen.compile(&src, &ir, plan.strategy, &mut timer)?;
        backend::link(&ir, &objects, &exe, link, cache, &mut timer)?;
    } else {
        fs::write(&ir, src.native_ir(&mut timer, false, false)?)?;
        backend::build(
            backend::Backend::Llvm,
            &ir,
            &exe,
            "-O0",
            link,
            cache,
            &mut timer,
        )?;
    }
    println!(
        "running {} test{}",
        tests.len(),
        if tests.len() == 1 { "" } else { "s" }
    );
    let mut passed = 0;
    for (id, case) in &tests {
        let result = Command::new(&exe).arg(id.to_string()).output()?;
        if result.status.success() {
            println!("test {} ... ok", case.name);
            passed += 1;
        } else {
            println!("test {} ... FAILED", case.name);
            let stdout = String::from_utf8_lossy(&result.stdout);
            if result.status.code() == Some(101) {
                eprintln!("assertion failed at {}", stdout.trim_end());
            } else {
                eprintln!(
                    "{} (line {}): {}\n{stdout}",
                    case.name, case.line, result.status
                );
            }
            eprint!("{}", String::from_utf8_lossy(&result.stderr));
        }
    }
    timer.mark("run tests");
    let summary = format!(
        "{passed} passed, {} failed, {} filtered out",
        tests.len() - passed,
        src.tests().len() - tests.len()
    );
    if passed != tests.len() {
        return Err(summary.into());
    }
    println!("{summary}");
    Ok(())
}
