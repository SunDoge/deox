mod builtin;
mod check;
mod comptime;
mod config;
mod coroutine;
mod demand;
pub mod diagnostics;
mod ffi;
pub use ffi::CInterface;

#[derive(Default)]
pub struct LibraryBindings {
    pub rust: Option<String>,
    pub c: Option<CInterface>,
}
mod flow;
mod format;
mod imports;
mod incremental;
pub mod inspect;
use deox_lexer as lex;
pub use incremental::{DebugGroups, FrontendCache};
mod llvm;
mod lower;
mod math;
mod memory;
pub mod mir;
mod mobility;
mod modules;
#[cfg(test)]
mod std_layers;
mod web;
pub use modules::{DependencyResolver, HeaderModule, HeaderRequest, SourceOptions, Sources};
mod mono;
mod numeric;
mod optimize;
mod package;
pub use package::{CHeader, Dependency, GitDependency, NativeLibraries, Package};
mod parse;
mod persist;
mod site;
pub mod syntax;
pub mod target;
mod testing;
mod traits;
pub use testing::TestCase;
mod typed;
pub mod verify;
use std::time::Instant;
pub use typed::{Def, Local, Sig};

pub struct Timer {
    pub enabled: bool,
    last: Instant,
}

impl Timer {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            last: Instant::now(),
        }
    }

    pub fn mark(&mut self, stage: &str) {
        if self.enabled {
            eprintln!(
                "{stage}: {:.3} ms",
                self.last.elapsed().as_secs_f64() * 1000.0
            )
        }
        self.last = Instant::now()
    }
}

