//! Move is structural over inline storage. References never inherit the
//! mobility of the pointee. Recheck after specialization for unbounded T.
use crate::{mir::*, syntax::*};
use std::collections::HashSet;

impl Types {
    pub fn movable(&self, t: Ty) -> bool {
        if self.fixed.is_empty() {
            return true;
        }
        self.move_inner(t, &mut HashSet::new(), 0, None)
    }
    pub fn proves_move(&self, t: Ty, env: &Generics) -> bool {
        self.move_inner(t, &mut HashSet::new(), 0, Some(env))
    }
    fn move_inner(
        &self,
        t: Ty,
        seen: &mut HashSet<Ty>,
        depth: usize,
        env: Option<&Generics>,
    ) -> bool {
        if depth > 96 {
            return false;
        }
        match t {
            Ty::Param(i) => env.is_none_or(|g| {
                g.get(i).is_some_and(|g| {
                    g.bounds
                        .iter()
                        .any(|b| matches!(b.0.as_str(), "Move" | "Copy"))
                })
            }),
            Ty::Array(i, _) => self.move_inner(self.elem(i), seen, depth + 1, env),
            Ty::Struct(id) | Ty::App(id, _) => {
                if self.fixed.contains(&id) {
                    return false;
                }
                if !seen.insert(t) {
                    return true;
                }
                let args = self.args(t);
                self.records[id].fields.iter().all(|(_, f)| {
                    let field = if args.is_empty() {
                        *f
                    } else {
                        self.subst(*f, &args)
                    };
                    self.move_inner(field, seen, depth + 1, env)
                })
            }
            _ => true,
        }
    }
}

pub fn check(module: &[Mir], types: &Types) -> Result<()> {
    if types.fixed.is_empty() {
        return Ok(());
    }
    for (id, r) in types.records.iter().enumerate() {
        if r.copy && !types.movable(Ty::Struct(id)) {
            return Err(r.name.1.error("E0702 Copy requires Move"));
        }
    }
    for m in module {
        if !m.sig.name.starts_with("drop.") {
            for &t in &m.sig.params {
                if !types.movable(t) {
                    let mut inner = t;
                    while let Ty::Array(i, _) = inner {
                        inner = types.elem(i);
                    }
                    return Err(types.records[inner.head().unwrap()]
                        .name
                        .1
                        .error("E0702 immovable parameter must be borrowed"));
                }
            }
        }
        let check = |op: Operand| match op {
            Operand::Move(l, s) if !types.movable(m.locals[l.0]) => {
                Err(s.error("E0702 cannot move an immovable value"))
            }
            _ => Ok(()),
        };
        for bb in &m.blocks {
            for Assign(_, r) in &bb.assigns {
                // Aggregate operands are fresh slots lowered directly into fields.
                if matches!(r, Rvalue::Aggregate(..)) {
                    continue;
                }
                let mut result = Ok(());
                r.operands(|op| {
                    if result.is_ok() {
                        result = check(op)
                    }
                });
                result?;
            }
            if let Some(Term::Call(_, args, ..)) = &bb.term {
                for &op in args {
                    check(op)?;
                }
            }
        }
    }
    Ok(())
}
