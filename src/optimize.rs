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
        Rvalue::Builtin(Builtin::Math(op), args, _) => {
            let mut values = [Value::Unit; 3];
            for (slot, a) in values.iter_mut().zip(args) {
                *slot = read(*a)?;
            }
            return op.eval(&values[..args.len()], types.layout());
        }
        Rvalue::Builtin(Builtin::Cast(to), args, _) => {
            return read(args[0])?.cast(*to, types.layout());
        }
        Rvalue::Builtin(Builtin::Negate, args, _) => return read(args[0])?.negate(),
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
            .all(|t| t.numeric() || matches!(t, Ty::Bool | Ty::Unit))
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

pub struct Live {
    pub functions: Vec<bool>,
    pub records: Vec<bool>,
    pub literals: Vec<bool>,
    pub memory: bool,
}

impl Live {
    // Follow storage and implicit drop edges too. Mark before visiting fields
    // so that a cycle through a reference is finite.
    fn mark_types(&mut self, types: &Types, m: &Mir, work: &mut Vec<usize>) {
        let mut pending = Vec::new();
        if let Some(&id) = types.coroutines.get(&m.sig.name) {
            pending.push(Ty::Struct(id));
        }
        for &t in m.locals.iter().chain(&m.sig.params).chain([&m.sig.ret]) {
            if matches!(
                t,
                Ty::Struct(_) | Ty::Ref(..) | Ty::Slice(..) | Ty::Array(..)
            ) {
                pending.push(t);
            }
        }
        for bb in &m.blocks {
            for Assign(_, r) in &bb.assigns {
                match r {
                    Rvalue::Builtin(Builtin::Text(i), _, _) => self.literals[*i] = true,
                    Rvalue::Builtin(Builtin::Heap(_, t), _, _) => {
                        self.memory = true;
                        pending.push(*t);
                    }
                    Rvalue::Aggregate(i, _) => pending.push(Ty::Struct(*i)),
                    _ => {}
                }
            }
        }
        while let Some(t) = pending.pop() {
            match t {
                Ty::Struct(id) if !self.records[id] => {
                    self.records[id] = true;
                    self.memory |= types.storage.contains_key(&id);
                    let r = &types.records[id];
                    work.extend(r.hook);
                    pending.extend(r.fields.iter().map(|(_, ty)| *ty));
                }
                Ty::Ref(i, _) | Ty::Slice(i, _) | Ty::Array(i, _) => pending.push(types.elem(i)),
                _ => {}
            }
        }
    }
}

pub fn simplify(module: &mut [Mir], types: &Types, timings: bool) -> Live {
    let eligible = module.iter().map(|m| scalar(m, types)).collect::<Vec<_>>();
    // Keep IDs stable: implicit calls to destructors and coroutine helpers
    // also refer to these indices.
    let mut work = module
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            m.sig.name == "main"
                || types.tests.contains(&m.sig.name)
                || types.exports.contains(&m.sig.name)
                || types.coroutines.contains_key(&m.sig.name)
        })
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    let mut live = Live {
        functions: vec![false; module.len()],
        records: vec![false; types.records.len()],
        literals: vec![false; types.literals.len()],
        memory: false,
    };
    let mut budget = 100_000;
    let mut folded = 0;
    while let Some(i) = work.pop() {
        if live.functions[i] {
            continue;
        }
        live.functions[i] = true;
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
        live.mark_types(types, m, &mut work);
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
            live.functions.iter().filter(|v| !**v).count()
        )
    }
    live
}
