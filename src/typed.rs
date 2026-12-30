use crate::{syntax::*, traits::Solver};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy)]
pub struct Local(pub usize);

#[derive(Debug, Clone, Copy)]
pub struct Def(pub usize);

pub type Body = Block<Local, Def, Ty>;

pub type ExprT = Expr<Local, Def, Ty>;

#[derive(Debug, Clone)]
pub struct Sig {
    pub name: String,
    pub params: Vec<Ty>,
    pub ret: Ty,
}

#[derive(Clone)]
pub enum Site {
    Direct(Def, Vec<Ty>, Vec<ExprT>),
    Method(String, String, Ty),
}
struct Signature {
    callback: Option<Callback>,
    id: Def,
    params: Vec<Ty>,
    ret: Ty,
    generics: Generics,
}
fn bindings(count: usize, args: Vec<Ty>, span: Span) -> Result<Vec<Option<Ty>>> {
    if args.is_empty() {
        Ok(vec![None; count])
    } else if args.len() == count {
        Ok(args.into_iter().map(Some).collect())
    } else {
        Err(span.error("E0401 type argument count"))
    }
}
fn finish(vars: Vec<Option<Ty>>, span: Span) -> Result<Vec<Ty>> {
    vars.into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| span.error("E0401 specify type arguments explicitly"))
}
#[derive(Clone)]
pub struct Typed {
    pub trailing: bool,
    pub attrs: Vec<ExprT>,
    pub constant: bool,

    pub sites: Vec<Site>,
    pub generic: bool,
    pub env: Generics,
    pub span: Span,
    pub hook: bool,
    pub sig: Sig,
    pub locals: Vec<Ty>,
    pub body: Body,
}

impl Typed {
    // Specialization mutates the body and storage types only. Keep site
    // expressions, constraints and assertions on the shared template.
    pub fn instantiate(&self) -> Self {
        Self {
            trailing: self.trailing,
            attrs: vec![],
            constant: self.constant,
            sites: vec![],
            generic: self.generic,
            env: vec![],
            span: self.span,
            hook: self.hook,
            sig: self.sig.clone(),
            locals: self.locals.clone(),
            body: self.body.clone(),
        }
    }
}
fn validate(types: &Types, i: usize, marks: &mut [u8], depth: usize) -> Result<()> {
    let r = &types.records[i];
    if marks[i] == 1 || depth >= 96 {
        return Err(r
            .name
            .1
            .error("E0203 recursive or excessively nested layout"));
    }
    if marks[i] == 2 {
        return Ok(());
    }
    marks[i] = 1;
    for (n, t) in &r.fields {
        if r.copy {
            let imp = &types.implementations[&("Copy".into(), Ty::Struct(i))];
            let args = imp
                .permutation
                .iter()
                .map(|i| Ty::Param(*i))
                .collect::<Vec<_>>();
            *types.env.borrow_mut() = imp.generics.clone();
            let ok = types.copy(types.subst(*t, &args));
            types.env.borrow_mut().clear();
            if !ok {
                return Err(n.1.error("E0203 field is not Copy"));
            }
        }
        let mut inner = *t;
        while let Ty::Array(id, _) = inner {
            inner = types.elem(id);
            if !types.free(inner) && !types.copy(inner) {
                return Err(n.1.error("E0301 array elements must be Copy"));
            }
        }
        if let Some(j) = inner.head() {
            validate(types, j, marks, depth + 1)?
        }
    }
    marks[i] = 2;
    Ok(())
}
pub fn check(items: Vec<Function>, types: &Types, solver: &Solver) -> Result<Vec<Typed>> {
    types.validate_impls(&items)?;
    let mut marks = vec![0; types.records.len()];
    for i in 0..marks.len() {
        validate(types, i, &mut marks, 0)?
    }
    let mut defs = HashMap::new();
    for (i, f) in items.iter().enumerate() {
        if types.lifetime && matches!(f.name.0.as_str(), "dx_borrow" | "dx_expire" | "dx_access") {
            return Err(f.name.1.error("E0107 reserved lifetime runtime symbol"));
        }
        if !types.storage.is_empty()
            && (Heap::named(&f.name.0).is_some()
                || matches!(f.name.0.as_str(), "malloc" | "calloc" | "realloc" | "free"))
        {
            return Err(f.name.1.error("E1001 reserved memory operation"));
        }
        if Builtin::named(&f.name.0).is_some()
            || types.record(&f.name.0).is_some()
            || types.trace && f.name.0 == "trace"
        {
            return Err(f.name.1.error("E0107 duplicate constructor or trace"));
        }
        if let Some(cb) = &f.callback
            && (Builtin::named(&cb.name.0).is_some()
                || types.record(&cb.name.0).is_some()
                || matches!(cb.name.0.as_str(), "size_of" | "same_type")
                || types.trace && cb.name.0 == "trace")
        {
            return Err(cb
                .name
                .1
                .error("E0801 callback name conflicts with a built-in or constructor"));
        }
        if defs
            .insert(
                f.name.0.clone(),
                Signature {
                    callback: f.callback.clone(),
                    id: Def(i),
                    params: f.params.iter().map(|p| p.1).collect(),
                    ret: f.ret,
                    generics: f.generics.clone(),
                },
            )
            .is_some()
        {
            return Err(f.name.1.error("E0107 duplicate function"));
        }
        if f.name.0 == "main"
            && (!f.generics.is_empty() || !f.params.is_empty() || f.ret != Ty::I32)
        {
            return Err(f.name.1.error("E0108 expected fn main() -> i32"));
        }
    }
    if !defs.contains_key("main") && types.exports.is_empty() {
        return Err(Span {
            file: 0,
            start: 0,
            end: 0,
        }
        .error("E0108 missing main"));
    }
    items
        .into_iter()
        .map(|f| {
            *types.env.borrow_mut() = f.generics.clone();
            let generic = !f.generics.is_empty();
            if generic {
                solver.bodies.set(solver.bodies.get() + 1)
            }
            let sig = Sig {
                name: f.name.0,
                params: f.params.iter().map(|p| p.1).collect(),
                ret: f.ret,
            };
            let hook = sig.name.starts_with("drop.");
            let mut c = Checker::new(types, solver, &defs, &f.generics, f.ret);
            c.callback = f.callback.as_ref();
            c.asynchronous = types.coroutines.contains_key(&sig.name);
            c.hook = hook;
            let mut attrs = vec![];
            for attr in f.attrs {
                let mark = c.locals.len();
                let a = c.expr(attr)?;
                c.locals.truncate(mark);
                expect(a.info, Ty::Bool, a.span, "E0601 attribute")?;
                attrs.push(a)
            }
            for (n, t) in f.params {
                c.bind(n, false, t)?;
            }
            let (body, ty) = c.block(f.body)?;
            if !types.externals.contains(&sig.name) && ty == Ty::Unit && f.ret != Ty::Unit {
                return Err(body.end.error("E0106 missing result"));
            }
            if !types.externals.contains(&sig.name) {
                expect(
                    ty,
                    f.ret,
                    body.tail.as_ref().map_or(body.end, |e| e.span),
                    "E0109 wrong return type",
                )?;
            }
            Ok(Typed {
                trailing: f.callback.is_some(),
                attrs,
                constant: f.constant,

                env: f.generics.clone(),
                generic,
                sites: c.sites,
                span: f.name.1,
                hook,
                sig,
                locals: c.locals,
                body,
            })
        })
        .collect()
}

