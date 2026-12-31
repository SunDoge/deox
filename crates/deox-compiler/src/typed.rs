mod closures;
mod format;
mod loops;
mod select;
mod sites;
mod specialize;
use crate::{syntax::*, traits::Solver};
use specialize::*;
use std::collections::HashMap;

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy)]
pub struct Local(pub usize);

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy)]
pub struct Def(pub usize);

pub type Body = Block<Local, Def, Ty>;

pub type ExprT = Expr<Local, Def, Ty>;

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct Sig {
    pub name: String,
    pub params: Vec<Ty>,
    pub ret: Ty,
}

#[derive(Clone)]
pub enum Site {
    Closure(Ty),
    Direct(Def, Vec<Ty>, Vec<(usize, ExprT)>),
    Method(String, String, Ty),
}
#[derive(Default)]
struct Explicit {
    args: Vec<Ty>,
    constants: Vec<(usize, ExprT)>,
}
struct Signature {
    template: Option<Box<Template>>,
    span: Span,
    trailing: bool,
    site: Option<sites::Injection>,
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
pub fn check(
    mut items: Vec<Function>,
    types: &Types,
    solver: &Solver,
    scopes: &[crate::imports::Scope],
    dirty: Option<&std::collections::HashSet<usize>>,
    mut additional: Option<&mut Vec<Error>>,
) -> Result<Vec<Typed>> {
    types.validate_impls(&items)?;
    let mut marks = vec![0; types.records.len()];
    for i in 0..marks.len() {
        validate(types, i, &mut marks, 0)?
    }
    let mut defs = HashMap::new();
    for (i, f) in items.iter().enumerate() {
        let symbol = types.symbol(&f.name.0);
        if types.lifetime && matches!(symbol, "dx_borrow" | "dx_expire" | "dx_access") {
            return Err(f.name.1.error("E0107 reserved lifetime runtime symbol"));
        }
        if !types.storage.is_empty()
            && (Heap::named(&f.name.0).is_some()
                || !types.imports.contains(&f.name.0)
                    && matches!(symbol, "malloc" | "calloc" | "realloc" | "free"))
        {
            return Err(f.name.1.error("E1001 reserved memory operation"));
        }
        if Builtin::named(&f.name.0, types).is_some()
            || types.record(&f.name.0).is_some()
            || types.trace && symbol == "trace"
        {
            return Err(f.name.1.error("E0107 duplicate constructor or trace"));
        }
        if let Some(path) = f.name.0.strip_prefix("static.")
            && let Some((owner, member)) = path.split_once('.')
            && let Some(record) = types.records.get(owner.parse::<usize>().unwrap())
            && record.enumeration
            && record.fields.iter().any(|(variant, _)| variant.0 == member)
        {
            return Err(f
                .name
                .1
                .error("E0107 associated function conflicts with enum variant"));
        }
        if defs
            .insert(
                f.name.0.clone(),
                Signature {
                    template: types.specialized.contains(&f.name.1.start).then(|| {
                        Box::new(Template {
                            params: f.params.clone(),
                            body: f.body.clone(),
                        })
                    }),
                    span: f.name.1,
                    trailing: f.trailing,
                    site: None,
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
        if f.name.0 == "main" {
            let argv = !types.target.is_some_and(|t| t.wasm())
                && matches!(f.params.as_slice(), [(_, Ty::I32), (_, Ty::Ptr(i, false))]
                    if matches!(types.elem(*i), Ty::Ptr(j, false) if types.elem(j) == Ty::U8));
            if !f.generics.is_empty() || !(f.params.is_empty() || argv) || f.ret != Ty::I32 {
                return Err(f.name.1.error("E0108 expected fn main() -> i32 or native fn main(argc: i32, argv: *const *const u8) -> i32"));
            }
        }
    }
    if types.facts.is_none()
        && !defs.contains_key("main")
        && types.exports.is_empty()
        && types.tests.is_empty()
    {
        return Err(Span {
            file: 0,
            start: 0,
            end: 0,
        }
        .error("E0108 missing main"));
    }
    let generated = std::cell::RefCell::new(Generated::default());
    let track = items.iter().any(|f| f.site.is_some());
    if track {
        sites::resolve(&items, types, scopes, &mut defs)?;
    }
    // Resolve opaque result types before checking their users, without
    // changing definition indices referenced by implementations and hooks.
    let factories = !types.callable_returns.is_empty() || !types.trait_returns.is_empty();
    if dirty.is_none() && factories {
        closures::order_factories(types, &mut items);
    }
    let mut templates = Vec::with_capacity(items.len());
    // Signatures have already been resolved. On a check-only pass,
    // independent bodies may still be checked after a failed body. Never
    // send incomplete templates to specialization or MIR lowering.
    let mut first_error = None;
    for mut f in items {
        if f.site.is_some() {
            // Hidden in the source signature. From here on this is an
            // ordinary argument, never part of a specialization key.
            f.params.push((Name("$site".into(), f.name.1), Ty::U64));
        }
        let cached = dirty.is_some_and(|set| !set.contains(&templates.len()));
        if cached
            || types.specialized.contains(&f.name.1.start)
            || types.deferred.contains(&f.name.1.start)
        {
            templates.push(Typed {
                span: f.name.1,
                constant: f.constant,
                attrs: vec![],
                sites: vec![],
                generic: (cached || types.specialized.contains(&f.name.1.start))
                    && !f.generics.is_empty(),
                env: f.generics,
                hook: false,
                locals: vec![],
                sig: Sig {
                    name: f.name.0,
                    params: f.params.iter().map(|p| p.1).collect(),
                    ret: f.ret,
                },
                body: Block {
                    stmts: vec![],
                    tail: None,
                    end: f.body.end,
                },
            });
            continue;
        }
        let checked = (|| -> Result<Typed> {
            let factory = types.factory(f.name.1.start);
            *types.env.borrow_mut() = f.generics.clone();
            let generic = !f.generics.is_empty();
            if generic {
                solver.bodies.set(solver.bodies.get() + 1)
            }
            let mut c = Checker::new(types, solver, &defs, &f.generics, f.ret);
            if track {
                c.calls.caller = crate::site::Identity::definition(&f, types, scopes);
            }
            let mut sig = Sig {
                name: f.name.0,
                params: f.params.iter().map(|p| p.1).collect(),
                ret: f.ret,
            };
            let hook = sig.name.starts_with("drop.");
            // Replaying a body may reuse checked signatures but cannot allocate
            // new specialized definitions against the immutable MIR snapshot.
            c.generated = dirty.is_none().then_some(&generated);
            c.asynchronous = types.coroutines.contains_key(&sig.name);
            c.hook = hook;
            let mut attrs = vec![];
            for attr in f.attrs {
                let mark = c.locals.len();
                let a = c.expr(attr)?;
                c.locals.truncate(mark);
                types.expect(a.info, Ty::Bool, a.span, "E0601 attribute")?;
                attrs.push(a)
            }
            for (n, t) in f.params {
                let mutable = matches!(t,Ty::Param(k) if types.callable_params.get(&f.generics[k].name.1.start).is_some_and(|s|s.mutable));
                c.bind(n, mutable, t)?;
            }
            let (body, ty) = c.block_hint(f.body, (!factory).then_some(f.ret))?;
            if factory {
                if let Some(spec) = types.callable_returns.get(&f.name.1.start) {
                    c.check_callable(ty, spec, body.end)?;
                    if types.references(ty) {
                        return Err(body.end.error("E0803 return an owned closure"));
                    }
                } else {
                    for bound in &types.trait_returns[&f.name.1.start] {
                        solver
                            .prove(types, &f.generics, &bound.0, ty)
                            .map_err(|msg| bound.1.error(format!("E0402 {msg}")))?;
                        if let Some(items) = types.equalities.get(&bound.1.start) {
                            for (item, &expected) in items {
                                let actual = types
                                    .projection(&f.generics, &bound.0, ty, item)
                                    .map_err(|msg| bound.1.error(format!("E0402 {msg}")))?;
                                types.expect(
                                    actual,
                                    expected,
                                    bound.1,
                                    "E0402 associated type mismatch",
                                )?;
                            }
                        }
                    }
                }
                c.locals[0] = ty;
                sig.ret = ty;
            }
            if !types.externals.contains(&sig.name) && ty == Ty::Unit && f.ret != Ty::Unit {
                return Err(body.end.error("E0106 missing result"));
            }
            if !factory && !types.externals.contains(&sig.name) {
                types.expect(
                    ty,
                    f.ret,
                    body.tail.as_ref().map_or(body.end, |e| e.span),
                    "E0109 wrong return type",
                )?;
            }
            let function = Typed {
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
            };
            if factory {
                defs.get_mut(&function.sig.name).unwrap().ret = ty;
            }
            Ok(function)
        })();
        match checked {
            Ok(function) => templates.push(function),
            Err(error) => {
                let Some(errors) = additional.as_deref_mut() else {
                    return Err(error);
                };
                if first_error.is_none() {
                    first_error = Some(error);
                } else {
                    errors.push(error);
                    if errors.len() >= 31 {
                        break;
                    }
                }
            }
        }
    }
    if let Some(error) = first_error {
        return Err(error);
    }
    if factories {
        templates.sort_unstable_by_key(|t| defs[&t.sig.name].id.0);
    }
    check_instances(types, solver, &defs, &generated)?;
    templates.extend(generated.into_inner().functions);
    Ok(templates)
}

impl Types {
    fn variant_pattern(
        &self,
        record: &Record,
        args: &[Ty],
        name: &Name,
        payload: bool,
        seen: &mut [bool],
    ) -> Result<(usize, Ty)> {
        let (owner, variant) = name
            .0
            .split_once("::")
            .ok_or_else(|| name.1.error("E0501 qualify the enum variant"))?;
        if owner != record.name.0 {
            return Err(name.1.error("E0501 wrong enum"));
        }
        let index = record
            .fields
            .iter()
            .position(|f| f.0.0 == variant)
            .ok_or_else(|| name.1.error("E0501 unknown variant"))?;
        if seen[index] {
            return Err(name.1.error("E0501 duplicate arm"));
        }
        seen[index] = true;
        let field = self.subst(record.fields[index].1, args);
        if payload != (field != Ty::Unit) {
            return Err(name.1.error("E0501 invalid variant pattern"));
        }
        Ok((index, field))
    }

    // Only std::core::Option gets the built-in diagnostics and C pointer ABI.
    // User-defined enums with the same shape may still support the ? operator.
    pub(crate) fn core_option_payload(&self, t: Ty) -> Option<Ty> {
        let Ty::App(id, _) = t else { return None };
        let name = &self.records[id].name;
        if name.0 != "std$core$Option" {
            return None;
        }
        let (_, args) = self.try_parts(t, name.1).ok()?;
        args.first().copied()
    }

    // Recognize the core declarations by both name and payload shape; e.g.
    // an unrelated struct Option<T> must never be interpreted as an enum.
    pub(crate) fn try_parts(&self, t: Ty, s: Span) -> Result<(usize, Vec<Ty>)> {
        let error = || s.error("E0901 expected Result<T,E> or Option<T> from std::core");
        let Ty::App(id, _) = t else {
            return Err(error());
        };
        let r = &self.records[id];
        let args = self.args(t);
        if !r.enumeration || r.fields.len() != 3 {
            return Err(error());
        }
        let field = |i: usize, n: &str, ty: Ty| r.fields[i].0.0 == n && r.fields[i].1 == ty;
        let valid = match (
            r.name.0.strip_prefix("std$core$").unwrap_or(&r.name.0),
            args.len(),
        ) {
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
        Ty::Ptr(i, _) | Ty::Ref(i, _) | Ty::Slice(i, _) | Ty::Array(i, _) => {
            unresolved(types, types.elem(i))
        }
        Ty::App(..) => types.args(t).into_iter().any(|a| unresolved(types, a)),
        _ => false,
    }
}

impl Types {
    fn expect(&self, got: Ty, want: Ty, s: Span, msg: &str) -> Result<()> {
        if got == Ty::Never || got == want {
            Ok(())
        } else {
            Err(self.type_mismatch(got, want, s, msg))
        }
    }

    #[cold]
    fn type_mismatch(&self, got: Ty, want: Ty, span: Span, msg: &str) -> Error {
        if self.core_option_payload(got) == Some(want) {
            let expected = match want {
                Ty::Ref(..) => "a non-null reference",
                Ty::Slice(..) => "a slice",
                Ty::Ptr(..) | Ty::CFunction(_) => "a non-null pointer",
                _ => "the value inside the Option",
            };
            span.error(format!(
                "{msg} requires {expected}. Unwrap the Option with match, let ... else or ?"
            ))
        } else if self.core_option_payload(want) == Some(got) {
            span.error(format!(
                "{msg} expects an Option. Wrap the value in core::Option::Some(...)"
            ))
        } else if want.nonnull_pointer() && got.integer() {
            span.error(format!(
                "{msg} requires a non-null pointer. Integers cannot be used as pointers"
            ))
        } else if matches!(want, Ty::Ref(..)) && got.integer() {
            span.error(format!(
                "{msg} requires a non-null reference. Borrow a value with & or &mut"
            ))
        } else {
            span.error(format!("{msg}: expected {want:?}, got {got:?}"))
        }
    }
}

struct Checker<'a> {
    calls: sites::CallSites,
    generated: Option<&'a std::cell::RefCell<Generated>>,
    special: Special,
    captures: HashMap<String, (ExprT, Capture)>,
    fields: Vec<(Name, Ty)>,
    tries: Vec<Option<Ty>>,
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
    bindings: Option<HashMap<usize, Span>>,
    scopes: Vec<HashMap<String, (Local, bool)>>,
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
            Kind::Builtin(Builtin::Number(..) | Builtin::Decimal(..), _) => true,
            Kind::Builtin(Builtin::Negate, args) => scalar(&args[0]),
            Kind::If(c, y, n) => {
                scalar(c)
                    && [y, n]
                        .iter()
                        .all(|b| b.stmts.is_empty() && b.tail.as_deref().is_some_and(scalar))
            }
            _ => false,
        }
    }
    if !scalar(&expr) {
        return Err(expr.span.error("E0604 expected scalar type condition"));
    }
    let e = Checker::new(types, &Solver::default(), &HashMap::new(), env, Ty::Bool).expr(expr)?;
    types.expect(e.info, Ty::Bool, e.span, "E0604 type condition")?;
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
            calls: Default::default(),
            generated: None,
            special: Special::default(),
            captures: HashMap::new(),
            fields: vec![],
            tries: vec![],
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
            bindings: types.facts.as_ref().map(|_| HashMap::new()),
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
        let id = Local(self.locals.len());
        if let (Some(bindings), Some(facts)) = (&mut self.bindings, &self.types.facts)
            && n.1.file == 0
            && !n.0.starts_with('$')
        {
            bindings.insert(id.0, n.1);
            facts.borrow_mut().local(&n, t, self.types, self.env);
        }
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

    fn resolve_associated(&self, n: &mut Name) -> Result<()> {
        if let Some((owner, member)) = n.0.split_once("::")
            && let Some(id) = self.types.record(owner)
        {
            let key = format!("static.{id}.{member}");
            if self.defs.contains_key(&key) {
                n.0 = key;
            } else if !self.types.records[id].enumeration {
                return Err(n
                    .1
                    .error(format!("E0102 unknown associated function {member}")));
            }
        }
        Ok(())
    }

    fn lookup(&self, n: &Name) -> Result<(Local, bool)> {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(&n.0).copied())
            .inspect(|(id, _)| {
                if let Some(span) = self.bindings.as_ref().and_then(|b| b.get(&id.0)) {
                    self.types.reference(n.1, *span);
                }
            })
            .ok_or_else(|| {
                if self.types.visibility.dotted_modules.contains(&n.1.start) {
                    n.1.error(format!("E0506 use '{}::' to access module members", n.0))
                } else {
                    n.1.error("E0102 undefined local")
                }
            })
    }

