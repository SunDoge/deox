//! Generate declarations selected explicitly or by active Deox imports.
mod clang;
mod system;
mod types;

use super::Package;
use clang::{Clang, Probes, Selection, prototype, spelling_of};
use deox_compiler::{Sources, Timer, target::Target};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::{Path, PathBuf},
};
pub use system::Libraries;
use types::{Position, Types};

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Default, PartialEq, usage_rs::Args)]
pub struct Options {
    /// Read a C header with Clang instead of a Rust SDK
    #[usage(long)]
    pub header: bool,
    /// Select by name, inferring functions, records, typedefs and integer constants
    #[usage(long)]
    pub symbol: Vec<String>,
    /// C functions to expose (repeatable, comma-separated, supports prefix*)
    #[usage(long)]
    pub function: Vec<String>,
    /// Struct names or typedefs whose fields should be public (repeatable)
    #[usage(long)]
    pub record: Vec<String>,
    /// Use opaque handles even for records with a visible layout
    #[usage(long)]
    pub opaque: Vec<String>,
    /// Integer macros or enum constants to evaluate with Clang (repeatable)
    #[usage(long)]
    pub constant: Vec<String>,
    /// Resolve include directories, macros and link libraries for a native package
    #[usage(long)]
    pub pkg_config: Vec<String>,
    /// Non-null result contract for an unannotated C function (repeatable)
    #[usage(long)]
    pub nonnull_return: Vec<String>,
    /// Allow a null argument, using function:1 for the first argument (repeatable)
    #[usage(long)]
    pub nullable_arg: Vec<String>,
    /// Add a C include directory (repeatable)
    #[usage(short = 'I', long)]
    pub include_dir: Vec<PathBuf>,
    /// Define a C macro, NAME or NAME=VALUE (repeatable)
    #[usage(short = 'D', long)]
    pub define: Vec<String>,
    /// Clang executable for C header generation
    #[usage(long)]
    pub clang: Option<PathBuf>,
    /// Target name from deox targets
    #[usage(long)]
    pub target: Option<String>,
    /// Target SDK or sysroot for Clang
    #[usage(long)]
    pub sysroot: Option<PathBuf>,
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

fn escaped(s: &str) -> bool {
    !deox_abi::identifier(s)
        || deox_abi::scalar(s)
        || matches!(s, "main" | "core" | "ffi" | "trace" | "assert" | "len")
}

fn dx_name(s: &str) -> String {
    if escaped(s.trim_end_matches('_')) {
        format!("{s}_")
    } else {
        s.into()
    }
}

/// Escape the entire underscore family to distinguish C `type` and `type_`.
pub fn imported_name(s: &str) -> &str {
    s.strip_suffix('_')
        .filter(|base| !base.is_empty() && escaped(base.trim_end_matches('_')))
        .unwrap_or(s)
}

struct Requests {
    symbols: BTreeSet<String>,
    functions: BTreeSet<String>,
    prefixes: BTreeSet<String>,
    records: BTreeSet<String>,
    constants: BTreeSet<String>,
    opaque: BTreeSet<String>,
}

impl Options {
    pub fn package(&self, input: &Path, namespace: Option<&str>) -> Result<Package> {
        let mut options = self.clone();
        let link = options.resolve_libraries()?;
        let mut package = options.translate(input, namespace, None)?;
        if !link.libraries.is_empty() || !link.library_dirs.is_empty() {
            package.manifest["link"] = json!(link);
        }
        Ok(package)
    }

    /// Translate with already resolved include paths. With dependency tracking,
    /// also return the files read by Clang, including transitive system headers.
    pub fn translate(
        &self,
        input: &Path,
        namespace: Option<&str>,
        dependencies: Option<&mut Vec<PathBuf>>,
    ) -> Result<Package> {
        let mut requests = Requests {
            symbols: names(&self.symbol)?,
            functions: BTreeSet::new(),
            prefixes: BTreeSet::new(),
            records: names(&self.record)?,
            constants: names(&self.constant)?,
            opaque: names(&self.opaque)?,
        };
        for entry in self.function.iter().flat_map(|s| s.split(',')) {
            if let Some(prefix) = entry.strip_suffix('*')
                && (prefix.is_empty() || identifier(prefix))
            {
                requests.prefixes.insert(prefix.to_owned());
            } else if identifier(entry) {
                requests.functions.insert(entry.to_owned());
            } else {
                return Err(format!("invalid C function selector {entry:?}"));
            }
        }
        if dependencies.is_none()
            && requests.symbols.is_empty()
            && requests.functions.is_empty()
            && requests.prefixes.is_empty()
            && requests.records.is_empty()
            && requests.constants.is_empty()
            && requests.opaque.is_empty()
        {
            return Err(
                "select at least one --symbol, --function, --record, --opaque or --constant".into(),
            );
        }
        if let Some(name) = requests.records.intersection(&requests.opaque).next() {
            return Err(format!("{name}: cannot select both --record and --opaque"));
        }
        let namespace = namespace
            .or_else(|| input.file_stem()?.to_str().filter(|s| identifier(s)))
            .unwrap_or("capi");
        if !identifier(namespace) {
            return Err(format!("invalid C package name {namespace:?}"));
        }
        let target = self.target()?;
        let clang = Clang {
            options: self,
            header: input,
            target,
        };
        let selected = clang.inspect(&mut requests, dependencies)?;
        let functions = requests.functions;
        let constants = requests.constants;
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
        let enums = clang.enum_types(&selected, &probes)?;
        let mut types = Types::new(&selected, enums)?;
        let mut bindings = Bindings::default();
        for name in selected.aliases.keys() {
            let ty = types.render(probes.alias(name)?, Position::Input { nullable: false })?;
            writeln!(bindings.code, "pub type {} = {ty};", dx_name(name)).unwrap();
            bindings.exports.insert(name.clone(), json!({"alias":ty}));
        }
        bindings.records(&mut types, &selected, &probes)?;
        bindings.functions(&mut types, &selected, &probes, &nonnull, &nullable)?;
        for name in constants {
            let (value, node) = probes.integer(&format!("const_{name}"))?;
            let spelling = spelling_of(node);
            let canonical = node["type"]["desugaredQualType"]
                .as_str()
                .unwrap_or(spelling);
            let ty = if let Some(key) = selected.enumerators.get(&name) {
                types.enum_scalar(key)?
            } else {
                types
                    .scalar(canonical, Some(spelling))
                    .map_err(|e| format!("{name}: {e}"))?
            };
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
        let count = bindings.exports.len() + selected.opaque.len();
        let manifest = json!({
            "generated_by":"deox-bindgen",
            "language":"C",
            "namespace":namespace,
            "target":target.rust,
            "opaque":types.opaque,
            "enums":types.enums,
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
            writeln!(self.checks,"assert(size_of::<{name}>()=={size});\nassert(align_of::<{name}>()=={align});\nlet mut off{i}=0;").unwrap();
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
                writeln!(self.checks,"let a{i}_{j}=align_of::<{ty}>();\noff{i}=(off{i}+a{i}_{j}-1)/a{i}_{j}*a{i}_{j};\nassert(off{i}=={offset});\noff{i}+=size_of::<{ty}>();").unwrap();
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
            let (ret, params) = prototype(proto).map_err(|e| format!("{name}: {e}"))?;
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
                writeln!(source, "import std::{module};").unwrap();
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
        if !types.aliases.is_empty() && !source.contains("import std::ffi;\n") {
            test.push_str("import std::ffi;\n");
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
            writeln!(test, "assert(same_type::<{actual},{canonical}>());").unwrap();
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