impl Types {
    // Recognize the core declarations by both name and payload shape; e.g.
    // an unrelated struct Option<T> must never be interpreted as an enum.
    pub(crate) fn try_parts(&self, t: Ty, s: Span) -> Result<(usize, Vec<Ty>)> {
        let error = || s.error("E0901 expected Result<T,E> or Option<T> from mod core");
        let Ty::App(id, _) = t else {
            return Err(error());
        };
        let r = &self.records[id];
        let args = self.args(t);
        if !r.enumeration || r.fields.len() != 3 {
            return Err(error());
        }
        let field = |i: usize, n: &str, ty: Ty| r.fields[i].0.0 == n && r.fields[i].1 == ty;
        let valid = match (r.name.0.as_str(), args.len()) {
            ("Option", 1) => field(1, "None", Ty::Unit) && field(2, "Some", Ty::Param(0)),
            ("Result", 2) => field(1, "Ok", Ty::Param(0)) && field(2, "Err", Ty::Param(1)),
            _ => false,
        };
        if !valid {
            return Err(error());
        }
        Ok((id, args))
    }
    // Concrete record names are specialized, but variant names and tag
    // positions are unchanged by monomorphization.
    pub(crate) fn try_indices(&self, id: usize) -> (usize, usize) {
        match self.records[id].fields[1].0.0.as_str() {
            "Ok" => (1, 2),
            "None" => (2, 1),
            _ => unreachable!("validated try carrier"),
        }
    }
}

fn unresolved(types: &Types, t: Ty) -> bool {
    match t {
        Ty::Never => true,
        Ty::Ref(i, _) | Ty::Slice(i, _) | Ty::Array(i, _) => unresolved(types, types.elem(i)),
        Ty::App(..) => types.args(t).into_iter().any(|a| unresolved(types, a)),
        _ => false,
    }
}

fn expect(got: Ty, want: Ty, s: Span, msg: &str) -> Result<()> {
    if got == Ty::Never || got == want {
        Ok(())
    } else {
        Err(s.error(format!("{msg}: expected {want:?}, got {got:?}")))
    }
}

struct Checker<'a> {
    fields: Vec<(Name, Ty)>,
    tries: Vec<Option<Ty>>,
    callback: Option<&'a Callback>,
    in_lambda: bool,
    asynchronous: bool,
    types: &'a Types,
    hook: bool,
    loops: usize,
    defs: &'a HashMap<String, Signature>,
    solver: &'a Solver,
    env: &'a Generics,
    sites: Vec<Site>,
    locals: Vec<Ty>,
    scopes: Vec<HashMap<String, (Local, bool)>>,
}

impl ExprT {
    fn coerce_literal(&mut self, ty: Ty) {
        if ty == Ty::Usize
            && let Kind::Lit(Value::Int(n)) = self.kind
            && n >= 0
        {
            self.kind = Kind::Lit(Value::Usize(n as u64));
            self.info = ty;
        }
    }
}
// At type declaration time only scalar operators and parameters are available.
// Restrict the expression before checking it against the incomplete module.
pub(crate) fn predicate(
    expr: Expr<Name, Name, Height>,
    env: &Generics,
    types: &Types,
) -> Result<ExprT> {
    fn scalar(e: &Expr<Name, Name, Height>) -> bool {
        match &e.kind {
            Kind::Read(_) | Kind::Lit(_) => true,
            Kind::Binary(_, l, r) => scalar(l) && scalar(r),
            _ => false,
        }
    }
    if !scalar(&expr) {
        return Err(expr.span.error("E0604 expected scalar type condition"));
    }
    let e = Checker::new(types, &Solver::default(), &HashMap::new(), env, Ty::Bool).expr(expr)?;
    expect(e.info, Ty::Bool, e.span, "E0604 type condition")?;
    Ok(e)
}

