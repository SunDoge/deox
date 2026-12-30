//! Ask Clang for declarations, then for the type trees of the selected items.
//! No target code is linked, loaded, or executed, including for cross builds.
use super::{Options, Result, Target, identifier};
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    io::Write as _,
    path::Path,
    process::{Command, Stdio},
};

pub struct Clang<'a> {
    pub options: &'a Options,
    pub header: &'a Path,
    pub target: Target,
}

impl Clang<'_> {
    fn ast(&self, probes: Option<&str>) -> Result<Vec<u8>> {
        let opts = self.options;
        let mut cmd = Command::new(opts.clang.as_deref().unwrap_or(Path::new("clang")));
        cmd.args([
            "-x",
            "c",
            "-std=gnu17",
            "-fsyntax-only",
            "-fno-color-diagnostics",
            "-Wno-nullability-completeness",
            "-Xclang",
            "-ast-dump=json",
        ]);
        cmd.arg(format!("--target={}", self.target.llvm));
        if let Some(path) = &opts.sysroot {
            let mut arg = std::ffi::OsString::from("--sysroot=");
            arg.push(path);
            cmd.arg(arg);
        }
        for dir in &opts.include_dir {
            cmd.arg("-I").arg(dir);
        }
        for def in &opts.define {
            cmd.arg("-D").arg(def);
        }
        if probes.is_some() {
            cmd.args(["-Xclang", "-ast-dump-filter=__deox_bind_"]);
        }
        cmd.arg("-include").arg(self.header).arg("-");
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start {:?}: {e}", cmd.get_program()))?;
        let mut stdin = child.stdin.take().unwrap();
        let (out, written) = std::thread::scope(|scope| {
            let writer = scope.spawn(move || stdin.write_all(probes.unwrap_or("").as_bytes()));
            (child.wait_with_output(), writer.join().unwrap())
        });
        let out = out.map_err(|e| format!("reading Clang output: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "Clang failed ({}): {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        written.map_err(|e| format!("sending C probes to Clang: {e}"))?;
        Ok(out.stdout)
    }

    pub fn inspect(
        &self,
        functions: &BTreeSet<String>,
        records: &BTreeSet<String>,
    ) -> Result<Selection> {
        let data = self.ast(None)?;
        let root: TranslationUnit = serde_json::from_slice(&data).map_err(invalid_ast)?;
        let mut declarations = BTreeMap::new();
        let mut definitions = BTreeMap::new();
        let mut tags = BTreeMap::new();
        let mut typedefs = BTreeMap::new();
        // Keep the large body of every unrelated system declaration as a
        // borrowed JSON slice. Only selected declarations need a full tree.
        for raw in root.inner {
            let key: Key = serde_json::from_str(raw.get()).map_err(invalid_ast)?;
            let name = key.name.unwrap_or_default();
            match key.kind {
                "FunctionDecl" if functions.contains(name) => {
                    declarations.insert(name, raw);
                }
                "RecordDecl" if !records.is_empty() && key.complete => {
                    definitions.insert(key.id, raw);
                    if !name.is_empty() {
                        tags.insert(name, raw);
                    }
                }
                "TypedefDecl" if records.contains(name) => {
                    typedefs.insert(name, raw);
                }
                _ => {}
            }
        }
        let parse = |raw: &RawValue| serde_json::from_str::<Value>(raw.get()).map_err(invalid_ast);
        let mut selected = Selection::default();
        for name in functions {
            let raw = declarations
                .get(name.as_str())
                .ok_or_else(|| format!("no C function declaration named {name}"))?;
            let node = parse(raw)?;
            if node["storageClass"] == "static" || node["inline"] == true {
                return Err(format!(
                    "{name}: static or inline functions require a C wrapper"
                ));
            }
            let mut symbol = node["mangledName"].as_str().unwrap_or(name);
            if self.target.macos() {
                symbol = symbol.strip_prefix('_').unwrap_or(symbol);
            }
            if !identifier(symbol) {
                return Err(format!("{name}: unsupported linker symbol {symbol:?}"));
            }
            let has_attr = |n: &Value, attr: &str| children(n).iter().any(|c| kind(c) == attr);
            let params: Vec<_> = children(&node)
                .iter()
                .filter(|x| x["kind"] == "ParmVarDecl")
                .map(|x| Parameter {
                    name: x["name"].as_str().unwrap_or("").to_owned(),
                    spelling: spelling_of(x).to_owned(),
                })
                .collect();
            selected.functions.push(Function {
                name: name.clone(),
                symbol: symbol.to_owned(),
                returns_nonnull: has_attr(&node, "ReturnsNonNullAttr"),
                nonnull_args: has_attr(&node, "NonNullAttr")
                    || children(&node).iter().any(|p| has_attr(p, "NonNullAttr")),
                params,
            });
        }
        for name in records {
            let missing = || format!("{name}: expected a complete C struct or typedef");
            let (spelling, tag, raw) = if let Some(raw) = typedefs.get(name.as_str()) {
                let alias = parse(raw)?;
                let mut node = child(&alias)?;
                while matches!(kind(node), "ElaboratedType" | "TypedefType" | "QualType") {
                    node = child(node)?;
                }
                if kind(node) != "RecordType" {
                    return Err(missing());
                }
                let id = node["decl"]["id"].as_str().ok_or_else(missing)?;
                let tag = node["decl"]["name"].as_str().unwrap_or("");
                let raw = definitions
                    .get(id)
                    .or_else(|| tags.get(tag))
                    .ok_or_else(missing)?;
                (name.clone(), spelling_of(node).to_owned(), *raw)
            } else {
                let raw = tags.get(name.as_str()).ok_or_else(missing)?;
                (format!("struct {name}"), format!("struct {name}"), *raw)
            };
            let node = parse(raw)?;
            if node["tagUsed"] != "struct" {
                return Err(format!("{name}: unions require a C wrapper"));
            }
            let mut fields = vec![];
            for entry in children(&node) {
                match kind(entry) {
                    "FieldDecl" if entry["isBitfield"] == true => {
                        return Err(format!("{name}: C bitfields are unsupported"));
                    }
                    "FieldDecl" => {
                        let field = entry["name"]
                            .as_str()
                            .filter(|n| identifier(n))
                            .ok_or_else(|| format!("{name}: anonymous fields are unsupported"))?;
                        fields.push(field.to_owned());
                    }
                    "PackedAttr" | "AlignedAttr" | "MaxFieldAlignmentAttr" | "MSStructAttr" => {
                        return Err(format!(
                            "{name}: custom packing or alignment is unsupported"
                        ));
                    }
                    _ => {}
                }
            }
            if fields.is_empty() {
                return Err(missing());
            }
            selected.records.push(Record {
                name: name.clone(),
                spelling,
                tag,
                fields,
            });
        }
        Ok(selected)
    }

    pub fn probe(
        &self,
        selected: &Selection,
        constants: &BTreeSet<String>,
        nullable: &BTreeSet<(&str, usize)>,
    ) -> Result<Probes> {
        let mut input = String::new();
        for f in &selected.functions {
            writeln!(input, "typedef __typeof__({0}) __deox_bind_fn_{0};", f.name).unwrap();
            // Clang's JSON contains NonNullAttr but omits its argument indices.
            // Have Clang check just the requested overrides, without executing
            // the code or applying the attribute to unrelated parameters.
            let allows_null = |i: usize| nullable.contains(&(f.name.as_str(), i + 1));
            if f.nonnull_args && (0..f.params.len()).any(allows_null) {
                let mut params = Vec::new();
                let mut args = Vec::new();
                for (i, p) in f.params.iter().enumerate() {
                    let name = format!("__dx_arg_{i}");
                    params.push(format!("__typeof__({}) {name}", p.spelling));
                    args.push(if allows_null(i) { "0".to_owned() } else { name });
                }
                writeln!(
                    input,
                    "#pragma clang diagnostic push\n#pragma clang diagnostic error \"-Wnonnull\""
                )
                .unwrap();
                writeln!(
                    input,
                    "static void __dx_contract_{0}({1}) {{ ({0})({2}); }}",
                    f.name,
                    params.join(", "),
                    args.join(", ")
                )
                .unwrap();
                writeln!(input, "#pragma clang diagnostic pop").unwrap();
            }
        }
        for (i, record) in selected.records.iter().enumerate() {
            let ty = &record.spelling;
            writeln!(input,"enum {{ __deox_bind_size_{i} = sizeof({ty}), __deox_bind_align_{i} = _Alignof({ty}) }};").unwrap();
            for (j, field) in record.fields.iter().enumerate() {
                writeln!(
                    input,
                    "typedef __typeof__((({ty}*)0)->{field}) __deox_bind_field_{i}_{j};"
                )
                .unwrap();
                writeln!(
                    input,
                    "enum {{ __deox_bind_offset_{i}_{j} = __builtin_offsetof({ty}, {field}) }};"
                )
                .unwrap();
            }
        }
        for name in constants {
            writeln!(input, "enum {{ __deox_bind_const_{name} = ({name}) }};").unwrap();
        }
        let data = self.ast(Some(&input))?;
        let mut probes = BTreeMap::new();
        for value in serde_json::Deserializer::from_slice(&data).into_iter::<Value>() {
            let node = value.map_err(invalid_ast)?;
            if let Some(name) = node["name"]
                .as_str()
                .and_then(|n| n.strip_prefix("__deox_bind_"))
            {
                probes.insert(name.to_owned(), node);
            }
        }
        Ok(Probes(probes))
    }
}

#[derive(Deserialize)]
struct TranslationUnit<'a> {
    #[serde(borrow)]
    inner: Vec<&'a RawValue>,
}
#[derive(Deserialize)]
struct Key<'a> {
    id: &'a str,
    kind: &'a str,
    name: Option<&'a str>,
    #[serde(rename = "completeDefinition", default)]
    complete: bool,
}

