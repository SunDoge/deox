//! Instantiate typed bodies. No lookup by source names or body type checking here.
use crate::{syntax::*, typed::*};
use std::collections::{HashMap, VecDeque};
// A callback retains the lexical instance that owns its captures and call
// sites. Expand its original body at each invocation, never clone a tree
// that already contains recursively expanded callbacks.
struct Lambda<'a> {
    params: Vec<Local>,
    body: Body,
    owner: &'a Instance<'a>,
}
#[derive(Clone)]
struct Instance<'a> {
    offset: usize,
    callback: Option<&'a Lambda<'a>>,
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
    queue: VecDeque<Instance<'static>>,
    locals: Vec<Ty>,
    expansions: usize,
    ct: crate::comptime::State,
}
pub fn collect(templates: &[Typed], types: &mut Types, timings: bool) -> Result<Vec<Typed>> {
    let mut cx = Collector {
        types,
        templates,
        layouts: HashMap::new(),
        fresh: vec![],
        bad_array: None,
        layout_depth: 0,
        limit: None,
        bad_move: None,
        functions: HashMap::new(),
        queue: VecDeque::new(),
        locals: vec![],
        expansions: 0,
        ct: Default::default(),
    };
    for (i, t) in templates.iter().enumerate() {
        if !t.generic && !t.trailing {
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
        for t in f
            .locals
            .iter_mut()
            .chain(&mut f.sig.params)
            .chain([&mut f.sig.ret])
        {
            *t = cx.concrete(*t, &instance.args)
        }
        cx.locals = std::mem::take(&mut f.locals);
        for attr in &template.attrs {
            if cx
                .ct
                .constant(cx.types, templates, &template.sites, &instance.args, attr)?
                != Value::Bool(true)
            {
                return Err(attr.span.error("E0601 compile-time assertion failed"));
            }
        }
        cx.block(&mut f.body, &template.sites, &instance)?;
        f.locals = std::mem::take(&mut cx.locals);
        if let Some(span) = cx.bad_move {
            return Err(span.error("E0402 record argument requires Move"));
        }
        if let Some(span) = cx.limit {
            return Err(span.error("E0404 layout expansion limit"));
        }
        if let Some(span) = cx.bad_array {
            return Err(span.error("E0301 array elements must be Copy"));
        }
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
    Ok(out)
}
impl Collector<'_> {
    fn request(&mut self, def: Def, args: Vec<Ty>, depth: usize) -> Result<Def> {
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
        self.queue.push_back(Instance {
            def,
            args,
            depth,
            offset: 0,
            callback: None,
        });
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
                for (name, field) in &self.types.records[id].fields {
                    if matches!(field, Ty::Array(..)) && !self.types.copy(*field) {
                        self.bad_array = Some(name.1);
                    }
                }
                self.layout_depth -= 1;
                Ty::Struct(id)
            }
            Ty::Ref(i, m) | Ty::Slice(i, m) => {
                let elem = self.concrete(self.types.elem(i), &[]);
                let j = self.types.intern(elem);
                if matches!(t, Ty::Ref(..)) {
                    Ty::Ref(j, m)
                } else {
                    Ty::Slice(j, m)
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
            if let Stmt::Let(l, ..) | Stmt::Set(l, _) = s {
                l.0 += inst.offset
            }
            match s {
                Stmt::While(c, body) => {
                    self.expr(c, sites, inst)?;
                    self.block(body, sites, inst)?
                }
                Stmt::Jump(..) => (),
                Stmt::Let(_, _, e) | Stmt::Set(_, e) | Stmt::Return(e) | Stmt::Discard(e) => {
                    self.expr(e, sites, inst)?
                }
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
                    | Builtin::FieldSize(..)
                    | Builtin::Eval
                    | Builtin::Size(_)
                    | Builtin::Property(..)
                    | Builtin::Same(..),
                _
            )
        ) {
            e.kind =
                Kind::Lit(
                    self.ct
                        .constant(self.types, self.templates, sites, &inst.args, e)?,
                );
            return Ok(());
        }
        e.info = self.concrete(e.info, &inst.args);
        match &mut e.kind {
            Kind::Try(body, _) => self.block(body, sites, inst)?,
            Kind::Question(value, _) => self.expr(value, sites, inst)?,
            Kind::Match(value, arms) => {
                self.expr(value, sites, inst)?;
                for arm in arms {
                    if let Some(l) = &mut arm.binding {
                        l.0 += inst.offset;
                    }
                    self.block(&mut arm.body, sites, inst)?
                }
            }
            Kind::Call(id, args, _) => {
                let (def, bindings) =
                    self.ct
                        .resolve(self.types, self.templates, sites, &inst.args, *id, e.span)?;
                if self.templates[def.0].trailing {
                    let Some(Expr {
                        kind: Kind::Lambda(mut params, body),
                        ..
                    }) = args.pop()
                    else {
                        return Err(e.span.error("E0801 missing lambda"));
                    };
                    for l in &mut params {
                        l.0 += inst.offset
                    }
                    for a in args.iter_mut() {
                        self.expr(a, sites, inst)?
                    }

                    let host = &self.templates[def.0];
                    self.expansions += 1;
                    if inst.depth >= 32
                        || self.expansions > 4096
                        || self.locals.len() + host.locals.len() > 65536
                    {
                        return Err(e.span.error("E0802 trailing expansion limit"));
                    }
                    // The caller supplies the result slot. In particular, init
                    // must not allocate an unused stack copy of a large T.
                    let offset = self.locals.len() - 1;
                    for &ty in &host.locals[1..] {
                        let t = self.concrete(ty, &bindings);
                        self.locals.push(t);
                    }
                    let nested = Instance {
                        def,
                        args: bindings,
                        depth: inst.depth + 1,
                        offset,
                        callback: Some(&Lambda {
                            params,
                            body,
                            owner: inst,
                        }),
                    };
                    let mut host_body = host.body.clone();
                    self.block(&mut host_body, &host.sites, &nested)?;
                    let values = std::mem::take(args)
                        .into_iter()
                        .enumerate()
                        .map(|(i, a)| (Local(offset + i + 1), a))
                        .collect();
                    e.kind = Kind::Inline(values, host_body);
                } else {
                    *id = self.request(def, bindings, inst.depth + 1)?;
                    for a in args {
                        self.expr(a, sites, inst)?
                    }
                }
            }
            Kind::Builtin(Builtin::Fields(t), args) => {
                let t = self.types.subst(*t, &inst.args);
                let count = self.types.reflected_fields(t, e.span)?.len();
                self.expansions += count;
                if self.expansions > 4096 {
                    return Err(e.span.error("E0603 field expansion limit"));
                }
                let Kind::Inline(_, body) = &args[0].kind else {
                    unreachable!()
                };
                let mut stmts = Vec::with_capacity(count);
                for i in 0..count {
                    let mut iteration = inst.clone();
                    iteration.args.push(Ty::Const(Value::Int(i as i32)));
                    let mut block = body.clone();
                    self.block(&mut block, sites, &iteration)?;
                    stmts.push(Stmt::Discard(Expr {
                        kind: Kind::Inline(vec![], block),
                        span: e.span,
                        info: Ty::Unit,
                    }));
                }
                e.kind = Kind::Inline(
                    vec![],
                    Block {
                        stmts,
                        tail: None,
                        end: e.span,
                    },
                );
            }
            Kind::Builtin(Builtin::FieldName(t, slot), _) => {
                let t = self.types.subst(*t, &inst.args);
                let Ty::Const(Value::Int(i)) = inst.args[*slot] else {
                    unreachable!()
                };
                let bytes = self.types.reflected_fields(t, e.span)?[i as usize]
                    .0
                    .0
                    .as_bytes()
                    .to_vec();
                let id = self.types.literals.len();
                self.types.literals.push(bytes);
                e.kind = Kind::Builtin(Builtin::Text(id), vec![]);
            }
            Kind::Builtin(op, args) => {
                if let Builtin::Heap(_, t) = op {
                    *t = self.concrete(*t, &inst.args)
                }
                for a in args {
                    self.expr(a, sites, inst)?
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
            Kind::Read(l) => l.0 += inst.offset,
            Kind::Invoke(args) => {
                for arg in args.iter_mut() {
                    self.expr(arg, sites, inst)?;
                }
                let lambda = inst
                    .callback
                    .as_ref()
                    .ok_or_else(|| e.span.error("E0801 missing callback"))?;
                self.expansions += 1;
                if self.expansions > 4096 {
                    return Err(e.span.error("E0802 trailing expansion limit"));
                }
                let values = lambda
                    .params
                    .iter()
                    .copied()
                    .zip(std::mem::take(args))
                    .collect();
                let mut body = lambda.body.clone();
                let owner = lambda.owner;
                self.block(&mut body, &self.templates[owner.def.0].sites, owner)?;
                e.kind = Kind::Inline(values, body);
            }
            Kind::Inline(..) | Kind::Lambda(..) => unreachable!(),
            Kind::Lit(_) => (),
        }
        Ok(())
    }
}