impl<'a> Checker<'a> {
    fn new(
        types: &'a Types,
        solver: &'a Solver,
        defs: &'a HashMap<String, Signature>,
        env: &'a Generics,
        ret: Ty,
    ) -> Self {
        Self {
            fields: vec![],
            tries: vec![],
            callback: None,
            in_lambda: false,
            asynchronous: false,
            sites: vec![],
            solver,
            env,
            types,
            hook: false,
            loops: 0,
            defs,
            locals: vec![ret],
            scopes: vec![HashMap::new()],
        }
    }
    fn bind(&mut self, n: Name, m: bool, t: Ty) -> Result<Local> {
        if self
            .env
            .iter()
            .any(|g| g.value.is_some() && g.name.0 == n.0)
        {
            return Err(n.1.error("E0604 binding shadows comptime parameter"));
        }
        if self.fields.iter().any(|(label, _)| label.0 == n.0) {
            return Err(n.1.error("E0604 shadowed field iterator"));
        }
        if self.callback.is_some_and(|cb| cb.name.0 == n.0) {
            return Err(n.1.error("E0801 binding shadows callback"));
        }
        let id = Local(self.locals.len());
        if self
            .scopes
            .last_mut()
            .unwrap()
            .insert(n.0, (id, m))
            .is_some()
        {
            return Err(n.1.error("E0107 duplicate binding"));
        }
        self.locals.push(t);
        Ok(id)
    }