fn invalid_ast(e: serde_json::Error) -> String {
    format!("invalid Clang AST: {e}")
}

#[derive(Default)]
pub struct Selection {
    pub functions: Vec<Function>,
    pub records: Vec<Record>,
}
pub struct Function {
    pub name: String,
    pub symbol: String,
    pub returns_nonnull: bool,
    pub nonnull_args: bool,
    pub params: Vec<Parameter>,
}
pub struct Parameter {
    pub name: String,
    spelling: String,
}
pub struct Record {
    pub name: String,
    pub spelling: String,
    pub tag: String,
    pub fields: Vec<String>,
}
pub fn kind(t: &Value) -> &str {
    t["kind"].as_str().unwrap_or("")
}
pub fn spelling_of(t: &Value) -> &str {
    t["type"]["qualType"].as_str().unwrap_or("")
}
pub fn children(t: &Value) -> &[Value] {
    t["inner"].as_array().map_or(&[], Vec::as_slice)
}
pub fn child(t: &Value) -> Result<&Value> {
    children(t)
        .first()
        .ok_or_else(|| format!("missing Clang type information for {}", spelling_of(t)))
}

pub fn prototype(node: &Value) -> Result<(&Value, &[Value])> {
    if kind(node) != "FunctionProtoType" || node["cc"] != "cdecl" || node["variadic"] == true {
        return Err(format!(
            "expected a fixed-arity C prototype, got {}",
            spelling_of(node)
        ));
    }
    children(node)
        .split_first()
        .ok_or_else(|| "missing C function signature".into())
}

