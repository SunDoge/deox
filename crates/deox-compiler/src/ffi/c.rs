//! C and C++ declarations for the same checked ABI used by LLVM.
use crate::{
    mir::Mir,
    syntax::{Ty, Types},
};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
};

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct CInterface {
    pub header: String,
    pub symbols: Vec<String>,
}

fn reserved(s: &str) -> bool {
    const KEYWORDS: &str = "alignas alignof and and_eq asm auto bitand bitor bool break case catch char char8_t char16_t char32_t class compl concept const consteval constexpr constinit const_cast continue co_await co_return co_yield decltype default delete do double dynamic_cast else enum explicit export extern false float for friend goto if inline int long mutable namespace new noexcept not not_eq nullptr operator or or_eq private protected public register reinterpret_cast requires restrict return short signed sizeof static static_assert static_cast struct switch template this thread_local throw true try typedef typeid typename union unsigned using virtual void volatile wchar_t while xor xor_eq size_t ptrdiff_t int8_t int16_t int32_t int64_t intptr_t uint8_t uint16_t uint32_t uint64_t uintptr_t NULL";
    KEYWORDS.split_ascii_whitespace().any(|k| k == s)
}

fn parameter(s: &str) -> bool {
    ["arg", "len"].iter().any(|prefix| {
        s.strip_prefix(prefix)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

fn unique(used: &mut HashSet<String>, name: &str) -> String {
    let short = name.rsplit('$').next().unwrap();
    let base = if reserved(short) || parameter(short) {
        format!("dx_{short}")
    } else {
        short.to_string()
    };
    let mut candidate = base.clone();
    let mut i = 1;
    while !used.insert(candidate.clone()) {
        i += 1;
        candidate = format!("{base}_{i}");
    }
    candidate
}

struct Header<'a> {
    types: &'a Types,
    used: HashSet<String>,
    names: HashMap<Ty, String>,
    records: Vec<usize>,
    forward: String,
}

impl Header<'_> {
    // Build declarators from the identifier outwards. Qualifiers belong to
    // the pointed-to type, which may itself be a pointer, array or callback.
    fn decl(&mut self, ty: Ty, name: String, constant: bool) -> String {
        let types = self.types;
        let ty = types.optional_pointer(ty).unwrap_or(ty);
        let qualifier = if constant { "const " } else { "" };
        let base = match ty {
            Ty::I8 => "int8_t",
            Ty::U8 => "uint8_t",
            Ty::I16 => "int16_t",
            Ty::U16 => "uint16_t",
            Ty::I32 => "int32_t",
            Ty::U32 => "uint32_t",
            Ty::I64 => "int64_t",
            Ty::U64 => "uint64_t",
            Ty::Usize => "size_t",
            Ty::Isize => "intptr_t",
            Ty::F32 => "float",
            Ty::F64 => "double",
            Ty::Bool => "bool",
            Ty::Unit => "void",
            Ty::Struct(_) | Ty::Opaque(_) => {
                if !self.names.contains_key(&ty) {
                    let original = match ty {
                        Ty::Struct(i) => {
                            self.records.push(i);
                            &types.records[i].name.0
                        }
                        Ty::Opaque(i) => &types.opaque[i].0,
                        _ => unreachable!(),
                    };
                    let id = unique(&mut self.used, original);
                    writeln!(self.forward, "typedef struct {id} {id};").unwrap();
                    self.names.insert(ty, id);
                }
                &self.names[&ty]
            }
            Ty::Ptr(i, m) | Ty::Ref(i, m) | Ty::Slice(i, m) => {
                let elem = types.elem(i);
                let mut ptr = format!("*{qualifier}{name}");
                if matches!(elem, Ty::Array(..)) {
                    ptr = format!("({ptr})");
                }
                return self.decl(elem, ptr, !m);
            }
            Ty::Array(i, n) => {
                return self.decl(types.elem(i), format!("{name}[{}]", n.get()), constant);
            }
            Ty::CFunction(i) => {
                let sig = types.c_signature(i);
                let args = self.params(&sig.params);
                return self.decl(sig.ret, format!("(*{qualifier}{name})({args})"), false);
            }
            _ => unreachable!("checked C ABI type"),
        };
        format!("{qualifier}{base} {name}")
    }

    fn params(&mut self, types: &[Ty]) -> String {
        if types.is_empty() {
            return "void".into();
        }
        let mut args = Vec::new();
        for (i, &ty) in types.iter().enumerate() {
            args.push(self.decl(ty, format!("arg{i}"), false));
            if matches!(ty, Ty::Slice(..)) {
                args.push(format!("size_t len{i}"));
            }
        }
        args.join(", ")
    }

    // Forward declarations suffice for pointer cycles. Embedded records
    // (including array elements) need a complete definition first.
    fn record(&mut self, i: usize, seen: &mut HashSet<usize>, out: &mut String) {
        if !seen.insert(i) {
            return;
        }
        let mut fields = String::new();
        let mut used = HashSet::new();
        for (field, ty) in &self.types.records[i].fields {
            let ty = *ty;
            let decl = self.decl(ty, unique(&mut used, &field.0), false);
            writeln!(fields, "    {decl};").unwrap();
            let mut elem = ty;
            while let Ty::Array(j, _) = elem {
                elem = self.types.elem(j);
            }
            if let Ty::Struct(j) = elem {
                self.record(j, seen, out);
            }
        }
        writeln!(out, "struct {} {{\n{fields}}};", self.names[&Ty::Struct(i)]).unwrap();
    }
}

pub fn interface(types: &Types, module: &[Mir]) -> Result<CInterface, String> {
    let mut h = Header {
        types,
        used: types.exports.clone(),
        names: HashMap::new(),
        records: vec![],
        forward: String::new(),
    };
    let mut functions = String::new();
    let mut symbols = Vec::new();
    for m in module {
        let f = &m.sig;
        if let Some(name) = f.name.strip_prefix("resume.")
            && types.exports.contains(name)
        {
            let args = if f.params.is_empty() {
                String::new()
            } else {
                format!(", {}", h.params(&f.params))
            };
            for op in ["layout", "init", "poll", "drop"] {
                symbols.push(format!("{name}__deox_{op}"));
            }
            writeln!(functions, "size_t {name}__deox_layout(size_t *alignment);\nvoid {name}__deox_init(void *frame{args});\nuint8_t {name}__deox_poll(void *frame, void *out);\nvoid {name}__deox_drop(void *frame);").unwrap();
        } else if types.exports.contains(&f.name) && !types.frame(f.ret) {
            let name = &f.name;
            if reserved(name) || !name.bytes().all(|b| b == b'_' || b.is_ascii_alphanumeric()) {
                return Err(format!(
                    "E0504 export '{name}' is not a portable C/C++ identifier"
                ));
            }
            let args = h.params(&f.params);
            writeln!(
                functions,
                "{};",
                h.decl(f.ret, format!("{name}({args})"), false)
            )
            .unwrap();
            symbols.push(name.clone());
        }
    }
    if symbols.is_empty() {
        return Err("E0504 no C exports".into());
    }
    let mut records = String::new();
    let mut seen = HashSet::new();
    let mut i = 0;
    while i < h.records.len() {
        h.record(h.records[i], &mut seen, &mut records);
        i += 1;
    }
    let body = format!("{}{}\n{}", h.forward, records, functions);
    let guard = format!("DEOX_{}_H", &blake3::hash(body.as_bytes()).to_hex()[..24]);
    let header = format!(
        "/* Generated by Deox. */\n#ifndef {guard}\n#define {guard}\n#include <stddef.h>\n#include <stdint.h>\n#ifndef __cplusplus\n#include <stdbool.h>\n#else\nextern \"C\" {{\n#endif\n\n{body}\n#ifdef __cplusplus\n}}\n#endif\n#endif /* {guard} */\n"
    );
    Ok(CInterface { header, symbols })
}
