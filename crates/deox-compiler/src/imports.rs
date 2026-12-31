//! Imports bind a module in one file. Resolve qualified names before the
//! ordinary parser, retaining source spans and stable internal symbol names.
use crate::{
    lex::Token,
    syntax::{Result, Span},
};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct Scope {
    /// Logical import path, independent of load order and the checkout directory.
    pub module: String,
    pub order: usize,
    pub testing: bool,
    pub standard: bool,
    scanned: bool,
    pub aliases: HashMap<String, usize>,
    // A dotted access must not load an unused module, even when a local has
    // the same name. Keep aliases for diagnostics on unresolved locals.
    pub(crate) declared: HashSet<String>,
    names: HashMap<String, Symbol>,
}
struct Symbol {
    internal: String,
    public: bool,
    function: bool,
}
pub struct Import {
    pub path: Vec<String>,
    pub alias: String,
    pub used: bool,
}

fn ident(s: &str) -> bool {
    s != "comptime" && s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
}

// The same qualification rule as scan(), applied only for a C import after
// build-profile and test selection. Strings and comments are not references.
pub fn members<'a>(tokens: &'a [Token<'_>], alias: &'a str) -> impl Iterator<Item = String> + 'a {
    tokens
        .windows(3)
        .enumerate()
        .filter(move |(i, w)| {
            w[0].text == alias
                && w[1].text == "::"
                && ident(w[2].text)
                && (*i == 0 || !matches!(tokens[i - 1].text, "." | "::" | "import"))
        })
        .map(|(_, w)| w[2].text.to_owned())
}