    fn block(&mut self, b: Block<Name, Name, Height>) -> Result<(Body, Ty)> {
        self.block_hint(b, None)
    }
    fn block_hint(&mut self, b: Block<Name, Name, Height>, hint: Option<Ty>) -> Result<(Body, Ty)> {
        let mut stmts = vec![];
        let mut exited = false;
        for stmt in b.stmts {
            let require_unit = matches!(stmt, Stmt::BlockExpr(_));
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
                    self.types
                        .expect(cond.info, Ty::Bool, cond.span, "E0104 condition")?;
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
                Stmt::Set(n, e) if self.capture(&n).is_some() => {
                    let ptr = self.capture_pointer(&n, true)?;
                    let Ty::Ref(i, _) = ptr.info else {
                        unreachable!()
                    };
                    let ty = self.types.elem(i);
                    if !self.types.movable(ty) {
                        return Err(n.1.error("E0702 immovable capture"));
                    }
                    let value = self.expected(e, false, Some(ty))?;
                    self.types.expect(value.info, ty, n.1, "E0109 assignment")?;
                    exited |= value.info == Ty::Never;
                    Stmt::Discard(Expr {
                        kind: Kind::Builtin(Builtin::Store, vec![ptr, value]),
                        info: Ty::Unit,
                        span: n.1,
                    })
                }
                Stmt::Set(n, e) => {
                    let (l, m) = self.lookup(&n)?;
                    if !self.types.movable(self.locals[l.0]) {
                        return Err(n.1.error("E0702 cannot overwrite an immovable value"));
                    }
                    if !m {
                        return Err(n.1.error("E0101 immutable binding"));
                    }
                    let e = self.expected(e, false, Some(self.locals[l.0]))?;
                    exited |= e.info == Ty::Never;
                    if matches!(e.kind,Kind::Read(x) if x.0==l.0) && !self.types.copy(e.info) {
                        return Err(e.span.error("E0204 self move"));
                    }
                    self.types
                        .expect(e.info, self.locals[l.0], e.span, "E0109 assignment")?;
                    Stmt::Set(l, e)
                }
                Stmt::Return(e) => {
                    if self.in_lambda {
                        return Err(e
                            .span
                            .error("E0802 use a final expression for the lambda result"));
                    }
                    let e = self.expected(e, false, Some(self.locals[0]))?;
                    self.types
                        .expect(e.info, self.locals[0], e.span, "E0109 wrong return type")?;
                    exited = true;
                    Stmt::Return(e)
                }
                Stmt::BlockExpr(e) | Stmt::Discard(e) => {
                    let end = e.span.after();
                    let e = self.expr(e)?;
                    if require_unit && !matches!(e.info, Ty::Unit | Ty::Never) {
                        return Err(end.error(
                            "E0109 add ';' to discard the block value or parenthesize the block to use its result",
                        ));
                    }
                    exited |= e.info == Ty::Never;
                    Stmt::Discard(e)
                }
            };
            stmts.push(s)
        }
        let tail = b
            .tail
            .map(|e| self.expected(*e, false, hint).map(Box::new))
            .transpose()?;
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
    fn writable(&self, v: &ExprT) -> bool {
        let mut root = v;
        while let Kind::Field(inner, name, _) = &root.kind {
            if matches!(inner.kind, Kind::Read(Local(1)))
                && self
                    .captures
                    .get(name)
                    .is_some_and(|(_, mode)| matches!(mode, Capture::Copy | Capture::Move))
            {
                return false;
            }
            root = inner
        }
        if let Ty::Ref(_, m) = root.info
            && matches!(v.kind, Kind::Field(..))
        {
            return m;
        }
        if let Kind::Read(l) = root.kind {
            return self
                .scopes
                .iter()
                .flat_map(|s| s.values())
                .any(|(id, m)| id.0 == l.0 && *m);
        }
        false
    }
    fn pointer_place(&self, value: ExprT, write: bool) -> Result<ExprT> {
        if !matches!(value.info, Ty::Ptr(..)) {
            let kind = match self.types.core_option_payload(value.info) {
                Some(Ty::Ref(..)) => "reference",
                Some(Ty::Ptr(..) | Ty::CFunction(_)) => "pointer",
                _ => return Ok(value),
            };
            return Err(value.span.error(format!(
                "E0301 unwrap the optional {kind} with match, let ... else or ? before dereferencing"
            )));
        }
        let op = Builtin::Reborrow(write);
        let info = op
            .result(&[value.info], self.types)
            .map_err(|msg| value.span.error(format!("E0504 {msg}")))?;
        Ok(Expr {
            info,
            span: value.span,
            kind: Kind::Builtin(op, vec![value]),
        })
    }
    fn builtin(
        &mut self,
        mut op: Builtin,
        args: Vec<Expr<Name, Name, Height>>,
        span: Span,
    ) -> Result<ExprT> {
        if let Builtin::Borrow(m) = op
            && let Kind::Read(n) = &args[0].kind
            && self.capture(n).is_some()
        {
            return self.capture_pointer(n, m);
        }
        let mut values: Vec<ExprT> = vec![];
        for (i, a) in args.into_iter().enumerate() {
            let hint = match (i, op) {
                (1, Builtin::Pointer(crate::ffi::Pointer::Parts(_))) => Some(Ty::Usize),
                (1, Builtin::Pointer(crate::ffi::Pointer::Offset)) => Some(Ty::Isize),
                (1, Builtin::Store | Builtin::Update(_)) => {
                    if let Ty::Ref(j, _) = values[0].info {
                        Some(self.types.elem(j))
                    } else {
                        None
                    }
                }
                (
                    1,
                    Builtin::IndexRef(_) | Builtin::Slice(_) | Builtin::Index | Builtin::SetIndex,
                )
                | (2, Builtin::Slice(_)) => Some(Ty::Usize),
                (_, Builtin::Array) => values.first().map(|v| v.info),
                _ => None,
            };
            let mut v = self.expected(
                a,
                i == 0 && (op.views_first() || op == Builtin::IndexPlace),
                hint,
            )?;
            if i == 0 && matches!(op, Builtin::Load | Builtin::Store | Builtin::Update(_)) {
                v = self.pointer_place(v, op != Builtin::Load)?;
            }
            if i == 0
                && matches!(
                    op,
                    Builtin::IndexPlace | Builtin::IndexRef(_) | Builtin::Slice(_) | Builtin::Index
                )
            {
                if op == Builtin::IndexPlace {
                    let mutable = match v.info {
                        Ty::Ref(_, m) | Ty::Slice(_, m) => m,
                        _ => self.writable(&v),
                    };
                    op = Builtin::IndexRef(mutable)
                }
                let root = if let Ty::Ref(id, _) = v.info {
                    self.types.elem(id)
                } else {
                    v.info
                };
                if self.types.storage_of(root) == Some(Storage::Vec) {
                    let mutable = matches!(op, Builtin::IndexRef(true) | Builtin::Slice(true));
                    self.auto_borrow(&mut v, Ty::Ref(self.types.intern(root), mutable))?;
                    let ty = Ty::Slice(self.types.intern(self.types.stored(root)), mutable);
                    v = Expr {
                        info: ty,
                        span: v.span,
                        kind: Kind::Builtin(Builtin::Heap(Heap::View(mutable), Ty::Unit), vec![v]),
                    };
                }
            }
            if i == 0
                && (matches!(op, Builtin::Borrow(true))
                    || matches!(
                        op,
                        Builtin::IndexRef(true) | Builtin::Slice(true) | Builtin::SetIndex
                    ) && matches!(v.info, Ty::Array(..)))
                && !self.writable(&v)
            {
                return Err(v.span.error("E0301 expected mutable storage"));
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
            values.push(v)
        }
        if let Builtin::Update(bin) = op {
            let Ty::Ref(j, true) = values[0].info else {
                return Err(span.error("E0301 expected writable reference"));
            };
            let t = self.types.elem(j);
            if !self.types.supports(t, bin) || values[1].info != t {
                return Err(span.error("E0109 invalid compound assignment"));
            }
            return Ok(Expr {
                kind: Kind::Builtin(Builtin::Update(bin), values),
                span,
                info: Ty::Unit,
            });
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
    // A comptime block and a computed generic argument use the same evaluation
    // boundary. Their locals must not escape into the runtime stack or frame.
    fn comptime_operand(
        &mut self,
        expr: Expr<Name, Name, Height>,
        hint: Option<Ty>,
    ) -> Result<ExprT> {
        let mark = self.locals.len();
        let loops = std::mem::take(&mut self.loops);
        let nested = std::mem::replace(&mut self.in_lambda, true);
        let value = self.expected(expr, false, hint);
        self.in_lambda = nested;
        self.loops = loops;
        self.locals.truncate(mark);
        value
    }

    fn explicit(&mut self, name: &Name, raw: Vec<GenericArg>) -> Result<Explicit> {
        if raw.is_empty() {
            return Ok(Explicit::default());
        }
        let mut constants = vec![];
        let args = raw
            .into_iter()
            .enumerate()
            .map(|(index, arg)| {
                match &arg {
                    GenericArg::Known(t) => return Ok(self.concrete(*t)),
                    GenericArg::FieldType(n) => return self.field_type(n),
                    GenericArg::Element(t) => {
                        return match self.types.args(self.concrete(*t)).as_slice() {
                            [t] if !matches!(t, Ty::Const(_)) => Ok(*t),
                            _ => Err(name.1.error("E0604 expected one type argument")),
                        };
                    }
                    _ => {}
                }
                let hint = self
                    .defs
                    .get(&name.0)
                    .and_then(|s| s.generics.get(index))
                    .and_then(|g| g.value);
                let (expr, ty) = match (arg, hint) {
                    (GenericArg::Computed(expr), Some(ty)) => (expr, ty),
                    (arg, hint) => {
                        let hint = hint.or_else(|| {
                            let owner = name.0.strip_prefix("record.").unwrap_or(&name.0);
                            let id = self.types.record(owner.split("::").next()?)?;
                            *self.types.record_params[id].get(index)?
                        });
                        return arg.immediate(hint, self.types.layout(), name.1);
                    }
                };
                let value = self.comptime_operand(*expr, Some(ty))?;
                self.types.expect(
                    value.info,
                    ty,
                    value.span,
                    "E0604 wrong comptime argument type",
                )?;
                match value.kind {
                    Kind::Lit(v) => return Ok(Ty::Const(v)),
                    // A forwarded parameter is already known symbolically. Keep
                    // it in dependent result types even without an inference hint.
                    Kind::Builtin(Builtin::Param(i), _) if i < self.env.len() => {
                        return Ok(Ty::Param(i));
                    }
                    _ => {}
                }
                constants.push((index, value));
                // This slot may acquire an independent constraint from argument or
                // result inference. Compare it to the evaluated value at the site.
                Ok(Ty::Never)
            })
            .collect::<Result<_>>()?;
        Ok(Explicit { args, constants })
    }

    fn infer_callable(
        &self,
        spec: &Callable,
        actual: Callable,
        vars: &mut [Option<Ty>],
        span: Span,
    ) -> Result<()> {
        for (pattern, got) in spec
            .params
            .iter()
            .zip(actual.params)
            .chain([(&spec.ret, actual.ret)])
        {
            if !self.types.infer(*pattern, got, vars) {
                return Err(span.error("E0803 incompatible closure signature"));
            }
        }
        Ok(())
    }

    fn call(
        &mut self,
        n: Name,
        out: Vec<ExprT>,
        explicit: Explicit,
        span: Span,
        trailing: bool,
        hint: Option<Ty>,
    ) -> Result<ExprT> {
        let Explicit {
            args: explicit,
            constants,
        } = explicit;
        let mut out = out;
        let mut n = n;
        let coroutine_op = n.0 == "await"
            || !self.types.coroutines.is_empty()
                && matches!(
                    n.0.as_str(),
                    "yield_now" | "wait_for_wake" | "result" | "poll"
                );
        if coroutine_op {
            if matches!(n.0.as_str(), "await" | "yield_now" | "wait_for_wake") && !self.asynchronous
            {
                return Err(n.1.error("E0701 suspension outside async fn"));
            }
            if matches!(n.0.as_str(), "poll" | "result" | "await") {
                if out.len() != 1 {
                    return Err(n.1.error("E0701 expected one task"));
                }
                let ty = out[0].info;
                if n.0 == "await" && self.types.frame(ty) {
                    self.auto_borrow(&mut out[0], Ty::Ref(self.types.intern(ty), true))?;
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
                    if qual.is_some_and(|q| q != name)
                        || (tr.span.file != n.1.file
                            && !self.types.visibility.public.contains(&tr.span.start))
                    {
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
                if qual.is_none()
                    && let Some(t) = proto.params.first()
                {
                    self.auto_borrow(&mut out[0], *t)?;
                }
                let mut substitutions = vec![receiver];
                for item in &self.types.traits[name].associated {
                    substitutions.push(
                        self.types
                            .projection(self.env, name, receiver, item)
                            .map_err(|msg| n.1.error(format!("E0402 {msg}")))?,
                    );
                }
                for (arg, t) in out.iter_mut().zip(&proto.params) {
                    self.reborrow_argument(arg, *t)?;
                    self.types.expect(
                        arg.info,
                        self.types.subst(*t, &substitutions),
                        arg.span,
                        "E0103 argument type",
                    )?
                }
                slot = Some((
                    Site::Method(name.clone(), method.to_owned(), receiver),
                    self.types.subst(proto.ret, &substitutions),
                ))
            }
        }
        let signature = self.defs.get(key);
        if trailing && !signature.is_some_and(|s| s.trailing) {
            return Err(n.1.error("E0801 trailing closure requires #[trailing]"));
        }
        let (site, mut info) = if let Some(resolved) = slot {
            resolved
        } else {
            let signature = signature.ok_or_else(|| n.1.error("E0102 undefined function"))?;
            // The synthesized poll/result operations belong to the language.
            // Their source span may be in an imported async function.
            if !coroutine_op {
                crate::imports::visible(&self.types.visibility, signature.span, n.1)?;
                self.types.reference(n.1, signature.span);
            }
            if !coroutine_op
                && signature.span.file != n.1.file
                && (self.types.exports.contains(key) || self.types.imports.contains(key))
                && !self.types.visibility.qualified.contains(&n.1.start)
            {
                return Err(n.1.error("E0507 qualify function with its module"));
            }
            // Anonymous impl parameters are appended after all named parameters.
            let count = signature.generics.len();
            let implicit = signature.generics.iter().filter(|g| g.inferred()).count();
            let mut vars = bindings(count - implicit, explicit, n.1)?;
            vars.resize(count, None);
            for (i, _) in &constants {
                vars[*i] = None;
            }
            for (v, g) in vars.iter().zip(&signature.generics) {
                if let Some(t) = v {
                    t.check_kind(g.value, self.env, n.1)?;
                }
            }
            if out.len() != signature.params.len() {
                return Err(n.1.error("E0103 argument count"));
            }

            if n.0.starts_with('.')
                && let Some(t) = signature.params.first()
            {
                self.auto_borrow(&mut out[0], *t)?;
            }
            for (a, t) in out.iter_mut().zip(&signature.params) {
                self.reborrow_argument(a, *t)?;
                if !self.types.infer(*t, a.info, &mut vars) {
                    return Err(self.types.type_mismatch(
                        a.info,
                        *t,
                        a.span,
                        "E0103 argument type",
                    ));
                }
            }
            if !self.types.equalities.is_empty() {
                for (i, g) in signature.generics.iter().enumerate() {
                    let Some(receiver) = vars[i] else {
                        continue;
                    };
                    for bound in &g.bounds {
                        let Some(items) = self.types.equalities.get(&bound.1.start) else {
                            continue;
                        };
                        for (item, pattern) in items {
                            if let Ok(actual) =
                                self.types.projection(self.env, &bound.0, receiver, item)
                                && !self.types.infer(*pattern, actual, &mut vars)
                            {
                                return Err(n.1.error(format!(
                                    "E0402 associated type mismatch for {}::{item}",
                                    bound.0
                                )));
                            }
                        }
                    }
                }
            }
            if vars.iter().any(Option::is_none)
                && let Some(t) = hint
            {
                let mut trial = vars.clone();
                if self.types.infer(signature.ret, t, &mut trial) {
                    vars = trial
                }
            }
            // An impl Fn(T) -> U argument also constrains T and U.
            if !self.types.callable_params.is_empty() {
                for (i, g) in signature.generics.iter().enumerate() {
                    if let Some(spec) = self.types.callable_params.get(&g.name.1.start)
                        && let Some(actual) = vars[i].and_then(|t| self.callable(t))
                    {
                        self.infer_callable(spec, actual, &mut vars, n.1)?;
                    }
                }
            }
            for (i, _) in &constants {
                vars[*i].get_or_insert(Ty::Never);
            }
            let args = finish(vars, n.1)?;
            self.solver
                .bounds(self.types, self.env, &signature.generics, &args)
                .map_err(|s| n.1.error(format!("E0402 {s}")))?;
            for (g, &t) in signature.generics.iter().zip(&args) {
                if let Some(spec) = self.types.callable_params.get(&g.name.1.start) {
                    self.check_callable(t, &spec.substitute(self.types, &args), n.1)?;
                }
            }
            if signature.ret == Ty::Never {
                return Err(n.1.error("E0803 unresolved impl return type"));
            }
            let ret = self.types.subst(signature.ret, &args);
            if !constants.is_empty() && unresolved(self.types, ret) {
                return Err(n.1.error(
                    "E0604 dependent result requires a known comptime argument or a result type",
                ));
            }
            if let Some(injection) = signature.site {
                out.push(self.calls.argument(injection, &mut self.sites, n.1));
            }
            if signature.template.is_some() {
                (self.instance(key, signature, args, n.1)?, ret)
            } else {
                (Site::Direct(signature.id, args, constants), ret)
            }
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
        self.expected(e, projection, None)
    }
    fn expected(
        &mut self,
        e: Expr<Name, Name, Height>,
        projection: bool,
        hint: Option<Ty>,
    ) -> Result<ExprT> {
        let (kind, ty) = match e.kind {
            Kind::Try(body, annotation) => {
                let annotation = annotation
                    .map(|t| self.concrete(t))
                    .or_else(|| hint.filter(|t| self.types.try_parts(*t, e.span).is_ok()));
                if let Some(t) = annotation {
                    self.types.try_parts(t, e.span)?;
                }
                self.tries.push(annotation);
                self.scopes.push(HashMap::new());
                let success_hint = annotation.map(|t| self.types.args(t)[0]);
                let (mut body, success) = self.block_hint(body, success_hint)?;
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
                    self.types
                        .expect(success, args[0], body.end, "E0901 try success type")?;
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
                if id == outer
                    && args[1..] != expected[1..]
                    && self.types.records[id].name.0 == "std$core$Result"
                {
                    return Err(e.span.error("E0901 incompatible ? error type. Convert it with core::map_err(value, [] |e| { ... })?"));
                }
                if id != outer || args[1..] != expected[1..] {
                    return Err(e.span.error("E0901 incompatible ? carrier or error type"));
                }
                (Kind::Question(Box::new(value), function), args[0])
            }
            Kind::Is(value, mut patterns) => {
                // Project an address even for non-Copy fields and indexed elements.
                let mut value = match *value {
                    Expr {
                        kind: Kind::Builtin(Builtin::Index, args),
                        span,
                        ..
                    } => self.builtin(Builtin::IndexRef(false), args, span)?,
                    Expr {
                        kind: Kind::Builtin(Builtin::Load, args),
                        span,
                        ..
                    } => self.builtin(Builtin::Reborrow(false), args, span)?,
                    other => self.project(other, true)?,
                };
                let root = match value.info {
                    Ty::Ref(i, _) => self.types.elem(i),
                    ty => ty,
                };
                let id = root
                    .head()
                    .filter(|i| self.types.records[*i].enumeration)
                    .ok_or_else(|| value.span.error("E0501 'is' requires an enum"))?;
                let record = &self.types.records[id];
                let args = self.types.args(root);
                let mut seen = vec![false; record.fields.len()];
                for pattern in &mut patterns {
                    pattern.index = self
                        .types
                        .variant_pattern(record, &args, &pattern.name, pattern.payload, &mut seen)?
                        .0;
                }
                if !matches!(value.info, Ty::Ref(_, false)) {
                    self.auto_borrow(&mut value, Ty::Ref(self.types.intern(root), false))?;
                }
                (Kind::Is(Box::new(value), patterns), Ty::Bool)
            }
            Kind::Match(value, arms) => {
                let value = self.expr(*value)?;
                let root = match value.info {
                    Ty::Ref(i, false) => {
                        if arms
                            .iter()
                            .any(|a| !a.borrow && a.binding.as_ref().is_some_and(|n| n.0 != "_"))
                        {
                            return Err(value.span.error("E0503 use ref binding on borrowed enum"));
                        }
                        self.types.elem(i)
                    }
                    t => t,
                };
                let id = root
                    .head()
                    .filter(|i| self.types.records[*i].enumeration)
                    .ok_or_else(|| value.span.error("E0501 match requires enum"))?;
                let record = &self.types.records[id];
                let args = self.types.args(root);
                let mut seen = vec![false; record.fields.len()];
                let mut result = Ty::Never;
                let mut resolved = vec![];
                for arm in arms {
                    if arm.name.0.starts_with('$') {
                        self.scopes.push(HashMap::new());
                        let (body, ty) = self.block_hint(arm.body, hint)?;
                        if arm.name.0 == "$diverge" && ty != Ty::Never {
                            return Err(arm.name.1.error("E0501 let else must exit"));
                        }
                        if result == Ty::Never {
                            result = ty
                        } else {
                            self.types
                                .expect(ty, result, arm.name.1, "E0105 incompatible arms")?
                        }
                        seen.fill(true);
                        resolved.push(Arm {
                            name: arm.name,
                            index: 0,
                            binding: None,
                            borrow: false,
                            body,
                        });
                        continue;
                    }
                    let (index, field) = self.types.variant_pattern(
                        record,
                        &args,
                        &arm.name,
                        arm.binding.is_some(),
                        &mut seen,
                    )?;
                    self.scopes.push(HashMap::new());
                    let binding = match arm.binding {
                        None => None,
                        Some(n) => {
                            if n.0 == "_" {
                                None
                            } else {
                                if !arm.borrow
                                    && !self.types.copy(field)
                                    && (record.hook.is_some() || !self.types.movable(field))
                                {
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
                    };
                    let (body, ty) = self.block_hint(arm.body, hint)?;
                    if result == Ty::Never {
                        result = ty
                    } else {
                        self.types
                            .expect(ty, result, arm.name.1, "E0105 incompatible arms")?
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
            // Keep contextual literals with their original precision until
            // a numeric generic is specialized.
            Kind::Lit(Value::Int(n))
                if n >= 0 && hint.is_some_and(|t| self.types.numeric_param(t)) =>
            {
                (
                    Kind::Builtin(Builtin::Number(n as u64, None), vec![]),
                    hint.unwrap(),
                )
            }
            Kind::Builtin(op @ Builtin::Number(_, None), _)
                if hint.is_some_and(|t| self.types.numeric_param(t)) =>
            {
                (Kind::Builtin(op, vec![]), hint.unwrap())
            }
            Kind::Builtin(op @ Builtin::Decimal(..), _)
                if hint.is_some_and(|t| matches!(t, Ty::Param(_)) && self.types.floating(t)) =>
            {
                (Kind::Builtin(op, vec![]), hint.unwrap())
            }
            Kind::Lit(Value::Int(n)) if n >= 0 && hint.is_some_and(Ty::numeric) => {
                return integer(n as u64, hint, e.span, self.types.layout());
            }
            Kind::Lit(v) => (Kind::Lit(v), v.ty()),
            Kind::Builtin(Builtin::Closure(id), mut args) => {
                if let Some(Ty::CFunction(index)) = hint {
                    return self.c_callback(index, id, args.pop().unwrap(), e.span);
                }
                return self.make_closure(id, args.pop().unwrap(), e.span, None);
            }
            Kind::Builtin(Builtin::Decimal(d, f), _) => {
                let v = if hint == Some(Ty::F32) {
                    if !f32::from_bits(f).is_finite() {
                        return Err(e.span.error("E0003 f32 literal out of range"));
                    }
                    Value::F32(f)
                } else {
                    Value::F64(d)
                };
                (Kind::Lit(v), v.ty())
            }
            Kind::Builtin(Builtin::Negate, mut args) => {
                // The positive magnitude of MIN cannot be typed on its own.
                let magnitude = match args[0].kind {
                    Kind::Builtin(Builtin::Number(n, suffix), _) => Some((n, suffix.or(hint))),
                    Kind::Lit(Value::Int(n)) if n >= 0 => Some((n as u64, hint)),
                    _ => None,
                };
                if let Some((n, ty)) = magnitude
                    && let ty = ty.unwrap_or(Ty::I32)
                    && ty.signed()
                    && -(n as i128) == ty.limits(self.types.layout()).0
                {
                    let v = Value::I64((-(n as i128)) as i64)
                        .cast(ty, self.types.layout())
                        .unwrap();
                    return Ok(Expr {
                        kind: Kind::Lit(v),
                        info: ty,
                        span: e.span,
                    });
                }
                let x = self.expected(
                    args.remove(0),
                    false,
                    hint.filter(|&t| self.types.number(t)),
                )?;
                let ty = x.info;
                if self.types.floating(ty) {
                    if let Kind::Lit(v) = x.kind {
                        (Kind::Lit(v.negate().unwrap()), ty)
                    } else {
                        (Kind::Builtin(Builtin::Negate, vec![x]), ty)
                    }
                } else if ty.integer() {
                    let zero = integer(0, Some(ty), e.span, self.types.layout())?;
                    (Kind::Binary(Op::Sub, Box::new(zero), Box::new(x)), ty)
                } else {
                    return Err(e.span.error("E0109 expected number"));
                }
            }
            Kind::Builtin(Builtin::Number(v, suffix), _) => {
                if suffix.or(hint) == Some(Ty::Usize) && v > self.types.layout().usize_max {
                    return Err(e.span.error("E0003 usize literal out of range"));
                }
                return integer(v, suffix.or(hint), e.span, self.types.layout());
            }
            Kind::Builtin(Builtin::Format(sink), args) => return self.format(sink, args, e.span),
            Kind::Builtin(Builtin::Select, args) => return self.select(args, e.span, hint),
            Kind::Builtin(Builtin::For(inclusive), args) => {
                return self.for_loop(args, inclusive, e.span);
            }
            Kind::Builtin(Builtin::Hint(t), mut args) => {
                let t = self.concrete(t);
                let v = self.expected(args.remove(0), false, Some(t))?;
                self.types.expect(v.info, t, v.span, "E0109 binding type")?;
                return Ok(v);
            }
            Kind::Builtin(Builtin::Complement, mut args) => {
                let x = self.expected(args.remove(0), false, hint)?;
                let t = x.info;
                let mask = match t {
                    Ty::I8 => Value::I8(-1),
                    Ty::I16 => Value::I16(-1),
                    Ty::Isize => Value::Isize(-1),
                    Ty::U16 => Value::U16(u16::MAX),
                    Ty::I32 => Value::Int(-1),
                    Ty::I64 => Value::I64(-1),
                    Ty::U32 => Value::U32(u32::MAX),
                    Ty::Usize => Value::Usize(self.types.layout().usize_max),
                    Ty::U64 => Value::Wide(u64::MAX),
                    Ty::U8 => Value::Byte(255),
                    _ => return Err(e.span.error("E0109 expected integer")),
                };
                let y = Expr {
                    kind: Kind::Lit(mask),
                    span: e.span,
                    info: t,
                };
                (Kind::Binary(Op::Xor, Box::new(x), Box::new(y)), t)
            }
            Kind::Builtin(op @ (Builtin::Array | Builtin::Repeat(_)), args)
                if matches!(hint, Some(Ty::Array(..))) =>
            {
                let Some(Ty::Array(i, _)) = hint else {
                    unreachable!()
                };
                let args = args
                    .into_iter()
                    .map(|a| Expr {
                        info: a.info,
                        span: a.span,
                        kind: Kind::Builtin(Builtin::Hint(self.types.elem(i)), vec![a]),
                    })
                    .collect();
                return self.builtin(op, args, e.span);
            }
            Kind::Read(n) if self.capture(&n).is_some() => {
                return self.read_capture(&n, projection);
            }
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
                let l = match self.lookup(&n) {
                    Ok((l, _)) => l,
                    Err(e) => return self.c_address(&n, e),
                };
                if self.hook && l.0 == 1 && !projection {
                    return Err(e.span.error("E0204 cannot move destructor receiver"));
                }
                (Kind::Read(l), self.locals[l.0])
            }
            Kind::Builtin(Builtin::Fields { owner: t, init }, mut args) => {
                let mut arg = args.pop().unwrap();
                let Kind::Lambda(mut labels, body) = arg.kind else {
                    unreachable!()
                };
                let label = labels.pop().unwrap();
                if init || !self.special.args.is_empty() {
                    return self.expand_fields(label, self.concrete(t), body, init, e.span);
                }
                if self.lookup(&label).is_ok()
                    || self.env.iter().any(|g| g.name.0 == label.0)
                    || self.fields.iter().any(|(n, _)| n.0 == label.0)
                {
                    return Err(label.1.error("E0604 conflicting field iterator"));
                }
                self.fields.push((label, t));
                arg.kind = Kind::Inline(body);
                let body = self.expr(arg)?;
                self.fields.pop();
                self.types
                    .expect(body.info, Ty::Unit, e.span, "E0604 field loop body")?;
                (
                    Kind::Builtin(
                        Builtin::Fields {
                            owner: t,
                            init: false,
                        },
                        vec![body],
                    ),
                    Ty::Unit,
                )
            }
            Kind::Builtin(Builtin::Eval, args) => {
                let value = self.comptime_operand(args.into_iter().next().unwrap(), hint)?;
                let info = Builtin::Eval
                    .result(&[value.info], self.types)
                    .map_err(|s| e.span.error(format!("E0301 Eval: {s}")))?;
                (Kind::Builtin(Builtin::Eval, vec![value]), info)
            }
            Kind::Builtin(op, args) => return self.builtin(op, args, e.span),
            Kind::Lambda(..) => return Err(e.span.error("E0801 unexpected lambda body")),
            Kind::Inline(body) => {
                let loops = std::mem::take(&mut self.loops);
                let nested = std::mem::replace(&mut self.in_lambda, true);
                self.scopes.push(HashMap::new());
                let (body, t) = self.block_hint(body, hint)?;
                self.loops = loops;
                self.in_lambda = nested;
                (Kind::Inline(body), t)
            }
            Kind::Call(mut n, mut args, explicit)
                if n.0 == "$invoke" || self.local_callee(&n).is_some() =>
            {
                if !explicit.is_empty() {
                    return Err(n.1.error("E0803 unexpected closure type arguments"));
                }
                let recv = if n.0 == "$invoke" {
                    args.remove(0)
                } else {
                    if let Some(i) = n.0.rfind('$') {
                        n.0.drain(..=i);
                    }
                    Expr {
                        span: n.1,
                        kind: Kind::Read(n),
                        info: 1,
                    }
                };
                return self.invoke_closure(recv, args, e.span);
            }
            Kind::Call(mut n, args, explicit) if n.0.starts_with("$trailing.") => {
                n.0.drain(.."$trailing.".len());
                self.resolve_associated(&mut n)?;
                if self.local_callee(&n).is_some()
                    || !n.0.starts_with('.') && !self.defs.get(&n.0).is_some_and(|s| s.trailing)
                {
                    return Err(n.1.error("E0801 trailing closure requires #[trailing]"));
                }
                let explicit = self.explicit(&n, explicit)?;
                let out = self.arguments(&n, args, &explicit.args, hint)?;
                return self.call(n, out, explicit, e.span, true, hint);
            }
            Kind::Call(mut n, args, explicit) => {
                if n.0 == "#unique" && explicit.is_empty() {
                    return self.unique(args, e.span);
                }
                if matches!(n.0.as_str(), "#attr" | "#has_attr") && explicit.is_empty() {
                    return self.attribute(&n, &args, e.span);
                }
                if n.0 == "#field_ref" && explicit.is_empty() {
                    return self.field_ref(args, e.span);
                }
                if n.0 == "caller_site" && !self.defs.contains_key(&n.0) {
                    let error = || {
                        n.1.error(
                            "E0605 caller_site() requires #[caller_site] on the enclosing function",
                        )
                    };
                    if !args.is_empty() || !explicit.is_empty() {
                        return Err(error());
                    }
                    let (id, _) = self
                        .lookup(&Name("$site".into(), n.1))
                        .map_err(|_| error())?;
                    return Ok(Expr {
                        span: e.span,
                        kind: Kind::Read(id),
                        info: Ty::U64,
                    });
                }
                if n.0 == "record.$record" {
                    let id = hint
                        .and_then(Ty::head)
                        .ok_or_else(|| n.1.error("E0401 missing contextual type"))?;
                    n.0 = format!("record.{}", self.types.records[id].name.0);
                }
                self.resolve_associated(&mut n)?;
                let mut explicit = self.explicit(&n, explicit)?;
                let owner =
                    n.0.strip_prefix("record.")
                        .unwrap_or(&n.0)
                        .split("::")
                        .next()
                        .unwrap();
                if explicit.args.is_empty()
                    && let Some(t) = hint
                    && t.head().is_some()
                    && t.head() == self.types.record(owner)
                {
                    explicit.args = self.types.args(t)
                }
                if !explicit.args.is_empty()
                    && let Some(id) = self.types.record(owner)
                {
                    for (arg, kind) in explicit.args.iter().zip(&self.types.record_params[id]) {
                        arg.check_kind(*kind, self.env, n.1)?;
                    }
                }
                if matches!(
                    n.0.as_str(),
                    "size_of" | "same_type" | "is_copy" | "is_movable" | "align_of" | "field_count"
                ) {
                    for arg in &explicit.args {
                        arg.check_kind(None, self.env, n.1)?;
                    }
                    let (op, info) = match (n.0.as_str(), explicit.args.as_slice()) {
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
                    let mut vars = bindings(record.arity, explicit.args, n.1)?;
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
                        let v = self.expected(arg, false, self.known(payload, &vars))?;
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

                if !explicit.args.is_empty() && Builtin::named(&n.0, self.types).is_some() {
                    return Err(n.1.error("E0401 unexpected type arguments"));
                }
                if matches!(n.0.as_str(), ".len" | "len") && args.len() == 1 {
                    let mut out = if n.0 == ".len" {
                        self.arguments(&n, args, &explicit.args, hint)?
                    } else {
                        vec![self.project(args.into_iter().next().unwrap(), true)?]
                    };
                    let root = out[0].info;
                    if matches!(out[0].kind, Kind::Field(..))
                        && self.types.storage_of(root).is_some()
                    {
                        self.auto_borrow(&mut out[0], Ty::Ref(self.types.intern(root), false))?;
                    }
                    if let Ok(info) = Builtin::Len.result(&[out[0].info], self.types) {
                        return Ok(Expr {
                            kind: Kind::Builtin(Builtin::Len, out),
                            span: e.span,
                            info,
                        });
                    }
                    return self.call(n, out, explicit, e.span, false, hint);
                }
                if let Some(op) = crate::ffi::Pointer::named(self.types, &n.0, &explicit.args, n.1)?
                {
                    return self.builtin(Builtin::Pointer(op), args, e.span);
                }
                if let Some(op) = crate::math::Math::named(&n.0) {
                    if !explicit.args.is_empty() {
                        return Err(n.1.error("E0401 unexpected type arguments"));
                    }
                    let values = args
                        .into_iter()
                        .map(|a| self.expected(a, false, op.input_hint(hint)))
                        .collect::<Result<Vec<_>>>()?;
                    let op = Builtin::Math(op);
                    let info = op
                        .result(
                            &values.iter().map(|a| a.info).collect::<Vec<_>>(),
                            self.types,
                        )
                        .map_err(|msg| n.1.error(format!("E0109 {msg}")))?;
                    return Ok(Expr {
                        kind: Kind::Builtin(op, values),
                        info,
                        span: e.span,
                    });
                }
                if let Some(op) = Builtin::named(&n.0, self.types) {
                    return self.builtin(op, args, e.span);
                }
                if !self.types.storage.is_empty()
                    && let Some(op) = Heap::named(&n.0)
                {
                    if matches!(op, Heap::BoxInit(_))
                        && args.len() != if n.0 == "std$memory$boxed" { 1 } else { 2 }
                    {
                        return Err(n
                            .1
                            .error("E1001 expected boxed(value) or box_in(allocator, value)"));
                    }
                    let mut values = vec![];
                    for a in args {
                        values.push(self.expr(a)?)
                    }
                    for arg in &explicit.args {
                        arg.check_kind(None, self.env, n.1)?;
                    }
                    return self.types.heap_expr(op, explicit.args, values, e.span);
                }
                let named = n.0.strip_prefix("record.");
                if let Some(id) = self.types.record(named.unwrap_or(&n.0)) {
                    self.types.reference(n.1, self.types.records[id].name.1);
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
                    let mut vars = bindings(self.types.records[id].arity, explicit.args, n.1)?;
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
                        crate::imports::visible(&self.types.visibility, fields[i].0.1, n.1)?;
                        let v = self.expected(arg, false, self.known(fields[i].1, &vars))?;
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
                    self.types.expect(a.info, Ty::I32, a.span, "E0103 trace")?;
                    let ty = if a.info == Ty::Never {
                        Ty::Never
                    } else {
                        Ty::Unit
                    };
                    (Kind::Trace(Box::new(a)), ty)
                } else {
                    let out = self.arguments(&n, args, &explicit.args, hint)?;
                    return self.call(n, out, explicit, e.span, false, hint);
                }
            }
            Kind::Field(base, name, _) => {
                if let Kind::Read(label) = &base.kind
                    && let Some(&(t, i)) = self.special.fields.get(&label.0)
                {
                    let (kind, info) = match name.as_str() {
                        "index" => (Kind::Lit(Value::Int(i as i32)), Ty::I32),
                        "name" => (
                            Kind::Builtin(Builtin::FieldName(t, FieldIndex::Known(i)), vec![]),
                            Ty::Slice(self.types.intern(Ty::U8), false),
                        ),
                        "size" => (
                            Kind::Builtin(Builtin::Size(self.field_type(label)?), vec![]),
                            Ty::I32,
                        ),
                        _ => return Err(e.span.error("E0604 unknown field property")),
                    };
                    return Ok(Expr {
                        kind,
                        info,
                        span: e.span,
                    });
                }
                if let Kind::Read(label) = &base.kind
                    && let Some(i) = self.fields.iter().position(|(n, _)| n.0 == label.0)
                {
                    let t = self.fields[i].1;
                    let slot = self.env.len() + i;
                    let (op, info) = match name.as_str() {
                        "index" => (Builtin::Param(slot), Ty::I32),
                        "name" => (
                            Builtin::FieldName(t, FieldIndex::Slot(slot)),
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
                        kind: Kind::Builtin(Builtin::Index, args),
                        span,
                        ..
                    } => self.builtin(Builtin::IndexPlace, args, span)?,
                    Expr {
                        kind: Kind::Builtin(Builtin::Load, mut args),
                        ..
                    } => {
                        let value = self.project(args.remove(0), true)?;
                        let writable = matches!(value.info, Ty::Ptr(_, true));
                        self.pointer_place(value, writable)?
                    }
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
                crate::imports::visible(&self.types.visibility, field.0.1, e.span)?;
                self.types.reference(
                    Span {
                        start: e.span.end.saturating_sub(name.len()),
                        ..e.span
                    },
                    field.0.1,
                );
                let field_ty = self.types.subst(field.1, &self.types.args(root));
                if !projection && !self.types.copy(field_ty) {
                    return Err(e.span.error("E0204 cannot move out of a field"));
                }
                (Kind::Field(Box::new(base), name, idx), field_ty)
            }
            Kind::Trace(..) | Kind::Construct(..) => unreachable!(),
            Kind::Binary(op, l, r) => {
                let numeric = hint.filter(|&t| self.types.number(t));
                let (l, r) = if inference_priority(&l) < inference_priority(&r) {
                    let r = self.expected(*r, false, numeric)?;
                    (self.expected(*l, false, Some(r.info))?, r)
                } else {
                    let l = self.expected(*l, false, numeric)?;
                    let r = self.expected(*r, false, Some(l.info))?;
                    (l, r)
                };
                let mut ty = if matches!(op, Op::Eq) {
                    if !self.types.number(l.info)
                        && !matches!(l.info, Ty::Never | Ty::Bool | Ty::Ptr(..))
                    {
                        return Err(l.span.error("E0109 expected scalar"));
                    }
                    if l.info != Ty::Never {
                        self.types
                            .expect(r.info, l.info, r.span, "E0109 equality")?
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
            Kind::If(c, y, n) if matches!(c.kind, Kind::Builtin(Builtin::Chosen(true), _)) => {
                self.scopes.push(HashMap::new());
                let (y, ty) = self.block_hint(y, hint)?;
                let c = Expr {
                    kind: Kind::Lit(Value::Bool(true)),
                    info: Ty::Bool,
                    span: c.span,
                };
                let cond = Expr {
                    span: c.span,
                    info: Ty::Bool,
                    kind: Kind::Builtin(Builtin::Eval, vec![c]),
                };
                (
                    Kind::If(
                        Box::new(cond),
                        y,
                        Block {
                            stmts: vec![],
                            tail: None,
                            end: n.end,
                        },
                    ),
                    ty,
                )
            }
            Kind::If(c, y, n) => {
                if !self.special.args.is_empty()
                    && let Some(test) = self.predicate(&c)?
                {
                    self.scopes.push(HashMap::new());
                    let (body, info) = self.block_hint(if test { y } else { n }, hint)?;
                    return Ok(Expr {
                        kind: Kind::Inline(body),
                        info,
                        span: e.span,
                    });
                }
                let c = self.expr(*c)?;
                self.types
                    .expect(c.info, Ty::Bool, c.span, "E0104 condition")?;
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
                let (y, a) = self.block_hint(y, hint)?;
                if let Some((_, saved)) = &refinement {
                    self.locals[..saved.len()].copy_from_slice(saved)
                }
                self.scopes.push(HashMap::new());
                let (n, b) = self.block_hint(n, hint)?;
                let ty = if c.info == Ty::Never {
                    Ty::Never
                } else if a == Ty::Never {
                    b
                } else if let Some((subst, _)) = &refinement
                    && self.types.subst(b, subst) == a
                {
                    b
                } else {
                    self.types.expect(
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

// Infer from typed operands before decimal literals, then integer literals.
fn inference_priority(e: &Expr<Name, Name, Height>) -> u8 {
    match &e.kind {
        Kind::Lit(Value::Int(_)) | Kind::Builtin(Builtin::Number(_, None), _) => 0,
        Kind::Builtin(Builtin::Decimal(..), _) => 1,
        Kind::Builtin(Builtin::Negate, args) => inference_priority(&args[0]),
        _ => 2,
    }
}

fn integer(
    x: u64,
    hint: Option<Ty>,
    span: Span,
    layout: crate::target::TargetLayout,
) -> Result<ExprT> {
    let ty = hint.filter(|t| t.numeric()).unwrap_or(Ty::I32);
    let v = Value::Wide(x)
        .cast(ty, layout)
        .ok_or_else(|| span.error("E0003 integer literal out of range"))?;
    Ok(Expr {
        kind: Kind::Lit(v),
        info: v.ty(),
        span,
    })
}

impl Checker<'_> {
    fn known(&self, t: Ty, vars: &[Option<Ty>]) -> Option<Ty> {
        if !self.types.free(t) {
            return Some(t);
        }
        let subst = vars
            .iter()
            .map(|v| v.unwrap_or(Ty::Never))
            .collect::<Vec<_>>();
        let ty = self.types.subst(t, &subst);
        (!unresolved(self.types, ty)).then_some(ty)
    }
    fn arguments(
        &mut self,
        n: &Name,
        args: Vec<Expr<Name, Name, Height>>,
        explicit: &[Ty],
        hint: Option<Ty>,
    ) -> Result<Vec<ExprT>> {
        // For homogeneous numeric parameters a typed argument anywhere in
        // the list determines contextual literal widths. Preserve call order.
        if let Some(sig) = self.defs.get(&n.0)
            && sig.generics.len() == 1
            && sig.generics[0].implies("Number")
            && sig.params.iter().all(|p| *p == Ty::Param(0))
            && !args.is_empty()
        {
            let anchor = args
                .iter()
                .enumerate()
                .max_by_key(|(_, x)| inference_priority(x))
                .unwrap()
                .0;
            let mut args = args;
            let expected = explicit
                .first()
                .copied()
                .or_else(|| hint.filter(|t| sig.ret == Ty::Param(0) && self.types.number(*t)));
            let first = self.expected(args.remove(anchor), false, expected)?;
            let mut values = args
                .into_iter()
                .map(|a| self.expected(a, false, Some(first.info)))
                .collect::<Result<Vec<_>>>()?;
            values.insert(anchor, first);
            return Ok(values);
        }
        // Other hints flow from known types and earlier arguments. The
        // normal call resolver remains authoritative for bounds and arity.
        let mut out = Vec::with_capacity(args.len());
        let method = n.0.strip_prefix('.');
        let mut sig = self.defs.get(&n.0);
        let mut vars = vec![];
        for (i, arg) in args.into_iter().enumerate() {
            if i == 0
                && let Some(method) = method
            {
                let recv = match arg {
                    Expr {
                        kind: Kind::Builtin(Builtin::Index, args),
                        span,
                        ..
                    } => self.builtin(Builtin::IndexPlace, args, span)?,
                    arg => self.project(arg, true)?,
                };
                let root = if let Ty::Ref(id, _) = recv.info {
                    self.types.elem(id)
                } else {
                    recv.info
                };
                sig = root
                    .head()
                    .and_then(|id| self.defs.get(&format!("method.{id}.{method}")));
                if let Some(s) = sig {
                    vars.resize(s.generics.len(), None);
                    if let Some(&param) = s.params.first() {
                        let pat = if let Ty::Ref(id, _) = param {
                            self.types.elem(id)
                        } else {
                            param
                        };
                        self.types.infer(pat, root, &mut vars);
                    }
                }
                out.push(recv);
                continue;
            }
            let mut expected = None;
            let mut pattern = None;
            if let Some(s) = sig {
                if i == 0 {
                    vars.resize(s.generics.len(), None);
                    for ((slot, _), t) in vars
                        .iter_mut()
                        .zip(&s.generics)
                        .filter(|(_, g)| !g.inferred())
                        .zip(explicit)
                    {
                        *slot = (*t != Ty::Never).then_some(*t)
                    }
                    if let Some(t) = hint
                        && !vars.is_empty()
                    {
                        let mut trial = vars.clone();
                        if self.types.infer(s.ret, t, &mut trial) {
                            vars = trial
                        }
                    }
                }
                if let Some(&t) = s.params.get(i) {
                    pattern = Some(t);
                    expected = self.known(t, &vars)
                }
            }
            let v = if matches!(expected, Some(Ty::CFunction(_))) {
                self.expected(arg, false, expected)?
            } else if let Kind::Builtin(Builtin::Closure(id), mut args) = arg.kind {
                let hint = if let (Some(s), Some(Ty::Param(k))) = (sig, pattern) {
                    self.types
                        .callable_params
                        .get(&s.generics[k].name.1.start)
                        .map(|spec| {
                            let known = vars
                                .iter()
                                .map(|t| t.unwrap_or(Ty::Never))
                                .collect::<Vec<_>>();
                            spec.substitute(self.types, &known)
                        })
                } else {
                    None
                };
                self.make_closure(id, args.pop().unwrap(), arg.span, hint)?
            } else {
                self.expected(arg, false, expected)?
            };
            if let Some(t) = pattern
                && !vars.is_empty()
            {
                self.types.infer(t, v.info, &mut vars);
                // A producer's output supplies the next closure's parameter
                // type before the closure body is checked.
                if let (Some(s), Ty::Param(k)) = (sig, t)
                    && let Some(spec) = self.types.callable_params.get(&s.generics[k].name.1.start)
                    && let Some(actual) = self.callable(v.info)
                {
                    self.infer_callable(spec, actual, &mut vars, v.span)?;
                }
            }
            out.push(v);
        }
        Ok(out)
    }
    // Passing an existing &mut binding to a declared &mut parameter is
    // shorthand for &mut *binding. Check the parameter before substitution:
    // a by-value T must still move, even if it is instantiated with &mut U.
    fn reborrow_argument(&self, arg: &mut ExprT, declared: Ty) -> Result<()> {
        if matches!(declared, Ty::Ref(_, true))
            && matches!(arg.info, Ty::Ref(_, true))
            && matches!(arg.kind, Kind::Read(_))
        {
            self.auto_borrow(arg, declared)?;
        }
        Ok(())
    }

    fn auto_borrow(&self, v: &mut ExprT, param: Ty) -> Result<()> {
        let Ty::Ref(_, mutable) = param else {
            if let Ty::Ref(i, _) = v.info
                && self.types.copy(self.types.elem(i))
            {
                let inner = self.types.elem(i);
                let old = std::mem::replace(
                    v,
                    Expr {
                        kind: Kind::Lit(Value::Unit),
                        info: inner,
                        span: v.span,
                    },
                );
                v.kind = Kind::Builtin(Builtin::Load, vec![old]);
                return Ok(());
            }
            if self.hook && matches!(v.kind, Kind::Read(Local(1))) {
                return Err(v.span.error("E0204 cannot move destructor receiver"));
            }
            if matches!(v.kind, Kind::Field(..)) && !self.types.copy(v.info) {
                return Err(v.span.error("E0204 cannot move out of a field"));
            }
            return Ok(());
        };
        let op = if let Ty::Ref(_, w) = v.info {
            if mutable && !w {
                return Err(v.span.error("E0301 expected mutable receiver"));
            }
            Builtin::Reborrow(mutable)
        } else {
            if mutable && matches!(v.kind, Kind::Field(..) | Kind::Read(_)) && !self.writable(v) {
                return Err(v.span.error("E0301 expected mutable receiver"));
            }
            Builtin::Borrow(mutable)
        };
        let info = op
            .result(&[v.info], self.types)
            .map_err(|s| v.span.error(s))?;
        let old = std::mem::replace(
            v,
            Expr {
                kind: Kind::Lit(Value::Unit),
                info,
                span: v.span,
            },
        );
        v.kind = Kind::Builtin(op, vec![old]);
        Ok(())
    }
}
