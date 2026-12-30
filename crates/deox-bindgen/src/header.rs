//! Generate only explicitly selected declarations. Clang is needed at
//! generation time, never while compiling a client of the generated package.
mod clang;
mod types;

use super::Package;
use clang::{Clang, Probes, Selection, children, kind, spelling_of};
use deox_compiler::{
    Sources, Timer,
    target::{HOST, Target},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::{Path, PathBuf},
};
use types::{Position, Types};

type Result<T> = std::result::Result<T, String>;

#[derive(Default, PartialEq, usage_rs::Args)]
pub struct Options {
    /// Read a C header with Clang instead of a Rust SDK
    #[usage(long)]
    pub header: bool,
    /// C functions to expose (repeatable, comma-separated)
    #[usage(long)]
    function: Vec<String>,
    /// Struct names or typedefs whose fields should be public (repeatable)
    #[usage(long)]
    record: Vec<String>,
    /// Integer macros or enum constants to evaluate with Clang (repeatable)
    #[usage(long)]
    constant: Vec<String>,
    /// Non-null result contract for an unannotated C function (repeatable)
    #[usage(long)]
    nonnull_return: Vec<String>,
    /// Allow a null argument, using function:1 for the first argument (repeatable)
    #[usage(long)]
    nullable_arg: Vec<String>,
    /// Add a C include directory (repeatable)
    #[usage(short = 'I', long)]
    include_dir: Vec<PathBuf>,
    /// Define a C macro, NAME or NAME=VALUE (repeatable)
    #[usage(short = 'D', long)]
    define: Vec<String>,
    /// Clang executable for C header generation
    #[usage(long)]
    clang: Option<PathBuf>,
    /// Target name from deox targets
    #[usage(long)]
    target: Option<String>,
    /// Target SDK or sysroot for Clang
    #[usage(long)]
    sysroot: Option<PathBuf>,
}