    fn lookup(&self, n: &Name) -> Result<(Local, bool)> {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(&n.0).copied())
            .ok_or_else(|| n.1.error("E0102 undefined local"))
    }

    fn block(&mut self, b: Block<Name, Name, Height>) -> Result<(Body, Ty)> {
        let mut stmts = vec![];
        let mut exited = false;
        for stmt in b.stmts {
            let s = match stmt {
                Stmt::Jump(br, span) => {
                    if self.loops == 0 {
                        return Err(span.error("E0205 jump outside loop"));
                    }
                    exited = true;
                    Stmt::Jump(br, span)
                }
                Stmt::While(cond, b) => {
                    let cond = self.expr(cond)?;
                    expect(cond.info, Ty::Bool, cond.span, "E0104 condition")?;
                    exited |= cond.info == Ty::Never;
                    self.loops += 1;
                    self.scopes.push(HashMap::new());
                    let (b, _) = self.block(b)?;
                    self.loops -= 1;
                    Stmt::While(cond, b)
                }
                Stmt::Let(n, m, e) => {
                    let e = self.expr(e)?;
                    exited |= e.info == Ty::Never;
                    Stmt::Let(self.bind(n, m, e.info)?, m, e)
                }
                Stmt::Set(n, e) => {
                    let (l, m) = self.lookup(&n)?;
                    if !self.types.movable(self.locals[l.0]) {
                        return Err(n.1.error("E0702 cannot overwrite an immovable value"));
                    }
                    if !m {
                        return Err(n.1.error("E0101 immutable binding"));
                    }
                    let e = self.expr(e)?;
                    exited |= e.info == Ty::Never;
                    if matches!(e.kind,Kind::Read(x) if x.0==l.0) && !self.types.copy(e.info) {
                        return Err(e.span.error("E0204 self move"));
                    }
                    expect(e.info, self.locals[l.0], e.span, "E0109 assignment")?;
                    Stmt::Set(l, e)
                }
                Stmt::Return(e) => {
                    if self.in_lambda {
                        return Err(e
                            .span
                            .error("E0802 use a final expression for the lambda result"));
                    }
                    let e = self.expr(e)?;
                    expect(e.info, self.locals[0], e.span, "E0109 wrong return type")?;
                    exited = true;
                    Stmt::Return(e)
                }
                Stmt::Discard(e) => {
                    let e = self.expr(e)?;
                    exited |= e.info == Ty::Never;
                    Stmt::Discard(e)
                }
            };
            stmts.push(s)
        }
        let tail = b.tail.map(|e| self.expr(*e).map(Box::new)).transpose()?;
        let ty = if exited {
            Ty::Never
        } else {
            tail.as_ref().map_or(Ty::Unit, |e| e.info)
        };
        self.scopes.pop();
        Ok((
            Block {
                stmts,
                tail,
                end: b.end,
            },
            ty,
        ))
    }

    fn expr(&mut self, e: Expr<Name, Name, Height>) -> Result<ExprT> {
        self.project(e, false)
    }
    fn builtin(
        &mut self,
        op: Builtin,
        args: Vec<Expr<Name, Name, Height>>,
        span: Span,
    ) -> Result<ExprT> {
        let mut values = vec![];
        for (i, a) in args.into_iter().enumerate() {
            let mut v = self.project(a, i == 0 && op.views_first())?;
            if i == 0
                && (matches!(op, Builtin::Borrow(true))
                    || matches!(
                        op,
                        Builtin::IndexRef(true) | Builtin::Slice(true) | Builtin::SetIndex
                    ) && matches!(v.info, Ty::Array(..)))
            {
                let mut root = &v;
                while let Kind::Field(inner, ..) = &root.kind {
                    root = inner
                }
                let writable = if let Ty::Ref(_, m) = root.info
                    && matches!(v.kind, Kind::Field(..))
                {
                    m
                } else if let Kind::Read(l) = root.kind {
                    self.scopes
                        .iter()
                        .flat_map(|s| s.values())
                        .any(|(id, m)| id.0 == l.0 && *m)
                } else {
                    false
                };
                if !writable {
                    return Err(v.span.error("E0301 expected mutable storage"));
                }
            }
            if i == 0
                && matches!(
                    op,
                    Builtin::IndexRef(_) | Builtin::Slice(_) | Builtin::SetIndex | Builtin::Index
                )
                && matches!(v.info, Ty::Array(..))
                && matches!(v.kind, Kind::Field(..))
            {
                let m = matches!(
                    op,
                    Builtin::IndexRef(true) | Builtin::Slice(true) | Builtin::SetIndex
                );
                v = Expr {
                    span: v.span,
                    info: Ty::Ref(self.types.intern(v.info), m),
                    kind: Kind::Builtin(Builtin::Borrow(m), vec![v]),
                };
            }
            if i > 0
                && matches!(
                    op,
                    Builtin::IndexRef(_) | Builtin::Slice(_) | Builtin::Index | Builtin::SetIndex
                )
                && (i == 1 || matches!(op, Builtin::Slice(_)))
                && matches!(v.kind, Kind::Lit(Value::Int(_)))
            {
                v = Expr {
                    span: v.span,
                    kind: Kind::Builtin(Builtin::Cast(Ty::Usize), vec![v]),
                    info: Ty::Usize,
                }
            }
            values.push(v)
        }
        let info = op
            .result(
                &values.iter().map(|a| a.info).collect::<Vec<_>>(),
                self.types,
            )
            .map_err(|s| span.error(format!("E0301 {op:?}: {s}")))?;
        Ok(Expr {
            kind: Kind::Builtin(op, values),
            span,
            info,
        })
    }
    fn call(
        &mut self,
        n: Name,
        out: Vec<ExprT>,
        explicit: Vec<Ty>,
        span: Span,
        lambda: Option<Expr<Name, Name, Height>>,
    ) -> Result<ExprT> {
        let mut out = out;
        let mut n = n;
        if let Some(cb) = self.callback.filter(|cb| cb.name.0 == n.0) {
            if lambda.is_some() || !explicit.is_empty() || out.len() != cb.params.len() {
                return Err(n.1.error("E0801 callback argument count"));
            }
            for (a, t) in out.iter().zip(&cb.params) {
                expect(a.info, *t, a.span, "E0801 callback argument")?;
            }
            return Ok(Expr {
                kind: Kind::Invoke(out),
                span,
                info: cb.ret,
            });
        }
        if !self.types.coroutines.is_empty() {
            if matches!(n.0.as_str(), "await" | "yield_now") && !self.asynchronous {
                return Err(n.1.error("E0701 suspension outside async fn"));
            }
            if matches!(n.0.as_str(), "poll" | "result" | "await") {
                if out.len() != 1 {
                    return Err(n.1.error("E0701 expected one task"));
                }
                let a = &out[0];
                if n.0 == "await" && self.types.frame(a.info) && matches!(a.kind, Kind::Call(..)) {
                    let v = out.pop().unwrap();
                    out.push(Expr {
                        span: v.span,
                        info: Ty::Ref(self.types.intern(v.info), true),
                        kind: Kind::Builtin(Builtin::Borrow(true), vec![v]),
                    });
                }
                let Ty::Ref(i, _) = out[0].info else {
                    return Err(n.1.error("E0701 expected task reference"));
                };
                let ty = self.types.elem(i);
                if !self.types.frame(ty) {
                    return Err(n.1.error("E0701 expected task reference"));
                }
                n.0 = format!("{}.{}", n.0, ty.head().unwrap());
            }
        }
        let mut key = n.0.as_str();
        let inherent;
        let mut slot = None;
        if key.starts_with('.') || key.contains("::") {
            let mut receiver = out
                .first()
                .ok_or_else(|| n.1.error("E0103 missing receiver"))?
                .info;
            if let Ty::Ref(i, _) = receiver {
                receiver = self.types.elem(i)
            }
            let (qual, method) = if let Some(name) = key.strip_prefix('.') {
                (None, name)
            } else {
                let (q, name) = key.split_once("::").unwrap();
                (Some(q), name)
            };
            inherent = receiver.head().map(|id| format!("method.{id}.{method}"));
            if qual.is_none() && inherent.as_ref().is_some_and(|k| self.defs.contains_key(k)) {
                key = inherent.as_deref().unwrap()
            } else {
                let mut candidates = vec![];
                let mut failure = None;
                for (name, tr) in &self.types.traits {
                    if qual.is_some_and(|q| q != name) {
                        continue;
                    }
                    if let Some(proto) = tr.methods.get(method) {
                        match self.solver.prove(self.types, self.env, name, receiver) {
                            Ok(()) => candidates.push((name, proto)),
                            Err(e) => failure = Some(e),
                        }
                    }
                }
                if candidates.len() > 1 {
                    return Err(n
                        .1
                        .error("E0403 ambiguous method, qualify with Trait::method"));
                }
                let (name, proto) = candidates.pop().ok_or_else(|| {
                    n.1.error(format!(
                        "E0402 {}",
                        failure.unwrap_or_else(|| "unknown method".into())
                    ))
                })?;
                if proto.params.len() != out.len() || !explicit.is_empty() {
                    return Err(n.1.error("E0103 argument count"));
                }
                for (arg, t) in out.iter().zip(&proto.params) {
                    expect(
                        arg.info,
                        self.types.subst(*t, &[receiver]),
                        arg.span,
                        "E0103 argument type",
                    )?
                }
                slot = Some((
                    Site::Method(name.clone(), method.to_owned(), receiver),
                    self.types.subst(proto.ret, &[receiver]),
                ))
            }
        }
        let signature = self.defs.get(key);
        let callback = signature.and_then(|s| s.callback.as_ref());
        if lambda.is_some() != callback.is_some() {
            return Err(n.1.error(if lambda.is_some() {
                "E0801 function requires #[trailing] to accept a lambda"
            } else {
                "E0801 missing trailing lambda"
            }));
        }
        let (site, mut info) = if let Some(resolved) = slot {
            resolved
        } else {
            let signature = signature.ok_or_else(|| n.1.error("E0102 undefined function"))?;
            let count = signature
                .generics
                .iter()
                .take_while(|g| g.position.is_none())
                .count();
            let mut constants = vec![];
            let mut vars = bindings(count, explicit, n.1)?;
            for (v, g) in vars.iter_mut().zip(&signature.generics) {
                if let Some(t) = v {
                    t.check_kind(g.value, self.env, n.1)?;
                }
            }
            for g in &signature.generics[count..] {
                let pos = g.position.unwrap() - constants.len();
                if pos >= out.len() {
                    return Err(n.1.error("E0103 missing comptime argument"));
                }
                let mut arg = out.remove(pos);
                let ty = g.value.unwrap();
                arg.coerce_literal(ty);
                if ty != arg.info {
                    return Err(arg.span.error("E0604 wrong comptime argument type"));
                }
                vars.push(None);
                constants.push(arg);
            }
            if out.len() != signature.params.len() {
                return Err(n.1.error("E0103 argument count"));
            }

            for (a, t) in out.iter().zip(&signature.params) {
                if !self.types.infer(*t, a.info, &mut vars) {
                    return Err(a.span.error("E0103 argument type"));
                }
            }
            if let (Some(cb), Some(raw)) = (callback, lambda) {
                let Kind::Lambda(names, body) = raw.kind else {
                    unreachable!()
                };
                if names.len() != cb.params.len() {
                    return Err(raw.span.error("E0801 lambda parameter count"));
                }
                let known = vars
                    .iter()
                    .map(|v| v.unwrap_or(Ty::Never))
                    .collect::<Vec<_>>();
                self.scopes.push(HashMap::new());
                let mut params = vec![];
                for (name, &t) in names.into_iter().zip(&cb.params) {
                    let ty = self.types.subst(t, &known);
                    if unresolved(self.types, ty) {
                        return Err(name.1.error(
                            "E0801 specify lambda input types with explicit type arguments",
                        ));
                    }
                    params.push(self.bind(name, false, ty)?);
                }
                let loops = std::mem::take(&mut self.loops);
                let outer_tries = std::mem::take(&mut self.tries);
                let nested = std::mem::replace(&mut self.in_lambda, true);
                let (body, ty) = self.block(body)?;
                self.loops = loops;
                self.in_lambda = nested;
                self.tries = outer_tries;
                if !self.types.infer(cb.ret, ty, &mut vars) {
                    return Err(raw.span.error("E0801 lambda result type"));
                }
                out.push(Expr {
                    kind: Kind::Lambda(params, body),
                    span: raw.span,
                    info: Ty::Unit,
                });
            }
            for (slot, arg) in vars[count..].iter_mut().zip(&constants) {
                let known = match arg.kind {
                    Kind::Lit(v) => Ty::Const(v),
                    Kind::Builtin(Builtin::Param(i), _) if i < self.env.len() => Ty::Param(i),
                    _ => Ty::Never,
                };
                if slot.is_some_and(|v| v != known) {
                    return Err(arg.span.error("E0604 conflicting comptime argument"));
                }
                *slot = Some(known);
            }
            let args = finish(vars, n.1)?;
            self.solver
                .bounds(self.types, self.env, &signature.generics, &args)
                .map_err(|s| n.1.error(format!("E0402 {s}")))?;
            let ret = self.types.subst(signature.ret, &args);
            if !constants.is_empty() && unresolved(self.types, ret) && signature.ret != Ty::Never {
                return Err(n
                    .1
                    .error("E0604 dependent result requires literal comptime argument"));
            }
            (Site::Direct(signature.id, args, constants), ret)
        };
        if out.iter().any(|a| a.info == Ty::Never) {
            info = Ty::Never
        }
        let index = self.sites.len();
        self.sites.push(site);
        Ok(Expr {
            kind: Kind::Call(Def(index), out, vec![]),
            info,
            span,
        })
    }
    fn project(&mut self, e: Expr<Name, Name, Height>, projection: bool) -> Result<ExprT> {
        let (kind, ty) = match e.kind {
            Kind::Try(body, annotation) => {
                if let Some(t) = annotation {
                    self.types.try_parts(t, e.span)?;
                }
                self.tries.push(annotation);
                self.scopes.push(HashMap::new());
                let (mut body, success) = self.block(body)?;
                let carrier = match self.tries.pop().unwrap() {
                    Some(t) => t,
                    None if !self.in_lambda
                        && self.types.try_parts(self.locals[0], e.span).is_ok() =>
                    {
                        self.locals[0]
                    }
                    None => return Err(e.span.error(
                        "E0901 cannot infer try type, use try::<Result<T,E>> or try::<Option<T>>",
                    )),
                };
                let (id, mut args) = self.types.try_parts(carrier, e.span)?;
                if annotation.is_some() {
                    expect(success, args[0], body.end, "E0901 try success type")?;
                }
                if success != Ty::Never {
                    args[0] = success;
                }
                let ty = self.types.app(id, args);
                // Construct only on the normal edge. This also leaves return,
                // break and continue targeting the surrounding function/loop.
                if success != Ty::Never {
                    let value = body.tail.take().map(|v| *v).unwrap_or(Expr {
                        kind: Kind::Lit(Value::Unit),
                        span: body.end,
                        info: Ty::Unit,
                    });
                    let (index, _) = self.types.try_indices(id);
                    let tag = Expr {
                        kind: Kind::Lit(Value::Int(index as i32)),
                        info: Ty::I32,
                        span: body.end,
                    };
                    body.tail = Some(Box::new(Expr {
                        span: value.span,
                        info: ty,
                        kind: Kind::Construct(id, vec![(0, tag), (index, value)]),
                    }));
                }
                (Kind::Try(body, None), ty)
            }
            Kind::Question(value, _) => {
                let value = self.expr(*value)?;
                let (id, args) = self.types.try_parts(value.info, e.span)?;
                if self.types.implementation("Drop", value.info).is_some() {
                    return Err(e
                        .span
                        .error("E0901 cannot unwrap an enum with a custom destructor"));
                }
                let function = self.tries.is_empty();
                let target = if let Some(slot) = self.tries.last_mut() {
                    *slot.get_or_insert(value.info)
                } else if self.in_lambda {
                    return Err(e.span.error("E0901 use a try block inside the lambda"));
                } else {
                    self.locals[0]
                };
                let (outer, expected) = self.types.try_parts(target, e.span)?;
                if id != outer || args[1..] != expected[1..] {
                    return Err(e.span.error("E0901 incompatible ? carrier or error type"));
                }
                (Kind::Question(Box::new(value), function), args[0])
            }
            Kind::Match(value, arms) => {
                let value = self.expr(*value)?;
                let id = value
                    .info
                    .head()
                    .filter(|i| self.types.records[*i].enumeration)
                    .ok_or_else(|| value.span.error("E0501 match requires enum"))?;
                let record = &self.types.records[id];
                let args = self.types.args(value.info);
                let mut seen = vec![false; record.fields.len()];
                let mut result = Ty::Never;
                let mut resolved = vec![];
                for arm in arms {
                    let variant = if let Some((owner, v)) = arm.name.0.split_once("::") {
                        if owner != record.name.0 {
                            return Err(arm.name.1.error("E0501 wrong enum"));
                        }
                        v
                    } else {
                        &arm.name.0
                    };
                    let index = record
                        .fields
                        .iter()
                        .position(|f| f.0.0 == variant)
                        .ok_or_else(|| arm.name.1.error("E0501 unknown variant"))?;
                    if seen[index] {
                        return Err(arm.name.1.error("E0501 duplicate arm"));
                    }
                    seen[index] = true;
                    let field = self.types.subst(record.fields[index].1, &args);
                    self.scopes.push(HashMap::new());
                    let binding = match arm.binding {
                        None if field == Ty::Unit => None,
                        Some(n) if field != Ty::Unit => {
                            if n.0 == "_" {
                                None
                            } else {
                                if !arm.borrow && !self.types.copy(field) {
                                    return Err(n.1.error("E0503 bind resource by ref"));
                                }
                                let ty = if arm.borrow {
                                    Ty::Ref(self.types.intern(field), false)
                                } else {
                                    field
                                };
                                Some(self.bind(n, false, ty)?)
                            }
                        }
                        _ => return Err(arm.name.1.error("E0501 invalid variant pattern")),
                    };
                    let (body, ty) = self.block(arm.body)?;
                    if result == Ty::Never {
                        result = ty
                    } else {
                        expect(ty, result, arm.name.1, "E0105 incompatible arms")?
                    }
                    resolved.push(Arm {
                        name: arm.name,
                        index,
                        binding,
                        borrow: arm.borrow,
                        body,
                    })
                }
                if let Some(i) = (1..seen.len()).find(|i| !seen[*i]) {
                    return Err(e
                        .span
                        .error(format!("E0502 missing variant {}", record.fields[i].0.0)));
                }
                (Kind::Match(Box::new(value), resolved), result)
            }
            Kind::Lit(v) => (Kind::Lit(v), v.ty()),
            Kind::Read(n) => {
                if let Some((i, g)) = self
                    .env
                    .iter()
                    .enumerate()
                    .find(|(_, g)| g.name.0 == n.0 && g.value.is_some())
                {
                    return Ok(Expr {
                        kind: Kind::Builtin(Builtin::Param(i), vec![]),
                        info: g.value.unwrap(),
                        span: e.span,
                    });
                }
                let l = self.lookup(&n)?.0;
                if self.hook && l.0 == 1 && !projection {
                    return Err(e.span.error("E0204 cannot move destructor receiver"));
                }
                (Kind::Read(l), self.locals[l.0])
            }
            Kind::Builtin(Builtin::Fields(t), mut args) => {
                let mut arg = args.pop().unwrap();
                let Kind::Lambda(mut labels, body) = arg.kind else {
                    unreachable!()
                };
                let label = labels.pop().unwrap();
                if self.lookup(&label).is_ok()
                    || self.env.iter().any(|g| g.name.0 == label.0)
                    || self.fields.iter().any(|(n, _)| n.0 == label.0)
                {
                    return Err(label.1.error("E0604 conflicting field iterator"));
                }
                self.fields.push((label, t));
                arg.kind = Kind::Inline(vec![], body);
                let body = self.expr(arg)?;
                self.fields.pop();
                expect(body.info, Ty::Unit, e.span, "E0604 field loop body")?;
                (Kind::Builtin(Builtin::Fields(t), vec![body]), Ty::Unit)
            }
            Kind::Builtin(Builtin::Eval, args) => {
                let mark = self.locals.len();
                let result = self.builtin(Builtin::Eval, args, e.span);
                // Evaluation has its own frame. These bindings must never
                // become runtime stack slots or coroutine captures.
                self.locals.truncate(mark);
                return result;
            }
            Kind::Builtin(op, args) => return self.builtin(op, args, e.span),
            Kind::Lambda(..) => return Err(e.span.error("E0801 expected a #[trailing] function")),
            Kind::Inline(_, body) => {
                let loops = std::mem::take(&mut self.loops);
                let nested = std::mem::replace(&mut self.in_lambda, true);
                self.scopes.push(HashMap::new());
                let (body, t) = self.block(body)?;
                self.loops = loops;
                self.in_lambda = nested;
                (Kind::Inline(vec![], body), t)
            }
            Kind::Invoke(..) => unreachable!(),
            Kind::Call(n, mut args, mut explicit) => {
                let owner =
                    n.0.strip_prefix("record.")
                        .unwrap_or(&n.0)
                        .split("::")
                        .next()
                        .unwrap();
                if !explicit.is_empty()
                    && let Some(id) = self.types.record(owner)
                {
                    for (arg, kind) in explicit.iter_mut().zip(&self.types.record_params[id]) {
                        arg.check_kind(*kind, self.env, n.1)?;
                    }
                }
                if matches!(
                    n.0.as_str(),
                    "size_of" | "same_type" | "is_copy" | "is_movable" | "align_of" | "field_count"
                ) {
                    for arg in &mut explicit {
                        arg.check_kind(None, self.env, n.1)?;
                    }
                    let (op, info) = match (n.0.as_str(), explicit.as_slice()) {
                        ("is_copy", [t]) => (Builtin::Property(Property::Copy, *t), Ty::Bool),
                        ("is_movable", [t]) => (Builtin::Property(Property::Move, *t), Ty::Bool),
                        ("align_of", [t]) => (Builtin::Property(Property::Align, *t), Ty::I32),
                        ("field_count", [t]) => (Builtin::Property(Property::Fields, *t), Ty::I32),
                        ("size_of", [t]) => (Builtin::Size(*t), Ty::I32),
                        ("same_type", [a, b]) => (Builtin::Same(*a, *b), Ty::Bool),
                        _ => return Err(n.1.error("E0601 incorrect type arguments")),
                    };
                    if !args.is_empty() {
                        return Err(n.1.error("E0601 expected no values"));
                    }
                    return Ok(Expr {
                        kind: Kind::Builtin(op, vec![]),
                        span: e.span,
                        info,
                    });
                }
                if let Some((owner, case)) = n.0.split_once("::")
                    && let Some(id) = self
                        .types
                        .record(owner)
                        .filter(|id| self.types.records[*id].enumeration)
                {
                    let record = &self.types.records[id];
                    let index = record
                        .fields
                        .iter()
                        .position(|f| f.0.0 == case)
                        .ok_or_else(|| n.1.error("E0501 unknown variant"))?;
                    let payload = record.fields[index].1;
                    let mut vars = bindings(record.arity, explicit, n.1)?;
                    if args.len() != usize::from(payload != Ty::Unit) {
                        return Err(n.1.error("E0501 wrong variant arity"));
                    }
                    let mut values = vec![(
                        0,
                        Expr {
                            span: n.1,
                            kind: Kind::Lit(Value::Int(index as i32)),
                            info: Ty::I32,
                        },
                    )];
                    let mut diverged = false;
                    if let Some(arg) = args.into_iter().next() {
                        let v = self.expr(arg)?;
                        diverged = v.info == Ty::Never;
                        if !self.types.infer(payload, v.info, &mut vars) {
                            return Err(v.span.error("E0103 payload type"));
                        }
                        values.push((index, v))
                    }
                    let info = if diverged {
                        Ty::Never
                    } else {
                        self.types.app(id, finish(vars, n.1)?)
                    };
                    return Ok(Expr {
                        kind: Kind::Construct(id, values),
                        info,
                        span: e.span,
                    });
                }

                if !explicit.is_empty() && Builtin::named(&n.0).is_some() {
                    return Err(n.1.error("E0401 unexpected type arguments"));
                }
                if let Some(op) = Builtin::named(&n.0) {
                    return self.builtin(op, args, e.span);
                }
                if !self.types.storage.is_empty()
                    && let Some(op) = Heap::named(&n.0)
                {
                    if matches!(op, Heap::BoxInit(_))
                        && args.len() != if n.0 == "boxed" { 1 } else { 2 }
                    {
                        return Err(n
                            .1
                            .error("E1001 expected boxed(value) or box_in(allocator, value)"));
                    }
                    let mut values = vec![];
                    for a in args {
                        values.push(self.expr(a)?)
                    }
                    for arg in &mut explicit {
                        arg.check_kind(None, self.env, n.1)?;
                    }
                    return self.types.heap_expr(op, explicit, values, e.span);
                }
                let named = n.0.strip_prefix("record.");
                if let Some(id) = self.types.record(named.unwrap_or(&n.0)) {
                    if self.types.storage.contains_key(&id) {
                        return Err(n.1.error("E1001 opaque storage, use its constructor"));
                    }
                    if self.types.records[id].enumeration {
                        return Err(n.1.error("E0501 use enum variant"));
                    }
                    let fields = &self.types.records[id].fields;
                    if args.len() != fields.len() {
                        return Err(n.1.error("E0203 incomplete construction"));
                    }
                    let mut seen = vec![false; fields.len()];
                    let mut values = vec![];
                    let mut vars = bindings(self.types.records[id].arity, explicit, n.1)?;
                    let mut diverged = false;
                    for (index, arg) in args.into_iter().enumerate() {
                        let (i, arg) = if named.is_some() {
                            let Kind::Field(inner, label, _) = arg.kind else {
                                unreachable!()
                            };
                            let i = fields
                                .iter()
                                .position(|f| f.0.0 == label)
                                .ok_or_else(|| arg.span.error("E0203 unknown field"))?;
                            if seen[i] {
                                return Err(arg.span.error("E0203 duplicate initializer"));
                            }
                            seen[i] = true;
                            (i, *inner)
                        } else {
                            (index, arg)
                        };
                        let v = self.expr(arg)?;
                        if !self.types.infer(fields[i].1, v.info, &mut vars) {
                            return Err(v.span.error("E0103 field type"));
                        }
                        if v.info == Ty::Never {
                            diverged = true
                        }
                        values.push((i, v))
                    }
                    let ty = if diverged {
                        Ty::Never
                    } else {
                        self.types.app(id, finish(vars, n.1)?)
                    };
                    (Kind::Construct(id, values), ty)
                } else if self.types.trace && n.0 == "trace" {
                    if args.len() != 1 {
                        return Err(n.1.error("E0103 expected trace(i32)"));
                    }
                    let a = self.expr(args.into_iter().next().unwrap())?;
                    expect(a.info, Ty::I32, a.span, "E0103 trace")?;
                    let ty = if a.info == Ty::Never {
                        Ty::Never
                    } else {
                        Ty::Unit
                    };
                    (Kind::Trace(Box::new(a)), ty)
                } else {
                    let lambda = if args
                        .last()
                        .is_some_and(|a| matches!(a.kind, Kind::Lambda(..)))
                    {
                        args.pop()
                    } else {
                        None
                    };
                    let mut out = vec![];
                    for a in args {
                        out.push(self.expr(a)?)
                    }
                    return self.call(n, out, explicit, e.span, lambda);
                }
            }
            Kind::Field(base, name, _) => {
                if let Kind::Read(label) = &base.kind
                    && let Some(i) = self.fields.iter().position(|(n, _)| n.0 == label.0)
                {
                    let t = self.fields[i].1;
                    let slot = self.env.len() + i;
                    let (op, info) = match name.as_str() {
                        "index" => (Builtin::Param(slot), Ty::I32),
                        "name" => (
                            Builtin::FieldName(t, slot),
                            Ty::Slice(self.types.intern(Ty::U8), false),
                        ),
                        "size" => (Builtin::FieldSize(t, slot), Ty::I32),
                        _ => {
                            return Err(e
                                .span
                                .error("E0604 expected field.index, field.name or field.size"));
                        }
                    };
                    return Ok(Expr {
                        kind: Kind::Builtin(op, vec![]),
                        info,
                        span: e.span,
                    });
                }
                let base = match *base {
                    Expr {
                        kind: Kind::Builtin(Builtin::Load, mut args),
                        ..
                    } => self.project(args.remove(0), true)?,
                    other => self.project(other, true)?,
                };
                let root = match base.info {
                    Ty::Ref(id, _) => self.types.elem(id),
                    t => t,
                };
                let Some(i) = root.head() else {
                    return Err(e.span.error("E0203 expected struct"));
                };
                if self.types.records[i].enumeration {
                    return Err(e.span.error("E0501 use match"));
                }
                let (idx, field) = self.types.records[i]
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, f)| f.0.0 == name)
                    .ok_or_else(|| e.span.error("E0203 unknown field"))?;
                let field_ty = self.types.subst(field.1, &self.types.args(root));
                if !projection && !self.types.copy(field_ty) {
                    return Err(e.span.error("E0204 cannot move out of a field"));
                }
                (Kind::Field(Box::new(base), name, idx), field_ty)
            }
            Kind::Trace(..) | Kind::Construct(..) => unreachable!(),
            Kind::Binary(op, l, r) => {
                let mut l = self.expr(*l)?;
                let mut r = self.expr(*r)?;
                l.coerce_literal(r.info);
                r.coerce_literal(l.info);
                let mut ty = if matches!(op, Op::Eq) {
                    if !l.info.numeric() && !matches!(l.info, Ty::Never | Ty::Bool) {
                        return Err(l.span.error("E0109 expected scalar"));
                    }
                    if l.info != Ty::Never {
                        expect(r.info, l.info, r.span, "E0109 equality")?
                    }
                    Ty::Bool
                } else {
                    Builtin::Arithmetic(op)
                        .result(&[l.info, r.info], self.types)
                        .map_err(|s| e.span.error(format!("E0109 {s}")))?
                };
                if [l.info, r.info].contains(&Ty::Never) {
                    ty = Ty::Never
                }
                (Kind::Binary(op, Box::new(l), Box::new(r)), ty)
            }
            Kind::If(c, y, n) => {
                let c = self.expr(*c)?;
                expect(c.info, Ty::Bool, c.span, "E0104 condition")?;
                // A direct compile-time type test proves an equality only in
                // the positive arm. Refine existing bindings while checking
                // that arm, then restore their types before checking the other.
                let refinement = if let Kind::Builtin(Builtin::Eval, args) = &c.kind
                    && let Kind::Builtin(Builtin::Same(x, y), _) = args[0].kind
                    && let (Ty::Param(i), t) = if matches!(x, Ty::Param(_)) {
                        (x, y)
                    } else {
                        (y, x)
                    }
                    && !self.types.free(t)
                {
                    let mut subst = (0..self.env.len()).map(Ty::Param).collect::<Vec<_>>();
                    subst[i] = t;
                    let saved = self.locals.clone();
                    for ty in &mut self.locals {
                        *ty = self.types.subst(*ty, &subst)
                    }
                    Some((subst, saved))
                } else {
                    None
                };
                self.scopes.push(HashMap::new());
                let (y, a) = self.block(y)?;
                if let Some((_, saved)) = &refinement {
                    self.locals[..saved.len()].copy_from_slice(saved)
                }
                self.scopes.push(HashMap::new());
                let (n, b) = self.block(n)?;
                let ty = if c.info == Ty::Never {
                    Ty::Never
                } else if a == Ty::Never {
                    b
                } else if let Some((subst, _)) = &refinement
                    && self.types.subst(b, subst) == a
                {
                    b
                } else {
                    expect(
                        b,
                        a,
                        n.tail.as_ref().map_or(n.end, |e| e.span),
                        "E0105 incompatible branches",
                    )?;
                    a
                };
                (Kind::If(Box::new(c), y, n), ty)
            }
        };
        Ok(Expr {
            span: e.span,
            info: ty,
            kind,
        })
    }
}
