//! Translate select into scoped locals, a polling loop and typed branch bodies.
//! Each child is constructed in its final slot. The existing async lowering
//! then owns suspension, parent cancellation and transfer of owned results.
use super::loops::{binary, body, conditional, node};
use super::*;

impl Checker<'_> {
    fn select_call(&mut self, s: Span, name: &str, task: Option<&ExprT>) -> ExprT {
        let key = match task {
            Some(t) => format!("{name}.{}", t.info.head().unwrap()),
            None => name.to_owned(),
        };
        let sig = &self.defs[&key];
        let args = task
            .map(|t| {
                let Ty::Ref(_, mutable) = sig.params[0] else {
                    unreachable!()
                };
                node(
                    t.span,
                    sig.params[0],
                    Kind::Builtin(Builtin::Borrow(mutable), vec![t.clone()]),
                )
            })
            .into_iter()
            .collect();
        let site = Def(self.sites.len());
        self.sites.push(Site::Direct(sig.id, vec![], vec![]));
        node(s, sig.ret, Kind::Call(site, args, vec![]))
    }

    pub(super) fn select(
        &mut self,
        args: Vec<Expr<Name, Name, Height>>,
        s: Span,
        hint: Option<Ty>,
    ) -> Result<ExprT> {
        if !self.asynchronous {
            return Err(s.error("E0701 select outside async fn"));
        }
        self.scopes.push(HashMap::new());
        let hidden = |name: &str| Name(format!("$select.{name}"), s);
        let read = |local, ty| node(s, ty, Kind::Read(local));
        let lit = |value: Value| node(s, value.ty(), Kind::Lit(value));
        let winner = self.bind(hidden("winner"), true, Ty::I32)?;
        let park = self.bind(hidden("park"), true, Ty::Bool)?;
        let mut prefix = vec![Stmt::Let(winner, true, lit(Value::Int(0)))];
        let mut poll = vec![Stmt::Let(park, true, lit(Value::Bool(true)))];
        let mut tasks = vec![];
        let mut arms = vec![];
        let mut args = args.into_iter();
        while let Some(init) = args.next() {
            let i = tasks.len();
            let init = self.expr(init)?;
            if !self.types.frame(init.info) {
                return Err(init
                    .span
                    .error("E0702 expected an async call in select (omit .await)"));
            }
            let local = self.bind(hidden(&format!("task{i}")), true, init.info)?;
            let task = node(init.span, init.info, Kind::Read(local));
            prefix.push(Stmt::Let(local, true, init));
            let status = self.bind(hidden(&format!("status{i}")), false, Ty::U8)?;
            let step = self.select_call(task.span, "step", Some(&task));
            poll.push(Stmt::Let(status, false, step));
            let is = |v| binary(s, Op::Eq, read(status, Ty::U8), lit(Value::Byte(v)));
            poll.push(Stmt::Discard(conditional(
                s,
                is(1),
                vec![
                    Stmt::Set(winner, lit(Value::Int(i as i32))),
                    Stmt::Jump(true, s),
                ],
            )));
            poll.push(Stmt::Discard(conditional(
                s,
                is(0),
                vec![Stmt::Set(park, lit(Value::Bool(false)))],
            )));
            tasks.push(task);
            let Kind::Lambda(mut names, arm) = args.next().unwrap().kind else {
                unreachable!()
            };
            arms.push((names.pop().unwrap(), arm));
        }
        // Pending I/O must not cause a busy loop. A cooperative yield by
        // any child still requires another poll, even if its peers parked.
        let suspend = |call| body(s, vec![Stmt::Discard(call)]);
        let wait = self.select_call(s, "wait_for_wake", None);
        let again = self.select_call(s, "yield_now", None);
        poll.push(Stmt::Discard(node(
            s,
            Ty::Unit,
            Kind::If(
                Box::new(read(park, Ty::Bool)),
                suspend(wait),
                suspend(again),
            ),
        )));
        prefix.push(Stmt::While(lit(Value::Bool(true)), body(s, poll)));

        let mut branches = vec![];
        let mut ty = Ty::Never;
        for ((name, arm), task) in arms.into_iter().zip(&tasks) {
            self.scopes.push(HashMap::new());
            let mut stmts = vec![];
            if name.0 != "_" {
                let result = self.select_call(name.1, "result", Some(task));
                stmts.push(Stmt::Let(
                    self.bind(name, false, result.info)?,
                    false,
                    result,
                ));
            }
            stmts.push(Stmt::Discard(node(
                s,
                Ty::Unit,
                Kind::Builtin(Builtin::SelectDrop, tasks.clone()),
            )));
            let (mut branch, result) = self.block_hint(arm, hint)?;
            if ty == Ty::Never {
                ty = result;
            } else {
                self.types
                    .expect(result, ty, branch.end, "E0105 incompatible select arms")?;
            }
            stmts.append(&mut branch.stmts);
            branch.stmts = stmts;
            branches.push(branch);
        }
        self.scopes.pop();
        let mut dispatch = branches.pop().unwrap();
        for (i, branch) in branches.into_iter().enumerate().rev() {
            let test = binary(s, Op::Eq, read(winner, Ty::I32), lit(Value::Int(i as i32)));
            let expr = node(s, ty, Kind::If(Box::new(test), branch, dispatch));
            dispatch = Block {
                stmts: vec![],
                tail: Some(Box::new(expr)),
                end: s,
            };
        }
        prefix.append(&mut dispatch.stmts);
        dispatch.stmts = prefix;
        Ok(node(s, ty, Kind::Inline(dispatch)))
    }
}
