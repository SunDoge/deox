//! A checkpoint of the last fully verified native Debug program. The checkpoint
//! is immutable on a hit: every dirty module is compared to the same baseline.
//! This keeps definition/layout IDs stable and avoids rewriting all MIR on edits.
use crate::{
    Sources, Timer,
    lex::Token,
    mir::{Mir, Term},
    mono,
    syntax::*,
};
use bincode::Options;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// The emitter and the object partitioner must agree on every placement.
pub struct DebugGroups;
impl DebugGroups {
    pub const LIMIT: usize = 128;
    pub fn count(definitions: usize) -> usize {
        1 + definitions.div_ceil(64).min(48)
    }
    pub fn group(name: &str, index: usize, count: usize) -> usize {
        if name == "main" || count <= 64 && name.starts_with("dx0$") {
            0
        } else {
            1 + index % (Self::count(count) - 1)
        }
    }
}

/// Storage lives in the CLI so the library never opens project cache files.
pub trait FrontendCache: Sync {
    fn load(&self) -> Option<Vec<u8>>;
    fn publish(&self, data: &[u8]);

    /// Only the grouped Debug driver can substitute existing object members.
    /// Other callers always get complete IR.
    fn grouped(&self) -> bool {
        false
    }
    fn reuse_groups(&self, _keys: &[[u8; 32]]) -> u64 {
        0
    }
}

#[derive(Serialize, Deserialize)]
struct Header {
    name: Name,
    params: Vec<(Name, Ty)>,
    ret: Ty,
    trailing: bool,
    site: Option<SiteAttr>,
    constant: bool,
    generics: Generics,
    end: Span,
    editable: bool,
}

impl Header {
    fn declaration(self) -> Function {
        Function {
            trailing: self.trailing,
            constant: self.constant,
            name: self.name,
            params: self.params,
            ret: self.ret,
            generics: self.generics,
            site: self.site,
            attrs: vec![],
            body: Block {
                end: self.end,
                stmts: vec![],
                tail: None,
            },
        }
    }
}

pub(crate) struct Pending {
    headers: Vec<Header>,
    pub universe: mono::Universe,
    pub checked: Vec<u8>,
}

impl Pending {
    pub fn new(types: &Types, functions: &[Function]) -> Option<Self> {
        // Type functions and aliases still require the original parser tables.
        if types.parser_extensions {
            return None;
        }
        let mut closures = types
            .closures
            .iter()
            .map(|c| c.span.start)
            .collect::<Vec<_>>();
        closures.sort_unstable();
        let headers = functions
            .iter()
            .map(|f| Header {
                name: f.name.clone(),
                params: f.params.clone(),
                ret: f.ret,
                trailing: f.trailing,
                site: f.site.clone(),
                constant: f.constant,
                generics: f.generics.clone(),
                end: f.body.end,
                editable: f.generics.is_empty()
                    && !f.constant
                    && f.site.is_none()
                    && !types.coroutines.contains_key(&f.name.0)
                    && !types.callable_returns.contains_key(&f.name.1.start)
                    && closures
                        .get(closures.partition_point(|&x| x < f.name.1.start))
                        .is_none_or(|&x| x >= f.body.end.start)
                    && f.attrs.is_empty()
                    && !types.deferred.contains(&f.name.1.start)
                    && !types.externals.contains(&f.name.0)
                    && !f.name.0.starts_with("drop."),
            })
            .collect();
        Some(Self {
            headers,
            universe: Default::default(),
            checked: vec![],
        })
    }
    pub fn checked_signatures(&mut self, templates: &[crate::typed::Typed]) {
        // Factories have inferred concrete results. Their bodies stay frozen
        // and replay indexes declarations in source order.
        for (header, template) in self.headers.iter_mut().zip(templates) {
            header.ret = template.sig.ret;
        }
    }

    pub fn save(
        self,
        sources: &Sources,
        types: &Types,
        module: &[Mir],
        store: &dyn FrontendCache,
    ) -> Option<blake3::Hash> {
        // Keep the large MIR payload last. Incompatible declarations and
        // failed checks need not allocate any of its blocks.
        let mut data = vec![0; 40];
        data[8..40].copy_from_slice(sources.input_key(false).as_bytes());
        // Explicit file boundaries, including empty files, matter even when
        // concatenating them produces identical text.
        let files: Vec<_> = sources
            .files
            .iter()
            .map(|(start, _)| sources.location(*start).1)
            .collect();
        let index = Snapshot {
            files,
            headers: self.headers,
            checked: &self.checked,
            universe: self.universe,
            types,
        };
        bincode::options().serialize_into(&mut data, &index).ok()?;
        let split = data.len() as u64;
        data[..8].copy_from_slice(&split.to_le_bytes());
        bincode::options().serialize_into(&mut data, module).ok()?;
        store.publish(&data);
        store
            .grouped()
            .then(|| blake3::hash(&data[..split as usize]))
    }
}

