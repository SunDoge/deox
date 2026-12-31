// Unlike ordinary generics, a specialized body is checked with concrete
// arguments. Reserve its Def before checking it so recursion shares the slot.
use super::*;
use std::{cell::RefCell, collections::VecDeque};
type Source = Block<Name, Name, Height>;
pub(super) struct Template {
    pub params: Vec<(Name, Ty)>,
    pub body: Source,
}
#[derive(Default)]
pub(super) struct Generated {
    pub functions: Vec<Typed>,
    ids: HashMap<(String, Vec<Ty>), usize>,
    pending: VecDeque<(usize, String, Vec<Ty>, usize)>,
    expanded: usize,
}
#[derive(Default)]
pub(super) struct Special {
    pub args: Vec<Ty>,
    pub fields: HashMap<String, (Ty, usize)>,
    unique: std::collections::HashSet<(usize, Vec<u8>)>,
    depth: usize,
}
pub(super) fn check_instances(
    types: &Types,
    solver: &Solver,
    defs: &HashMap<String, Signature>,
    generated: &RefCell<Generated>,
) -> Result<()> {
    let env = vec![];
    loop {
        let Some((slot, key, args, depth)) = generated.borrow_mut().pending.pop_front() else {
            break;
        };
        let sig = &defs[&key];
        let template = sig.template.as_ref().unwrap();
        types.env.borrow_mut().clear();
        let ret = types.subst(sig.ret, &args);
        let mut c = Checker::new(types, solver, defs, &env, ret);
        c.generated = Some(generated);
        c.special.depth = depth;
        c.special.args = args;
        for (n, t) in &template.params {
            c.bind(n.clone(), false, c.concrete(*t))?;
        }
        let (body, ty) = c.block_hint(template.body.clone(), Some(ret))?;
        types.expect(ty, ret, body.end, "E0109 wrong specialized return type")?;
        let f = &mut generated.borrow_mut().functions[slot];
        f.locals = c.locals;
        f.sites = c.sites;
        f.body = body;
    }
    Ok(())
}
impl Checker<'_> {
    pub(super) fn concrete(&self, t: Ty) -> Ty {
        if self.special.args.is_empty() {
            t
        } else {
            self.types.subst(t, &self.special.args)
        }
    }
    pub(super) fn instance(
        &self,
        key: &str,
        s: &Signature,
        args: Vec<Ty>,
        span: Span,
    ) -> Result<Site> {
        if args.iter().any(|&t| self.types.free(t)) {
            return Err(span.error("E0604 specialized call needs concrete types"));
        }
        let mut g = self
            .generated
            .ok_or_else(|| span.error("E0604 invalid specialization context"))?
            .borrow_mut();
        let id = (key.to_owned(), args.clone());
        let slot = if let Some(&i) = g.ids.get(&id) {
            i
        } else {
            if self.special.depth >= 64 || g.ids.len() >= 4096 {
                return Err(span.error("E0604 specialization limit"));
            }
            let i = g.functions.len();
            g.functions.push(Typed {
                span: s.span,
                constant: false,
                attrs: vec![],
                sites: vec![],
                generic: false,
                env: vec![],
                hook: false,
                locals: vec![],
                sig: Sig {
                    name: format!("specialized.{key}.{i}"),
                    params: s
                        .params
                        .iter()
                        .map(|&t| self.types.subst(t, &args))
                        .collect(),
                    ret: self.types.subst(s.ret, &args),
                },
                body: Block {
                    stmts: vec![],
                    tail: None,
                    end: s.span,
                },
            });
            g.ids.insert(id, i);
            g.pending
                .push_back((i, key.to_owned(), args, self.special.depth + 1));
            i
        };
        Ok(Site::Direct(Def(self.defs.len() + slot), vec![], vec![]))
    }
    pub(super) fn predicate(&mut self, c: &Expr<Name, Name, Height>) -> Result<Option<bool>> {
        let Kind::Builtin(Builtin::Eval, operands) = &c.kind else {
            return Ok(None);
        };
        let Kind::Call(n, params, raw) = &operands[0].kind else {
            return Ok(None);
        };
        if n.0 == "#has_attr" && raw.is_empty() {
            let value = self.attribute(n, params, c.span)?;
            let Kind::Lit(Value::Bool(b)) = value.kind else {
                unreachable!()
            };
            return Ok(Some(b));
        }
        if !n.0.starts_with('#') || !params.is_empty() {
            return Ok(None);
        }
        let explicit = self.explicit(n, raw.clone())?;
        Ok(Some(match (n.0.as_str(), explicit.args.as_slice()) {
            ("#same_type", [a, b]) => a == b,
            ("#same_head", [a, b]) => a.head().is_some() && a.head() == b.head(),
            ("#is_number", [t]) => t.numeric(),
            ("#is_float", [t]) => t.float(),
            _ => return Err(n.1.error("E0604 invalid type predicate")),
        }))
    }
    fn field(&self, n: &Name) -> Result<(Ty, usize)> {
        self.special
            .fields
            .get(&n.0)
            .copied()
            .ok_or_else(|| n.1.error("E0604 expected active field"))
    }
    pub(super) fn field_type(&self, n: &Name) -> Result<Ty> {
        let (t, i) = self.field(n)?;
        Ok(self.types.subst(
            self.types.reflected_fields(t, n.1)?[i].1,
            &self.types.args(t),
        ))
    }
    pub(super) fn field_ref(
        &mut self,
        args: Vec<Expr<Name, Name, Height>>,
        span: Span,
    ) -> Result<ExprT> {
        let [label, base] = args.as_slice() else {
            return Err(span.error("E0604 expected field and reference"));
        };
        let Kind::Read(n) = &label.kind else {
            return Err(span.error("E0604 expected field"));
        };
        let (t, i) = self.field(n)?;
        let Kind::Read(v) = &base.kind else {
            return Err(span.error("E0604 expected a reference binding"));
        };
        let (local, _) = self.lookup(v)?;
        self.types.expect(
            self.locals[local.0],
            Ty::Ref(self.types.intern(t), false),
            span,
            "E0604 wrong field owner",
        )?;
        let name = self.types.reflected_fields(t, span)?[i].0.0.clone();
        self.builtin(
            Builtin::Borrow(false),
            vec![Expr {
                kind: Kind::Field(Box::new(base.clone()), name, 0),
                span,
                info: 1,
            }],
            span,
        )
    }
    pub(super) fn expand_fields(
        &mut self,
        label: Name,
        t: Ty,
        body: Source,
        init: bool,
        span: Span,
    ) -> Result<ExprT> {
        if self.special.args.is_empty()
            || self.lookup(&label).is_ok()
            || self.special.fields.contains_key(&label.0)
        {
            return Err(span.error("E0604 expected fresh field iterator in #[specialize]"));
        }
        let fields = self.types.reflected_fields(t, span)?;
        if init && self.types.records[t.head().unwrap()].hook.is_some() {
            return Err(
                span.error("E0604 cannot reflectively initialize a struct with a drop hook")
            );
        }
        if init && !self.types.movable(t) {
            return Err(span.error("E0604 initialization requires Move"));
        }
        {
            let mut g = self.generated.unwrap().borrow_mut();
            g.expanded += fields.len();
            if g.expanded > 4096 {
                return Err(span.error("E0604 field expansion limit"));
            }
        }
        let mut stmts = vec![];
        let mut values = vec![];
        self.scopes.push(HashMap::new());
        let outer = std::mem::take(&mut self.special.unique);
        for (i, (field, _)) in fields.iter().enumerate() {
            crate::imports::visible(&self.types.visibility, field.1, span)?;
            self.special.fields.insert(label.0.clone(), (t, i));
            let expected = if init {
                self.field_type(&label)?
            } else {
                Ty::Unit
            };
            self.scopes.push(HashMap::new());
            let (b, info) = self.block_hint(body.clone(), Some(expected))?;
            self.types
                .expect(info, expected, span, "E0604 field body")?;
            self.special.fields.remove(&label.0);
            let value = Expr {
                kind: Kind::Inline(b),
                span,
                info,
            };
            if init {
                // Named locals keep prior fields on the normal drop path if a later field fails.
                let local = self.bind(Name(format!("$field{i}"), span), false, expected)?;
                stmts.push(Stmt::Let(local, false, value));
                values.push((
                    i,
                    Expr {
                        kind: Kind::Read(local),
                        span,
                        info: expected,
                    },
                ));
            } else {
                stmts.push(Stmt::Discard(value));
            }
        }
        self.scopes.pop();
        self.special.unique = outer;
        let tail = init.then(|| {
            Box::new(Expr {
                kind: Kind::Construct(t.head().unwrap(), values),
                span,
                info: t,
            })
        });
        Ok(Expr {
            kind: Kind::Inline(Block {
                stmts,
                tail,
                end: body.end,
            }),
            span,
            info: if init { t } else { Ty::Unit },
        })
    }
}

