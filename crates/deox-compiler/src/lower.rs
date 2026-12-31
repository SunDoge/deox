use crate::{mir::*, syntax::*, typed::*};

pub fn lower(f: Typed, types: &Types) -> Mir {
    let mut cx = Builder {
        m: Mir {
            sig: f.sig,
            locals: f.locals,
            blocks: vec![Basic::default()],
        },
        types,
        owned: vec![],
        loops: vec![],
        tries: vec![],
    };
    if types.externals.contains(&cx.m.sig.name) {
        cx.m.blocks.clear();
        return cx.m;
    }
    if !f.hook {
        for i in 1..=cx.m.sig.params.len() {
            cx.own(Local(i))
        }
    }
    if let Some(end) = cx.block(&f.body, Some(Local(0)), 0) {
        cx.clean(end, 0);
        cx.finish(end, Term::Return)
    }
    cx.m
}
struct Loop {
    head: Bb,
    exit: Bb,
    depth: usize,
}
struct Builder<'a> {
    m: Mir,
    types: &'a Types,
    owned: Vec<Local>,
    loops: Vec<Loop>,
    tries: Vec<(Local, Bb, usize)>,
}

fn projection(mut base: &ExprT) -> (&ExprT, Vec<usize>) {
    let mut path = vec![];
    while let Kind::Field(inner, _, idx) = &base.kind {
        path.push(*idx);
        base = inner;
        if matches!(base.info, Ty::Ref(..)) {
            break;
        }
    }
    path.reverse();
    (base, path)
}

