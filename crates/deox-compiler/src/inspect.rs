//! Opt-in, per-entry navigation. A failed check still leaves declarations
//! and any references resolved before the first error available to callers.
use crate::{
    Sources, Timer,
    diagnostics::{Position, Range},
    syntax::*,
};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

#[derive(Default, Debug)]
pub(crate) struct Facts {
    pub(crate) records: Vec<(Span, usize)>,
    fields: BTreeMap<usize, (Span, String)>,
    locals: BTreeMap<usize, (Span, String)>,
    uses: BTreeMap<usize, (usize, usize)>,
}

impl Types {
    pub(crate) fn reference(&self, usage: Span, definition: Span) {
        if let Some(facts) = &self.facts
            && usage.file == 0
        {
            facts
                .borrow_mut()
                .uses
                .insert(usage.start, (usage.end, definition.start));
        }
    }
}

fn display(types: &Types, env: &[Generic], t: Ty) -> String {
    let inner = |i| display(types, env, types.elem(i));
    match t {
        Ty::Ref(i, m) => format!("&{}{}", if m { "mut " } else { "" }, inner(i)),
        Ty::Slice(i, m) => format!("&{}[{}]", if m { "mut " } else { "" }, inner(i)),
        Ty::Ptr(i, m) => format!("*{} {}", if m { "mut" } else { "const" }, inner(i)),
        Ty::Array(i, n) => format!(
            "[{}; {}]",
            inner(i),
            match n {
                Length::Fixed(n) => n.to_string(),
                Length::Param(j) => display(types, env, Ty::Param(j)),
            }
        ),
        Ty::Param(i) => env
            .get(i)
            .map_or_else(|| format!("T{i}"), |g| g.name.0.clone()),
        Ty::Struct(i) | Ty::App(i, _) if types.closure(i).is_some() => "closure".into(),
        Ty::App(i, _) => format!(
            "{}<{}>",
            display(types, env, Ty::Struct(i)),
            types
                .args(t)
                .into_iter()
                .map(|v| display(types, env, v))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Ty::Struct(i) => types.records[i]
            .name
            .0
            .rsplit('$')
            .next()
            .unwrap()
            .to_owned(),
        Ty::Unit => "()".into(),
        Ty::Never => "!".into(),
        Ty::Opaque(_) | Ty::Const(_) | Ty::CFunction(_) => types.show(t),
        _ => format!("{t:?}").to_lowercase(),
    }
}

impl Facts {
    pub(crate) fn resolve_records(&mut self, types: &Types) {
        for (span, id) in self.records.drain(..) {
            self.uses
                .insert(span.start, (span.end, types.records[id].name.1.start));
        }
        let referenced: std::collections::HashSet<_> =
            self.uses.values().map(|&(_, def)| def).collect();
        for record in &types.records {
            for (name, t) in &record.fields {
                if referenced.contains(&name.1.start) {
                    self.fields.insert(
                        name.1.start,
                        (name.1, format!("{}: {}", name.0, display(types, &[], *t))),
                    );
                }
            }
        }
    }
    pub(crate) fn local(&mut self, n: &Name, t: Ty, types: &Types, env: &[Generic]) {
        self.locals.insert(
            n.1.start,
            (n.1, format!("{}: {}", n.0, display(types, env, t))),
        );
    }
}

#[derive(Serialize)]
pub struct Symbol {
    pub name: String,
    pub kind: &'static str,
    pub detail: String,
    pub path: String,
    pub range: Range,
    #[serde(skip)]
    pub column: usize,
    #[serde(skip)]
    span: Span,
    #[serde(skip)]
    public: bool,
}

/// Only retain navigation data, never the full dependency source graph.
#[derive(Default)]
pub struct Document {
    aliases: HashMap<String, usize>,
    items: BTreeMap<usize, Symbol>,
    uses: BTreeMap<usize, (usize, usize)>,
}

impl Sources {
    pub fn inspect(mut self) -> (Document, std::result::Result<String, String>) {
        self.inspection = Some(Default::default());
        let result = self.check(&mut Timer::new(false), false, false);
        let facts = self
            .inspection
            .take()
            .unwrap()
            .into_inner()
            .unwrap_or_default();
        let mut doc = Document {
            aliases: std::mem::take(&mut self.scopes[0].aliases),
            ..Document::default()
        };
        let mut needed = doc
            .aliases
            .values()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        needed.insert(0);
        needed.extend(facts.uses.values().map(|(_, at)| self.file(*at) as usize));
        // Keep navigation working while editing an incomplete function body.
        for (file, (base, _)) in self.files.iter().enumerate() {
            if !needed.contains(&file) {
                continue;
            }
            let (path, src, _) = self.location(*base);
            doc.scan(file, *base, path, src, &facts);
        }
        doc.uses = facts.uses;
        (doc, result)
    }
}

impl Document {
    /// A dependency may be missing or the import list still being edited.
    pub fn outline_only(path: &str, src: &str) -> Self {
        let mut doc = Self::default();
        doc.scan(0, 0, path, src, &Facts::default());
        doc
    }
    fn scan(&mut self, file: usize, base: usize, path: &str, src: &str, facts: &Facts) {
        let lines = std::iter::once(0)
            .chain(src.match_indices('\n').map(|(i, _)| i + 1))
            .collect::<Vec<_>>();
        let mut add = |span: Span, kind, detail: String, public| {
            let Some(name) = src.get(span.start - base..span.end - base) else {
                return;
            };
            let at = span.start - base;
            let line = lines.partition_point(|&i| i <= at) - 1;
            let prefix = &src[lines[line]..at];
            let character = prefix.encode_utf16().count();
            let range = Range {
                start: Position { line, character },
                end: Position {
                    line,
                    character: character + name.encode_utf16().count(),
                },
            };
            self.items.entry(span.start).or_insert_with(|| Symbol {
                name: name.into(),
                kind,
                detail,
                public,
                path: path.into(),
                column: prefix.chars().count(),
                range,
                span,
            });
        };
        let Ok(tokens) = crate::lex::lex(src) else {
            return;
        };
        let mut depth = 0usize;
        for (i, pair) in tokens.windows(2).enumerate() {
            let kind = match pair[0].text {
                "{" => {
                    depth += 1;
                    continue;
                }
                "}" => {
                    depth = depth.saturating_sub(1);
                    continue;
                }
                "fn" if depth == 0 => "function",
                "fn" => "method",
                "struct" if depth == 0 => "struct",
                "enum" if depth == 0 => "enum",
                "trait" if depth == 0 => "trait",
                "type" if depth == 0 => "type",
                _ => continue,
            };
            if !pair[1]
                .text
                .starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            {
                continue;
            }
            let start = pair[0].span.start;
            let end = tokens[i + 2..]
                .iter()
                .find(|t| matches!(t.text, "{" | ";"))
                .map_or(pair[1].span.end, |t| t.span.start);
            let span = Span {
                file: file as u32,
                start: base + pair[1].span.start,
                end: base + pair[1].span.end,
            };
            let public = tokens[..i]
                .iter()
                .rev()
                .find(|t| !matches!(t.text, "async" | "comptime" | "extern" | "\"C\""))
                .is_some_and(|t| t.text == "pub");
            add(span, kind, src[start..end].trim().to_owned(), public);
        }
        let range = base..=base + src.len();
        for (_, (span, detail)) in facts.locals.range(range.clone()) {
            if src
                .get(span.start - base..span.end - base)
                .is_some_and(|n| !n.is_empty() && detail.starts_with(&format!("{n}: ")))
            {
                add(*span, "local", detail.clone(), false);
            }
        }
        for (_, (span, detail)) in facts.fields.range(range) {
            add(*span, "field", detail.clone(), false);
        }
    }
    pub fn outline(&self) -> Vec<&Symbol> {
        self.items
            .values()
            .filter(|i| i.span.file == 0 && !matches!(i.kind, "local" | "field"))
            .collect()
    }
    pub fn at(&self, offset: usize) -> Option<&Symbol> {
        if let Some((_, (end, def))) = self.uses.range(..=offset).next_back()
            && offset < *end
        {
            return self.items.get(def);
        }
        if let Some((_, i)) = self.items.range(..=offset).next_back()
            && offset < i.span.end
        {
            return Some(i);
        }
        None
    }
    pub fn complete(&self, src: &str, offset: usize) -> Vec<&Symbol> {
        let Some(before) = src.get(..offset) else {
            return vec![];
        };
        let word = |c: char| !c.is_ascii_alphanumeric() && c != '_';
        let prefix = before.rsplit(word).next().unwrap();
        let qualifier = before[..before.len() - prefix.len()]
            .strip_suffix("::")
            .and_then(|s| s.rsplit(word).next());
        let file = match qualifier {
            Some(alias) => match self.aliases.get(alias) {
                Some(id) => *id,
                None => return vec![],
            },
            None => 0,
        };
        self.items
            .values()
            .filter(|i| {
                i.span.file as usize == file
                    && (file == 0 || i.public)
                    && !matches!(i.kind, "field" | "method" | "local")
                    && i.name.starts_with(prefix)
            })
            .collect()
    }
}
