mod closure;
mod expressions;
mod foreign;
mod type_fn;
use crate::{
    lex::{Token, lex},
    syntax::*,
};
use expressions::*;

fn string_bytes(text: &str) -> Vec<u8> {
    let mut bytes = vec![];
    let c_string = text.starts_with('c');
    let mut input = text[1 + usize::from(c_string)..text.len() - 1].bytes();
    while let Some(c) = input.next() {
        bytes.push(if c == b'\\' {
            match input.next().unwrap() {
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                b'0' => 0,
                other => other,
            }
        } else {
            c
        });
    }
    bytes
}

type Ast = Expr<Name, Name, Height>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExprMode {
    Value,
    BeforeBlock,
    Statement,
}

pub fn parse(sources: &crate::Sources, timings: bool) -> Result<Program> {
    let src = sources.text.as_str();
    let target = sources.target;
    let scopes = &sources.scopes;
    let debug = sources.debug;
    let all = sources.all;
    // Lexer offsets are monotone, including the final EOF token.
    let mut file = 0;
    let mut tokens = lex(src)?;
    for t in &mut tokens {
        while sources
            .files
            .get(file + 1)
            .is_some_and(|(start, _)| *start <= t.span.start)
        {
            file += 1;
        }
        t.span.file = file as u32;
    }
    crate::config::select(&mut tokens, debug, |file| {
        scopes.get(file as usize).is_some_and(|s| s.testing)
    })?;
    let visibility = crate::imports::resolve(&mut tokens, scopes)?;
    let mut formatted = vec![];
    let mut record_names = std::collections::HashMap::new();
    let mut record_params = vec![];
    let mut aliases = std::collections::HashMap::new();
    let mut opaque = Vec::<Name>::new();
    let mut depth = 0usize;
    let mut associated_scope = false;
    for (idx, w) in tokens.windows(2).enumerate() {
        if depth == 0 && matches!(w[0].text, "trait" | "impl") {
            associated_scope = true;
        } else if depth == 1 && w[0].text == "}" {
            associated_scope = false;
        }
        if depth == 1 && associated_scope && w[0].text == "type" {
            continue;
        }
        match w[0].text {
            "if" if w[1].text == "comptime" => {
                return Err(w[1].span.error(
                    "E0601 use 'comptime if' for a compile-time branch or bind the comptime value before 'if'",
                ));
            }
            "{" => depth += 1,
            "}" => depth = depth.saturating_sub(1),
            _ => {}
        }
        if w[0].text == "#"
            && w[1].text == "["
            && tokens.get(idx + 2).is_some_and(|t| t.text == "format")
            && tokens.get(idx + 3).is_some_and(|t| t.text == "]")
        {
            if depth != 0 {
                return Err(w[0]
                    .span
                    .error("E1303 #[format] requires a top-level function"));
            }
            formatted.push(idx);
        }
        if matches!(w[0].text, "struct" | "enum") || w[0].text == "type" {
            if w[0].text == "type" && idx > 0 && matches!(tokens[idx - 1].text, ":" | "->") {
                continue;
            }
            let name = w[1].text;
            if record_names.contains_key(name)
                || aliases.contains_key(name)
                || opaque.iter().any(|n| n.0 == name)
            {
                return Err(w[1].span.error("E0107 duplicate type"));
            }

            if w[0].text == "type" {
                if tokens.get(idx + 2).is_some_and(|t| t.text == ";") {
                    opaque.push(Name(name.into(), w[1].span));
                } else {
                    aliases.insert(name, idx + 3);
                }
                continue;
            }
            record_names.insert(name.to_owned(), record_params.len());
            let mut kinds = vec![];
            if tokens.get(idx + 2).is_some_and(|t| t.text == "<") {
                let mut start = true;
                for (j, t) in tokens.iter().enumerate().skip(idx + 3) {
                    if t.text == ">" {
                        break;
                    }
                    if start {
                        kinds.push(
                            if t.text == "comptime"
                                && tokens.get(j + 3).is_none_or(|t| t.text != "type")
                            {
                                Some(scalar(tokens.get(j + 3).copied().unwrap_or(*t))?)
                            } else {
                                None
                            },
                        );
                    }
                    start = t.text == ",";
                }
            }
            record_params.push(kinds)
        }
    }
    let mut p = Parser {
        deferred: Default::default(),
        formats: Default::default(),
        factory: None,
        tokens,
        pos: 0,
        type_fns: Default::default(),
        ct: Default::default(),
        aliases,
        expanding: vec![],
        generics: vec![],
        associated: Default::default(),
        types: Types {
            facts: sources.inspection.as_ref().map(|_| Default::default()),
            visibility,
            opaque,
            target,
            record_names,
            record_params,
            ..Types::default()
        },
    };
    // Parse forwarders in dependency order before ordinary functions.
    // Use the ordinary parser for signatures and bodies. Only the expanded
    // stream operations survive into type checking.
    let mut ranges = std::collections::HashMap::new();
    for start in formatted {
        p.pos = start + 4;
        p.generics.clear();
        let f = p.function(None, false, false)?;
        p.formats.define(&p.types, f)?;
        ranges.insert(start, p.pos);
    }
    p.pos = 0;
    if !all {
        p.deferred = crate::demand::deferred(&p.tokens, &p.formats);
    }
    if timings {
        eprintln!("deferred bodies: {}", p.deferred.len());
    }
    let mut functions = vec![];
    let mut async_bodies = vec![];

    while !p.at("") {
        if p.at("#")
            && let Some(&end) = ranges.get(&p.pos)
        {
            p.pos = end;
            continue;
        }
        p.generics.clear();
        p.associated.clear();
        if p.type_function()? {
            continue;
        }
        if p.at("#")
            && p.tokens
                .get(p.pos + 2)
                .is_some_and(|t| t.text == "immovable")
            && p.tokens.get(p.pos + 4).is_some_and(|t| t.text == "struct")
        {
            p.need("#")?;
            p.need("[")?;
            p.need("immovable")?;
            p.need("]")?;
            p.types.fixed.insert(p.types.records.len());
        }
        let storage = p.at("#")
            && p.tokens.get(p.pos + 2).is_some_and(|t| t.text == "storage")
            && p.tokens.get(p.pos + 4).is_some_and(|t| t.text == "struct");
        if storage {
            p.need("#")?;
            p.need("[")?;
            p.need("storage")?;
            p.need("]")?;
        }
        if p.at("#") && p.tokens.get(p.pos + 2).is_some_and(|t| t.text == "repr") {
            for token in ["#", "[", "repr", "(", "C", ")", "]"] {
                p.need(token)?;
            }
            if storage || !p.at("struct") {
                return Err(p.cur().span.error("E0504 expected C struct"));
            }
            p.types.c_records.insert(p.types.records.len());
        }
        if p.at("#")
            && p.tokens
                .get(p.pos + 2)
                .is_some_and(|t| matches!(t.text, "export" | "test"))
        {
            let attr = p.tokens[p.pos + 2].text;
            for token in ["#", "[", attr, "]"] {
                p.need(token)?;
            }
            if attr == "export" && p.eat("async") {
                async_bodies.push(functions.len());
            }
            if !p.at("fn") {
                return Err(p.cur().span.error("E0504 expected #[export] fn"));
            }
            let f = p.function(None, false, false)?;
            if !f.generics.is_empty() || f.ret == Ty::Never || f.name.0 == "main" {
                return Err(f
                    .name
                    .1
                    .error("E0504 expected non-generic library function"));
            }
            if attr == "test" {
                p.types.tests.insert(f.name.0.clone());
            } else {
                p.types.exports.insert(f.name.0.clone());
            }
            functions.push(f);
        } else if p.at("extern") || p.has_link_name() {
            let standard = scopes
                .get(p.cur().span.file as usize)
                .is_some_and(|s| s.standard);
            p.foreign(&mut functions, standard)?;
        } else if p.eat("enum") {
            let name = p.name()?;
            p.parameters(false, false)?;
            p.need("{")?;
            let mut fields = vec![(Name("$tag".into(), name.1), Ty::I32)];
            while !p.eat("}") {
                let v = p.name()?;
                if fields.iter().any(|f| f.0.0 == v.0) {
                    return Err(v.1.error("E0501 duplicate variant"));
                }
                let t = if p.eat("(") {
                    let ty = p.ty()?;
                    p.need(")")?;
                    ty
                } else {
                    Ty::Unit
                };
                fields.push((v, t));
                if !p.eat(",") {
                    p.need("}")?;
                    break;
                }
            }
            if fields.len() == 1 {
                return Err(name.1.error("E0501 empty enum"));
            }
            p.types.records.push(Record {
                name,
                arity: p.generics.len(),
                fields,
                copy: false,
                hook: None,
                enumeration: true,
            })
        } else if p.eat("type") {
            let name = p.name()?;
            p.need("=")?;
            let ty = p.ty()?;
            if ty.numeric() {
                p.types.numeric_aliases.insert(name.0, ty);
            }
            p.terminator()?;
        } else if p.eat("trait") {
            let name = p.name()?;
            p.need("{")?;
            // The receiver is already parameter zero in trait prototypes.
            p.generics.push(Generic {
                name: Name("Self".into(), name.1),
                bounds: vec![name.clone()],
                value: None,
            });
            // Trait signatures substitute [Self, A, B, ...] in declaration order.
            let mut associated = Vec::new();
            while p.eat("type") {
                let item = p.name()?;
                if p.associated
                    .insert(item.0.clone(), Ty::Param(associated.len() + 1))
                    .is_some()
                {
                    return Err(item.1.error("E0401 duplicate associated type"));
                }
                associated.push(item.0);
                p.terminator()?;
            }
            let mut methods = std::collections::BTreeMap::new();
            while !p.eat("}") {
                p.need("fn")?;
                let method = p.name()?;
                let (params, ret) = p.signature(Some(Ty::Param(0)), false, false, None)?;
                let signature = params.iter().map(|a| a.1).collect();
                let default = if p.at("{") {
                    if !associated.is_empty() {
                        return Err(method
                            .1
                            .error("E0401 associated types require explicit methods"));
                    }
                    // One generic template, instantiated only for receivers
                    // which don't override this method.
                    let id = functions.len();
                    let body = p.function_body(method.1)?;
                    functions.push(Function {
                        name: Name(format!("default.{}.{}", name.0, method.0), method.1),
                        params,
                        ret,
                        body,
                        generics: p.generics.clone(),
                        constant: false,
                        site: None,
                        trailing: false,
                        attrs: vec![],
                    });
                    Some(id)
                } else {
                    p.terminator()?;
                    None
                };
                let proto = Prototype {
                    default,
                    params: signature,
                    ret,
                };
                if methods.insert(method.0, proto).is_some() {
                    return Err(method.1.error("E0401 duplicate method"));
                }
            }
            if matches!(
                name.0.as_str(),
                "Copy" | "Drop" | "Move" | "Owned" | "Number" | "Float"
            ) || p
                .types
                .traits
                .insert(
                    name.0,
                    Trait {
                        associated,
                        methods,
                        span: name.1,
                    },
                )
                .is_some()
            {
                return Err(name.1.error("E0401 duplicate trait"));
            }
        } else if p.eat("struct") {
            let name = p.name()?;
            p.parameters(true, false)?;
            for (i, g) in p.generics.iter().enumerate() {
                for b in &g.bounds {
                    if b.0 != "Move" {
                        return Err(b.1.error("E0401 only Move bounds supported on records"));
                    }
                    p.types
                        .move_bounds
                        .entry(p.types.records.len())
                        .or_default()
                        .push(i);
                }
            }
            p.need("{")?;
            let mut fields: Vec<(Name, Ty)> = vec![];
            while !p.eat("}") {
                let attrs = p.field_attributes()?;
                let n = p.name()?;
                if !attrs.is_empty() {
                    p.types.field_attrs.insert(n.1.start, attrs);
                }
                if fields.iter().any(|f| f.0.0 == n.0) {
                    return Err(n.1.error("E0107 duplicate field"));
                }
                p.need(":")?;
                fields.push((n, p.ty()?));
                if !p.eat(",") {
                    p.need("}")?;
                    break;
                }
            }
            if storage {
                if !fields.is_empty() {
                    return Err(name.1.error("E1001 storage has opaque fields"));
                }
                fields = p.types.storage_fields(&name, p.generics.len())?;
            }
            p.types.records.push(Record {
                enumeration: false,
                name,
                arity: p.generics.len(),
                fields,
                copy: false,
                hook: None,
            })
        } else if p.eat("impl") {
            p.parameters(true, false)?;
            let tr = if p.tokens.get(p.pos + 1).is_some_and(|t| t.text == "for") {
                let t = p.name()?;
                p.need("for")?;
                Some(t.0)
            } else {
                None
            };
            let span = p.cur().span;
            let owner = p.ty()?;
            let id = owner.constructor();
            if owner.head().is_none()
                && (!(owner.numeric() || owner == Ty::Bool)
                    || tr.is_none()
                    || matches!(tr.as_deref(), Some("Copy" | "Drop")))
            {
                return Err(span.error("E0401 invalid implementation target"));
            }
            let mut permutation = vec![];
            for a in p.types.args(owner) {
                let Ty::Param(i) = a else {
                    return Err(span.error("E0401 specialized implementation"));
                };
                if permutation.contains(&i) {
                    return Err(span.error("E0401 repeated parameter"));
                }
                permutation.push(i)
            }
            if permutation.len() != p.generics.len() {
                return Err(span.error("E0401 unused implementation parameter"));
            }
            p.where_clause()?;
            let mut imp = Implementation {
                associated: Default::default(),
                span,
                generics: p.generics.clone(),
                permutation,
                methods: Default::default(),
            };
            p.need("{")?;
            if tr.is_some() && !matches!(tr.as_deref(), Some("Copy" | "Drop")) {
                while p.eat("type") {
                    let item = p.name()?;
                    p.need("=")?;
                    let ty = p.ty()?;
                    if p.associated.insert(item.0, ty).is_some() {
                        return Err(item.1.error("E0401 duplicate associated type"));
                    }
                    p.terminator()?;
                }
                imp.associated = p.associated.clone();
            }
            match tr.as_deref() {
                Some("Copy") => (),
                Some("Drop") => {
                    let mut f = p.function(Some(owner), true, false)?;
                    if f.name.0 != "drop" || f.params.len() != 1 || f.ret != Ty::Unit {
                        return Err(span.error("E0203 expected fn drop(self)"));
                    }
                    f.name.0 = format!("drop.{}", owner.head().unwrap());
                    imp.methods.insert("drop".into(), functions.len());
                    functions.push(f)
                }
                name => {
                    while !p.at("}") {
                        if name.is_none() && p.eat("async") {
                            async_bodies.push(functions.len());
                        }
                        let mut f = p.function(Some(owner), false, name.is_none())?;
                        p.generics.truncate(imp.generics.len());
                        if f.trailing && name.is_some() {
                            return Err(f.name.1.error("E0801 trailing callback on trait method"));
                        }
                        if imp
                            .methods
                            .insert(f.name.0.clone(), functions.len())
                            .is_some()
                        {
                            return Err(f.name.1.error("E0401 duplicate method"));
                        }
                        f.name.0 = if let Some(n) = name {
                            format!("impl.{n}.{}.{}", functions.len(), f.name.0)
                        } else {
                            let kind = if f.params.first().is_some_and(|(n, _)| n.0 == "self") {
                                "method"
                            } else {
                                if !imp.permutation.iter().copied().eq(0..imp.generics.len()) {
                                    return Err(f.name.1.error("E0401 associated function requires parameters in declaration order"));
                                }
                                "static"
                            };
                            format!("{kind}.{}.{}", owner.head().unwrap(), f.name.0)
                        };
                        functions.push(f)
                    }
                }
            }
            if let Some(n) = tr
                && p.types.implementations.insert((n, id), imp).is_some()
            {
                return Err(span.error("E0401 conflicting implementation"));
            }
            p.need("}")?;
        } else {
            if p.eat("async") {
                async_bodies.push(functions.len())
            }
            functions.push(p.function(None, false, false)?)
        }
    }
    if let Some(f) = functions.iter().find(|f| p.formats.contains(&f.name.0)) {
        return Err(f.name.1.error("E0107 duplicate function"));
    }
    let mut types = p.types;
    types.parser_extensions = !p.type_fns.is_empty() || !p.aliases.is_empty();
    types.formats = p.formats;
    types.closure_base = types.records.len();
    for c in &types.closures {
        let arity = c.generics + c.captures.len();
        let fields = c
            .captures
            .iter()
            .enumerate()
            .map(|(i, (n, _))| (Name(format!("$capture{i}"), n.1), Ty::Param(c.generics + i)))
            .collect();
        types.record_params.push(vec![None; arity]);
        types.records.push(Record {
            enumeration: false,
            arity,
            fields,
            copy: false,
            hook: None,
            name: Name(format!("$closure.{}", types.records.len()), c.span),
        });
    }
    for ((name, head), imp) in &types.implementations {
        if let Ty::Struct(id) = *head
            && matches!(name.as_str(), "Copy" | "Drop")
        {
            if types.storage.contains_key(&id) {
                return Err(imp
                    .span
                    .error("E1001 storage owns its destructor and cannot be Copy"));
            }
            let r = &mut types.records[id];
            if r.copy || r.hook.is_some() {
                return Err(imp.span.error("E0203 conflicting implementation"));
            }
            r.copy = name == "Copy";
            r.hook = imp.methods.get("drop").copied()
        }
    }
    async_bodies.retain(|&i| !types.deferred.contains(&functions[i].name.1.start));
    crate::coroutine::expand(&mut types, &mut functions, async_bodies)?;
    crate::site::expand_components(&types, &mut functions)?;
    Ok(Program { functions, types })
}
fn scalar(t: Token) -> Result<Ty> {
    if t.text == "bool" {
        Ok(Ty::Bool)
    } else {
        Ty::number_type(t.text)
            .ok_or_else(|| t.span.error("E0604 expected scalar comptime parameter"))
    }
}
struct Parser<'a> {
    deferred: std::collections::HashMap<usize, usize>,
    formats: crate::format::Forwards,
    factory: Option<usize>,
    type_fns: std::collections::HashMap<String, type_fn::TypeFn>,
    ct: crate::comptime::State,
    generics: Generics,
    associated: std::collections::BTreeMap<String, Ty>,

    aliases: std::collections::HashMap<&'a str, usize>,
    expanding: Vec<&'a str>,
    types: Types,
    tokens: Vec<Token<'a>>,
    pos: usize,
}
impl<'a> Parser<'a> {
    fn cur(&self) -> Token<'a> {
        self.tokens[self.pos]
    }

    fn at(&self, s: &str) -> bool {
        self.cur().text == s
    }

    fn eat(&mut self, s: &str) -> bool {
        if self.at(s) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn need(&mut self, s: &str) -> Result<()> {
        if self.eat(s) {
            Ok(())
        } else {
            Err(self.cur().span.error(format!("E0002 expected '{s}'")))
        }
    }

    fn terminator(&mut self) -> Result<()> {
        if self.eat(";") {
            return Ok(());
        }
        // Point to the insertion site even if the next token is on a
        // different line or belongs to another module.
        Err(self.tokens[self.pos - 1]
            .span
            .after()
            .error("E0002 expected ';'"))
    }

    fn field_attributes(&mut self) -> Result<Vec<FieldAttribute>> {
        let mut attrs: Vec<FieldAttribute> = vec![];
        while self.eat("#") {
            self.need("[")?;
            let namespace = self.name()?;
            // Attribute names are labels, even if a module defines a symbol of the same name.
            let ns = namespace.0.rsplit('$').next().unwrap();
            let list = self.eat("(");
            loop {
                let (key, span) = if list {
                    let n = self.name()?;
                    (Some(n.0.rsplit('$').next().unwrap().to_owned()), n.1)
                } else {
                    (None, namespace.1)
                };
                if attrs.iter().any(|a| a.namespace == ns && a.key == key) {
                    return Err(span.error("E0606 duplicate field attribute key"));
                }
                let value = if list && self.eat("=") {
                    let token = self.cur();
                    if !token.text.starts_with('"') {
                        return Err(token.span.error("E0606 expected string attribute value"));
                    }
                    self.pos += 1;
                    Some(string_bytes(token.text))
                } else {
                    None
                };
                attrs.push(FieldAttribute {
                    namespace: ns.to_owned(),
                    key,
                    value,
                    span,
                });
                if !list || !self.eat(",") || self.at(")") {
                    break;
                }
            }
            if list {
                self.need(")")?;
            }
            self.need("]")?;
        }
        Ok(attrs)
    }

    fn name(&mut self) -> Result<Name> {
        let t = self.cur();
        match t.text.rsplit('$').next() {
            Some("comptime") => return Err(t.span.error("E0002 'comptime' is a reserved keyword")),
            Some("await") => {
                return Err(t
                    .span
                    .error("E0701 'await' is a postfix operator, use task.await"));
            }
            _ => {}
        }
        if !t
            .text
            .starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            || matches!(
                t.text,
                "match"
                    | "enum"
                    | "import"
                    | "as"
                    | "pub"
                    | "trait"
                    | "extern"
                    | "type"
                    | "while"
                    | "break"
                    | "continue"
                    | "struct"
                    | "impl"
                    | "for"
                    | "fn"
                    | "let"
                    | "mut"
                    | "return"
                    | "if"
                    | "else"
                    | "true"
                    | "false"
                    | "null"
                    | "i32"
                    | "bool"
            )
        {
            return Err(t.span.error("E0002 expected identifier"));
        }
        self.pos += 1;
        Ok(Name(t.text.into(), t.span))
    }

    fn parameters(&mut self, bounds: bool, function: bool) -> Result<()> {
        if self.eat("<") {
            loop {
                let ct = self.eat("comptime");
                let n = self.name()?;
                if self.generics.iter().any(|a| a.name.0 == n.0) {
                    return Err(n.1.error("E0401 duplicate type parameter"));
                }
                let mut constraints = vec![];
                let mut value = None;
                if ct {
                    self.need(":")?;
                    if self.at("type") {
                        return Err(n.1.error(
                            "E0604 declare a type parameter as T, without 'comptime' or ': type'",
                        ));
                    }
                    value = Some(scalar(self.cur())?);
                    self.pos += 1;
                } else if bounds && self.eat(":") {
                    if function && (self.at("Fn") || self.at("FnMut")) {
                        let spec = self.callable()?;
                        self.types.callable_params.insert(n.1.start, spec);
                    } else {
                        constraints = self.bounds()?;
                    }
                }
                self.generics.push(Generic {
                    name: n,
                    bounds: constraints,
                    value,
                });
                if self.eat(">") {
                    break;
                }
                self.need(",")?;
            }
        }
        Ok(())
    }
    fn bounds(&mut self) -> Result<Vec<Name>> {
        let mut bounds = vec![];
        loop {
            let bound = self.name()?;
            if self.eat("<") {
                let mut items = std::collections::BTreeMap::new();
                loop {
                    let item = self.name()?;
                    self.need("=")?;
                    let ty = self.ty()?;
                    if items.insert(item.0, ty).is_some() {
                        return Err(item.1.error("E0401 duplicate associated type constraint"));
                    }
                    if self.eat(">") {
                        break;
                    }
                    self.need(",")?;
                }
                self.types.equalities.insert(bound.1.start, items);
            }
            bounds.push(bound);
            if !self.eat("+") {
                break;
            }
        }
        Ok(bounds)
    }
    fn argument(&mut self, d: usize) -> Result<GenericArg> {
        let t = self.cur();
        if self.eat("#field_type") {
            self.need("(")?;
            let n = self.name()?;
            self.need(")")?;
            return Ok(GenericArg::FieldType(n));
        }
        if self.eat("#element_type") {
            self.need("(")?;
            let t = self.ty()?;
            self.need(")")?;
            return Ok(GenericArg::Element(t));
        }
        let arg = if self.eat("true") || self.eat("false") {
            Ty::Const(Value::Bool(t.text == "true"))
        } else if self.at("-") || t.text.starts_with(|c: char| c.is_ascii_digit()) {
            let neg = self.eat("-");
            let tok = self.cur();
            if !tok.text.starts_with(|c: char| c.is_ascii_digit()) {
                return Err(tok.span.error("E0003 expected numeric literal"));
            }
            self.pos += 1;
            match decimal(tok)? {
                Some(Kind::Lit(v)) => Ty::Const(if neg { v.negate().unwrap() } else { v }),
                Some(Kind::Builtin(Builtin::Decimal(d, f), _)) => {
                    return Ok(GenericArg::Decimal(
                        d | (neg as u64) << 63,
                        f | (neg as u32) << 31,
                    ));
                }
                Some(_) => unreachable!(),
                None => {
                    let (n, suffix) = number(tok)?;
                    return Ok(GenericArg::Integer(n, neg, suffix));
                }
            }
        } else if let Some(i) = self
            .generics
            .iter()
            .position(|g| g.name.0 == t.text && g.value.is_some())
        {
            self.pos += 1;
            Ty::Param(i)
        } else {
            self.nested_ty(d + 1)?
        };
        Ok(GenericArg::Known(arg))
    }
    fn angle_list<T>(
        &mut self,
        mut argument: impl FnMut(&mut Self, usize) -> Result<T>,
    ) -> Result<Vec<T>> {
        self.need("<")?;
        let mut args = vec![];
        loop {
            args.push(argument(self, args.len())?);
            if self.eat(">") {
                return Ok(args);
            }
            self.need(",")?
        }
    }
    fn ty(&mut self) -> Result<Ty> {
        self.nested_ty(0)
    }
    fn nested_ty(&mut self, d: usize) -> Result<Ty> {
        if d > 64 {
            return Err(self.cur().span.error("E0002 type too deep"));
        }
        if self.at("extern") {
            let span = self.cur().span;
            self.pos += 1;
            self.need("\"C\"")?;
            self.need("fn")?;
            let params = self.list(|p| p.nested_ty(d + 1))?;
            let ret = if self.eat("->") {
                self.nested_ty(d + 1)?
            } else {
                Ty::Unit
            };
            return Ok(Ty::CFunction(self.types.intern_c_function(
                Callable {
                    mutable: false,
                    params,
                    ret,
                },
                span,
            )));
        }
        if self.eat("*") {
            let mutable = self.eat("mut");
            if !mutable {
                self.need("const")?;
            }
            let elem = if let Some(id) = self
                .types
                .opaque
                .iter()
                .position(|n| n.0 == self.cur().text)
            {
                self.pos += 1;
                Ty::Opaque(id)
            } else {
                self.nested_ty(d + 1)?
            };
            return Ok(Ty::Ptr(self.types.intern(elem), mutable));
        }
        if self.eat("&") {
            let m = self.eat("mut");
            if self.at("[") {
                let pos = self.pos;
                self.pos += 1;
                let t = self.nested_ty(d + 1)?;
                if self.eat("]") {
                    return Ok(Ty::Slice(self.types.intern(t), m));
                }
                self.pos = pos
            }
            let t = self.nested_ty(d + 1)?;
            return Ok(Ty::Ref(self.types.intern(t), m));
        }
        if self.eat("[") {
            let t = self.nested_ty(d + 1)?;
            self.need(";")?;
            let tok = self.cur();
            let n = if let Some(i) = self
                .generics
                .iter()
                .position(|g| g.name.0 == tok.text && g.value == Some(Ty::Usize))
            {
                Length::Param(i)
            } else {
                let (len, suffix) = number(tok)?;
                if !matches!(suffix, None | Some(Ty::Usize)) || len > u32::MAX as u64 {
                    return Err(tok
                        .span
                        .error("E0002 expected array length or comptime usize"));
                }
                Length::Fixed(len)
            };
            self.pos += 1;
            self.need("]")?;
            return Ok(Ty::Array(self.types.intern(t), n));
        }
        let tok = self.cur();
        if tok.text == "Self"
            && self
                .tokens
                .get(self.pos + 1)
                .is_some_and(|t| t.text == "::")
        {
            self.pos += 2;
            let item = self.name()?;
            return self
                .associated
                .get(&item.0)
                .copied()
                .ok_or_else(|| item.1.error("E0401 unknown associated type"));
        }
        if let Some(i) = self
            .generics
            .iter()
            .position(|a| a.name.0 == tok.text && a.value.is_none())
        {
            self.pos += 1;
            if self.eat("::") {
                let item = self.name()?;
                let mut found = self.generics[i]
                    .bounds
                    .iter()
                    .filter_map(|b| self.types.equalities.get(&b.1.start)?.get(&item.0).copied());
                let ty = found.next().ok_or_else(|| {
                    item.1
                        .error("E0401 specify an associated type equality on the bound")
                })?;
                if found.next().is_some() {
                    return Err(item.1.error("E0403 ambiguous associated type"));
                }
                return Ok(ty);
            }
            return Ok(Ty::Param(i));
        }
        if self.type_fns.contains_key(tok.text) {
            return self.type_call(d);
        }
        if let Some(&idx) = self.aliases.get(tok.text) {
            if self.expanding.contains(&tok.text) || idx >= self.tokens.len() {
                return Err(tok.span.error("E0401 recursive type alias"));
            }
            let resume = self.pos + 1;
            self.expanding.push(tok.text);
            self.pos = idx;
            let env = std::mem::take(&mut self.generics);
            let t = self.nested_ty(d + 1)?;
            self.generics = env;
            self.expanding.pop();
            self.pos = resume;
            return Ok(t);
        }
        if let Some(ty) = Ty::number_type(tok.text) {
            self.pos += 1;
            return Ok(ty);
        }
        if self.types.opaque.iter().any(|n| n.0 == tok.text) {
            return Err(tok
                .span
                .error("E0504 opaque C types require *const or *mut"));
        }
        if self.eat("(") {
            self.need(")")?;
            Ok(Ty::Unit)
        } else if !self.cur().text.is_empty()
            && let Some(i) = self.types.record(self.cur().text)
        {
            if let Some(facts) = &self.types.facts
                && tok.span.file == 0
            {
                facts.borrow_mut().records.push((tok.span, i));
            }
            self.pos += 1;
            let args = if self.at("<") {
                self.angle_list(|p, index| {
                    let hint = p.types.record_params[i].get(index).copied().flatten();
                    let span = p.cur().span;
                    p.argument(d)?.immediate(hint, p.types.layout(), span)
                })?
            } else {
                vec![]
            };
            let kinds = &self.types.record_params[i];
            if args.len() != kinds.len() {
                return Err(tok.span.error("E0401 incorrect number of type arguments"));
            }
            for (arg, kind) in args.iter().zip(kinds) {
                arg.check_kind(*kind, &self.generics, tok.span)?;
            }
            Ok(self.types.app(i, args))
        } else if self.eat("bool") {
            Ok(Ty::Bool)
        } else {
            Err(self.cur().span.error("E0002 expected type"))
        }
    }

    fn list<T>(&mut self, mut f: impl FnMut(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        self.need("(")?;
        let mut v = vec![];
        while !self.eat(")") {
            v.push(f(self)?);
            if !self.eat(",") {
                self.need(")")?;
                break;
            }
        }
        Ok(v)
    }

    fn signature(
        &mut self,
        owner: Option<Ty>,
        hook: bool,
        inherent: bool,
        free_function: Option<Span>,
    ) -> Result<(Vec<(Name, Ty)>, Ty)> {
        let mut first = true;
        let params = self.list(|p| {
            if p.at("comptime") {
                return Err(p.cur().span.error(
                    "E0604 use the generic list for types and comptime values, e.g. <T, comptime N: usize>",
                ));
            }
            let borrow = owner.is_some() && first && !hook && p.eat("&");
            let mutable = borrow && p.eat("mut");
            let n = p.name()?;
            if let Some(id) = owner.filter(|_| first) {
                first = false;
                if n.0 != "self" {
                    return Err(n.1.error("E0203 expected self"));
                }
                let t = id;
                return Ok((
                    n,
                    if borrow {
                        Ty::Ref(p.types.intern(t), mutable)
                    } else {
                        t
                    },
                ));
            }
            p.need(":")?;
            if (inherent || free_function.is_some()) && p.eat("impl") {
                // Each argument-position impl Trait introduces a fresh,
                // inferred type parameter. Closures also carry a signature.
                let bounds = if p.at("Fn") || p.at("FnMut") {
                    let spec = p.callable()?;
                    p.types.callable_params.insert(n.1.start, spec);
                    vec![]
                } else {
                    p.bounds()?
                };
                let ty = Ty::Param(p.generics.len());
                p.generics.push(Generic {
                    name: Name(format!("$impl{}", n.1.start), n.1),
                    bounds,
                    value: None,
                });
                return Ok((n, ty));
            }
            if p.at("fn") {
                return Err(n
                    .1
                    .error("E0801 use impl Fn or impl FnMut for a closure parameter"));
            }
            Ok((n, p.ty()?))
        })?;
        if owner.is_some() && params.is_empty() {
            return Err(self.cur().span.error("E0203 expected self"));
        }
        let ret = if self.eat("->") {
            if let Some(span) = free_function
                && self.eat("impl")
            {
                if self.at("Fn") || self.at("FnMut") {
                    let spec = self.callable()?;
                    self.types.callable_returns.insert(span.start, spec);
                } else {
                    let bounds = self.bounds()?;
                    self.types.trait_returns.insert(span.start, bounds);
                }
                Ty::Never
            } else {
                self.ty()?
            }
        } else {
            Ty::Unit
        };
        Ok((params, ret))
    }
    fn function_body(&mut self, span: Span) -> Result<Block<Name, Name, Height>> {
        let first_literal = self.types.literals.len();
        let body = if let Some(&end) = self.deferred.get(&self.pos) {
            self.types.deferred.insert(span.start);
            self.pos = end + 1;
            Block {
                stmts: vec![],
                tail: None,
                end: self.tokens[end].span,
            }
        } else {
            self.block(0)?
        };
        if first_literal != self.types.literals.len() {
            self.types
                .body_literals
                .insert(body.end.start, first_literal..self.types.literals.len());
        }
        Ok(body)
    }

    // Lower where clauses to ordinary bounds, before building any signatures
    // for the solver. No new kind of predicate or inference step is needed.
    fn where_clause(&mut self) -> Result<()> {
        if !self.eat("where") {
            return Ok(());
        }
        loop {
            let name = self.name()?;
            self.need(":")?;
            let bounds = self.bounds()?;
            let param = self
                .generics
                .iter_mut()
                .find(|g| g.name.0 == name.0 && g.value.is_none() && !g.inferred())
                .ok_or_else(|| {
                    name.1
                        .error("E0401 expected a named type parameter in where clause")
                })?;
            for bound in bounds {
                if param.bounds.iter().any(|b| b.0 == bound.0) {
                    return Err(bound.1.error("E0401 duplicate where bound"));
                }
                param.bounds.push(bound);
            }
            if !self.eat(",") || self.at("{") {
                return Ok(());
            }
        }
    }

    fn function(&mut self, owner: Option<Ty>, hook: bool, inherent: bool) -> Result<Function> {
        let mut attrs = vec![];
        let mut saved = vec![];
        let mut specialize = false;
        let mut trailing = false;
        let mut site = None;
        while self.eat("#") {
            self.need("[")?;
            if self.eat("specialize") {
                if specialize {
                    return Err(self.cur().span.error("E0604 duplicate #[specialize]"));
                }
                self.need("]")?;
                specialize = true;
                continue;
            }
            if matches!(self.cur().text, "caller_site" | "component")
                && matches!(self.tokens[self.pos + 1].text, "]" | "(")
            {
                if site.is_some() {
                    return Err(self.cur().span.error("E0605 duplicate call site attribute"));
                }
                let component = self.at("component");
                self.pos += 1;
                let mapper = if self.eat("(") {
                    let name = self.name()?;
                    self.need(")")?;
                    Some(name)
                } else {
                    None
                };
                self.need("]")?;
                site = Some(SiteAttr { component, mapper });
                continue;
            }
            if self.at("trailing") && self.tokens[self.pos + 1].text == "]" {
                if trailing {
                    return Err(self.cur().span.error("E0801 duplicate #[trailing]"));
                }
                trailing = true;
                self.pos += 2;
                continue;
            }
            let start = self.pos;
            let mut depth = 1;
            while depth > 0 {
                if self.at("") {
                    return Err(self.cur().span.error("E0601 missing attribute delimiter"));
                }
                if self.at("[") {
                    depth += 1
                } else if self.at("]") {
                    depth -= 1
                }
                self.pos += 1
            }
            saved.push((start, self.pos))
        }
        let constant = self.eat("comptime");
        self.need("fn")?;
        let name = self.name()?;
        if owner.is_none() {
            self.parameters(true, true)?
        }
        let associated = inherent
            && self.at("(")
            && self
                .tokens
                .get(self.pos + 1)
                .is_some_and(|t| !matches!(t.text, "self" | "&"));
        let (params, ret) = self.signature(
            if associated { None } else { owner },
            hook,
            inherent,
            owner.is_none().then_some(name.1),
        )?;
        if owner.is_none() {
            self.where_clause()?;
        }
        if specialize {
            if constant
                || owner.is_some()
                || trailing
                || site.is_some()
                || !saved.is_empty()
                || self.generics.is_empty()
                || self
                    .generics
                    .iter()
                    .any(|g| g.value.is_some() || g.inferred())
                || ret == Ty::Never
            {
                return Err(name.1.error("E0604 #[specialize] requires an ordinary generic function with type parameters"));
            }
            self.types.specialized.insert(name.1.start);
        }
        if site.is_some() && (hook || owner.is_some() && !inherent || name.0 == "main") {
            return Err(name
                .1
                .error("E0605 call site requires a function or inherent method"));
        }
        if trailing
            && !params.last().is_some_and(|(n, t)| {
                matches!(t, Ty::Param(i) if self.types.callable_params.contains_key(&self.generics[*i].name.1.start))
                    && !self.generics.iter().any(|g| g.name.1.start > n.1.start)
            })
        {
            return Err(name
                .1
                .error("E0801 #[trailing] requires a final impl Fn or impl FnMut parameter"));
        }
        if ret == Ty::Never && constant {
            return Err(name.1.error("E0803 invalid closure factory"));
        }
        let resume = self.pos;
        for (start, end) in saved {
            self.pos = start;
            attrs.push(self.expr(0, 0)?);
            self.need("]")?;
            if self.pos != end {
                return Err(self.cur().span.error("E0601 invalid attribute"));
            }
        }
        self.pos = resume;
        if trailing && (hook || constant || name.0 == "main" || !attrs.is_empty()) {
            return Err(name
                .1
                .error("E0801 expected ordinary function or inherent method"));
        }
        self.factory = (ret == Ty::Never).then_some(name.1.start);
        let mut body = self.function_body(name.1)?;
        self.factory = None;
        if self.types.factory(name.1.start) {
            if body.tail.is_none()
                && matches!(body.stmts.last(), Some(Stmt::Return(_)))
                && let Some(Stmt::Return(e)) = body.stmts.pop()
            {
                body.tail = Some(Box::new(e));
            }
            if let Some(Expr {
                kind: Kind::Builtin(Builtin::Closure(id), _),
                ..
            }) = body.tail.as_deref()
                && let Some(spec) = self.types.callable_returns.get(&name.1.start)
            {
                let c = &mut self.types.closures[id - self.types.record_params.len()];
                for (t, &hint) in c.params.iter_mut().zip(&spec.params) {
                    if *t == Ty::Never {
                        *t = hint;
                    }
                }
                c.result.get_or_insert(spec.ret);
            }
        }
        Ok(Function {
            trailing,
            site,
            attrs,
            constant,
            generics: self.generics.clone(),
            name,
            params,
            ret,
            body,
        })
    }

    fn block(&mut self, d: usize) -> Result<Block<Name, Name, Height>> {
        if d >= 96 {
            return Err(self.cur().span.error("E0002 nesting too deep"));
        }
        self.need("{")?;
        self.block_contents(d)
    }
    fn block_contents(&mut self, d: usize) -> Result<Block<Name, Name, Height>> {
        let mut stmts = vec![];
        let mut tail = None;
        while !self.at("}") {
            let tok = self.cur();
            let mut block = false;
            let stmt = if self.eat("for") {
                block = true;
                Stmt::Discard(self.for_loop(d, tok.span)?)
            } else if self.eat("while") {
                block = true;
                let c = self.expr_mode(0, d + 1, ExprMode::BeforeBlock)?;
                Stmt::While(c, self.block(d + 1)?)
            } else if self.eat("break") || self.eat("continue") {
                Stmt::Jump(tok.text == "break", tok.span)
            } else if self.at("let")
                && self
                    .tokens
                    .get(self.pos + 2)
                    .is_some_and(|t| matches!(t.text, "(" | "::"))
            {
                self.pos += 1;
                let (binding, value) = self.pattern_test(d, true)?;
                Stmt::Let(binding.unwrap(), false, value)
            } else if self.eat("let") {
                let m = self.eat("mut");
                let n = self.name()?;
                let ty = if self.eat(":") {
                    Some(self.ty()?)
                } else {
                    None
                };
                self.need("=")?;
                let e = self.expr(0, d)?;
                let e = if let Some(t) = ty {
                    let h = e.info;
                    node(Kind::Builtin(Builtin::Hint(t), vec![e]), n.1, h)
                } else {
                    e
                };
                Stmt::Let(n, m, e)
            } else if self.eat("return") {
                Stmt::Return(if self.at("}") || self.at(";") {
                    literal(Value::Unit, tok.span)
                } else {
                    self.expr(0, d)?
                })
            } else {
                let e = self.expr_mode(0, d, ExprMode::Statement)?;
                if let Some(op) = self.assignment_op() {
                    self.assignment(e, d, op)?
                } else {
                    if self.at("}") {
                        tail = Some(Box::new(e));
                        break;
                    }
                    block = self.ends_block(tok.text, &e);
                    // Only a trailing call can implicitly discard a value.
                    if block && !self.at(";") && !matches!(e.kind, Kind::Call(..)) {
                        Stmt::BlockExpr(e)
                    } else {
                        Stmt::Discard(e)
                    }
                }
            };
            stmts.push(stmt);
            if block {
                self.eat(";");
            } else {
                self.terminator()?;
            }
        }
        let end = self.cur().span;
        self.need("}")?;
        Ok(Block { stmts, tail, end })
    }

    fn expr(&mut self, min: u8, d: usize) -> Result<Ast> {
        self.expr_mode(min, d, ExprMode::Value)
    }

    fn comptime_block(&mut self, d: usize) -> Result<Box<Ast>> {
        let start = self.cur().span;
        self.need("comptime")?;
        let mut body = self.block(d + 1)?;
        // Reuse the tail's allocation. A single expression has no block
        // locals or statements for the evaluator to visit.
        if body.stmts.is_empty()
            && let Some(tail) = body.tail.take()
        {
            return Ok(tail);
        }
        let span = start.to(body.end);
        let h = 1 + block_height(&body);
        Ok(Box::new(node(Kind::Inline(body), span, h)))
    }

    // An expression ending with a brace is not necessarily a block statement.
    // In particular a record, a closure value, and a call taking an ordinary
    // closure argument still require a separator.
    fn ends_block(&self, first: &str, e: &Ast) -> bool {
        if self.tokens[self.pos - 1].text != "}" {
            return false;
        }
        match &e.kind {
            Kind::Call(name, ..) => name.0.starts_with("$trailing."),
            Kind::If(..) | Kind::Match(..) | Kind::Try(..) => {
                matches!(first, "if" | "$selected" | "match" | "try" | "comptime")
            }
            Kind::Builtin(Builtin::Fields { .. } | Builtin::Eval, _) => first == "comptime",
            Kind::Builtin(Builtin::Select, _) => first == "select",
            _ => false,
        }
    }

    // Parse only the nested conditional. Postfix and binary operators
    // following its last block belong to the entire chain.
    fn conditional(&mut self, d: usize) -> Result<Ast> {
        let start = self.cur().span;
        if d >= 96 {
            return Err(start.error("E0002 expression too deep"));
        }
        if self.at("if") && self.tokens[self.pos + 1].text == "let" {
            self.pos += 2;
            return Ok(self.pattern_test(d, false)?.1);
        }
        let constant = self.eat("comptime");
        self.need("if")?;
        let mut cond = self.expr_mode(0, d + 1, ExprMode::BeforeBlock)?;
        if constant {
            let span = cond.span;
            let h = cond.info + 1;
            cond = node(Kind::Builtin(Builtin::Eval, vec![cond]), span, h);
        }
        let yes = self.block(d + 1)?;
        let no = self.alternative(d, yes.end)?;
        let height = 1 + cond.info.max(block_height(&yes)).max(block_height(&no));
        let span = start.to(no.end);
        Ok(node(Kind::If(Box::new(cond), yes, no), span, height))
    }

    fn alternative(&mut self, d: usize, end: Span) -> Result<Block<Name, Name, Height>> {
        if !self.eat("else") {
            return Ok(Block {
                stmts: vec![],
                tail: None,
                end,
            });
        }
        if self.at("if") || (self.at("comptime") && self.tokens[self.pos + 1].text == "if") {
            return Ok(tail(self.conditional(d + 1)?));
        }
        self.block(d + 1)
    }

    // Unparenthesized conditions leave their opening brace for the control block.
    fn expr_mode(&mut self, min: u8, d: usize, mode: ExprMode) -> Result<Ast> {
        let t = self.cur();
        if d >= 96 {
            return Err(t.span.error("E0002 expression too deep"));
        }
        let mut height = 1;
        let kind = if self.at("build")
            && self.tokens[self.pos + 1].text == "::"
            && let Some(flag) = self
                .types
                .target
                .unwrap_or(crate::target::HOST)
                .property(self.tokens[self.pos + 2].text)
        {
            self.pos += 3;
            Kind::Lit(Value::Bool(flag))
        } else if self.eat("$selected") {
            let body = self.block(d + 1)?;
            height += block_height(&body);
            let empty = Block {
                stmts: vec![],
                tail: None,
                end: body.end,
            };
            Kind::If(
                Box::new(node(
                    Kind::Builtin(Builtin::Chosen(true), vec![]),
                    t.span,
                    1,
                )),
                body,
                empty,
            )
        } else if self.at("comptime") && matches!(self.tokens[self.pos + 1].text, "init" | "for") {
            let init = self.tokens[self.pos + 1].text == "init";
            self.pos += 2;
            let label = self.name()?;
            self.need("in")?;
            self.need("#fields")?;
            self.need("(")?;
            let ty = self.ty()?;
            self.need(")")?;
            let body = self.block(d + 1)?;
            height += block_height(&body);
            Kind::Builtin(
                Builtin::Fields { owner: ty, init },
                vec![Expr {
                    info: height,
                    span: t.span.to(body.end),
                    kind: Kind::Lambda(vec![label], body),
                }],
            )
        } else if self.at("comptime") && self.tokens[self.pos + 1].text == "{" {
            let block = self.comptime_block(d)?;
            height += block.info;
            Kind::Builtin(Builtin::Eval, vec![*block])
        } else if self.at("comptime") && self.tokens[self.pos + 1].text != "if" {
            return Err(t
                .span
                .error("E0601 expected 'comptime { ... }', 'comptime if' or 'comptime for'"));
        } else if self.at("try") && matches!(self.tokens[self.pos + 1].text, "{" | "::") {
            self.pos += 1;
            let hint = if self.eat("::") {
                self.need("<")?;
                let t = self.ty()?;
                self.need(">")?;
                Some(t)
            } else {
                None
            };
            let body = self.block(d + 1)?;
            height += block_height(&body);
            Kind::Try(body, hint)
        } else if mode != ExprMode::BeforeBlock
            && self.at("select")
            && self.tokens[self.pos + 1].text == "{"
        {
            self.pos += 2;
            let mut args = vec![];
            while !self.eat("}") {
                let binding = self.name()?;
                self.need("=")?;
                let task = self.expr(0, d + 1)?;
                self.need("=>")?;
                let block = self.at("{");
                let body = if block {
                    self.block(d + 1)?
                } else {
                    tail(self.expr(0, d + 1)?)
                };
                // Each arm becomes one level of the result dispatch.
                height = height.max(1 + args.len() / 2 + task.info.max(block_height(&body)));
                if height > 128 {
                    return Err(binding.1.error("E0002 select expression too deep"));
                }
                let span = binding.1.to(body.end);
                args.push(task);
                args.push(node(Kind::Lambda(vec![binding], body), span, 1));
                if !self.eat(",") && !block && !self.at("}") {
                    return Err(self
                        .cur()
                        .span
                        .error("E0002 expected ',' between select arms"));
                }
            }
            if args.is_empty() {
                return Err(t.span.error("E0702 select requires at least one task"));
            }
            Kind::Builtin(Builtin::Select, args)
        } else if self.eat("match") {
            let scrutinee = self.expr_mode(0, d + 1, ExprMode::BeforeBlock)?;
            height += scrutinee.info;
            self.need("{")?;
            let mut arms = vec![];
            while !self.eat("}") {
                let (name, binding, borrow) = self.pattern()?;
                self.need("=>")?;
                let block = self.at("{");
                let body = if block {
                    self.block(d + 1)?
                } else {
                    let expr = self.expr(0, d + 1)?;
                    Block {
                        stmts: vec![],
                        end: expr.span,
                        tail: Some(Box::new(expr)),
                    }
                };
                height = height.max(1 + block_height(&body));
                arms.push(Arm {
                    name,
                    index: 0,
                    binding,
                    borrow,
                    body,
                });
                if !self.eat(",") && !block && !self.at("}") {
                    return Err(self.tokens[self.pos - 1]
                        .span
                        .after()
                        .error("E0002 expected ',' between match arms"));
                }
            }
            Kind::Match(Box::new(scrutinee), arms)
        } else if self.eat("!") || self.eat("-") || self.eat("~") {
            let v = self.expr_mode(11, d + 1, mode)?;
            height += v.info;
            match t.text {
                "!" => Kind::Binary(
                    Op::Eq,
                    Box::new(v),
                    Box::new(literal(Value::Bool(false), t.span)),
                ),
                "-" => Kind::Builtin(Builtin::Negate, vec![v]),
                _ => Kind::Builtin(Builtin::Complement, vec![v]),
            }
        } else if self.eat("&") || self.eat("*") {
            let m = t.text == "&" && self.eat("mut");
            let base = self.expr_mode(11, d + 1, mode)?;
            height += base.info;
            if t.text == "&" {
                match base.kind {
                    Kind::Builtin(Builtin::Load, args) => Kind::Builtin(Builtin::Reborrow(m), args),
                    Kind::Builtin(Builtin::Index, args) => {
                        Kind::Builtin(Builtin::IndexRef(m), args)
                    }
                    Kind::Builtin(Builtin::Slice(_), args) => {
                        Kind::Builtin(Builtin::Slice(m), args)
                    }
                    _ => Kind::Builtin(Builtin::Borrow(m), vec![base]),
                }
            } else {
                Kind::Builtin(Builtin::Load, vec![base])
            }
        } else if self.at("[") && self.closure_start() {
            self.pos += 1;
            let closure = self.closure(t.span, d)?;
            height = closure.info;
            closure.kind
        } else if self.eat("[") {
            let mut args = vec![];
            let mut array = Builtin::Array;
            while !self.eat("]") {
                let a = self.expr(0, d + 1)?;
                height = height.max(1 + a.info);
                args.push(a);
                if args.len() == 1 && self.eat(";") {
                    let count = self.cur();
                    let (n, suffix) = number(count)?;
                    if n > u32::MAX as u64 || !matches!(suffix, None | Some(Ty::Usize)) {
                        return Err(count.span.error("E0301 invalid array length"));
                    }
                    self.pos += 1;
                    self.need("]")?;
                    array = Builtin::Repeat(n as u32);
                    break;
                }
                if !self.eat(",") {
                    self.need("]")?;
                    break;
                }
            }
            Kind::Builtin(array, args)
        } else if self.at("if") || self.at("comptime") {
            let branch = self.conditional(d)?;
            height = branch.info;
            branch.kind
        } else if self.eat("(") {
            if self.eat(")") {
                Kind::Lit(Value::Unit)
            } else {
                let e = self.expr(0, d + 1)?;
                self.need(")")?;
                height = e.info;
                e.kind
            }
        } else if self.at("null") {
            return Err(t.span.error(
                "E0504 Deox values are non-null. Use core::Option::None() for an absent value",
            ));
        } else if t.text.starts_with('"') || t.text.starts_with("c\"") {
            self.pos += 1;
            let c_string = t.text.starts_with('c');
            let mut bytes = string_bytes(t.text);
            let id = self.types.literals.len();
            if c_string {
                if bytes.contains(&0) {
                    return Err(t
                        .span
                        .error("E0504 C string literal contains an interior NUL"));
                }
                bytes.push(0);
            }
            self.types.literals.push(bytes);
            Kind::Builtin(
                if c_string {
                    Builtin::CText(id)
                } else {
                    Builtin::Text(id)
                },
                vec![],
            )
        } else if self.eat("true") || self.eat("false") {
            Kind::Lit(Value::Bool(t.text == "true"))
        } else if t.text.starts_with(|c: char| c.is_ascii_digit()) {
            self.pos += 1;
            if let Some(kind) = decimal(t)? {
                kind
            } else {
                let (v, suffix) = number(t)?;
                match suffix {
                    None if v <= i32::MAX as u64 => Kind::Lit(Value::Int(v as i32)),
                    _ => Kind::Builtin(Builtin::Number(v, suffix), vec![]),
                }
            }
        } else {
            let mut n = if matches!(
                t.text,
                "#same_type"
                    | "#same_head"
                    | "#is_number"
                    | "#is_float"
                    | "#field_ref"
                    | "#attr"
                    | "#has_attr"
                    | "#unique"
            ) {
                self.pos += 1;
                Name(t.text.into(), t.span)
            } else if self.eat(".") {
                if !self.at("{") {
                    return Err(t.span.error("E0501 qualify variants with 'Enum::Variant'"));
                }
                Name("$record".into(), t.span)
            } else if self.eat("i32") {
                Name("i32".into(), t.span)
            } else {
                self.name()?
            };
            // Module aliases are already resolved. The remaining path is a
            // type (or trait) and one member, with at most one turbofish.
            let mut explicit = vec![];
            if self.eat("::") {
                if self.at("<") {
                    explicit = self.angle_list(|p, _| {
                        if p.at("comptime") {
                            let expr = p.comptime_block(d)?;
                            height = height.max(1 + expr.info);
                            Ok(GenericArg::Computed(expr))
                        } else {
                            p.argument(0)
                        }
                    })?;
                    if self.eat("::") {
                        let member = self.name()?;
                        n.0 = format!("{}::{}", n.0, member.0);
                    }
                } else {
                    let member = self.name()?;
                    n.0 = format!("{}::{}", n.0, member.0);
                    if self.at("::") {
                        return Err(self.cur().span.error(
                            "E0401 place type arguments before the member, as in Type::<T>::member",
                        ));
                    }
                }
            }
            if self.at(".") && self.types.record(&n.0).is_some() {
                return Err(self
                    .cur()
                    .span
                    .error("E0506 use '::' for associated functions and variants"));
            }
            if !explicit.is_empty() && !self.at("(") && !self.at("{") {
                return Err(n.1.error("E0401 expected generic call"));
            }
            if self.at("{") && (n.0 == "$record" || self.types.record(&n.0).is_some()) {
                self.pos += 1;
                let mut args = vec![];
                while !self.eat("}") {
                    let field = self.name()?;
                    let a = if self.eat(":") {
                        self.expr(0, d + 1)?
                    } else {
                        node(Kind::Read(field.clone()), field.1, 1)
                    };
                    height = height.max(1 + a.info);
                    args.push(Expr {
                        span: field.1,
                        info: a.info,
                        kind: Kind::Field(Box::new(a), field.0, 0),
                    });
                    if !self.eat(",") {
                        self.need("}")?;
                        break;
                    }
                }
                Kind::Call(Name(format!("record.{}", n.0), n.1), args, explicit)
            } else if self.at("(") {
                if let Some(factory) = self.factory {
                    self.types
                        .factory_calls
                        .entry(factory)
                        .or_default()
                        .push(n.0.clone());
                }
                let args = self.list(|p| p.expr(0, d + 1))?;
                height += args.iter().map(|a| a.info).max().unwrap_or(0);
                crate::format::expand(&mut self.types, &self.formats, n, args, explicit)?
            } else {
                Kind::Read(n)
            }
        };
        if height > 128 {
            return Err(t.span.error("E0002 expression too deep"));
        }
        let mut left = Expr {
            kind,
            span: t.span.to(self.tokens[self.pos - 1].span),
            info: height,
        };
        let mut eq = false;

        loop {
            // Prefer a complete block statement over swallowing the beginning
            // of the next expression (e.g. *p = value). A chain or ? continues
            // the expression. In value position all operators remain available.
            if mode == ExprMode::Statement
                && min == 0
                && self.ends_block(t.text, &left)
                && !self.at("?")
                && (!self.at(".") || self.tokens[self.pos + 1].text == "{")
            {
                break;
            }
            if self.at("(") {
                let mut args = self.list(|p| p.expr(0, d + 1))?;
                height = 1 + height.max(args.iter().map(|e| e.info).max().unwrap_or(0));
                if height > 128 {
                    return Err(t.span.error("E0002 expression too deep"));
                }
                args.insert(0, left);
                left = node(
                    Kind::Call(Name("$invoke".into(), t.span), args, vec![]),
                    t.span.to(self.tokens[self.pos - 1].span),
                    height,
                );
                continue;
            }
            if self.eat("?") {
                height += 1;
                if height > 128 {
                    return Err(t.span.error("E0002 expression too deep"));
                }
                left = Expr {
                    span: left.span.to(self.tokens[self.pos - 1].span),
                    info: height,
                    kind: Kind::Question(Box::new(left), false),
                };
                continue;
            }
            if self.at("[")
                && let Kind::Call(callee, args, _) = &mut left.kind
                && self.closure_start()
            {
                if callee.0.starts_with("$trailing.")
                    || callee.0.starts_with("record.")
                    || callee.0 == "$invoke"
                {
                    return Err(self.cur().span.error("E0801 unexpected trailing closure"));
                }
                let start = self.cur().span;
                self.pos += 1;
                let closure = self.closure(start, d)?;
                height = height.max(1 + closure.info);
                if height > 128 {
                    return Err(t.span.error("E0002 expression too deep"));
                }
                left.span = left.span.to(self.tokens[self.pos - 1].span);
                left.info = height;
                callee.0.insert_str(0, "$trailing.");
                args.push(closure);
                continue;
            }
            if mode != ExprMode::BeforeBlock && self.at("{") && matches!(left.kind, Kind::Call(..))
            {
                return Err(self
                    .cur()
                    .span
                    .error("E0801 expected explicit capture list and pipes, e.g. [] || { ... }"));
            }
            if self.eat("[") {
                let mut args = vec![left, self.expr(0, d + 1)?];
                let inclusive = self.at("..=");
                let op = if self.eat("..") || self.eat("..=") {
                    let mut end = self.expr(0, d + 1)?;
                    if inclusive {
                        let h = end.info;
                        end = node(
                            Kind::Binary(
                                Op::Add,
                                Box::new(end),
                                Box::new(literal(Value::Usize(1), t.span)),
                            ),
                            t.span,
                            h + 1,
                        )
                    }
                    args.push(end);
                    Builtin::Slice(false)
                } else {
                    Builtin::Index
                };
                self.need("]")?;
                height = 1 + args.iter().map(|a| a.info).max().unwrap();
                if height > 128 {
                    return Err(t.span.error("E0002 expression too deep"));
                }
                left = Expr {
                    kind: Kind::Builtin(op, args),
                    span: t.span.to(self.tokens[self.pos - 1].span),
                    info: height,
                };
                continue;
            }
            if self.eat(".") {
                height += 1;
                let mut field = if self.eat("await") {
                    Name("await".into(), self.tokens[self.pos - 1].span)
                } else {
                    self.name()?
                };
                let kind = if field.0 == "await" {
                    if self.at("(") || self.at("::") {
                        return Err(field.1.error("E0701 use task.await without arguments"));
                    }
                    Kind::Call(field, vec![left], vec![])
                } else if self.at("(") {
                    let mut args = self.list(|p| p.expr(0, d + 1))?;
                    height = height.max(1 + args.iter().map(|a| a.info).max().unwrap_or(0));
                    args.insert(0, left);
                    field.0.insert(0, '.');
                    Kind::Call(field, args, vec![])
                } else {
                    Kind::Field(Box::new(left), field.0, 0)
                };
                if height > 128 {
                    return Err(t.span.error("E0002 expression too deep"));
                }
                left = Expr {
                    kind,
                    span: t.span.to(self.tokens[self.pos - 1].span),
                    info: height,
                };
                continue;
            }
            let Some((symbol, op, bp, width)) = self.infix() else {
                break;
            };
            if bp < min {
                break;
            }
            if eq && bp == 3 {
                return Err(self.cur().span.error("E0002 chained equality"));
            }
            eq = bp == 3;
            self.pos += width;
            if symbol == "is" {
                let patterns = self.is_patterns()?;
                height += 1;
                if height > 128 {
                    return Err(t.span.error("E0002 expression too deep"));
                }
                let span = t.span.to(self.tokens[self.pos - 1].span);
                left = node(Kind::Is(Box::new(left), patterns), span, height);
                continue;
            }
            let right = self.expr_mode(bp + 1, d + 1, mode)?;
            height = 1 + left.info.max(right.info);
            if height > 128 {
                return Err(self.cur().span.error("E0002 expression too deep"));
            }
            let span = t.span.to(right.span);
            let kind = match symbol {
                "&&" => Kind::If(
                    Box::new(left),
                    tail(right),
                    tail(literal(Value::Bool(false), span)),
                ),
                "||" => Kind::If(
                    Box::new(left),
                    tail(literal(Value::Bool(true), span)),
                    tail(right),
                ),
                "!=" => Kind::Binary(
                    Op::Eq,
                    Box::new(node(
                        Kind::Binary(Op::Eq, Box::new(left), Box::new(right)),
                        span,
                        height,
                    )),
                    Box::new(literal(Value::Bool(false), span)),
                ),
                _ => Kind::Binary(op, Box::new(left), Box::new(right)),
            };
            left = node(kind, span, height);
        }
        Ok(left)
    }
}

fn block_height(block: &Block<Name, Name, Height>) -> Height {
    block
        .stmts
        .iter()
        .map(|stmt| match stmt {
            Stmt::While(c, body) => c.info.max(block_height(body)),
            Stmt::Jump(..) => 0,
            Stmt::Let(_, _, e)
            | Stmt::Set(_, e)
            | Stmt::BlockExpr(e)
            | Stmt::Discard(e)
            | Stmt::Return(e) => e.info,
        })
        .chain(block.tail.iter().map(|e| e.info))
        .max()
        .unwrap_or(0)
}

// Reparse one runtime body against the original declarations. The caller
// supplies a balanced, resolved token range followed by an EOF sentinel.
pub(crate) fn body(tokens: Vec<Token<'_>>, types: &mut Types) -> Result<Block<Name, Name, Height>> {
    let mut parser = Parser {
        deferred: Default::default(),
        formats: types.formats.clone(),
        factory: None,
        tokens,
        pos: 0,
        type_fns: Default::default(),
        ct: Default::default(),
        aliases: Default::default(),
        expanding: vec![],
        generics: vec![],
        associated: Default::default(),
        types: std::mem::take(types),
    };
    let block = parser.block(0)?;
    parser.need("")?;
    *types = parser.types;
    Ok(block)
}