impl Builder<'_> {
    fn new_bb(&mut self) -> Bb {
        self.m.blocks.push(Basic::default());
        self.m.blocks.len() - 1
    }
    fn finish(&mut self, b: Bb, t: Term) {
        debug_assert!(self.m.blocks[b].term.is_none());
        self.m.blocks[b].term = Some(t)
    }
    fn assign(&mut self, b: Bb, dst: Local, r: Rvalue) {
        self.m.blocks[b].assigns.push(Assign(dst, r))
    }
    fn temp(&mut self, t: Ty) -> Local {
        self.m.locals.push(t);
        Local(self.m.locals.len() - 1)
    }
    fn own(&mut self, l: Local) {
        self.owned.push(l)
    }
    fn clean(&mut self, b: Bb, from: usize) {
        for i in (from..self.owned.len()).rev() {
            let l = self.owned[i];
            self.assign(
                b,
                l,
                if matches!(self.m.locals[l.0], Ty::Struct(_))
                    && !self.types.copy(self.m.locals[l.0])
                {
                    Rvalue::Clean
                } else {
                    Rvalue::End
                },
            )
        }
    }
    fn end_scope(&mut self, b: Bb, from: usize) {
        self.clean(b, from);
        self.owned.truncate(from)
    }
    fn take(&self, l: Local, s: Span) -> Operand {
        if self.types.copy(self.m.locals[l.0]) {
            Operand::Copy(l)
        } else {
            Operand::Move(l, s)
        }
    }
    fn block(&mut self, body: &Body, dst: Option<Local>, b: Bb) -> Option<Bb> {
        let depth = self.owned.len();
        let end = self.contents(body, dst, b);
        if let Some(bb) = end {
            self.clean(bb, depth)
        }
        self.owned.truncate(depth);
        end
    }
    fn contents(&mut self, body: &Body, dst: Option<Local>, mut b: Bb) -> Option<Bb> {
        // A final unit statement can write the block's () directly. Its
        // temporaries still die at the same scope exit as those of a tail.
        let (stmts, tail) = match (body.stmts.as_slice(), body.tail.as_deref(), dst) {
            ([prefix @ .., Stmt::Discard(e)], None, Some(l))
                if e.info == Ty::Unit && self.m.locals[l.0] == Ty::Unit =>
            {
                (prefix, Some(e))
            }
            (stmts, tail, _) => (stmts, tail),
        };
        for stmt in stmts {
            let mark = self.owned.len();
            match stmt {
                Stmt::Let(l, _, e) => {
                    b = self.lower_into(e, *l, b)?;
                    self.end_scope(b, mark);
                    self.own(*l)
                }
                Stmt::Set(l, e) => {
                    let (value, end) = self.operand(e, b)?;
                    b = end;
                    if matches!(e.info, Ty::Struct(_)) && !self.types.copy(e.info) {
                        self.assign(b, *l, Rvalue::Clean)
                    }
                    self.assign(b, *l, Rvalue::Use(value));
                    self.end_scope(b, mark)
                }
                Stmt::BlockExpr(e) | Stmt::Discard(e) => {
                    b = self.operand(e, b)?.1;
                    self.end_scope(b, mark)
                }
                Stmt::Return(e) => {
                    let end = self.lower_into(e, Local(0), b)?;
                    self.clean(end, 0);
                    self.finish(end, Term::Return);
                    return None;
                }
                Stmt::Jump(br, _) => {
                    let Loop { head, exit, depth } = *self.loops.last().unwrap();
                    self.clean(b, depth);
                    self.finish(b, Term::Goto(if *br { exit } else { head }));
                    return None;
                }
                Stmt::While(cond, body) => {
                    let head = self.new_bb();
                    self.finish(b, Term::Goto(head));
                    let (test, test_bb) = self.operand(cond, head)?;
                    self.end_scope(test_bb, mark);
                    let start = self.new_bb();
                    let exit = self.new_bb();
                    self.finish(test_bb, Term::Branch(test, start, exit));
                    self.loops.push(Loop {
                        head,
                        exit,
                        depth: mark,
                    });
                    if let Some(end) = self.block(body, None, start) {
                        self.finish(end, Term::Goto(head))
                    }
                    self.loops.pop();
                    b = exit
                }
            }
        }
        match (tail, dst) {
            (Some(e), Some(l)) => self.lower_into(e, l, b),
            (Some(e), None) => Some(self.operand(e, b)?.1),
            (None, Some(l)) => {
                self.assign(b, l, Rvalue::Use(Operand::Const(Value::Unit)));
                Some(b)
            }
            (None, None) => Some(b),
        }
    }
    fn operand(&mut self, e: &ExprT, b: Bb) -> Option<(Operand, Bb)> {
        if let Kind::Lit(v) = e.kind {
            return Some((Operand::Const(v), b));
        }
        let l = self.temp(e.info);
        let end = self.lower_into(e, l, b)?;
        self.own(l);
        Some((self.take(l, e.span), end))
    }
    // Inspect an existing place without moving it. Only an rvalue needs a
    // temporary, which is cleaned up at the usual expression boundary.
    fn inspect(&mut self, e: &ExprT, span: Span, b: Bb) -> Option<(Operand, Bb)> {
        if let Kind::Read(l) = e.kind {
            return Some((Operand::Inspect(l, span), b));
        }
        let l = self.temp(e.info);
        let end = self.lower_into(e, l, b)?;
        self.own(l);
        Some((Operand::Inspect(l, span), end))
    }
    fn lower_into(&mut self, e: &ExprT, dst: Local, mut b: Bb) -> Option<Bb> {
        let r = match &e.kind {
            // Only the definition-time Move pass sees unfolded constants.
            // Their private locals have no slots in the runtime function.
            Kind::Builtin(Builtin::Eval, _) => Rvalue::Builtin(Builtin::Eval, vec![], e.span),
            Kind::Builtin(Builtin::SelectDrop, tasks) => {
                // End ownership before entering the winning arm. Flow analysis
                // clears drop flags, including cancellation after another await.
                for task in tasks.iter().rev() {
                    let Kind::Read(local) = task.kind else {
                        unreachable!()
                    };
                    self.assign(b, local, Rvalue::Clean);
                }
                Rvalue::Use(Operand::Const(Value::Unit))
            }
            Kind::Builtin(Builtin::Borrow(mutable), args) => {
                let (base, path) = projection(&args[0]);
                let (source, next) = self.inspect(base, e.span, b)?;
                b = next;
                Rvalue::Address(source, path, *mutable, !matches!(base.kind, Kind::Read(_)))
            }
            Kind::Builtin(Builtin::Heap(Heap::BoxInit(fallible), boxed), args) => {
                // Keep the allocation independently owned until initialization
                // commits. Early returns, ? and cancellation free only raw bytes.
                let (limit, next) = self.operand(&args[0], b)?;
                b = next;
                let raw_ty = Ty::Struct(self.types.std_record("Allocation").unwrap());
                let raw = self.temp(raw_ty);
                self.assign(
                    b,
                    raw,
                    Rvalue::Builtin(Builtin::Heap(Heap::AllocBox, *boxed), vec![limit], e.span),
                );
                self.own(raw);
                let addr = self.temp(Ty::Ref(self.types.intern(raw_ty), false));
                self.assign(
                    b,
                    addr,
                    Rvalue::Address(Operand::Inspect(raw, e.span), vec![], false, false),
                );
                let valid = self.temp(Ty::Bool);
                self.assign(
                    b,
                    valid,
                    Rvalue::Builtin(
                        Builtin::Heap(Heap::Valid, Ty::Unit),
                        vec![Operand::Copy(addr)],
                        e.span,
                    ),
                );
                let finish = if *fallible {
                    let yes = self.new_bb();
                    let no = self.new_bb();
                    let join = self.new_bb();
                    self.finish(b, Term::Branch(Operand::Copy(valid), yes, no));
                    self.assign(
                        no,
                        dst,
                        Rvalue::Aggregate(
                            e.info.head().unwrap(),
                            vec![(0, Operand::Const(Value::Int(1)))],
                        ),
                    );
                    self.finish(no, Term::Goto(join));
                    b = yes;
                    Some(join)
                } else {
                    let check = self.temp(Ty::Unit);
                    self.assign(
                        b,
                        check,
                        Rvalue::Builtin(Builtin::Assert, vec![Operand::Copy(valid)], e.span),
                    );
                    None
                };
                let depth = self.owned.len();
                let slot = self.temp(args[1].info);
                let end = self.lower_into(&args[1], slot, b);
                if let Some(end) = end {
                    let target = if *fallible { self.temp(*boxed) } else { dst };
                    self.assign(
                        end,
                        target,
                        Rvalue::Builtin(
                            Builtin::Heap(Heap::Commit, *boxed),
                            vec![Operand::Move(raw, e.span), Operand::Inspect(slot, e.span)],
                            e.span,
                        ),
                    );
                    self.clean(end, depth);
                    if let Some(join) = finish {
                        self.assign(
                            end,
                            dst,
                            Rvalue::Aggregate(
                                e.info.head().unwrap(),
                                vec![
                                    (0, Operand::Const(Value::Int(2))),
                                    (2, Operand::Move(target, e.span)),
                                ],
                            ),
                        );
                        self.finish(end, Term::Goto(join));
                    }
                }
                self.owned.truncate(depth);
                return finish.or(end);
            }
            Kind::Builtin(Builtin::Update(op), args) => {
                // Freeze the address and read its old value before RHS side effects.
                let ptr = self.temp(args[0].info);
                if let Kind::Read(l) = args[0].kind {
                    self.assign(b, ptr, Rvalue::Use(Operand::Inspect(l, args[0].span)));
                } else {
                    b = self.lower_into(&args[0], ptr, b)?;
                }
                self.own(ptr);
                let p = Operand::Inspect(ptr, e.span);
                let old = self.temp(args[1].info);
                self.assign(b, old, Rvalue::Builtin(Builtin::Load, vec![p], e.span));
                let (rhs, next) = self.operand(&args[1], b)?;
                b = next;
                let value = self.temp(args[1].info);
                self.assign(
                    b,
                    value,
                    Rvalue::Builtin(
                        Builtin::Arithmetic(*op),
                        vec![Operand::Copy(old), rhs],
                        e.span,
                    ),
                );
                Rvalue::Builtin(Builtin::Store, vec![p, Operand::Copy(value)], e.span)
            }
            Kind::Builtin(op, args) => {
                let mut values = vec![];
                for (i, arg) in args.iter().enumerate() {
                    if i == 0
                        && op.views_first()
                        && let Kind::Read(l) = arg.kind
                    {
                        // Capture a reference value before evaluating any
                        // later argument that might reassign the original slot.
                        let view = Operand::Inspect(l, arg.span);
                        if args.len() > 1 && matches!(arg.info, Ty::Ref(..) | Ty::Slice(..)) {
                            let ptr = self.temp(arg.info);
                            self.assign(b, ptr, Rvalue::Use(view));
                            self.own(ptr);
                            values.push(Operand::Inspect(ptr, arg.span));
                        } else {
                            values.push(view)
                        }
                        continue;
                    }
                    let (a, next) = self.operand(arg, b)?;
                    b = next;
                    values.push(a)
                }
                Rvalue::Builtin(*op, values, e.span)
            }
            Kind::Try(body, _) => {
                let join = self.new_bb();
                self.tries.push((dst, join, self.owned.len()));
                if let Some(end) = self.block(body, Some(dst), b) {
                    self.finish(end, Term::Goto(join));
                }
                self.tries.pop();
                return Some(join);
            }
            Kind::Question(value, function) => {
                let id = value.info.head().unwrap();
                let (success, failure) = self.types.try_indices(id);
                let owner = self.temp(value.info);
                b = self.lower_into(value, owner, b)?;
                self.own(owner);
                let tag = self.temp(Ty::I32);
                self.assign(
                    b,
                    tag,
                    Rvalue::Field(Operand::Inspect(owner, e.span), vec![0]),
                );
                let test = self.temp(Ty::Bool);
                self.assign(
                    b,
                    test,
                    Rvalue::Eq(
                        Operand::Copy(tag),
                        Operand::Const(Value::Int(success as i32)),
                    ),
                );
                let yes = self.new_bb();
                let no = self.new_bb();
                self.finish(b, Term::Branch(Operand::Copy(test), yes, no));

                let boundary = if *function { None } else { self.tries.last() }.copied();
                let (target, depth) = boundary.map_or((Local(0), 0), |(l, _, d)| (l, d));
                let mut fields = vec![(0, Operand::Const(Value::Int(failure as i32)))];
                if self.types.records[id].fields[failure].0.0 == "Err" {
                    let error = self.types.subst(
                        self.types.records[id].fields[failure].1,
                        &self.types.args(value.info),
                    );
                    let payload = self.temp(error);
                    self.assign(
                        no,
                        payload,
                        Rvalue::Field(self.take(owner, e.span), vec![failure]),
                    );
                    fields.push((failure, self.take(payload, e.span)));
                }
                let output = self.m.locals[target.0].head().unwrap();
                self.assign(no, target, Rvalue::Aggregate(output, fields));
                self.clean(no, depth);
                self.finish(
                    no,
                    boundary.map_or(Term::Return, |(_, join, _)| Term::Goto(join)),
                );
                b = yes;
                Rvalue::Field(self.take(owner, e.span), vec![success])
            }
            Kind::Is(value, patterns) => {
                // The checker supplies a shared reference, including for temporaries.
                // Read the tag once and keep the test in a single basic block.
                let (source, next) = self.inspect(value, value.span, b)?;
                b = next;
                let tag = self.temp(Ty::I32);
                self.assign(b, tag, Rvalue::Field(source, vec![0]));
                if let [p] = patterns.as_slice() {
                    Rvalue::Eq(
                        Operand::Copy(tag),
                        Operand::Const(Value::Int(p.index as i32)),
                    )
                } else {
                    let mut tags: Vec<_> = patterns.iter().map(|p| p.index as i32).collect();
                    tags.sort_unstable();
                    Rvalue::TagIn(Operand::Copy(tag), tags)
                }
            }
            Kind::Match(value, arms) => {
                let owner = self.temp(value.info);
                b = self.lower_into(value, owner, b)?;
                self.own(owner);
                let source = Operand::Inspect(owner, value.span);
                let tag = self.temp(Ty::I32);
                self.assign(b, tag, Rvalue::Field(source, vec![0]));
                let mut ends = vec![];
                for (i, arm) in arms.iter().enumerate() {
                    let start = if i + 1 == arms.len() {
                        b
                    } else {
                        let cond = self.temp(Ty::Bool);
                        self.assign(
                            b,
                            cond,
                            Rvalue::Eq(
                                Operand::Copy(tag),
                                Operand::Const(Value::Int(arm.index as i32)),
                            ),
                        );
                        let yes = self.new_bb();
                        let next = self.new_bb();
                        self.finish(b, Term::Branch(Operand::Copy(cond), yes, next));
                        b = next;
                        yes
                    };
                    let mark = self.owned.len();
                    if let Some(l) = arm.binding {
                        let r = if arm.borrow {
                            Rvalue::Address(
                                source,
                                vec![arm.index],
                                false,
                                !matches!(value.info, Ty::Ref(..)),
                            )
                        } else {
                            let from = if self.types.copy(self.m.locals[l.0]) {
                                source
                            } else {
                                self.take(owner, arm.name.1)
                            };
                            Rvalue::Field(from, vec![arm.index])
                        };
                        self.assign(start, l, r);
                        self.own(l)
                    }
                    if let Some(end) = self.block(&arm.body, Some(dst), start) {
                        self.clean(end, mark);
                        ends.push(end)
                    }
                    self.owned.truncate(mark)
                }
                return if ends.len() < 2 {
                    ends.pop()
                } else {
                    let join = self.new_bb();
                    for end in ends {
                        self.finish(end, Term::Goto(join))
                    }
                    Some(join)
                };
            }
            Kind::Lit(v) => Rvalue::Use(Operand::Const(*v)),
            Kind::Read(l) => Rvalue::Use(if self.types.copy(e.info) {
                Operand::Copy(*l)
            } else {
                Operand::Move(*l, e.span)
            }),
            Kind::Trace(a) => {
                let (op, next) = self.operand(a, b)?;
                b = next;
                Rvalue::Trace(op)
            }
            Kind::Field(..) => {
                let (base, path) = projection(e);
                let (source, next) = self.inspect(base, base.span, b)?;
                b = next;
                Rvalue::Field(source, path)
            }
            Kind::Construct(id, fields) => {
                let mut values = vec![];
                for (i, a) in fields {
                    let (op, next) = self.operand(a, b)?;
                    values.push((*i, op));
                    b = next
                }
                Rvalue::Aggregate(*id, values)
            }
            Kind::Binary(op, l, r) => {
                let (a, next) = self.operand(l, b)?;
                let (c, end) = self.operand(r, next)?;
                b = end;
                match op {
                    Op::Add if e.info == Ty::I32 => Rvalue::Add(a, c),
                    Op::Eq => Rvalue::Eq(a, c),
                    _ => Rvalue::Builtin(Builtin::Arithmetic(*op), vec![a, c], e.span),
                }
            }
            Kind::Inline(body) => {
                let depth = self.owned.len();
                let end = self.block(body, Some(dst), b)?;
                self.end_scope(end, depth);
                return Some(end);
            }
            Kind::Lambda(..) => unreachable!("unresolved lambda"),
            Kind::Call(id, args, _) => {
                let id = *id;
                let mut ops = vec![];
                for a in args {
                    let (op, next) = self.operand(a, b)?;
                    ops.push(op);
                    b = next
                }
                let next = self.new_bb();
                if self.types.coroutines.contains_key(&self.m.sig.name) {
                    self.m.blocks[b].cancel = self
                        .owned
                        .iter()
                        .rev()
                        .filter(|l| {
                            let t = self.m.locals[l.0];
                            matches!(t, Ty::Struct(_)) && !self.types.copy(t)
                        })
                        .map(|l| (*l, None))
                        .collect();
                }
                self.finish(b, Term::Call(id, ops, dst, next));
                return Some(next);
            }
            Kind::If(cond, y, n) => {
                if let Kind::Builtin(Builtin::Chosen(yes), _) = cond.kind {
                    return self.block(if yes { y } else { n }, Some(dst), b);
                }
                let mark = self.owned.len();
                let (test, b) = self.operand(cond, b)?;
                self.end_scope(b, mark);
                let yes = self.new_bb();
                let no = self.new_bb();
                self.finish(b, Term::Branch(test, yes, no));
                let a = self.block(y, Some(dst), yes);
                let c = self.block(n, Some(dst), no);
                return match (a, c) {
                    (Some(x), Some(y)) => {
                        let join = self.new_bb();
                        self.finish(x, Term::Goto(join));
                        self.finish(y, Term::Goto(join));
                        Some(join)
                    }
                    _ => a.or(c),
                };
            }
        };
        self.assign(b, dst, r);
        Some(b)
    }
}
