//! Instantiate typed bodies. No lookup by source names or body type checking here.
use crate::{syntax::*, typed::*};
use std::collections::{HashMap, VecDeque};
#[derive(Clone)]
struct Instance {
    def: Def,
    args: Vec<Ty>,
    depth: usize,
}
struct Collector<'a> {
    types: &'a mut Types,
    templates: &'a [Typed],
    layouts: HashMap<Ty, usize>,
    fresh: Vec<(Ty, usize)>,
    bad_array: Option<Span>,
    layout_depth: usize,
    limit: Option<Span>,
    bad_move: Option<Span>,
    functions: HashMap<(usize, Vec<Ty>), Def>,
    queue: VecDeque<Instance>,
    expansions: usize,
    ct: crate::comptime::State,
}
#[derive(serde::Serialize, serde::Deserialize, Default)]
pub(crate) struct Universe {
    layouts: HashMap<Ty, usize>,
    functions: HashMap<(usize, Vec<Ty>), Def>,
}

pub fn collect(
    templates: &[Typed],
    types: &mut Types,
    all: bool,
    timings: bool,
    snapshot: Option<&mut Universe>,
) -> Result<Vec<Typed>> {
    let mut cx = Collector::new(types, templates, Universe::default());
    for (i, t) in templates.iter().enumerate() {
        // Start with externally visible and implicit entries. Explicit calls
        // are requested after resolving the trait and selecting comptime arms.
        let root = all
            || t.sig.name == "main"
            || t.hook
            || cx.types.tests.contains(&t.sig.name)
            || cx.types.exports.contains(&t.sig.name)
            || cx.types.coroutines.contains_key(&t.sig.name);
        if root && !t.generic && !cx.types.deferred.contains(&t.span.start) {
            cx.request(Def(i), vec![], 0)?;
        }
    }
    for r in &mut cx.types.records {
        if r.arity == 0
            && let Some(d) = r.hook
        {
            r.hook = Some(cx.functions[&(d, vec![])].0)
        }
    }
    let first_layout = cx.types.records.len();
    for i in 0..first_layout {
        if cx.types.records[i].arity == 0 {
            let mut fields = cx.types.records[i].fields.clone();
            for (_, t) in &mut fields {
                *t = cx.concrete(*t, &[])
            }
            cx.types.records[i].fields = fields;
        }
    }
    let mut out = vec![];
    while let Some(instance) = cx.queue.pop_front() {
        let template = &templates[instance.def.0];
        let mut f = template.instantiate();
        if f.generic {
            f.sig.name = format!("{}.{}", f.sig.name, out.len())
        }
        if f.generic && cx.types.imports.contains(&template.sig.name) {
            let mut import = CallbackImport {
                symbol: template.sig.name.clone(),
                functions: Default::default(),
            };
            for (i, &ty) in template.sig.params.iter().enumerate() {
                if let Ty::Param(p) = ty {
                    let (def, bindings) =
                        crate::comptime::closure_target(cx.types, instance.args[p], template.span)?;
                    let target = cx.request(def, bindings, instance.depth + 1)?;
                    import.functions.insert(i, target.0);
                }
            }
            cx.types.callback_imports.insert(f.sig.name.clone(), import);
            cx.types.externals.insert(f.sig.name.clone());
        }
        cx.specialize_body(&mut f, template, &instance)?;
        // Layout IDs are allocated in discovery order. Only visit new ones.
        let mut fresh = std::mem::take(&mut cx.fresh);
        for (t, layout) in fresh.drain(..) {
            if let Some((imp, args)) = cx.types.implementation("Drop", t)
                && crate::traits::Solver::default()
                    .prove(cx.types, &vec![], "Drop", t)
                    .is_ok()
            {
                let hook = Def(imp.methods["drop"]);
                cx.types.records[layout].hook = Some(cx.request(hook, args, instance.depth + 1)?.0)
            }
        }
        cx.fresh = fresh;

        out.push(f)
    }
    if timings {
        cx.ct.report()
    }
    if let Some(slot) = snapshot {
        slot.layouts = cx.layouts;
        slot.functions = cx.functions;
    }
    Ok(out)
}

