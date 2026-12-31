//! Restricted, deterministic evaluation of already typed scalar expressions.
use crate::{syntax::*, typed::*};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Hash, PartialEq, Eq)]
struct Key {
    target: &'static str,
    def: usize,
    types: Vec<Ty>,
    values: Vec<Value>,
}
struct Eval<'a> {
    types: &'a Types,
    functions: &'a [Typed],
    state: &'a mut State,
    sites: &'a [Site],
    bindings: &'a [Ty],
}
#[derive(Default)]
pub struct State {
    cache: HashMap<Key, Value>,
    active: HashSet<Key>,
    pub(crate) steps: usize,
    hits: usize,
    layouts: HashMap<Ty, (usize, usize)>,
    visiting: HashSet<Ty>,
}
enum Exit {
    Error(Error),
    Return(Value),
    Jump(bool),
}
type Outcome = std::result::Result<Value, Exit>;
impl From<Error> for Exit {
    fn from(e: Error) -> Self {
        Self::Error(e)
    }
}
type Frame = HashMap<usize, Value>;

pub fn closure_target(types: &Types, t: Ty, s: Span) -> Result<(Def, Vec<Ty>)> {
    let c = t
        .head()
        .and_then(|i| types.closure(i))
        .ok_or_else(|| s.error("E0803 expected closure"))?;
    let (def, _) = c
        .target
        .get()
        .ok_or_else(|| s.error("E0803 unresolved closure"))?;
    let mut args = types.args(t);
    args.truncate(c.generics);
    Ok((Def(*def), args))
}