pub fn scan(
    tokens: &[Token<'_>],
    text: &mut String,
    base: usize,
    prefix: &str,
) -> Result<(Scope, Vec<Import>)> {
    let mut scope = Scope {
        scanned: true,
        standard: prefix.starts_with("std$"),
        ..Default::default()
    };
    let mut imports = vec![];
    let mut used = HashSet::new();
    let mut aliases = HashSet::new();
    let at = |i: usize| tokens.get(i).map_or("", |t| t.text);
    let mut depth = 0usize;
    let mut in_extern = false;
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i];
        if depth == 0 && t.text == "import" {
            let mut path = vec![];
            loop {
                i += 1;
                if !ident(at(i)) {
                    return Err(t.span.error("E0506 expected module path"));
                }
                path.push(at(i).to_owned());
                i += 1;
                if at(i) == "." {
                    return Err(tokens[i]
                        .span
                        .error("E0506 use '::' between import path segments"));
                }
                if at(i) != "::" {
                    break;
                }
            }
            let alias = if at(i) == "as" {
                if !ident(at(i + 1)) {
                    return Err(t.span.error("E0506 expected import alias"));
                }
                i += 2;
                at(i - 1).to_owned()
            } else {
                path.last().unwrap().clone()
            };
            if !aliases.insert(alias.clone()) {
                return Err(t
                    .span
                    .error(format!("E0506 duplicate module alias {alias}")));
            }
            if at(i) != ";" {
                return Err(tokens[i - 1]
                    .span
                    .after()
                    .error("E0506 expected ';' after import"));
            }
            i += 1;
            let range = base + t.span.start..base + tokens[i - 1].span.end;
            let blank = text[range.clone()]
                .bytes()
                .map(|b| if b == b'\n' { '\n' } else { ' ' })
                .collect::<String>();
            text.replace_range(range, &blank);
            imports.push(Import {
                path,
                alias,
                used: false,
            });
            continue;
        }
        if depth == 0 && matches!(t.text, "mod" | "dep" | "use") && ident(at(i + 1)) {
            return Err(t
                .span
                .error("E0506 use import app::name or import std::name"));
        }
        if (depth == 0 || (in_extern && depth == 1))
            && matches!(t.text, "fn" | "struct" | "enum" | "type" | "trait")
            && ident(at(i + 1))
            && !(t.text == "type" && i > 0 && matches!(at(i - 1), ":" | "->"))
        {
            let name = at(i + 1);
            let mut j = i;
            while j > 0 && matches!(at(j - 1), "async" | "comptime") {
                j -= 1;
            }
            if j > 1 && at(j - 2) == "extern" && at(j - 1) == "\"C\"" {
                j -= 2;
            } else if j > 0 && at(j - 1) == "extern" {
                j -= 1;
            }
            let public = j > 0 && at(j - 1) == "pub";
            if public {
                j -= 1;
            }
            let abi = j >= 4
                && at(j - 4) == "#"
                && at(j - 3) == "["
                && at(j - 2) == "export"
                && at(j - 1) == "]";
            let internal = if abi || name == "main" && matches!(prefix, "" | "dx0$") {
                name.to_owned()
            } else {
                format!("{prefix}{name}")
            };
            scope.names.insert(
                name.into(),
                Symbol {
                    internal,
                    public,
                    function: t.text == "fn",
                },
            );
        }
        if at(i + 1) == "::" && at(i + 2) != "<" && (i == 0 || !matches!(at(i - 1), "." | "::")) {
            used.insert(t.text);
        }
        match t.text {
            "{" => {
                if depth == 0 {
                    in_extern = i > 0 && matches!(at(i - 1), "extern" | "\"C\"");
                }
                depth += 1;
            }
            "}" => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    let mut builtin = |name: &str| {
        scope.names.insert(
            name.into(),
            Symbol {
                internal: format!("{prefix}{name}"),
                public: true,
                function: true,
            },
        );
    };
    match prefix {
        "std$ffi$" => {
            for &(name, _) in crate::ffi::Pointer::NAMES {
                builtin(name);
            }
        }
        "std$io$" => ["print", "eprint"].into_iter().for_each(builtin),
        "std$fmt$" => ["format", "format_in", "write"]
            .into_iter()
            .for_each(builtin),
        "std$memory$" => ["boxed", "box_in", "try_box_in"]
            .into_iter()
            .for_each(builtin),
        "std$math$" => {
            for &(name, _) in crate::math::Math::NAMES {
                builtin(name);
            }
        }
        _ => {}
    }
    for import in &mut imports {
        if scope.names.contains_key(&import.alias) {
            return Err(tokens[0].span.error(format!(
                "E0506 import conflicts with declaration {}",
                import.alias
            )));
        }
        import.used = used.contains(import.alias.as_str());
    }
    scope.declared = aliases;
    Ok((scope, imports))
}

#[derive(serde::Serialize, serde::Deserialize, Default, Debug)]
pub struct Visibility {
    pub public: HashSet<usize>,
    pub qualified: HashSet<usize>,
    pub dotted_modules: HashSet<usize>,
    // A bare function name in value position can still be shadowed by a local.
    pub function_values: HashMap<usize, String>,
}
pub fn resolve<'a>(tokens: &mut Vec<Token<'a>>, scopes: &'a [Scope]) -> Result<Visibility> {
    let mut visibility = Visibility::default();
    if scopes.first().is_none_or(|s| !s.scanned) && scopes.len() <= 1 {
        return Ok(visibility);
    }
    let mut i = 0;
    let mut out = 0;
    let mut depth = 0usize;
    let mut in_extern = false;
    // Variants live under their enum. Only payload types can refer to
    // module items, even when a variant has the same name as a trait.
    let mut enum_parens: Option<usize> = None;
    while i < tokens.len() {
        let mut t = tokens[i];
        let scope = &scopes[t.span.file as usize];
        let at = |idx: usize| tokens.get(idx).map_or("", |t| t.text);
        if t.text == "pub" {
            let mut j = i + 1;
            if matches!(at(j), "async" | "comptime") {
                j += 1;
            }
            if at(j) == "extern" {
                j += 1;
                if at(j) == "\"C\"" {
                    j += 1;
                }
            }
            if matches!(at(j), "struct" | "enum" | "fn" | "trait" | "type") {
                j += 1;
            } else if depth != 1 || at(j + 1) != ":" {
                return Err(t.span.error("E0506 expected declaration after pub"));
            }
            if !ident(at(j)) {
                return Err(t.span.error("E0506 expected public name"));
            }
            visibility.public.insert(tokens[j].span.start);
            i += 1;
            continue;
        }
        let prev = if out > 0 { at(out - 1) } else { "" };
        if !matches!(prev, "." | "::") && at(i + 1) == "." && scope.declared.contains(t.text) {
            visibility.dotted_modules.insert(t.span.start);
        }
        if !matches!(prev, "." | "::")
            && at(i + 1) == "::"
            && let Some(&id) = scope.aliases.get(t.text)
        {
            let name = at(i + 2);
            let symbol = scopes[id].names.get(name).ok_or_else(|| {
                t.span
                    .error(format!("E0506 unknown member {}::{name}", t.text))
            })?;
            if !symbol.public {
                return Err(t
                    .span
                    .error(format!("E0507 private member {}::{name}", t.text)));
            }
            visibility.qualified.insert(t.span.start);
            t.text = &symbol.internal;
            t.span.end = tokens[i + 2].span.end;
            i += 2;
        } else if !matches!(prev, "." | "::")
            && !(depth != 0 && !in_extern && prev == "fn")
            && !(depth == 1 && enum_parens == Some(0))
            && at(i + 1) != ":"
            && let Some(sym) = scope.names.get(t.text)
        {
            if !sym.function
                || prev == "fn"
                || matches!(at(i + 1), "(" | "::")
                || prev == "("
                    && out >= 4
                    && at(out - 4) == "#"
                    && matches!(at(out - 2), "caller_site" | "component")
            {
                t.text = &sym.internal;
            } else {
                visibility
                    .function_values
                    .insert(t.span.start, sym.internal.clone());
            }
        }
        if let Some(n) = &mut enum_parens {
            match t.text {
                "(" => *n += 1,
                ")" => *n = n.saturating_sub(1),
                _ => {}
            }
        }
        match t.text {
            "enum" if depth == 0 => enum_parens = Some(0),
            "{" => {
                if depth == 0 {
                    in_extern = matches!(prev, "extern" | "\"C\"");
                }
                depth += 1;
            }
            "}" => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    enum_parens = None;
                }
            }
            _ => {}
        }
        tokens[out] = t;
        out += 1;
        i += 1;
    }
    tokens.truncate(out);
    // Type functions must be registered before their first use. Reorder
    // whole file ranges in dependency order and retain original spans.
    if scopes.len() > 1 {
        let eof = tokens.pop().unwrap();
        let mut ranges = vec![0..0; scopes.len()];
        for (idx, t) in tokens.iter().enumerate() {
            let range = &mut ranges[scopes[t.span.file as usize].order];
            if range.start == range.end {
                range.start = idx;
            }
            range.end = idx + 1;
        }
        let mut ordered = Vec::with_capacity(out);
        for range in ranges {
            ordered.extend_from_slice(&tokens[range]);
        }
        ordered.push(eof);
        *tokens = ordered;
    }
    Ok(visibility)
}

pub fn visible(public: &Visibility, declaration: Span, usage: Span) -> Result<()> {
    if declaration.file != usage.file && !public.public.contains(&declaration.start) {
        return Err(usage.error("E0507 private field or method"));
    }
    Ok(())
}