// Only reuse a closed set of specializations. New requests, layouts and
// compile-time evaluation require the original templates and a fresh build.
impl Universe {
    pub(crate) fn specialize(
        self,
        types: &mut Types,
        templates: &[Typed],
        dirty: &std::collections::HashSet<usize>,
    ) -> Option<Vec<(usize, Typed)>> {
        let mut cx = Collector::new(types, templates, self);
        let mut out = vec![];
        for &def in dirty {
            let id = cx.functions.get(&(def, vec![]))?.0;
            let instance = Instance {
                def: Def(def),
                args: vec![],
                depth: 0,
            };
            let template = &templates[def];
            let mut f = template.instantiate();
            cx.specialize_body(&mut f, template, &instance).ok()?;
            if !cx.fresh.is_empty()
                || !cx.queue.is_empty()
                || cx.expansions != 0
                || cx.ct.steps != 0
            {
                return None;
            }
            out.push((id, f));
        }
        Some(out)
    }
}
impl<'a> Collector<'a> {
    fn new(types: &'a mut Types, templates: &'a [Typed], universe: Universe) -> Self {
        Self {
            types,
            templates,
            layouts: universe.layouts,
            fresh: vec![],
            bad_array: None,
            layout_depth: 0,
            limit: None,
            bad_move: None,
            functions: universe.functions,
            queue: VecDeque::new(),
            expansions: 0,
            ct: Default::default(),
        }
    }

    fn specialize_body(
        &mut self,
        f: &mut Typed,
        template: &Typed,
        instance: &Instance,
    ) -> Result<()> {
        for t in f
            .locals
            .iter_mut()
            .chain(&mut f.sig.params)
            .chain([&mut f.sig.ret])
        {
            *t = self.concrete(*t, &instance.args)
        }
        for attr in &template.attrs {
            if self.ct.constant(
                self.types,
                self.templates,
                &template.sites,
                &instance.args,
                attr,
            )? != Value::Bool(true)
            {
                return Err(attr.span.error("E0601 compile-time assertion failed"));
            }
        }
        self.block(&mut f.body, &template.sites, instance)?;
        if let Some(span) = self.bad_move {
            return Err(span.error("E0402 record argument requires Move"));
        }
        if let Some(span) = self.limit {
            return Err(span.error("E0404 layout expansion limit"));
        }
        if let Some(span) = self.bad_array {
            return Err(span.error("E0301 array elements must be Copy"));
        }

        Ok(())
    }

