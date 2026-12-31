use super::*;

type Ast = Expr<Name, Name, Height>;

// Only factories need a concrete return layout before their callers can
// be checked. Resolve their acyclic dependencies in one pass. Cycles
// stay unresolved and the normal call checker diagnoses the use site.
pub(super) fn order_factories(types: &Types, items: &mut [Function]) {
    let factories: HashMap<_, _> = items
        .iter()
        .filter(|f| types.callable_returns.contains_key(&f.name.1.start))
        .map(|f| (f.name.0.as_str(), f.name.1.start))
        .collect();
    let mut waiting = HashMap::<usize, usize>::new();
    let mut callers = HashMap::<usize, Vec<usize>>::new();
    let mut ready = vec![];
    for f in items.iter() {
        let id = f.name.1.start;
        if !types.callable_returns.contains_key(&id) {
            continue;
        }
        let count = waiting.entry(id).or_default();
        for call in types.factory_calls.get(&id).into_iter().flatten() {
            if let Some(&callee) = factories.get(call.as_str()) {
                callers.entry(callee).or_default().push(id);
                *count += 1;
            }
        }
        if *count == 0 {
            ready.push(id);
        }
    }
    let mut rank = HashMap::new();
    while let Some(id) = ready.pop() {
        rank.insert(id, rank.len());
        for parent in callers.get(&id).into_iter().flatten() {
            let n = waiting.get_mut(parent).unwrap();
            *n -= 1;
            if *n == 0 {
                ready.push(*parent);
            }
        }
    }
    items.sort_by_key(|f| rank.get(&f.name.1.start).copied().unwrap_or(usize::MAX));
}

impl Callable {
    pub(super) fn substitute(&self, types: &Types, args: &[Ty]) -> Self {
        Self {
            mutable: self.mutable,
            params: self.params.iter().map(|&t| types.subst(t, args)).collect(),
            ret: types.subst(self.ret, args),
        }
    }
}