#[derive(Serialize, Deserialize)]
struct Snapshot<'a, T> {
    #[serde(borrow)]
    files: Vec<&'a str>,
    headers: Vec<Header>,
    checked: &'a [u8],
    universe: mono::Universe,
    types: T,
}

// The demand pass uses the name before '(' or '::'. A new dependency
// (including one in a discarded branch) must go through normal discovery.
fn dependencies<'a>(tokens: &[Token<'a>]) -> Option<Vec<&'a str>> {
    let mut names = vec![];
    for (i, t) in tokens.iter().enumerate() {
        match t.text {
            "fn" | "comptime" | "type" | "struct" | "enum" | "#" | "pub" | "import" | "async"
            | "extern" => return None,
            "(" | "::" => names.push(tokens[i.checked_sub(1)?].text),
            _ => {}
        }
    }
    Some(names)
}

fn opener(tokens: &[Token<'_>], end: usize) -> Option<usize> {
    let mut depth = 0usize;
    for i in (0..=end).rev() {
        match tokens[i].text {
            "}" => depth += 1,
            "{" => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

// Require byte-identical declarations and braces. Match from the end so
// changing the length of a body cannot shift the IDs of following items.
fn edits(old: &str, new: &str, ends: &HashMap<usize, usize>) -> Option<Vec<(usize, usize, usize)>> {
    let before = crate::lex::lex(old).ok()?;
    let after = crate::lex::lex(new).ok()?;
    let (mut a, mut b) = (before.len() - 1, after.len() - 1);
    let (mut x, mut y) = (old.len(), new.len());
    let mut edits = vec![];
    while a > 0 {
        a -= 1;
        b = b.checked_sub(1)?;
        if let Some(&id) = ends.get(&before[a].span.start) {
            if before[a].text != "}" || after[b].text != "}" {
                return None;
            }
            let (i, j) = (opener(&before, a)?, opener(&after, b)?);
            let (p, q) = (before[a].span.start, after[b].span.start);
            if old[p..x] != new[q..y] {
                return None;
            }
            x = before[i].span.end;
            y = after[j].span.end;
            if old[x..p] != new[y..q] {
                if dependencies(&before[i..=a])? != dependencies(&after[j..=b])? {
                    return None;
                }
                edits.push((id, after[j].span.start, q));
            }
            a = i;
            b = j;
        }
    }
    (b == 0 && old[..x] == new[..y]).then_some(edits)
}

fn calls(m: &Mir) -> impl Iterator<Item = usize> + '_ {
    m.blocks.iter().filter_map(|b| match &b.term {
        Some(Term::Call(d, ..)) => Some(d.0),
        _ => None,
    })
}

pub(crate) fn restore(
    sources: &Sources,
    data: &[u8],
    timer: &mut Timer,
) -> Option<(Types, Vec<Mir>)> {
    let split = u64::from_le_bytes(*data.first_chunk()?) as usize;
    let (index, mir) = data.split_at_checked(split)?;
    if index.get(8..40)? != sources.input_key(false).as_bytes() {
        return None;
    }
    // Deserializing the MIR graph is independent of name resolution and
    // checking edited bodies. Keep small snapshots on the calling thread.
    let load = || bincode::options().deserialize::<Vec<Mir>>(mir).ok();
    if mir.len() < 1024 * 1024 {
        return replay(sources, index, timer, load);
    }
    std::thread::scope(|scope| {
        let task = std::thread::Builder::new().spawn_scoped(scope, load).ok();
        replay(sources, index, timer, || match task {
            Some(task) => task.join().ok()?,
            None => load(),
        })
    })
}

fn replay(
    sources: &Sources,
    index: &[u8],
    timer: &mut Timer,
    load: impl FnOnce() -> Option<Vec<Mir>>,
) -> Option<(Types, Vec<Mir>)> {
    let Snapshot {
        files,
        headers,
        checked,
        universe,
        mut types,
    }: Snapshot<Types> = bincode::options().deserialize(index.get(40..)?).ok()?;
    if files.len() != sources.files.len() {
        return None;
    }
    let mut checked: Types = bincode::options().deserialize(checked).ok()?;
    let mut dirty = HashSet::new();
    let mut changed = 0;
    let mut items: Vec<_> = headers
        .into_iter()
        .map(|h| (h.editable, h.declaration()))
        .collect();
    let mut base = 0;
    // Resolved visibility is indexed by absolute offset. Give edits a disjoint
    // span namespace after the baseline. Errors are re-run on fresh source.
    let extra = files.iter().map(|s| s.len() + 1).sum::<usize>();
    for (file, old) in files.iter().enumerate() {
        let start = sources.files[file].0;
        let new = sources.location(start).1;
        let offset = base;
        base += old.len() + 1;
        if *old == new {
            continue;
        }
        changed += 1;
        let ends = items
            .iter()
            .enumerate()
            .filter(|(_, (editable, f))| *editable && f.body.end.file as usize == file)
            .map(|(id, (_, f))| (f.body.end.start - offset, id))
            .collect();
        let patches = edits(old, new, &ends)?;
        let mut tokens = crate::lex::lex(new).ok()?;
        for t in &mut tokens {
            t.span.file = file as u32;
            t.span.start += extra + start;
            t.span.end += extra + start;
        }
        crate::config::select(&mut tokens, true, |_| false).ok()?;
        let vis = crate::imports::resolve(&mut tokens, &sources.scopes).ok()?;
        checked.visibility.qualified.extend(vis.qualified);
        checked.visibility.dotted_modules.extend(vis.dotted_modules);
        checked
            .visibility
            .function_values
            .extend(vis.function_values);
        for (id, begin, end) in patches {
            let i = tokens
                .binary_search_by_key(&(extra + start + begin), |t| t.span.start)
                .ok()?;
            let j = tokens
                .binary_search_by_key(&(extra + start + end), |t| t.span.start)
                .ok()?;
            let mut body = tokens[i..=j].to_vec();
            body.push(*tokens.last()?);
            // Replay literal allocation at its original position, including
            // the chunks created by format expansion. Never renumber another
            // function's literals.
            let n = checked.literals.len();
            let slots = checked
                .body_literals
                .get(&items[id].1.body.end.start)
                .cloned()
                .unwrap_or(n..n);
            let tail = checked.literals.split_off(slots.start);
            items[id].1.body = crate::parse::body(body, &mut checked).ok()?;
            if checked.literals.len() != slots.end {
                return None;
            }
            types.literals[slots.clone()].clone_from_slice(&checked.literals[slots.clone()]);
            checked.literals.extend(tail.into_iter().skip(slots.len()));
            if checked.closures.len() != types.closures.len() {
                return None;
            }
            dirty.insert(id);
        }
    }
    timer.mark("module cache");
    let solver = crate::traits::Solver::default();
    let templates = crate::typed::check(
        items.into_iter().map(|(_, f)| f).collect(),
        &checked,
        &solver,
        &sources.scopes,
        Some(&dirty),
        None,
    )
    .ok()?;
    // A generated closure definition has no source header to replay.
    if dirty.iter().any(|&i| {
        templates[i]
            .sites
            .iter()
            .any(|s| matches!(s, crate::typed::Site::Closure(_)))
    }) {
        return None;
    }
    if !checked.same_interners(&types) {
        return None;
    }
    timer.mark("incremental type check");
    let updates = universe.specialize(&mut types, &templates, &dirty)?;
    let mut module = load()?;
    timer.mark("MIR cache load");
    for (id, f) in updates {
        let mut m = crate::lower::lower(f, &types);
        if calls(&m).ne(calls(&module[id])) {
            return None;
        }
        let plan = crate::flow::analyze_cached(&m).ok()?;
        crate::flow::elaborate(&mut m, plan, false);
        module[id] = m;
    }
    crate::mobility::check(&module, &types).ok()?;
    crate::verify::verify_types(&module, &types).ok()?;
    timer.mark("incremental MIR");
    if timer.enabled {
        eprintln!(
            "frontend cache: {} modules reused, {} changed; {} typed bodies reused, {} checked; {} MIR reused, {} lowered",
            files.len() - changed,
            changed,
            templates.len() - checked.deferred.len() - dirty.len(),
            dirty.len(),
            module.len() - dirty.len(),
            dirty.len()
        );
    }
    Some((types, module))
}

impl Types {
    fn same_interners(&self, concrete: &Self) -> bool {
        self.elements.prefix_of(&concrete.elements)
            && self.apps.prefix_of(&concrete.apps)
            && concrete
                .c_functions
                .borrow()
                .starts_with(&self.c_functions.borrow())
            && concrete.literals.starts_with(&self.literals)
    }
}
