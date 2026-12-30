//! Ask Clang for declarations, then for the type trees of the selected items.
//! No target code is linked, loaded, or executed, including for cross builds.
use super::{Options, Requests, Result, Target, identifier};
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub struct Clang<'a> {
    pub options: &'a Options,
    pub header: &'a Path,
    pub target: Target,
}

impl Clang<'_> {
    fn ast(&self, probes: Option<&str>, deps: Option<&mut Vec<PathBuf>>) -> Result<Vec<u8>> {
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
        // Keep -MD output separate from the (potentially very large) AST.
        // In particular -MF - can interleave writes in the middle of JSON.
        if deps.is_some() {
            cmd.args(["-MD", "-MF", "/dev/stderr", "-MT", "__deox_deps"]);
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
            let diagnostics = String::from_utf8_lossy(&out.stderr);
            let message = diagnostics
                .split_once("__deox_deps:")
                .map_or(diagnostics.as_ref(), |(text, _)| text);
            return Err(format!("Clang failed ({}): {}", out.status, message.trim()));
        }
        written.map_err(|e| format!("sending C probes to Clang: {e}"))?;
        if let Some(files) = deps {
            *files = dependencies(&out.stderr).unwrap_or_default();
        }
        Ok(out.stdout)
    }

    pub fn inspect(
        &self,
        requests: &mut Requests,
        deps: Option<&mut Vec<PathBuf>>,
    ) -> Result<Selection> {
        let data = self.ast(None, deps)?;
        let root: TranslationUnit = serde_json::from_slice(&data).map_err(invalid_ast)?;
        let mut declarations = BTreeMap::new();
        let mut definitions = BTreeMap::new();
        let mut tags = BTreeMap::new();
        let mut typedefs = BTreeMap::new();
        let mut enums = Vec::new();
        let mut enum_aliases = BTreeMap::new();
        let select_types = !requests.records.is_empty()
            || !requests.symbols.is_empty()
            || !requests.opaque.is_empty();
        let select_constants = !requests.constants.is_empty() || !requests.symbols.is_empty();
        let parse = |raw: &RawValue| serde_json::from_str::<Value>(raw.get()).map_err(invalid_ast);
        // Keep the large body of every unrelated system declaration as a
        // borrowed JSON slice. Only selected declarations need a full tree.
        for raw in root.inner {
            let key: Key = serde_json::from_str(raw.get()).map_err(invalid_ast)?;
            let name = key.name.unwrap_or_default();
            match key.kind {
                "FunctionDecl"
                    if requests.functions.contains(name)
                        || requests.symbols.contains(name)
                        || (!name.is_empty()
                            && requests.prefixes.iter().any(|p| name.starts_with(p))) =>
                {
                    declarations.insert(name, raw);
                }
                "RecordDecl" if select_types => {
                    if key.complete {
                        definitions.insert(key.id, raw);
                    }
                    if !name.is_empty() {
                        if key.complete {
                            tags.insert(name, raw);
                        } else {
                            tags.entry(name).or_insert(raw);
                        }
                    }
                }
                "TypedefDecl" => {
                    if requests.records.contains(name)
                        || requests.symbols.contains(name)
                        || requests.opaque.contains(name)
                    {
                        typedefs.insert(name, raw);
                    }
                    if select_constants && raw.get().contains("\"EnumType\"") {
                        let ty = parse(raw)?;
                        if let Some(node) = underlying(&ty)
                            && kind(node) == "EnumType"
                            && let Some(id) = node["decl"]["id"].as_str()
                        {
                            enum_aliases.entry(id.to_owned()).or_insert(name);
                        }
                    }
                }
                "EnumDecl" if select_constants => enums.push((key.id, name, raw)),
                _ => {}
            }
        }
        let mut selected = Selection::default();
        let explicit_records = requests.records.clone();
        for name in &requests.symbols {
            if declarations.contains_key(name.as_str()) {
                requests.functions.insert(name.clone());
            } else if requests.records.contains(name) || requests.opaque.contains(name) {
                continue;
            } else if let Some(raw) = typedefs.get(name.as_str()) {
                let ty = parse(raw)?;
                if underlying(&ty).is_some_and(|v| kind(v) == "RecordType") {
                    requests.records.insert(name.clone());
                } else {
                    selected.aliases.insert(name.clone(), name.clone());
                }
            } else if tags.contains_key(name.as_str()) {
                requests.records.insert(name.clone());
            } else if enums.iter().any(|(_, tag, _)| *tag == name) {
                selected
                    .aliases
                    .insert(name.clone(), format!("enum {name}"));
            } else {
                requests.constants.insert(name.clone());
            }
        }
        // C enumerators usually have type int even when their parent enum
        // is unsigned or packed. Keep the parent for typed Deox constants.
        for (id, tag, raw) in enums {
            let ty = if !tag.is_empty() {
                format!("enum {tag}")
            } else if let Some(alias) = enum_aliases.get(id) {
                alias.to_string()
            } else {
                continue;
            };
            let node: EnumMembers = serde_json::from_str(raw.get()).map_err(invalid_ast)?;
            for member in node.inner {
                if let Some(name) = member.name
                    && requests.constants.contains(name)
                {
                    selected.enumerators.insert(name.to_owned(), ty.clone());
                }
            }
        }
        for &name in declarations.keys() {
            if !requests.functions.contains(name) {
                let node = parse(declarations[name])?;
                if node["storageClass"] != "static"
                    && node["inline"] != true
                    && node["isImplicit"] != true
                {
                    requests.functions.insert(name.to_owned());
                }
            }
        }
        for prefix in &requests.prefixes {
            if !requests.functions.iter().any(|n| n.starts_with(prefix)) {
                return Err(format!("no external C functions matching {prefix}*"));
            }
        }
        for name in &requests.functions {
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
        for name in requests.records.iter().chain(&requests.opaque) {
            let missing = || format!("{name}: expected a complete C struct or typedef");
            let (spelling, tag, raw) = if let Some(raw) = typedefs.get(name.as_str()) {
                let alias = parse(raw)?;
                let node = underlying(&alias).ok_or_else(missing)?;
                if kind(node) != "RecordType" {
                    return Err(missing());
                }
                let id = node["decl"]["id"].as_str().ok_or_else(missing)?;
                let tag = node["decl"]["name"].as_str().unwrap_or("");
                let raw = definitions.get(id).or_else(|| tags.get(tag)).copied();
                (name.clone(), spelling_of(node).to_owned(), raw)
            } else {
                let raw = tags.get(name.as_str()).ok_or_else(missing)?;
                (
                    format!("struct {name}"),
                    format!("struct {name}"),
                    Some(*raw),
                )
            };
            let complete =
                raw.is_some_and(|r| serde_json::from_str::<Key>(r.get()).is_ok_and(|k| k.complete));
            if requests.opaque.contains(name) || (!complete && !explicit_records.contains(name)) {
                if selected
                    .opaque
                    .insert(tag.clone(), super::dx_name(name))
                    .is_some()
                {
                    return Err(format!("multiple names selected for {tag}"));
                }
                continue;
            }
            if !complete {
                return Err(missing());
            }
            let node = parse(raw.ok_or_else(missing)?)?;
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
        for (name, spelling) in &selected.aliases {
            writeln!(input, "typedef {spelling} __deox_bind_alias_{name};").unwrap();
        }
        self.probe_source(&input)
    }
    fn probe_source(&self, input: &str) -> Result<Probes> {
        if input.is_empty() {
            return Ok(Probes(BTreeMap::new()));
        }
        let data = self.ast(Some(input), None)?;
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

    /// C enums are compatible with a target-dependent integer type. Use
    /// Clang's compatibility rules even for packed, unsigned or wide enums.
    pub fn enum_types(
        &self,
        selected: &Selection,
        probes: &Probes,
    ) -> Result<BTreeMap<String, String>> {
        let mut enums = selected
            .enumerators
            .values()
            .cloned()
            .collect::<BTreeSet<_>>();
        for name in probes.0.keys() {
            if name.starts_with("fn_") || name.starts_with("field_") {
                super::types::collect_enums(probes.ty(name)?, &mut enums)?;
            } else if let Some(alias) = name.strip_prefix("alias_") {
                super::types::collect_enums(probes.alias(alias)?, &mut enums)?;
            }
        }
        if enums.is_empty() {
            return Ok(BTreeMap::new());
        }
        let integers = [
            "_Bool",
            "char",
            "signed char",
            "unsigned char",
            "short",
            "unsigned short",
            "int",
            "unsigned int",
            "long",
            "unsigned long",
            "long long",
            "unsigned long long",
        ];
        let cases = integers
            .iter()
            .enumerate()
            .map(|(i, ty)| format!("{ty}: {i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut input = String::new();
        for (i, ty) in enums.iter().enumerate() {
            writeln!(
                input,
                "enum {{ __deox_bind_enum_{i} = _Generic(({ty})0, {cases}) }};"
            )
            .unwrap();
        }
        let result = self.probe_source(&input)?;
        enums
            .into_iter()
            .enumerate()
            .map(|(i, name)| {
                let n = result.integer(&format!("enum_{i}"))?.0;
                let repr = integers
                    .get(n as usize)
                    .ok_or("invalid C enum representation")?;
                Ok((name, super::types::builtin(repr)?.to_owned()))
            })
            .collect()
    }
}

fn underlying(alias: &Value) -> Option<&Value> {
    let mut node = children(alias).first()?;
    while matches!(
        kind(node),
        "ElaboratedType" | "TypedefType" | "QualType" | "ParenType"
    ) {
        node = children(node).last()?;
    }
    Some(node)
}

// Unescape a single Make dependency rule, including names with spaces.
// A missing or unparseable rule disables the cache for this translation.
fn dependencies(stderr: &[u8]) -> Option<Vec<PathBuf>> {
    let text = std::str::from_utf8(stderr).ok()?;
    let rule = text.rsplit_once("__deox_deps:")?.1.replace("\\\n", " ");
    let mut chars = rule.lines().next()?.chars().peekable();
    let mut result = vec![];
    let mut path = String::new();
    while let Some(c) = chars.next() {
        match c {
            '\\' => path.push(chars.next()?),
            '$' if chars.next_if_eq(&'$').is_some() => path.push('$'),
            ' ' | '\t' => {
                if !path.is_empty() {
                    result.push(PathBuf::from(std::mem::take(&mut path)));
                }
            }
            _ => path.push(c),
        }
    }
    if !path.is_empty() {
        result.push(PathBuf::from(path));
    }
    Some(result)
}

#[derive(Deserialize)]
struct EnumMembers<'a> {
    #[serde(borrow, default)]
    inner: Vec<Member<'a>>,
}
#[derive(Deserialize)]
struct Member<'a> {
    name: Option<&'a str>,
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
    pub opaque: BTreeMap<String, String>,
    pub aliases: BTreeMap<String, String>,
    pub enumerators: BTreeMap<String, String>,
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
    pub fn alias(&self, name: &str) -> Result<&Value> {
        child(self.get(&format!("alias_{name}"))?)
    }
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