pub fn compile(src: &str, path: &str, mir_only: bool, timer: &mut Timer) -> Result<String, String> {
    compile_with(src, path, mir_only, timer, false)
}
pub fn compile_with(
    src: &str,
    path: &str,
    mir_only: bool,
    timer: &mut Timer,
    trace: bool,
) -> Result<String, String> {
    pipeline(
        &Sources::load(path, src)?,
        if mir_only { Output::Mir } else { Output::Raw },
        timer,
        trace,
    )
}
pub fn check_source(
    src: &str,
    path: &str,
    timer: &mut Timer,
    trace: bool,
) -> Result<String, String> {
    pipeline(&Sources::load(path, src)?, Output::Check, timer, trace)
}
pub fn check_borrows(
    src: &str,
    path: &str,
    timer: &mut Timer,
    trace: bool,
) -> Result<String, String> {
    pipeline(
        &Sources::load(path, src)?,
        Output::BorrowCheck,
        timer,
        trace,
    )
}
impl Sources {
    pub fn check(&self, timer: &mut Timer, trace: bool, borrow: bool) -> Result<String, String> {
        pipeline(
            self,
            if borrow {
                Output::BorrowCheck
            } else {
                Output::Check
            },
            timer,
            trace,
        )
    }
    pub fn mir(&self, timer: &mut Timer, trace: bool) -> Result<String, String> {
        pipeline(self, Output::Mir, timer, trace)
    }
    pub fn web_bindings(&self, timer: &mut Timer, typescript: bool) -> Result<String, String> {
        if !self.target.is_some_and(|t| t.web()) {
            return Err("JS bindings require wasm32-freestanding".into());
        }
        pipeline(
            self,
            if typescript { Output::Ts } else { Output::Js },
            timer,
            false,
        )
    }
    pub fn lifetime_ir(&self, timer: &mut Timer, trace: bool) -> Result<String, String> {
        if self.target.is_some() {
            return Err("lifetime checks require a native build".into());
        }
        pipeline(self, Output::Lifetime, timer, trace)
    }
    pub fn rust_bindings(&self, timer: &mut Timer, trace: bool) -> Result<String, String> {
        pipeline(self, Output::Rust, timer, trace)
    }
    pub fn c_interface(&self, timer: &mut Timer) -> Result<CInterface, String> {
        let mut bindings = LibraryBindings {
            c: Some(CInterface::default()),
            rust: None,
        };
        pipeline_with_bindings(self, Output::CHeader, timer, false, Some(&mut bindings))?;
        Ok(bindings.c.unwrap())
    }
    /// Use the same checked signatures for the native object and its Rust
    /// declarations, even if an editor replaces a source file mid-build.
    pub fn library_ir(
        &self,
        timer: &mut Timer,
        archive: bool,
        rust: Option<&mut String>,
    ) -> Result<String, String> {
        let mut bindings = LibraryBindings {
            rust: rust.as_ref().map(|_| String::new()),
            c: None,
        };
        let code = self.library_ir_with_bindings(timer, archive, Some(&mut bindings))?;
        if let Some(out) = rust {
            *out = bindings.rust.unwrap();
        }
        Ok(code)
    }
    pub fn library_ir_with_bindings(
        &self,
        timer: &mut Timer,
        archive: bool,
        bindings: Option<&mut LibraryBindings>,
    ) -> Result<String, String> {
        pipeline_with_bindings(
            self,
            if archive {
                Output::Library
            } else {
                Output::Build
            },
            timer,
            false,
            bindings,
        )
    }
    pub fn supports_frontend_cache(&self) -> bool {
        self.debug
            && !self.all
            && self.target.is_none()
            && self.tests.is_empty()
            && self.files.len() > 1
    }
    pub fn incremental_ir(
        &self,
        timer: &mut Timer,
        store: &dyn FrontendCache,
    ) -> Result<String, String> {
        let cache = self.supports_frontend_cache().then_some(store);
        pipeline_cached(self, Output::Exe, timer, false, None, cache)
    }
    pub fn native_ir(
        &self,
        timer: &mut Timer,
        trace: bool,
        library: bool,
    ) -> Result<String, String> {
        pipeline(
            self,
            if library {
                Output::Library
            } else {
                Output::Exe
            },
            timer,
            trace,
        )
    }
    pub fn llvm_ir(&self, timer: &mut Timer, trace: bool) -> Result<String, String> {
        pipeline(self, Output::Build, timer, trace)
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Output {
    Check,
    BorrowCheck,
    Mir,
    Raw,
    Build,
    Rust,
    CHeader,
    Js,
    Ts,
    Exe,
    Library,
    Lifetime,
}
fn pipeline(
    sources: &Sources,
    output: Output,
    timer: &mut Timer,
    trace: bool,
) -> Result<String, String> {
    pipeline_with_bindings(sources, output, timer, trace, None)
}

fn pipeline_with_bindings(
    sources: &Sources,
    output: Output,
    timer: &mut Timer,
    trace: bool,
    bindings: Option<&mut LibraryBindings>,
) -> Result<String, String> {
    pipeline_cached(sources, output, timer, trace, bindings, None)
}

fn pipeline_cached(
    sources: &Sources,
    output: Output,
    timer: &mut Timer,
    trace: bool,
    bindings: Option<&mut LibraryBindings>,
    cache: Option<&dyn FrontendCache>,
) -> Result<String, String> {
    // Debug builds have large unoptimized parser and checker frames. Give
    // library clients the same stack budget regardless of the caller thread.
    #[cfg(debug_assertions)]
    {
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(16 * 1024 * 1024)
                .spawn_scoped(scope, || {
                    compile_module(sources, output, timer, trace, bindings, cache)
                })
                .map_err(|err| err.to_string())?
                .join()
                .unwrap()
        })
    }
    #[cfg(not(debug_assertions))]
    compile_module(sources, output, timer, trace, bindings, cache)
}

fn diagnostic(path: &str, src: &str, offset: usize, message: &str) -> String {
    let before = &src[..offset];
    let line = before.bytes().filter(|b| *b == b'\n').count() + 1;
    let col = before.rsplit('\n').next().unwrap().chars().count() + 1;
    let code = src.split('\n').nth(line - 1).unwrap_or("");
    let hint = diagnostics::help(message)
        .map(|h| format!("\nhelp: {h}"))
        .unwrap_or_default();
    format!(
        "{path}:{line}:{col}: {message}\n{code}\n{}^{hint}",
        " ".repeat(col - 1)
    )
}