fn identifier(s: &str) -> bool {
    s.as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn names(list: &[String]) -> Result<BTreeSet<String>> {
    list.iter()
        .flat_map(|s| s.split(','))
        .map(|s| {
            if identifier(s) {
                Ok(s.to_owned())
            } else {
                Err(format!("invalid C identifier {s:?}"))
            }
        })
        .collect()
}

fn dx_name(s: &str) -> String {
    if !deox_abi::identifier(s)
        || deox_abi::scalar(s)
        || matches!(s, "main" | "core" | "ffi" | "trace" | "assert" | "len")
    {
        format!("{s}_")
    } else {
        s.into()
    }
}

impl Options {
    pub fn package(&self, input: &Path, namespace: Option<&str>) -> Result<Package> {
        let functions = names(&self.function)?;
        let records = names(&self.record)?;
        let constants = names(&self.constant)?;
        let count = functions.len() + records.len() + constants.len();
        if count == 0 {
            return Err("select at least one --function, --record or --constant".into());
        }
        let namespace = namespace
            .or_else(|| input.file_stem()?.to_str().filter(|s| identifier(s)))
            .unwrap_or("capi");
        if !identifier(namespace) {
            return Err(format!("invalid C package name {namespace:?}"));
        }
        let target = self
            .target
            .as_deref()
            .filter(|t| *t != "native")
            .map(Target::parse)
            .transpose()?
            .unwrap_or(HOST);
        let clang = Clang {
            options: self,
            header: input,
            target,
        };
        let selected = clang.inspect(&functions, &records)?;
        let nonnull = names(&self.nonnull_return)?;
        if let Some(name) = nonnull.difference(&functions).next() {
            return Err(format!("--nonnull-return requires --function {name}"));
        }
        let mut nullable = BTreeSet::new();
        for spec in &self.nullable_arg {
            let invalid = || {
                format!(
                    "--nullable-arg expects a selected function and 1-based argument number, got {spec:?}"
                )
            };
            let (name, idx) = spec.split_once(':').ok_or_else(invalid)?;
            let n = idx.parse::<usize>().map_err(|_| invalid())?;
            if !selected
                .functions
                .iter()
                .any(|f| f.name == name && (1..=f.params.len()).contains(&n))
            {
                return Err(invalid());
            }
            nullable.insert((name, n));
        }
        let probes = clang.probe(&selected, &constants, &nullable)?;
        let mut types = Types::new(&selected)?;
        let mut bindings = Bindings::default();
        bindings.records(&mut types, &selected, &probes)?;
        bindings.functions(&mut types, &selected, &probes, &nonnull, &nullable)?;
        for name in constants {
            let (value, node) = probes.integer(&format!("const_{name}"))?;
            let spelling = spelling_of(node);
            let canonical = node["type"]["desugaredQualType"]
                .as_str()
                .unwrap_or(spelling);
            let ty = types
                .scalar(canonical, Some(spelling))
                .map_err(|e| format!("{name}: {e}"))?;
            let public = dx_name(&name);
            writeln!(
                bindings.code,
                "pub comptime fn {public}() -> {ty} {{ {value} }}"
            )
            .unwrap();
            bindings
                .exports
                .insert(name, json!({"type":ty,"value":value.to_string()}));
        }
        let source = bindings.source(&types);
        bindings.validate(&source, &types, target)?;
        let manifest = json!({
            "generated_by":"deox-bindgen",
            "language":"C",
            "namespace":namespace,
            "target":target.rust,
            "opaque":types.opaque,
            "exports":bindings.exports,
        });
        Ok(Package {
            namespace: namespace.into(),
            target: target.rust.into(),
            count,
            manifest,
            source,
        })
    }
}

#[derive(Default)]
struct Bindings {
    code: String,
    imports: String,
    checks: String,
    exports: BTreeMap<String, Value>,
}
impl Bindings {
    fn records(&mut self, types: &mut Types, selected: &Selection, probes: &Probes) -> Result<()> {
        for (i, record) in selected.records.iter().enumerate() {
            let name = dx_name(&record.name);
            let size = probes.integer(&format!("size_{i}"))?.0;
            let align = probes.integer(&format!("align_{i}"))?.0;
            writeln!(self.code, "#[repr(C)]\npub struct {name} {{").unwrap();
            writeln!(self.checks,"assert(size_of::<{name}>()=={size})\nassert(align_of::<{name}>()=={align})\nlet mut off{i}=0").unwrap();
            let mut fields = vec![];
            for (j, field) in record.fields.iter().enumerate() {
                let cty = probes.ty(&format!("field_{i}_{j}"))?;
                let ty = types
                    .render(cty, Position::Field)
                    .map_err(|e| format!("{name}.{field}: {e}"))?;
                let offset = probes.integer(&format!("offset_{i}_{j}"))?.0;
                let dx_field = dx_name(field);
                writeln!(self.code, "    pub {dx_field}: {ty},").unwrap();
                // Evaluate the layout with the Deox target, including the
                // alignment of arrays, nested records, and optional pointers.
                writeln!(self.checks,"let a{i}_{j}=align_of::<{ty}>()\noff{i}=(off{i}+a{i}_{j}-1)/a{i}_{j}*a{i}_{j}\nassert(off{i}=={offset})\noff{i}+=size_of::<{ty}>()").unwrap();
                fields.push(json!({"name":field,"type":ty,"offset":offset}));
            }
            writeln!(self.code, "}}\nimpl Copy for {name} {{}}\n").unwrap();
            self.exports.insert(
                record.name.clone(),
                json!({"size":size,"align":align,"fields":fields}),
            );
        }
        Ok(())
    }
    fn functions(
        &mut self,
        types: &mut Types,
        selected: &Selection,
        probes: &Probes,
        nonnull: &BTreeSet<String>,
        nullable: &BTreeSet<(&str, usize)>,
    ) -> Result<()> {
        for f in &selected.functions {
            let name = &f.name;
            let proto = probes.ty(&format!("fn_{name}"))?;
            if kind(proto) != "FunctionProtoType"
                || proto["cc"] != "cdecl"
                || proto["variadic"] == true
            {
                return Err(format!(
                    "{name}: expected a fixed-arity C prototype, got {}",
                    spelling_of(proto)
                ));
            }
            let Some((ret, params)) = children(proto).split_first() else {
                return Err(format!("missing signature for {name}"));
            };
            if params.len() != f.params.len() {
                return Err(format!("inconsistent C parameter count for {name}"));
            }
            let ret = types
                .render(
                    ret,
                    Position::Output {
                        nonnull: f.returns_nonnull || nonnull.contains(name),
                    },
                )
                .map_err(|e| format!("{name} result: {e}"))?;
            let mut args = vec![];
            let mut seen = BTreeSet::new();
            for (idx, cty) in params.iter().enumerate() {
                let n = idx + 1;
                let ty = types
                    .render(
                        cty,
                        Position::Input {
                            nullable: nullable.contains(&(name.as_str(), n)),
                        },
                    )
                    .map_err(|e| format!("{name} argument {n}: {e}"))?;
                let candidate = f.params[idx].name.trim_start_matches('_');
                let mut arg = if identifier(candidate) {
                    dx_name(candidate)
                } else {
                    format!("arg{n}")
                };
                while !seen.insert(arg.clone()) {
                    arg.push('_');
                }
                args.push(format!("{arg}: {ty}"));
            }
            let public = dx_name(name);
            if public != f.symbol {
                writeln!(self.imports, "    #[link_name({:?})]", f.symbol).unwrap();
            }
            let result = if ret == "()" {
                String::new()
            } else {
                format!(" -> {ret}")
            };
            writeln!(
                self.imports,
                "    pub fn {public}({}){result};",
                args.join(", ")
            )
            .unwrap();
            self.exports.insert(
                name.clone(),
                json!({"symbol":f.symbol,"params":args,"result":ret}),
            );
        }
        Ok(())
    }
    fn source(&self, types: &Types) -> String {
        let mut source = String::from("// Generated by deox-bindgen\n");
        for module in ["core", "ffi"] {
            let prefix = format!("{module}::");
            if self.code.contains(&prefix) || self.imports.contains(&prefix) {
                writeln!(source, "import std::{module}").unwrap();
            }
        }
        if !self.imports.is_empty() || !types.opaque.is_empty() {
            source.push_str("\nextern \"C\" {\n");
            for name in types.opaque.values() {
                writeln!(source, "    pub type {name};").unwrap();
            }
            source.push_str(&self.imports);
            source.push_str("}\n");
        }
        if !self.code.is_empty() {
            source.push('\n');
            source.push_str(&self.code);
        }
        source
    }
    fn validate(&self, source: &str, types: &Types, target: Target) -> Result<()> {
        let mut test = String::new();
        if !types.aliases.is_empty() && !source.contains("import std::ffi\n") {
            test.push_str("import std::ffi\n");
        }
        test.push_str(source);
        test.push_str("\nfn main()->i32 { comptime {\n");
        for &(actual, alias) in &types.aliases {
            let canonical = match (alias, target.layout().pointer_bytes) {
                ("usize", 4) => "u32",
                ("usize", _) => "u64",
                ("isize", 4) => "i32",
                ("isize", _) => "i64",
                _ => alias,
            };
            writeln!(test, "assert(same_type::<{actual},{canonical}>())").unwrap();
        }
        test.push_str(&self.checks);
        test.push_str("\n}\n0 }\n");
        Sources::load("generated.dx", &test)?
            .with_target(target)
            .check(&mut Timer::new(false), false, false)
            .map_err(|e| format!("generated declaration or C layout check failed:\n{e}"))?;
        Ok(())
    }
}
