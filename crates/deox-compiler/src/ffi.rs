//! C imports and exports. Only references and slices carry Deox borrow semantics.
mod c;
pub use c::{CInterface, interface};
mod pointer;
mod rust;
use crate::syntax::*;
pub use pointer::Pointer;
pub use rust::bindings;

fn scalar(t: Ty) -> bool {
    t.numeric() || t == Ty::Bool
}
impl Types {
    pub fn intern_c_function(&self, sig: Callable, span: Span) -> usize {
        let mut table = self.c_functions.borrow_mut();
        if let Some(i) = table.iter().position(|(s, _)| *s == sig) {
            return i;
        }
        let i = table.len();
        table.push((sig, span));
        i
    }
    pub fn c_signature(&self, index: usize) -> Callable {
        self.c_functions.borrow()[index].0.clone()
    }
    pub fn valid_c_signature(&self, sig: &Callable) -> bool {
        let pass = |t: Ty| {
            scalar(t)
                || (t.nonnull_pointer() || self.optional_pointer(t).is_some()) && layout(self, t)
        };
        !self.target.is_some_and(|t| t.wasm())
            && sig.params.iter().copied().all(pass)
            && (sig.ret == Ty::Unit || pass(sig.ret))
    }
}
fn layout(types: &Types, t: Ty) -> bool {
    if let Some(ptr) = types.optional_pointer(t) {
        return layout(types, ptr);
    }
    match t {
        Ty::Ptr(i, _) => {
            matches!(types.elem(i), Ty::Unit | Ty::Opaque(_)) || layout(types, types.elem(i))
        }
        Ty::CFunction(_) => !types.target.is_some_and(|t| t.wasm()),
        Ty::Struct(i) => types.c_records.contains(&i),
        Ty::Array(i, Length::Fixed(n)) => n > 0 && layout(types, types.elem(i)),
        _ => scalar(t),
    }
}
pub fn validate(types: &Types, functions: &[Function]) -> Result<()> {
    for (sig, span) in types.c_functions.borrow().iter() {
        if !types.valid_c_signature(sig) {
            return Err(span.error("E0504 C function pointers require a native target and concrete scalar or pointer types"));
        }
    }
    for &i in &types.c_records {
        let r = &types.records[i];
        if r.arity != 0
            || r.hook.is_some()
            || r.fields.is_empty()
            || types.fixed.contains(&i)
            || r.fields.iter().any(|(_, t)| !layout(types, *t))
        {
            return Err(r
                .name
                .1
                .error("E0504 repr(C) requires a nonempty plain struct with C-compatible fields"));
        }
    }
    let mut imports = std::collections::HashMap::new();
    for f in functions {
        let name = &f.name.0;
        if !types.exports.contains(name) && !types.imports.contains(name) {
            continue;
        }
        if types.exports.contains(name) && types.frame(f.ret) {
            if types.target.is_some_and(|t| t.wasm()) || f.params.iter().any(|(_, t)| !scalar(*t)) {
                return Err(f
                    .name
                    .1
                    .error("E0504 async exports require a native target and scalar parameters"));
            }
            for op in ["layout", "init", "poll", "drop"] {
                let symbol = format!("{name}__deox_{op}");
                if let Some(g) = functions.iter().find(|g| types.symbol(&g.name.0) == symbol) {
                    return Err(g
                        .name
                        .1
                        .error(format!("E0504 reserved async export symbol {symbol}")));
                }
            }
            continue;
        }
        if types.target.is_some_and(|t| t.web())
            && matches!(
                types.symbol(name),
                "memory"
                    | "deox_alloc"
                    | "deox_free"
                    | "malloc"
                    | "free"
                    | "calloc"
                    | "realloc"
                    | "memcpy"
                    | "memmove"
                    | "memset"
                    | "__heap_base"
            )
        {
            return Err(f.name.1.error("E0504 reserved WebAssembly runtime symbol"));
        }
        let allowed = |t| match t {
            Ty::Ref(i, _) => layout(types, types.elem(i)),
            Ty::Ptr(..) | Ty::CFunction(_) | Ty::App(..) => layout(types, t),
            _ => scalar(t),
        };
        let unsupported =
            "E0504 unsupported C signature, pass plain #[repr(C)] records by reference";
        if !(allowed(f.ret) || f.ret == Ty::Unit) {
            return Err(f.name.1.error(unsupported));
        }
        for &(ref param, ty) in &f.params {
            match ty {
                Ty::Param(i) => {
                    let spec = types.callable_params.get(&f.generics[i].name.1.start);
                    if !types.imports.contains(name)
                        || !spec.is_some_and(|cb| types.valid_c_signature(cb))
                    {
                        return Err(param.1.error(
                            "E0504 callbacks require a native import and impl Fn or FnMut with scalar or pointer arguments and scalar, pointer or unit result",
                        ));
                    }
                }
                Ty::Slice(i, _) if layout(types, types.elem(i)) => (),
                _ if allowed(ty) => (),
                _ => return Err(param.1.error(unsupported)),
            }
        }
        if types.imports.contains(name) {
            let symbol = types.symbol(name);
            let previous = imports.insert(symbol, f);
            let runtime = runtime_signature(types, symbol);
            if previous.is_some_and(|prev| signature(types, prev) != signature(types, f))
                || runtime.is_some_and(|expected| expected != signature(types, f))
            {
                return Err(f
                    .name
                    .1
                    .error(format!("E0504 conflicting C signatures for {symbol}")));
            }
        }
    }
    if !imports.is_empty() {
        for f in functions {
            let name = &f.name.0;
            if !types.imports.contains(name) && imports.contains_key(name.as_str()) {
                return Err(f
                    .name
                    .1
                    .error(format!("E0504 C symbol {name} already imported")));
            }
        }
    }
    Ok(())
}

// Compare flattened signatures only when a symbol is actually shared.
// A native pointer + count and a Deox slice have the same calling convention.
fn signature(types: &Types, f: &Function) -> String {
    let wire = |t| types.optional_pointer(t).unwrap_or(t);
    let params = f
        .params
        .iter()
        .map(|&(_, t)| {
            if matches!(t, Ty::Param(_)) {
                "ptr, ptr".into()
            } else {
                wire(t).c_param(types)
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("{}({params})", wire(f.ret).c_return(types))
}

fn runtime_signature(types: &Types, name: &str) -> Option<String> {
    let w = types.layout().word;
    if !types.storage.is_empty() {
        match name {
            "malloc" => return Some(format!("ptr({w})")),
            "calloc" => return Some(format!("ptr({w}, {w})")),
            "realloc" => return Some(format!("ptr(ptr, {w})")),
            "free" => return Some("void(ptr)".into()),
            _ => {}
        }
    }
    if !types.tests.is_empty() {
        match name {
            "puts" | "atoi" => return Some("i32(ptr)".into()),
            "exit" => return Some("void(i32)".into()),
            _ => {}
        }
    }
    None
}