impl Checker<'_> {
    pub(super) fn local_callee<'n>(&self, n: &'n Name) -> Option<&'n str> {
        if (self.types.closures.is_empty()
            && self.types.callable_params.is_empty()
            && self.types.c_functions.borrow().is_empty())
            || self.types.visibility.qualified.contains(&n.1.start)
            || n.0.starts_with(['.', '$'])
        {
            return None;
        }
        // Resolution qualified a same-file function before local scopes
        // existed. A local callable still takes precedence over that name.
        let key = n.0.rsplit('$').next()?;
        let ty = self
            .scopes
            .iter()
            .rev()
            .find_map(|s| s.get(key))
            .map(|(l, _)| self.locals[l.0])
            .or_else(|| self.captures.get(key).map(|(v, _)| v.info))?;
        let value = match ty {
            Ty::Ref(i, _) => self.types.elem(i),
            _ => ty,
        };
        (matches!(value, Ty::CFunction(_))
            || matches!(self.types.optional_pointer(value), Some(Ty::CFunction(_)))
            || self.callable(ty).is_some())
        .then_some(key)
    }
    pub(super) fn callable(&self, t: Ty) -> Option<Callable> {
        match t {
            Ty::Param(i) => self
                .types
                .callable_params
                .get(&self.env.get(i)?.name.1.start)
                .cloned(),
            Ty::Ref(i, _) if !matches!(self.types.elem(i), Ty::Ref(..)) => {
                self.callable(self.types.elem(i))
            }
            _ => {
                let (_, sig) = self.types.closure(t.head()?)?.target.get()?;
                Some(sig.substitute(self.types, &self.types.args(t)))
            }
        }
    }
    pub(super) fn check_callable(&self, t: Ty, want: &Callable, span: Span) -> Result<()> {
        if matches!(t, Ty::Ref(..)) {
            return Err(span.error("E0803 expected a closure value"));
        }
        let got = self
            .callable(t)
            .ok_or_else(|| span.error("E0803 expected a closure"))?;
        if got.params != want.params || got.ret != want.ret || got.mutable && !want.mutable {
            return Err(span.error("E0803 incompatible closure signature or mutability"));
        }
        Ok(())
    }
    pub(super) fn capture(&self, n: &Name) -> Option<&(ExprT, Capture)> {
        if self.captures.is_empty() || self.lookup(n).is_ok() {
            return None;
        }
        self.captures.get(&n.0)
    }
    pub(super) fn capture_pointer(&self, n: &Name, mutable: bool) -> Result<ExprT> {
        let (field, mode) = self.capture(n).unwrap();
        if mutable && !matches!(mode, Capture::Mutable | Capture::Borrow(true)) {
            return Err(n.1.error("E0803 immutable capture"));
        }
        let op = if matches!(mode, Capture::Borrow(_)) {
            Builtin::Reborrow(mutable)
        } else {
            Builtin::Borrow(mutable)
        };
        let info = op
            .result(&[field.info], self.types)
            .map_err(|s| n.1.error(s))?;
        Ok(Expr {
            kind: Kind::Builtin(op, vec![field.clone()]),
            info,
            span: n.1,
        })
    }
    pub(super) fn read_capture(&self, n: &Name, projection: bool) -> Result<ExprT> {
        let (field, mode) = self.capture(n).unwrap();
        let mut value = field.clone();
        value.span = n.1;
        if let Capture::Borrow(_) = mode {
            if projection {
                return Ok(value);
            }
            let Ty::Ref(i, _) = field.info else {
                unreachable!()
            };
            value = Expr {
                kind: Kind::Builtin(Builtin::Load, vec![value]),
                info: self.types.elem(i),
                span: n.1,
            };
        }
        if !projection && !self.types.copy(value.info) {
            return Err(n.1.error("E0803 cannot move out of a reusable closure"));
        }
        Ok(value)
    }

    pub(super) fn c_address(&self, n: &Name, e: Error) -> Result<ExprT> {
        let key = self
            .types
            .visibility
            .function_values
            .get(&n.1.start)
            .unwrap_or(&n.0);
        if !self.types.imports.contains(key) && !self.types.exports.contains(key) {
            return Err(e);
        }
        let f = self.defs.get(key).ok_or(e)?;
        crate::imports::visible(&self.types.visibility, f.span, n.1)?;
        if f.span.file != n.1.file && !self.types.visibility.qualified.contains(&n.1.start) {
            return Err(n.1.error("E0507 qualify function with its module"));
        }
        let sig = Callable {
            mutable: false,
            params: f.params.clone(),
            ret: f.ret,
        };
        if !f.generics.is_empty() || !self.types.valid_c_signature(&sig) {
            return Err(n
                .1
                .error("E0504 expected a native C function with scalar or pointer types"));
        }
        let index = self.types.intern_c_function(sig, n.1);
        Ok(Expr {
            kind: Kind::Builtin(Builtin::CAddress(index, f.id.0), vec![]),
            info: Ty::CFunction(index),
            span: n.1,
        })
    }

    pub(super) fn c_callback(
        &mut self,
        index: usize,
        id: usize,
        body: Ast,
        span: Span,
    ) -> Result<ExprT> {
        let closure = self.types.closure(id).unwrap();
        if !closure.captures.is_empty() {
            return Err(span.error("E0803 C function pointers require an empty capture list []"));
        }
        let sig = self.types.c_signature(index);
        let value = self.make_closure(id, body, span, Some(sig.clone()))?;
        self.check_callable(value.info, &sig, span)?;
        // There is no environment to construct. The generated C entry will
        // supply the empty receiver when invoking this closure's body.
        let target = closure.target.get().unwrap().0;
        Ok(Expr {
            kind: Kind::Builtin(Builtin::CAddress(index, target), vec![]),
            info: Ty::CFunction(index),
            span,
        })
    }
    pub(super) fn make_closure(
        &mut self,
        id: usize,
        lambda: Ast,
        span: Span,
        hint: Option<Callable>,
    ) -> Result<ExprT> {
        let c = self.types.closure(id).unwrap();
        let mut params = c.params.clone();
        let mut result = c.result;
        if let Some(spec) = hint {
            for (t, known) in params.iter_mut().zip(spec.params) {
                if *t == Ty::Never {
                    *t = known;
                }
            }
            if !unresolved(self.types, spec.ret) {
                result.get_or_insert(spec.ret);
            }
        }
        if params.iter().any(|&t| unresolved(self.types, t)) {
            return Err(
                span.error("E0803 annotate closure parameters or supply a callable context")
            );
        }
        let Kind::Lambda(names, body) = lambda.kind else {
            unreachable!()
        };
        let mutable = c
            .captures
            .iter()
            .any(|(_, m)| matches!(m, Capture::Borrow(true) | Capture::Mutable));
        // The nominal environment keeps the outer specialization arguments
        // even if a generic parameter occurs only inside the closure body.
        let mut env: Vec<_> = (0..c.generics).map(Ty::Param).collect();
        let mut fields = Vec::new();
        for (i, (n, mode)) in c.captures.iter().enumerate() {
            let raw = Expr {
                kind: Kind::Read(n.clone()),
                span: n.1,
                info: 1,
            };
            let value = match mode {
                Capture::Borrow(m) => self.builtin(Builtin::Borrow(*m), vec![raw], n.1)?,
                _ => self.expr(raw)?,
            };
            if *mode == Capture::Copy && !self.types.copy(value.info) {
                return Err(n.1.error("E0803 use move or borrow for a non-Copy capture"));
            }
            if !self.types.movable(value.info) {
                return Err(n.1.error("E0702 cannot move immovable capture"));
            }
            env.push(value.info);
            fields.push((i, value));
        }
        let info = self.types.app(id, env);
        let receiver = Ty::Ref(self.types.intern(info), mutable);
        let mut inner = Checker::new(
            self.types,
            self.solver,
            self.defs,
            self.env,
            result.unwrap_or(Ty::Never),
        );
        inner.generated = self.generated;
        // A closure belongs to its lexical function, even if other modules
        // or closures have shifted its compiler-generated definition index.
        inner.calls = std::mem::take(&mut self.calls);
        inner.in_lambda = result.is_none();
        let base = inner.bind(Name("$env".into(), span), false, receiver)?;
        for ((n, mode), (i, v)) in c.captures.iter().zip(&fields) {
            let read = Expr {
                kind: Kind::Read(base),
                span: n.1,
                info: receiver,
            };
            let field = Expr {
                kind: Kind::Field(Box::new(read), n.0.clone(), *i),
                span: n.1,
                info: v.info,
            };
            if inner.captures.insert(n.0.clone(), (field, *mode)).is_some() {
                return Err(n.1.error("E0803 duplicate capture"));
            }
        }
        for (n, &t) in names.into_iter().zip(&params) {
            if inner.captures.contains_key(&n.0) {
                return Err(n.1.error("E0803 parameter shadows capture"));
            }
            inner.bind(n, false, t)?;
        }
        let (body, actual) = inner.block_hint(body, result)?;
        self.calls = inner.calls;
        let ret = result.unwrap_or(actual);
        if ret == Ty::Never {
            return Err(span.error("E0803 annotate closure result"));
        }
        self.types
            .expect(actual, ret, span, "E0803 closure result")?;
        if ret
            .head()
            .is_some_and(|id| self.types.closure(id).is_some())
            && self.types.references(ret)
        {
            return Err(span.error("E0803 return an owned closure"));
        }
        inner.locals[0] = ret;
        let mut generated = self.generated.unwrap().borrow_mut();
        let def = self.defs.len() + generated.functions.len();
        let spec = Callable {
            mutable,
            params: params.clone(),
            ret,
        };
        c.target
            .set((def, spec))
            .map_err(|_| span.error("E0803 duplicate closure definition"))?;
        generated.functions.push(Typed {
            attrs: vec![],
            constant: false,
            sites: inner.sites,
            generic: !self.env.is_empty(),
            env: self.env.clone(),
            span,
            hook: false,
            sig: Sig {
                name: format!("closure.{id}"),
                params: std::iter::once(receiver).chain(params).collect(),
                ret,
            },
            locals: inner.locals,
            body,
        });
        Ok(Expr {
            kind: Kind::Construct(id, fields),
            span,
            info,
        })
    }
    pub(super) fn invoke_closure(&mut self, raw: Ast, args: Vec<Ast>, span: Span) -> Result<ExprT> {
        let mut recv = match raw {
            Expr {
                kind: Kind::Builtin(Builtin::Index, args),
                span,
                ..
            } => self.builtin(Builtin::IndexPlace, args, span)?,
            other => self.project(other, true)?,
        };
        let ty = if let Ty::Ref(i, _) = recv.info {
            self.types.elem(i)
        } else {
            recv.info
        };
        if matches!(self.types.optional_pointer(ty), Some(Ty::CFunction(_))) {
            return Err(span.error("E0504 unwrap the optional C function pointer with match, let ... else or ? before calling it"));
        }
        if let Ty::CFunction(index) = ty {
            let spec = self.types.c_signature(index);
            if args.len() != spec.params.len() {
                return Err(span.error("E0504 C function pointer argument count"));
            }
            if recv.info != ty {
                recv = Expr {
                    span,
                    info: ty,
                    kind: Kind::Builtin(Builtin::Load, vec![recv]),
                };
            }
            let mut values = vec![recv];
            for (arg, param) in args.into_iter().zip(spec.params) {
                let value = self.expected(arg, false, Some(param))?;
                self.types.expect(
                    value.info,
                    param,
                    value.span,
                    "E0103 C function pointer argument",
                )?;
                values.push(value);
            }
            return Ok(Expr {
                kind: Kind::Builtin(Builtin::CInvoke, values),
                info: spec.ret,
                span,
            });
        }
        let spec = self
            .callable(ty)
            .ok_or_else(|| span.error("E0803 expected callable value"))?;
        if args.len() != spec.params.len() {
            return Err(span.error("E0803 closure argument count"));
        }
        self.auto_borrow(&mut recv, Ty::Ref(self.types.intern(ty), spec.mutable))?;
        let mut values = vec![recv];
        for (raw, t) in args.into_iter().zip(spec.params) {
            let mut arg = self.expected(raw, false, Some(t))?;
            self.reborrow_argument(&mut arg, t)?;
            self.types
                .expect(arg.info, t, arg.span, "E0803 closure argument")?;
            values.push(arg);
        }
        let site = Def(self.sites.len());
        self.sites.push(Site::Closure(ty));
        Ok(Expr {
            kind: Kind::Call(site, values, vec![]),
            info: spec.ret,
            span,
        })
    }
}