fn compile_module(
    sources: &Sources,
    output: Output,
    timer: &mut Timer,
    trace: bool,
    bindings: Option<&mut LibraryBindings>,
    cache: Option<&dyn FrontendCache>,
) -> Result<String, String> {
    sources.validate_abi()?;
    if let Some(store) = cache
        && let Some(data) = store.load()
        && let Some((types, module)) = incremental::restore(sources, &data, timer)
    {
        let groups = store.grouped().then(|| {
            // restore already validated the index boundary.
            let end = u64::from_le_bytes(*data.first_chunk().unwrap()) as usize;
            (store, blake3::hash(&data[..end]))
        });
        return emit(sources, output, timer, types, module, groups);
    }
    let src = sources.text.as_str();
    let render = |syntax::Error(span, msg): syntax::Error, severity| {
        let (path, src, offset) = sources.location(span.start);
        if let Some(sink) = &sources.diagnostics {
            sink.record(
                path,
                src,
                offset,
                span.end.saturating_sub(span.start),
                &msg,
                severity,
            );
        }
        diagnostic(path, src, offset, &msg)
    };
    let report = |err| render(err, diagnostics::Severity::Error);
    let ast = parse::parse(sources, timer.enabled).map_err(report)?;
    timer.mark("parse");
    let mut types = ast.types;
    for ((name, head), imp) in &types.implementations {
        let local = |s: syntax::Span| {
            sources.packages[s.file as usize] == sources.packages[imp.span.file as usize]
        };
        let owns_trait = types.traits.get(name).is_some_and(|tr| local(tr.span));
        let owns_type = head
            .head()
            .is_some_and(|id| local(types.records[id].name.1));
        if !owns_type && !owns_trait {
            return Err(report(imp.span.error("E0401 orphan implementation")));
        }
    }
    types.trace = trace;
    types.lifetime = output == Output::Lifetime;
    ffi::validate(&types, &ast.functions).map_err(report)?;
    let main = ast.functions.iter().any(|f| f.name.0 == "main");
    if !sources.tests.is_empty() {
        for name in ["atoi", "puts", "exit"] {
            if types.exports.contains(name) {
                return Err(format!(
                    "E1201 {name} is reserved by the native test runner"
                ));
            }
        }
    }
    if matches!(output, Output::Exe | Output::Lifetime) && !main && sources.tests.is_empty() {
        return Err("E0108 executable requires main".into());
    }
    if (matches!(
        output,
        Output::Library | Output::CHeader | Output::Js | Output::Ts
    ) || bindings.as_ref().is_some_and(|b| b.c.is_some()))
        && (main || types.exports.is_empty())
    {
        return Err("E0504 library requires #[export] fn and no main".into());
    }
    let solver = traits::Solver::default();
    let mut pending = cache.and_then(|_| incremental::Pending::new(&types, &ast.functions));
    let mut errors = Vec::new();
    let collect = matches!(output, Output::Check | Output::BorrowCheck);
    let templates = typed::check(
        ast.functions,
        &types,
        &solver,
        &sources.scopes,
        None,
        collect.then_some(&mut errors),
    );
    if let (Some(dest), Some(facts)) = (&sources.inspection, types.facts.take()) {
        let mut facts = facts.into_inner();
        facts.resolve_records(&types);
        let _ = dest.set(facts);
    }
    let templates = templates.map_err(|first| {
        errors.push(first);
        errors.sort_by_key(|e| e.0.start);
        errors
            .into_iter()
            .map(report)
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    for t in templates.iter().filter(|f| {
        f.generic
            && !types.specialized.contains(&f.span.start)
            && !types.externals.contains(&f.sig.name)
    }) {
        *types.env.borrow_mut() = t.env.clone();
        let mir = lower::lower(t.instantiate(), &types);
        flow::analyze(&mir, src).map_err(report)?;
    }
    types.env.borrow_mut().clear();
    timer.mark("resolve + type");
    if let Some(p) = &mut pending {
        use bincode::Options;
        p.checked_signatures(&templates);
        if bincode::options()
            .serialize_into(&mut p.checked, &types)
            .is_err()
        {
            pending = None;
        }
    }
    let hir = mono::collect(
        &templates,
        &mut types,
        sources.all,
        timer.enabled,
        pending.as_mut().map(|p| &mut p.universe),
    )
    .map_err(report)?;
    if timer.enabled {
        eprintln!(
            "constraint queries: {}\ncache hits: {}\ngeneric bodies checked: {}\ninstances: {}",
            solver.queries.get(),
            solver.hits.get(),
            solver.bodies.get(),
            hir.iter().filter(|f| f.generic).count()
        )
    }
    timer.mark("monomorphization + comptime");
    comptime::validate_layouts(&types).map_err(report)?;
    timer.mark("layout validation");
    let mut module: Vec<_> = hir.into_iter().map(|f| lower::lower(f, &types)).collect();
    timer.mark("MIR");
    let plans = module
        .iter()
        .filter(|m| !types.externals.contains(&m.sig.name))
        .map(|m| flow::analyze(m, src))
        .collect::<syntax::Result<Vec<_>>>()
        .map_err(report)?;
    timer.mark("Move analysis");
    mobility::check(&module, &types).map_err(report)?;
    if matches!(output, Output::Check | Output::BorrowCheck) {
        coroutine::layout(&module, &mut types).map_err(report)?;
        let warnings = module
            .iter()
            .filter(|m| !types.externals.contains(&m.sig.name))
            .flat_map(|m| check::analyze(m, &types, output == Output::BorrowCheck))
            .map(|err| render(err, diagnostics::Severity::Warning))
            .collect::<Vec<_>>()
            .join("\n");
        timer.mark("reference check");
        return Ok(warnings);
    }
    for (m, p) in module
        .iter_mut()
        .filter(|m| !types.externals.contains(&m.sig.name))
        .zip(plans)
    {
        flow::elaborate(m, p, types.lifetime)
    }
    timer.mark("Drop elaboration");
    if !types.coroutines.is_empty() {
        coroutine::layout(&module, &mut types).map_err(report)?;
    }
    verify::verify_types(&module, &types)?;
    timer.mark("MIR verify");
    if matches!(output, Output::Js | Output::Ts) {
        return web::bindings(&types, &module, output == Output::Ts);
    }
    if output == Output::Rust {
        return Ok(ffi::bindings(&types, &module, &sources.persisted));
    }
    if let Some(dest) = bindings {
        if let Some(rust) = &mut dest.rust {
            *rust = ffi::bindings(&types, &module, &sources.persisted);
        }
        if let Some(c) = &mut dest.c {
            *c = ffi::interface(&types, &module)?;
        }
    }
    if output == Output::CHeader {
        return Ok(String::new());
    }
    if output == Output::Mir {
        return Ok(format!("{module:#?}\n"));
    }
    let groups = pending.zip(cache).and_then(|(p, store)| {
        let index = p.save(sources, &types, &module, store);
        timer.mark("frontend cache save");
        index.map(|key| (store, key))
    });
    emit(sources, output, timer, types, module, groups)
}

fn emit(
    sources: &Sources,
    output: Output,
    timer: &mut Timer,
    types: syntax::Types,
    mut module: Vec<mir::Mir>,
    groups: Option<(&dyn FrontendCache, blake3::Hash)>,
) -> Result<String, String> {
    let live = if matches!(
        output,
        Output::Build | Output::Exe | Output::Library | Output::Lifetime
    ) {
        let live = optimize::simplify(&mut module, &types, !sources.debug, timer.enabled);
        #[cfg(debug_assertions)]
        verify::verify_types(&module, &types)?;
        timer.mark("MIR simplify");
        Some(live)
    } else {
        None
    };
    let ir = llvm::emit(
        &module,
        &types,
        live.as_ref(),
        (types.lifetime || !sources.tests.is_empty()).then_some(sources),
        groups,
    );
    timer.mark("LLVM IR");
    if timer.enabled {
        eprintln!("IR bytes: {}", ir.len())
    }
    Ok(ir)
}
