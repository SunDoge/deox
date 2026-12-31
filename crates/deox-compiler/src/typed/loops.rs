//! Eliminate for loops before specialization. The loop state is hidden in
//! its own lexical scope, so ordinary cleanup also covers break and return.
use super::*;

pub(super) fn node(span: Span, info: Ty, kind: Kind<Local, Def, Ty>) -> ExprT {
    Expr { span, info, kind }
}
pub(super) fn binary(span: Span, op: Op, l: ExprT, r: ExprT) -> ExprT {
    let t = if op == Op::Add { l.info } else { Ty::Bool };
    node(span, t, Kind::Binary(op, Box::new(l), Box::new(r)))
}
pub(super) fn body(span: Span, stmts: Vec<Stmt<Local, Def, Ty>>) -> Body {
    Block {
        stmts,
        tail: None,
        end: span,
    }
}
pub(super) fn conditional(span: Span, cond: ExprT, stmts: Vec<Stmt<Local, Def, Ty>>) -> ExprT {
    node(
        span,
        Ty::Unit,
        Kind::If(Box::new(cond), body(span, stmts), body(span, vec![])),
    )
}

impl Checker<'_> {
    pub(super) fn for_loop(
        &mut self,
        mut args: Vec<Expr<Name, Name, Height>>,
        inclusive: bool,
        s: Span,
    ) -> Result<ExprT> {
        let Kind::Lambda(mut names, raw) = args.pop().unwrap().kind else {
            unreachable!()
        };
        let name = names.pop().unwrap();
        let indexed = names.pop();
        let start = args.remove(0);
        let range = args.pop();
        let mut prefix = vec![];
        let mut each = vec![];
        let mut data = None;
        let mut drain = false;
        self.scopes.push(HashMap::new());
        let hidden = |key: &str| Name(format!("$for.{key}"), s);
        let read = |local, ty| node(s, ty, Kind::Read(local));
        let op = |op: Builtin, args: Vec<ExprT>| -> Result<ExprT> {
            let ty = op
                .result(&args.iter().map(|a| a.info).collect::<Vec<_>>(), self.types)
                .map_err(|msg| s.error(format!("E0205 {msg}")))?;
            Ok(node(s, ty, Kind::Builtin(op, args)))
        };
        let (lo, hi) = if let Some(end) = range {
            if indexed.is_some() {
                return Err(s.error("E0205 enumerate expects a collection"));
            }
            let (lo, hi) = if matches!(start.kind, Kind::Lit(Value::Int(_))) {
                let hi = self.expr(end)?;
                (self.expected(start, false, Some(hi.info))?, hi)
            } else {
                let lo = self.expr(start)?;
                let hi = self.expected(end, false, Some(lo.info))?;
                (lo, hi)
            };
            if !lo.info.integer() || lo.info != hi.info {
                return Err(s.error("E0205 expected matching integer range bounds"));
            }
            (lo, hi)
        } else {
            let mut source = self.expr(start)?;
            if let Some(spec) = self.callable(source.info) {
                if !spec.params.is_empty() || self.types.core_option_payload(spec.ret).is_none() {
                    return Err(s.error(
                        "E0205 iterator must return std::core::Option<T> and take no arguments",
                    ));
                }
                return self.pull_loop(source, name, indexed, raw, s, false);
            }
            if self.types.traits.contains_key("std$iter$Iterator")
                && self
                    .solver
                    .prove(self.types, self.env, "std$iter$Iterator", source.info)
                    .is_ok()
            {
                return self.pull_loop(source, name, indexed, raw, s, true);
            }
            let mut by_ref = None;
            if let Ty::Ref(i, m) = source.info {
                let t = self.types.elem(i);
                by_ref = Some(m);
                if self.types.storage_of(t) == Some(Storage::Vec) {
                    source = op(Builtin::Heap(Heap::View(m), Ty::Unit), vec![source])?;
                } else if matches!(t, Ty::Slice(..)) {
                    source = op(Builtin::SliceBorrow, vec![source])?;
                } else if !matches!(t, Ty::Array(..)) {
                    return Err(s.error("E0205 expected array or Vec reference"));
                }
            } else if self.types.storage_of(source.info) == Some(Storage::Vec) {
                drain = true;
            } else if !matches!(source.info, Ty::Slice(..) | Ty::Array(..)) {
                return Err(s.error("E0205 expected range, array, slice or Vec"));
            }
            let ty = source.info;
            let local = self.bind(hidden("items"), drain, ty)?;
            prefix.push(Stmt::Let(local, drain, source));
            let mut value = read(local, ty);
            let len = op(Builtin::Len, vec![value.clone()])?;
            if drain {
                value = op(Builtin::Borrow(true), vec![value])?;
                prefix.push(Stmt::Discard(op(
                    Builtin::Heap(Heap::Reverse, Ty::Unit),
                    vec![value.clone()],
                )?));
            }
            data = Some((value, by_ref));
            (integer(0, Some(Ty::Usize), s, self.types.layout())?, len)
        };
        let t = lo.info;
        let cursor = self.bind(hidden("cursor"), true, t)?;
        let end = self.bind(hidden("end"), false, t)?;
        prefix.push(Stmt::Let(cursor, true, lo));
        prefix.push(Stmt::Let(end, false, hi));
        let index = read(cursor, t);
        let limit = read(end, t);
        self.scopes.push(HashMap::new());
        if let Some(n) = indexed {
            each.push(Stmt::Let(self.bind(n, false, t)?, false, index.clone()));
        }
        let item = match data {
            None => index.clone(),
            Some((v, _)) if drain => op(Builtin::Heap(Heap::Pop, Ty::Unit), vec![v])?,
            Some((v, borrow)) => op(
                borrow.map_or(Builtin::Index, Builtin::IndexRef),
                vec![v, index.clone()],
            )?,
        };
        each.push(Stmt::Let(self.bind(name, false, item.info)?, false, item));
        // Advance before the body so continue cannot skip the increment.
        let advance = Stmt::Set(
            cursor,
            binary(
                s,
                Op::Add,
                index.clone(),
                integer(1, Some(t), s, self.types.layout())?,
            ),
        );
        let less = binary(s, Op::Lt, index.clone(), limit.clone());
        let condition = if inclusive {
            // Do not form MAX + 1 for closed ranges.
            let active = self.bind(hidden("active"), true, Ty::Bool)?;
            prefix.push(Stmt::Let(active, true, binary(s, Op::Le, index, limit)));
            each.push(Stmt::Set(active, less));
            let test = read(active, Ty::Bool);
            each.push(Stmt::Discard(conditional(s, test.clone(), vec![advance])));
            test
        } else {
            each.push(advance);
            less
        };
        self.loops += 1;
        let (mut block, _) = self.block(raw)?;
        self.loops -= 1;
        each.append(&mut block.stmts);
        block.stmts = each;
        prefix.push(Stmt::While(condition, block));
        self.scopes.pop();
        Ok(conditional(
            s,
            node(s, Ty::Bool, Kind::Lit(Value::Bool(true))),
            prefix,
        ))
    }

    // Evaluate the iterator once. Reuse normal closure calls and the same
    // pattern/cleanup paths as "let Some(item) = next() else { break; }".
    fn pull_loop(
        &mut self,
        source: ExprT,
        name: Name,
        indexed: Option<Name>,
        mut raw: Block<Name, Name, Height>,
        s: Span,
        iterator: bool,
    ) -> Result<ExprT> {
        let next = Name("$for.next".into(), s);
        let local = self.bind(next.clone(), true, source.info)?;
        let mut prefix = vec![Stmt::Let(local, true, source)];
        let expr = |kind| Expr {
            kind,
            span: s,
            info: 1,
        };
        let read = |n| expr(Kind::Read(n));
        let (method, receiver) = if iterator {
            (
                "std$iter$Iterator::next",
                expr(Kind::Builtin(Builtin::Borrow(true), vec![read(next)])),
            )
        } else {
            ("$invoke", read(next))
        };
        let call = expr(Kind::Call(Name(method.into(), s), vec![receiver], vec![]));
        let item = Name("$for.value".into(), s);
        let some = Arm {
            name: Name("std$core$Option::Some".into(), s),
            index: 0,
            borrow: false,
            binding: Some(item.clone()),
            body: Block {
                stmts: vec![],
                tail: Some(Box::new(read(item))),
                end: s,
            },
        };
        let done = Arm {
            name: Name("$diverge".into(), s),
            index: 0,
            borrow: false,
            binding: None,
            body: Block {
                stmts: vec![Stmt::Jump(true, s)],
                tail: None,
                end: s,
            },
        };
        let value = expr(Kind::Match(Box::new(call), vec![some, done]));
        let mut each = vec![Stmt::Let(name, false, value)];
        if let Some(index) = indexed {
            let pos = Name("$for.pos".into(), s);
            let cursor = self.bind(pos.clone(), true, Ty::Usize)?;
            prefix.push(Stmt::Let(
                cursor,
                true,
                node(s, Ty::Usize, Kind::Lit(Value::Usize(0))),
            ));
            let current = read(pos.clone());
            each.push(Stmt::Let(index, false, current.clone()));
            let one = expr(Kind::Lit(Value::Usize(1)));
            each.push(Stmt::Set(
                pos,
                expr(Kind::Binary(Op::Add, Box::new(current), Box::new(one))),
            ));
        }
        each.append(&mut raw.stmts);
        raw.stmts = each;
        self.scopes.push(HashMap::new());
        self.loops += 1;
        let (block, _) = self.block(raw)?;
        self.loops -= 1;
        let yes = node(s, Ty::Bool, Kind::Lit(Value::Bool(true)));
        prefix.push(Stmt::While(yes.clone(), block));
        self.scopes.pop();
        Ok(conditional(s, yes, prefix))
    }
}