pub struct Probes(BTreeMap<String, Value>);
impl Probes {
    fn get(&self, key: &str) -> Result<&Value> {
        self.0
            .get(key)
            .ok_or_else(|| format!("Clang did not describe {key}"))
    }
    pub fn ty(&self, key: &str) -> Result<&Value> {
        let typeof_expr = child(self.get(key)?)?;
        if kind(typeof_expr) != "TypeOfExprType" {
            return Err(format!("missing __typeof__ information for {key}"));
        }
        if let Some(expected) = key.strip_prefix("fn_") {
            let mut expr = child(typeof_expr)?;
            while kind(expr) == "ParenExpr" {
                expr = child(expr)?;
            }
            if expr["referencedDecl"]["name"] != expected {
                return Err(format!(
                    "{expected}: a macro redirects this function, select the underlying C declaration"
                ));
            }
        }
        children(typeof_expr)
            .last()
            .ok_or_else(|| format!("missing C type for {key}"))
    }
    pub fn integer(&self, key: &str) -> Result<(i128, &Value)> {
        let mut node = child(self.get(key)?)?;
        while kind(node) == "ImplicitCastExpr" {
            node = child(node)?;
        }
        let n = node["value"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| format!("{key}: expected an integer constant"))?;
        Ok((n, node))
    }
}
