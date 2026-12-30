//! C imports and exports. Only references and slices carry Deox borrow semantics.
mod pointer;
use crate::{mir::Mir, syntax::*};
pub use pointer::Pointer;
use std::fmt::Write;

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

fn ident(name: &str) -> String {
    let name = name.rsplit('$').next().unwrap();
    match name {
        "_" | "self" | "Self" | "crate" | "super" => format!("__dx_{name}"),
        _ => format!("r#{name}"),
    }
}
fn rust(types: &Types, t: Ty) -> String {
    if let Some(ptr) = types.optional_pointer(t) {
        if matches!(ptr, Ty::CFunction(_)) {
            return format!("Option<{}>", rust(types, ptr));
        }
        return rust(types, ptr);
    }
    match t {
        Ty::U8 => "u8".into(),
        Ty::I8 => "i8".into(),
        Ty::I16 => "i16".into(),
        Ty::U16 => "u16".into(),
        Ty::Isize => "isize".into(),
        Ty::U64 => "u64".into(),
        Ty::I64 => "i64".into(),
        Ty::U32 => "u32".into(),
        Ty::F32 => "f32".into(),
        Ty::F64 => "f64".into(),
        Ty::Usize => "usize".into(),
        Ty::I32 => "i32".into(),
        Ty::Bool => "bool".into(),
        Ty::Unit => "()".into(),
        Ty::CFunction(i) => {
            let sig = types.c_signature(i);
            let params = sig
                .params
                .into_iter()
                .map(|t| rust(types, t))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "unsafe extern \"C\" fn({params}) -> {}",
                rust(types, sig.ret)
            )
        }
        Ty::Ptr(i, m) | Ty::Ref(i, m) | Ty::Slice(i, m) => format!(
            "*{} {}",
            if m { "mut" } else { "const" },
            if types.elem(i) == Ty::Unit {
                "core::ffi::c_void".into()
            } else {
                rust(types, types.elem(i))
            }
        ),
        Ty::Array(i, n) => format!("[{}; {}]", rust(types, types.elem(i)), n.get()),
        Ty::Struct(i) => ident(&types.records[i].name.0),
        Ty::Opaque(i) => ident(&types.opaque[i].0),
        _ => unreachable!("checked C signature"),
    }
}
pub fn bindings(types: &Types, module: &[Mir], schemas: &crate::persist::Schemas) -> String {
    let mut out =
        String::from("// Generated by deox. Follow the declared pointer ownership contracts.\n");
    if !schemas.is_empty() {
        out.push_str("#[allow(non_upper_case_globals, dead_code)]\npub mod __deox_persist {\n");
        for (record, fields) in schemas {
            writeln!(
                out,
                "    pub const {}: &[&str] = &{fields:?};",
                ident(record)
            )
            .unwrap();
        }
        out.push_str("}\n");
    }
    for name in &types.opaque {
        writeln!(
            out,
            "#[repr(C)]\npub struct {} {{ _private: [u8; 0] }}",
            ident(&name.0)
        )
        .unwrap();
    }
    for &id in &types.c_records {
        let r = &types.records[id];
        writeln!(out, "#[repr(C)]\npub struct {} {{", ident(&r.name.0)).unwrap();
        for (field, t) in &r.fields {
            writeln!(out, "    pub {}: {},", ident(&field.0), rust(types, *t)).unwrap();
        }
        out.push_str("}\n");
    }
    for m in module {
        if let Some(name) = m.sig.name.strip_prefix("resume.")
            && types.exports.contains(name)
        {
            async_binding(&mut out, types, name, &m.sig);
        }
    }
    let mut imports = String::new();
    let mut declared = std::collections::HashSet::new();
    out.push_str("unsafe extern \"C\" {\n");
    for m in module {
        let f = &m.sig;
        let callbacks = types.callback_imports.get(&f.name);
        let name = callbacks.map_or(&f.name, |cb| &cb.symbol);
        if types.system_imports.contains(name)
            || types.frame(f.ret)
            || !types.exports.contains(name) && !types.imports.contains(name)
            || !declared.insert(name)
        {
            continue;
        }
        let mut params = vec![];
        for (i, t) in f.params.iter().enumerate() {
            if let Some(&target) = callbacks.and_then(|cb| cb.functions.get(&i)) {
                let sig = &module[target].sig;
                let ctx = "*mut core::ffi::c_void";
                let mut args = vec![ctx.into()];
                args.extend(sig.params[1..].iter().map(|&t| rust(types, t)));
                params.push(format!("env{i}: {ctx}"));
                params.push(format!(
                    "callback{i}: Option<unsafe extern \"C\" fn({}) -> {}>",
                    args.join(", "),
                    rust(types, sig.ret)
                ));
                continue;
            }
            params.push(format!("arg{i}: {}", rust(types, *t)));
            if matches!(t, Ty::Slice(..)) {
                params.push(format!("len{i}: usize"))
            }
        }
        if types.imports.contains(name) {
            writeln!(
                imports,
                "#[allow(non_camel_case_types)]\npub type {} = unsafe extern \"C\" fn({}) -> {};",
                ident(name),
                params.join(", "),
                rust(types, f.ret)
            )
            .unwrap();
            continue;
        }
        writeln!(
            out,
            "    #[link_name = {:?}]\n    pub fn {}({}) -> {};",
            f.name,
            ident(&f.name),
            params.join(", "),
            rust(types, f.ret)
        )
        .unwrap();
    }
    out.push_str("}\n");
    out.push_str(&imports);
    out
}

fn async_binding(out: &mut String, types: &Types, name: &str, sig: &crate::typed::Sig) {
    let params = sig
        .params
        .iter()
        .enumerate()
        .map(|(i, t)| format!("arg{i}: {}", rust(types, *t)))
        .collect::<Vec<_>>()
        .join(", ");
    let sep = if params.is_empty() { "" } else { ", " };
    let args = (0..sig.params.len())
        .map(|i| format!(", arg{i}"))
        .collect::<String>();
    let function = ident(name);
    let result = rust(types, sig.ret);
    writeln!(
        out,
        r#"/// # Safety
/// Keep the matching Deox library and its host services alive for the entire task.
pub unsafe fn {function}({params}) -> ::deox_async::Task<{result}> {{
    unsafe extern "C" {{
        #[link_name = "{name}__deox_layout"]
        fn layout(alignment: *mut usize) -> usize;
        #[link_name = "{name}__deox_init"]
        fn init(frame: *mut u8{sep}{params});
        #[link_name = "{name}__deox_poll"]
        fn step(frame: *mut u8, out: *mut u8) -> u8;
        #[link_name = "{name}__deox_drop"]
        fn destroy(frame: *mut u8);
    }}
    unsafe {{ ::deox_async::Task::new(layout, |frame| init(frame{args}), step, destroy) }}
}}"#
    )
    .unwrap();
}