impl Checker<'_> {
    pub(super) fn attribute(
        &mut self,
        n: &Name,
        args: &[Expr<Name, Name, Height>],
        span: Span,
    ) -> Result<ExprT> {
        let test = n.0 == "#has_attr";
        if !(if test { 2..=3 } else { 3..=4 }).contains(&args.len()) {
            return Err(span.error("E0606 incorrect attribute arguments"));
        }
        let Kind::Read(label) = &args[0].kind else {
            return Err(span.error("E0606 expected field iterator"));
        };
        let (t, i) = self.field(label)?;
        let field = &self.types.reflected_fields(t, span)?[i].0;
        let literal = |arg: &Expr<Name, Name, Height>| match arg.kind {
            Kind::Builtin(Builtin::Text(id), _) => Ok(id),
            _ => Err(arg
                .span
                .error("E0606 attribute query requires string literals")),
        };
        let namespace = &self.types.literals[literal(&args[1])?];
        let key = args.get(2).map(literal).transpose()?;
        let found = self
            .types
            .field_attrs
            .get(&field.1.start)
            .and_then(|attrs| {
                attrs.iter().enumerate().find(|(_, a)| {
                    a.namespace.as_bytes() == namespace
                        && key.is_none_or(|id| {
                            a.key.as_deref().map(str::as_bytes) == Some(&self.types.literals[id])
                        })
                })
            });
        if test {
            return Ok(Expr {
                kind: Kind::Lit(Value::Bool(found.is_some())),
                info: Ty::Bool,
                span,
            });
        }
        let Some((k, attr)) = found else {
            let fallback = args
                .get(3)
                .ok_or_else(|| field.1.error("E0606 missing field attribute"))?;
            let value = self.expr(fallback.clone())?;
            return match value.kind {
                Kind::Builtin(Builtin::Text(_) | Builtin::FieldName(..), _) => Ok(value),
                _ => Err(fallback.span.error("E0606 expected a compile-time string")),
            };
        };
        if attr.value.is_none() {
            return Err(attr
                .span
                .error("E0606 expected a string-valued attribute, found flag"));
        }
        Ok(Expr {
            kind: Kind::Builtin(Builtin::FieldName(t, FieldIndex::Attribute(i, k)), vec![]),
            info: Ty::Slice(self.types.intern(Ty::U8), false),
            span,
        })
    }

    pub(super) fn unique(
        &mut self,
        mut args: Vec<Expr<Name, Name, Height>>,
        span: Span,
    ) -> Result<ExprT> {
        if args.len() != 1 || self.special.fields.is_empty() {
            return Err(span.error("E0606 #unique expects one string in a field expansion"));
        }
        let value = self.expr(args.pop().unwrap())?;
        let bytes = match value.kind {
            Kind::Builtin(Builtin::Text(id), _) => &self.types.literals[id][..],
            Kind::Builtin(Builtin::FieldName(t, index), _) => {
                self.types.field_bytes(t, index, span)?
            }
            _ => return Err(span.error("E0606 #unique requires a compile-time string")),
        };
        if !self.special.unique.insert((span.start, bytes.to_vec())) {
            return Err(span.error(format!(
                "E0606 duplicate value {:?}",
                String::from_utf8_lossy(bytes)
            )));
        }
        Ok(value)
    }
}