pub fn validate_layouts(types: &Types) -> Result<()> {
    let mut state = State::default();
    let mut eval = Eval {
        state: &mut state,
        types,
        functions: &[],
        sites: &[],
        bindings: &[],
    };
    for (i, r) in types.records.iter().enumerate() {
        if r.arity == 0 {
            eval.layout(Ty::Struct(i), r.name.1)?;
        }
    }
    Ok(())
}
impl State {
    pub fn layout_of(&mut self, types: &Types, t: Ty, s: Span) -> Result<(usize, usize)> {
        Eval {
            state: self,
            types,
            functions: &[],
            sites: &[],
            bindings: &[],
        }
        .layout(t, s)
    }
    pub fn constant(
        &mut self,
        types: &Types,
        functions: &[Typed],
        sites: &[Site],
        bindings: &[Ty],
        expr: &ExprT,
    ) -> Result<Value> {
        let mut eval = Eval {
            state: self,
            types,
            functions,
            sites,
            bindings,
        };
        eval.constant(expr)
    }
    pub fn resolve(
        &mut self,
        types: &Types,
        functions: &[Typed],
        sites: &[Site],
        bindings: &[Ty],
        id: Def,
        span: Span,
    ) -> Result<(Def, Vec<Ty>)> {
        Eval {
            state: self,
            types,
            functions,
            sites,
            bindings,
        }
        .resolve(id, span)
    }
    pub fn report(&self) {
        eprintln!(
            "comptime steps: {}\ncomptime cache hits: {}",
            self.steps, self.hits
        )
    }
}
impl Eval<'_> {
    fn layout(&mut self, t: Ty, s: Span) -> Result<(usize, usize)> {
        if let Some(l) = self.state.layouts.get(&t) {
            return Ok(*l);
        }
        if !self.state.visiting.insert(t) || self.state.visiting.len() > 128 {
            return Err(s.error("E0602 cyclic or too deep layout"));
        }
        let overflow = || s.error("E0602 layout exceeds target limits");
        let align = |n: usize, a: usize| {
            n.checked_add(a - 1)
                .map(|v| v & !(a - 1))
                .ok_or_else(overflow)
        };
        let result = match t {
            Ty::Unit | Ty::Bool | Ty::U8 | Ty::I8 => (1, 1),
            Ty::I16 | Ty::U16 => (2, 2),
            Ty::I32 | Ty::U32 | Ty::F32 => (4, 4),
            Ty::U64 | Ty::I64 | Ty::F64 => (8, 8),
            t if matches!(
                t,
                Ty::Ref(..)
                    | Ty::Ptr(..)
                    | Ty::CFunction(_)
                    | Ty::Usize
                    | Ty::Isize
                    | Ty::Slice(..)
            ) || self.types.optional_pointer(t).is_some() =>
            {
                let layout = self.types.layout();
                let words = if matches!(t, Ty::Slice(..)) { 2 } else { 1 };
                (words * layout.pointer_bytes, layout.pointer_align)
            }
            Ty::Array(id, Length::Fixed(n)) => {
                if n > u32::MAX as u64 {
                    return Err(overflow());
                }
                let (size, a) = self.layout(self.types.elem(id), s)?;
                (size.checked_mul(n as usize).ok_or_else(overflow)?, a)
            }
            Ty::Struct(id) | Ty::App(id, _) => {
                let bindings = self.types.args(t);
                let (mut size, mut alignment) = (0, 1);
                for (name, field) in &self.types.records[id].fields {
                    let field = if bindings.is_empty() {
                        *field
                    } else {
                        self.types.subst(*field, &bindings)
                    };
                    let mut budget = 8192;
                    if !self.types.bounded(field, &mut budget, 0) {
                        return Err(s.error("E0602 layout expansion limit"));
                    }
                    let (n, a) = self.layout(field, name.1)?;
                    alignment = alignment.max(a);
                    size = align(size, a)?.checked_add(n).ok_or_else(overflow)?
                }
                (align(size, alignment)?, alignment)
            }
            _ => return Err(s.error("E0602 unknown layout")),
        };
        if result.0 > i32::MAX as usize {
            return Err(overflow());
        }
        self.state.visiting.remove(&t);
        self.state.layouts.insert(t, result);
        Ok(result)
    }
    fn tick(&mut self, s: Span) -> Result<()> {
        self.state.steps += 1;
        if self.state.steps > 100000 {
            return Err(s.error("E0603 comptime step limit"));
        }
        Ok(())
    }
    fn constant(&mut self, e: &ExprT) -> Result<Value> {
        self.expr(e, &mut Frame::new()).map_err(|exit| match exit {
            Exit::Error(e) => e,
            _ => e.span.error("E0601 invalid control flow in constant"),
        })
    }
    fn resolve(&mut self, id: Def, s: Span) -> Result<(Def, Vec<Ty>)> {
        Ok(match &self.sites[id.0] {
            Site::Closure(receiver) => {
                let t = self.types.subst(*receiver, self.bindings);
                closure_target(self.types, t, s)?
            }
            Site::Direct(def, vars, ct) => {
                let mut bindings = vars
                    .iter()
                    .map(|t| self.types.subst(*t, self.bindings))
                    .collect::<Vec<_>>();
                for (index, arg) in ct {
                    let value = Ty::Const(self.constant(arg)?);
                    if bindings[*index] != Ty::Never && bindings[*index] != value {
                        return Err(arg
                            .span
                            .error("E0604 comptime argument conflicts with the inferred value"));
                    }
                    bindings[*index] = value;
                }
                (*def, bindings)
            }
            Site::Method(name, method, receiver) => {
                let t = self.types.subst(*receiver, self.bindings);
                let (imp, args) = self
                    .types
                    .implementation(name, t)
                    .ok_or_else(|| s.error("E0402 missing implementation"))?;
                if let Some(&id) = imp.methods.get(method) {
                    (Def(id), args)
                } else {
                    let id = self.types.traits[name].methods[method]
                        .default
                        .ok_or_else(|| s.error("E0402 missing method"))?;
                    (Def(id), vec![t])
                }
            }
        })
    }
    fn call(&mut self, id: Def, args: Vec<Value>, s: Span) -> Outcome {
        let (def, bindings) = self.resolve(id, s)?;
        let f = &self.functions[def.0];
        let mut budget = 8192;
        if bindings
            .iter()
            .any(|&t| !self.types.bounded(t, &mut budget, 0))
        {
            return Err(s.error("E0603 comptime specialization limit").into());
        }
        if !f.constant {
            return Err(s.error("E0601 call requires comptime fn").into());
        }
        let key = Key {
            target: self.types.target.unwrap_or(crate::target::HOST).zig,
            def: def.0,
            types: bindings,
            values: args,
        };
        if let Some(v) = self.state.cache.get(&key) {
            self.state.hits += 1;
            return Ok(*v);
        }
        if self.state.active.len() >= 64 || !self.state.active.insert(key.clone()) {
            return Err(s.error("E0603 recursive comptime evaluation").into());
        }
        let mut frame = key
            .values
            .iter()
            .enumerate()
            .map(|(i, v)| (i + 1, *v))
            .collect();
        let mut nested = Eval {
            types: self.types,
            functions: self.functions,
            state: self.state,
            sites: &f.sites,
            bindings: &key.types,
        };
        for attr in &f.attrs {
            if nested.constant(attr)? != Value::Bool(true) {
                return Err(attr
                    .span
                    .error("E0601 compile-time assertion failed")
                    .into());
            }
        }
        let v = match nested.block(&f.body, &mut frame) {
            Ok(v) | Err(Exit::Return(v)) => v,
            other => return other,
        };
        self.state.active.remove(&key);
        self.state.cache.insert(key, v);
        Ok(v)
    }
    fn block(&mut self, b: &Body, frame: &mut Frame) -> Outcome {
        for stmt in &b.stmts {
            match stmt {
                Stmt::Set(l, e) if !frame.contains_key(&l.0) => {
                    return Err(e.span.error("E0601 runtime assignment in constant").into());
                }
                Stmt::Let(l, _, e) | Stmt::Set(l, e) => {
                    let v = self.expr(e, frame)?;
                    frame.insert(l.0, v);
                }
                Stmt::Return(e) => return Err(Exit::Return(self.expr(e, frame)?)),
                Stmt::BlockExpr(e) | Stmt::Discard(e) => {
                    self.expr(e, frame)?;
                }
                Stmt::Jump(br, _) => return Err(Exit::Jump(*br)),
                Stmt::While(cond, body) => {
                    while self.expr(cond, frame)? == Value::Bool(true) {
                        match self.block(body, frame) {
                            Ok(_) | Err(Exit::Jump(false)) => (),
                            Err(Exit::Jump(true)) => break,
                            err => return err,
                        }
                    }
                }
            }
        }
        if let Some(e) = &b.tail {
            self.expr(e, frame)
        } else {
            Ok(Value::Unit)
        }
    }
    fn expr(&mut self, e: &ExprT, frame: &mut Frame) -> Outcome {
        self.tick(e.span)?;
        let unsupported =
            || Exit::Error(e.span.error("E0601 operation unavailable at compile time"));
        match &e.kind {
            Kind::Lit(v) => Ok(*v),
            Kind::Read(l) => frame
                .get(&l.0)
                .copied()
                .ok_or_else(|| e.span.error("E0601 runtime variable in constant").into()),
            Kind::Binary(op, l, r) => {
                let x = self.expr(l, frame)?;
                let y = self.expr(r, frame)?;
                x.binary_for(*op, y, self.types.layout()).ok_or_else(|| {
                    if matches!(x, Value::Usize(_)) {
                        Exit::Error(e.span.error("E0601 usize overflow"))
                    } else {
                        unsupported()
                    }
                })
            }
            Kind::Inline(body) => self.block(body, frame),
            Kind::If(c, y, n) => {
                let test = self.expr(c, frame)?;
                self.block(if test == Value::Bool(true) { y } else { n }, frame)
            }
            Kind::Call(id, args, _) => {
                let mut values = vec![];
                for a in args {
                    values.push(self.expr(a, frame)?)
                }
                self.call(*id, values, e.span)
            }
            Kind::Builtin(Builtin::Fields { owner: t, .. }, args) => {
                let t = self.types.subst(*t, self.bindings);
                let count = self.types.reflected_fields(t, e.span)?.len();
                let mut bindings = self.bindings.to_vec();
                for i in 0..count {
                    bindings.push(Ty::Const(Value::Int(i as i32)));
                    Eval {
                        bindings: &bindings,
                        state: self.state,
                        sites: self.sites,
                        types: self.types,
                        functions: self.functions,
                    }
                    .expr(&args[0], frame)?;
                    bindings.pop();
                }
                Ok(Value::Unit)
            }
            Kind::Builtin(Builtin::FieldSize(t, slot), _) => {
                let t = self.types.subst(*t, self.bindings);
                let Ty::Const(Value::Int(i)) = self.bindings[*slot] else {
                    return Err(unsupported());
                };
                let field = self.types.reflected_fields(t, e.span)?[i as usize].1;
                let field = self.types.subst(field, &self.types.args(t));
                Ok(Value::Int(self.layout(field, e.span)?.0 as i32))
            }
            Kind::Builtin(Builtin::Param(i), _) => match self.bindings[*i] {
                Ty::Const(v) => Ok(v),
                _ => Err(unsupported()),
            },
            Kind::Builtin(Builtin::Number(n, None), _) => Value::Wide(*n)
                .cast(self.types.subst(e.info, self.bindings), self.types.layout())
                .ok_or_else(|| e.span.error("E0003 integer literal out of range").into()),
            Kind::Builtin(Builtin::Decimal(d, f), _) => {
                match self.types.subst(e.info, self.bindings) {
                    Ty::F32 if f32::from_bits(*f).is_finite() => Ok(Value::F32(*f)),
                    Ty::F64 => Ok(Value::F64(*d)),
                    _ => Err(e.span.error("E0003 float literal out of range").into()),
                }
            }
            Kind::Builtin(Builtin::Math(op), args) => op
                .eval(self.expr(&args[0], frame)?, self.types.layout())
                .ok_or_else(unsupported),
            Kind::Builtin(Builtin::Negate, args) => {
                self.expr(&args[0], frame)?.negate().ok_or_else(unsupported)
            }
            Kind::Builtin(Builtin::Cast(to), args) => self
                .expr(&args[0], frame)?
                .cast(*to, self.types.layout())
                .ok_or_else(|| e.span.error("E0601 numeric cast out of range").into()),
            Kind::Builtin(Builtin::Property(prop, t), _) => {
                let t = self.types.subst(*t, self.bindings);
                Ok(match prop {
                    Property::Move => Value::Bool(self.types.movable(t)),
                    Property::Copy => Value::Bool(self.types.copy(t)),
                    Property::Align => Value::Int(self.layout(t, e.span)?.1 as i32),
                    Property::Fields => {
                        Value::Int(self.types.reflected_fields(t, e.span)?.len() as i32)
                    }
                })
            }
            Kind::Builtin(Builtin::Size(t), _) => Ok(Value::Int(
                self.layout(self.types.subst(*t, self.bindings), e.span)?.0 as i32,
            )),
            Kind::Builtin(Builtin::Same(a, b), _) => Ok(Value::Bool(
                self.types.subst(*a, self.bindings) == self.types.subst(*b, self.bindings),
            )),
            Kind::Builtin(Builtin::Eval, args) => self.expr(&args[0], frame),
            Kind::Builtin(Builtin::Assert, args) => {
                if self.expr(&args[0], frame)? == Value::Bool(true) {
                    Ok(Value::Unit)
                } else {
                    Err(e.span.error("E0601 assertion failed").into())
                }
            }
            _ => Err(unsupported()),
        }
    }
}
