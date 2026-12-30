//! Cheap, bounded optimizations for verified MIR. Never speculate across
//! memory, cleanup, suspension, unknown calls, or a potentially failing check.
use crate::{Local, mir::*, syntax::*};

fn value(op: Operand, locals: &[Option<Value>]) -> Option<Value> {
    match op {
        Operand::Const(v) => Some(v),
        Operand::Copy(i) => locals[i.0],
        _ => None,
    }
}

fn compute(types: &Types, r: &Rvalue, locals: &[Option<Value>]) -> Option<Value> {
    let read = |a| value(a, locals);
    let (op, a, b) = match r {
        Rvalue::Use(a) => return read(*a),
        Rvalue::Add(a, b) => (Op::Add, *a, *b),
        Rvalue::Eq(a, b) => (Op::Eq, *a, *b),
        Rvalue::Builtin(Builtin::Arithmetic(op), args, _) => (*op, args[0], args[1]),
        _ => return None,
    };
    read(a)?.binary_for(op, read(b)?, types.layout())
}

fn scalar(m: &Mir, types: &Types) -> bool {
    !m.blocks.is_empty()
        && !types.coroutines.contains_key(&m.sig.name)
        && m.locals
            .iter()
            .all(|t| matches!(t, Ty::I32 | Ty::Usize | Ty::Bool | Ty::Unit))
}

// Follow one constant path, including calls such as size::<T>(). Bail out
// on back edges: loops belong to explicit CTFE or the optimizing backend.
fn evaluate(
    types: &Types,
    module: &[Mir],
    eligible: &[bool],
    id: usize,
    args: &[Value],
    budget: &mut usize,
    depth: usize,
) -> Option<Value> {
    if !eligible[id] || depth >= 24 {
        return None;
    }
    let m = &module[id];
    *budget = budget.checked_sub(m.locals.len())?;
    let mut locals = vec![None; m.locals.len()];
    for (i, v) in args.iter().enumerate() {
        locals[i + 1] = Some(*v)
    }
    let mut b = 0;
    loop {
        let bb = &m.blocks[b];
        *budget = budget.checked_sub(bb.assigns.len() + 1)?;
        for Assign(i, r) in &bb.assigns {
            locals[i.0] = Some(compute(types, r, &locals)?);
        }
        let next = match bb.term.as_ref()? {
            Term::Return => return locals[0],
            Term::Goto(n) => *n,
            Term::Branch(op, y, n) => {
                if value(*op, &locals)? == Value::Bool(true) {
                    *y
                } else {
                    *n
                }
            }
            Term::Call(callee, params, dst, n) => {
                let inputs = params
                    .iter()
                    .map(|a| value(*a, &locals))
                    .collect::<Option<Vec<_>>>()?;
                locals[dst.0] = Some(evaluate(
                    types,
                    module,
                    eligible,
                    callee.0,
                    &inputs,
                    budget,
                    depth + 1,
                )?);
                *n
            }
        };
        if next <= b {
            return None;
        }
        b = next;
    }
}

pub fn simplify(module: &mut [Mir], types: &Types, timings: bool) -> Vec<bool> {
    let eligible = module.iter().map(|m| scalar(m, types)).collect::<Vec<_>>();
    // Keep IDs stable: implicit calls to destructors and coroutine helpers
    // also refer to these indices.
    let mut work = module
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            m.sig.name == "main"
                || types.exports.contains(&m.sig.name)
                || types.coroutines.contains_key(&m.sig.name)
        })
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    work.extend(
        types
            .records
            .iter()
            .filter(|r| r.arity == 0)
            .filter_map(|r| r.hook),
    );
    let mut live = vec![false; module.len()];
    let mut budget = 100_000;
    let mut folded = 0;
    while let Some(i) = work.pop() {
        if live[i] {
            continue;
        }
        live[i] = true;
        if module[i].sig.params.is_empty()
            && let Some(v) = evaluate(types, module, &eligible, i, &[], &mut budget, 0)
        {
            let m = &mut module[i];
            m.locals.truncate(1);
            m.blocks = vec![Basic {
                assigns: vec![Assign(Local(0), Rvalue::Use(Operand::Const(v)))],
                term: Some(Term::Return),
                cancel: vec![],
            }];
            folded += 1;
            continue;
        }
        let m = &mut module[i];
        let mut locals = if eligible[i] {
            vec![None; m.locals.len()]
        } else {
            vec![]
        };
        let mut changed = vec![];
        for bb in &mut m.blocks {
            if eligible[i] {
                for Assign(dst, r) in &mut bb.assigns {
                    let result = compute(types, r, &locals);
                    if let Some(v) = result {
                        *r = Rvalue::Use(Operand::Const(v));
                        changed.push(dst.0);
                    }
                    locals[dst.0] = result;
                }
                if let Some(Term::Branch(c, y, n)) = bb.term
                    && let Some(Value::Bool(v)) = value(c, &locals)
                {
                    bb.term = Some(Term::Goto(if v { y } else { n }));
                }
                for dst in changed.drain(..) {
                    locals[dst] = None;
                }
            }
            if let Some(Term::Call(f, ..)) = bb.term {
                work.push(f.0)
            }
        }
    }
    if timings {
        eprintln!(
            "MIR constant functions: {folded}\nMIR functions skipped: {}",
            live.iter().filter(|v| !**v).count()
        )
    }
    live
}