    fn request(&mut self, def: Def, args: Vec<Ty>, depth: usize) -> Result<Def> {
        if self
            .types
            .deferred
            .contains(&self.templates[def.0].span.start)
        {
            return Err(self.templates[def.0]
                .span
                .error("E0101 missing function dependency"));
        }
        // Non-generic calls do not grow specialization depth.
        let depth = if self.templates[def.0].generic {
            depth
        } else {
            0
        };
        let key = (def.0, args);
        if let Some(id) = self.functions.get(&key) {
            return Ok(*id);
        }
        let args = &key.1;
        let mut budget = 8192;
        if depth >= 64
            || self.functions.len() >= 16384
            || args.iter().any(|t| !self.types.bounded(*t, &mut budget, 0))
        {
            return Err(self.templates[def.0]
                .span
                .error("E0404 instance expansion limit"));
        }
        let id = Def(self.functions.len());
        let args = args.clone();
        self.functions.insert(key, id);
        self.queue.push_back(Instance { def, args, depth });
        Ok(id)
    }
    fn concrete(&mut self, t: Ty, args: &[Ty]) -> Ty {
        let t = self.types.subst(t, args);
        match t {
            Ty::App(i, _) => {
                if let Some(id) = self.layouts.get(&t) {
                    return Ty::Struct(*id);
                }
                if self.layout_depth >= 64 || self.limit.is_some() || self.layouts.len() > 16384 {
                    self.limit = Some(self.types.records[i].name.1);
                    return Ty::Unit;
                }
                self.layout_depth += 1;
                let args = self.types.args(t);
                let id = self.types.records.len();
                if let Some(&kind) = self.types.storage.get(&i) {
                    self.types.storage.insert(id, kind);
                }
                if self.types.fixed.contains(&i) {
                    self.types.fixed.insert(id);
                }
                if self
                    .types
                    .move_bounds
                    .get(&i)
                    .is_some_and(|bounds| bounds.iter().any(|&n| !self.types.movable(args[n])))
                {
                    self.bad_move = Some(self.types.records[i].name.1);
                }
                self.layouts.insert(t, id);
                self.fresh.push((t, id));
                let r = &self.types.records[i];
                let name = Name(format!("{}.{}", r.name.0, id), r.name.1);
                let fields = r.fields.clone();
                self.types.records.push(Record {
                    enumeration: r.enumeration,
                    name,
                    fields: vec![],
                    copy: self.types.copy(t),
                    arity: 0,
                    hook: None,
                });
                let concrete = fields
                    .into_iter()
                    .map(|(name, t)| (name, self.concrete(t, &args)))
                    .collect();
                self.types.records[id].fields = concrete;
                if self.types.optional_pointer(t).is_some() {
                    let payload = self.types.records[id].fields[2].1;
                    self.types.nullable.insert(id, payload);
                }
                for (name, field) in &self.types.records[id].fields {
                    if matches!(field, Ty::Array(..)) && !self.types.copy(*field) {
                        self.bad_array = Some(name.1);
                    }
                }
                self.layout_depth -= 1;
                Ty::Struct(id)
            }
            Ty::CFunction(i) => {
                let (mut sig, span) = self.types.c_functions.borrow()[i].clone();
                for t in sig.params.iter_mut().chain([&mut sig.ret]) {
                    *t = self.concrete(*t, &[]);
                }
                Ty::CFunction(self.types.intern_c_function(sig, span))
            }
            Ty::Ptr(i, m) | Ty::Ref(i, m) | Ty::Slice(i, m) => {
                let elem = self.concrete(self.types.elem(i), &[]);
                let j = self.types.intern(elem);
                match t {
                    Ty::Ptr(..) => Ty::Ptr(j, m),
                    Ty::Ref(..) => Ty::Ref(j, m),
                    _ => Ty::Slice(j, m),
                }
            }
            Ty::Array(i, n) => {
                let elem = self.concrete(self.types.elem(i), &[]);
                Ty::Array(self.types.intern(elem), n)
            }
            _ => t,
        }
    }
    fn block(&mut self, b: &mut Body, sites: &[Site], inst: &Instance) -> Result<()> {
        for s in &mut b.stmts {
            match s {
                Stmt::While(c, body) => {
                    self.expr(c, sites, inst)?;
                    self.block(body, sites, inst)?
                }
                Stmt::Jump(..) => (),
                Stmt::Let(_, _, e)
                | Stmt::Set(_, e)
                | Stmt::Return(e)
                | Stmt::BlockExpr(e)
                | Stmt::Discard(e) => self.expr(e, sites, inst)?,
            }
        }
        if let Some(e) = &mut b.tail {
            self.expr(e, sites, inst)?
        }
        Ok(())
    }
    fn expr(&mut self, e: &mut ExprT, sites: &[Site], inst: &Instance) -> Result<()> {
        if matches!(
            e.kind,
            Kind::Builtin(
                Builtin::Param(_)
                    | Builtin::Number(..)
                    | Builtin::Decimal(..)
                    | Builtin::FieldSize(..)
                    | Builtin::Eval
                    | Builtin::Size(_)
                    | Builtin::Property(..)
                    | Builtin::Same(..),
                _
            )
        ) {
            let value = self
                .ct
                .constant(self.types, self.templates, sites, &inst.args, e)?;
            e.kind = Kind::Lit(value);
            e.info = value.ty();
            return Ok(());
        }
        e.info = self.concrete(e.info, &inst.args);
        match &mut e.kind {
            Kind::Try(body, _) => self.block(body, sites, inst)?,
            Kind::Question(value, _) | Kind::Is(value, _) => self.expr(value, sites, inst)?,
            Kind::Match(value, arms) => {
                self.expr(value, sites, inst)?;
                for arm in arms {
                    self.block(&mut arm.body, sites, inst)?
                }
            }
            Kind::Call(id, args, _) => {
                let (def, bindings) =
                    self.ct
                        .resolve(self.types, self.templates, sites, &inst.args, *id, e.span)?;
                // Fn can satisfy an FnMut parameter. The concrete call
                // then needs only a shared borrow of the environment.
                if matches!(sites[id.0], Site::Closure(_))
                    && matches!(self.templates[def.0].sig.params[0], Ty::Ref(_, false))
                    && let Ty::Ref(elem, true) = args[0].info
                    && let Kind::Builtin(op, _) = &mut args[0].kind
                {
                    *op = match op {
                        Builtin::Borrow(_) => Builtin::Borrow(false),
                        Builtin::Reborrow(_) => Builtin::Reborrow(false),
                        _ => unreachable!("closure receiver requires a borrow"),
                    };
                    args[0].info = Ty::Ref(elem, false);
                }
                *id = self.request(def, bindings, inst.depth + 1)?;
                for a in args {
                    self.expr(a, sites, inst)?
                }
            }
            Kind::Builtin(Builtin::Fields { owner: t, .. }, args) => {
                let t = self.types.subst(*t, &inst.args);
                let count = self.types.reflected_fields(t, e.span)?.len();
                self.expansions += count;
                if self.expansions > 4096 {
                    return Err(e.span.error("E0603 field expansion limit"));
                }
                let Kind::Inline(body) = &args[0].kind else {
                    unreachable!()
                };
                let mut stmts = Vec::with_capacity(count);
                for i in 0..count {
                    let mut iteration = inst.clone();
                    iteration.args.push(Ty::Const(Value::Int(i as i32)));
                    let mut block = body.clone();
                    self.block(&mut block, sites, &iteration)?;
                    stmts.push(Stmt::Discard(Expr {
                        kind: Kind::Inline(block),
                        span: e.span,
                        info: Ty::Unit,
                    }));
                }
                e.kind = Kind::Inline(Block {
                    stmts,
                    tail: None,
                    end: e.span,
                });
            }
            Kind::Builtin(Builtin::FieldName(t, slot), _) => {
                let t = self.types.subst(*t, &inst.args);
                let (i, attr) = match *slot {
                    FieldIndex::Attribute(i, k) => (i, Some(k)),
                    FieldIndex::Known(i) => (i, None),
                    FieldIndex::Slot(n) => {
                        let Ty::Const(Value::Int(i)) = inst.args[n] else {
                            unreachable!()
                        };
                        (i as usize, None)
                    }
                };
                let field = &self.types.reflected_fields(t, e.span)?[i].0;
                let bytes = if let Some(k) = attr {
                    self.types.field_attrs[&field.1.start][k]
                        .value
                        .clone()
                        .unwrap()
                } else {
                    field.0.as_bytes().to_vec()
                };
                let id = self.types.literals.len();
                self.types.literals.push(bytes);
                e.kind = Kind::Builtin(Builtin::Text(id), vec![]);
            }
            Kind::Builtin(Builtin::CAddress(index, target), _) => {
                let Ty::CFunction(id) = e.info else {
                    unreachable!()
                };
                *index = id;
                let f = &self.templates[*target];
                let closure = f.sig.name.starts_with("closure.");
                let args = if f.generic { inst.args.clone() } else { vec![] };
                *target = self.request(Def(*target), args, inst.depth + 1)?.0;
                if closure {
                    self.types.c_trampolines.insert(*target);
                }
            }
            Kind::Builtin(op, args) => {
                if let Builtin::Heap(_, t) | Builtin::Pointer(crate::ffi::Pointer::Cast(t)) = op {
                    *t = self.concrete(*t, &inst.args)
                }
                for a in args.iter_mut() {
                    self.expr(a, sites, inst)?
                }
                if !inst.args.is_empty()
                    && (matches!(op, Builtin::Pointer(_))
                        || matches!(op, Builtin::Reborrow(_))
                            && matches!(args[0].info, Ty::Ptr(..)))
                {
                    op.result(&args.iter().map(|a| a.info).collect::<Vec<_>>(), self.types)
                        .map_err(|msg| e.span.error(format!("E0504 {msg}")))?;
                }
            }
            Kind::Field(base, ..) | Kind::Trace(base) => self.expr(base, sites, inst)?,
            Kind::Construct(id, fields) => {
                if let Ty::Struct(i) = e.info {
                    *id = i
                }
                for (_, v) in fields {
                    self.expr(v, sites, inst)?
                }
            }
            Kind::Binary(_, l, r) => {
                self.expr(l, sites, inst)?;
                self.expr(r, sites, inst)?
            }
            Kind::If(c, y, n) => {
                // Select before requesting either arm, including recursive specializations.
                if let Kind::Builtin(Builtin::Eval, values) = &c.kind {
                    let yes = self.ct.constant(
                        self.types,
                        self.templates,
                        sites,
                        &inst.args,
                        &values[0],
                    )? == Value::Bool(true);
                    c.kind = Kind::Builtin(Builtin::Chosen(yes), vec![]);
                    self.block(if yes { y } else { n }, sites, inst)?
                } else {
                    self.expr(c, sites, inst)?;
                    self.block(y, sites, inst)?;
                    self.block(n, sites, inst)?
                }
            }
            Kind::Read(_) => (),
            Kind::Inline(body) => self.block(body, sites, inst)?,
            Kind::Lambda(..) => unreachable!(),
            Kind::Lit(_) => (),
        }
        Ok(())
    }
}
