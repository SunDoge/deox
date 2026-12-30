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
            return op.eval(read(args[0])?, types.layout());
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
    pub noinline: Vec<bool>,
    pub records: Vec<bool>,
    pub literals: Vec<bool>,
    pub memory: bool,
}

// LLVM strongly favors inlining a function with just one internal call site.
// Repeating that up a call tree can leave the machine backend with a single
// enormous basic block. Estimate the size after merging single-use children
// bottom-up. Keep a large subtree separate if it would exceed the budget.
// No recursion: cycles simply never enter the ready list.
fn inline_boundaries(module: &[Mir], live: &[bool], types: &Types) -> Vec<bool> {
    const BUDGET: usize = 2048; // MIR assignments and terminators
    const SMALL: usize = 128; // always leave small helpers to LLVM
    let mut size = vec![0usize; module.len()];
    let mut parent = vec![None; module.len()];
    let mut shared = vec![false; module.len()];
    for (caller, m) in module.iter().enumerate() {
        if !live[caller] {
            continue;
        }
        for block in &m.blocks {
            size[caller] += 1 + block.assigns.len();
            if let Some(Term::Call(callee, ..)) = block.term
                && parent[callee.0].replace(caller).is_some()
            {
                shared[callee.0] = true;
            }
        }
    }
    if size.iter().sum::<usize>() <= BUDGET {
        return Vec::new();
    }
    let mut children = vec![0usize; module.len()];
    for (id, caller) in parent.iter_mut().enumerate() {
        let name = &module[id].sig.name;
        if shared[id] || types.exports.contains(name) || name == "main" {
            *caller = None;
        } else if let Some(p) = *caller {
            children[p] += 1;
        }
    }
    let mut ready: Vec<_> = (0..module.len()).filter(|&i| children[i] == 0).collect();
    let mut keep = vec![false; module.len()];
    while let Some(i) = ready.pop() {
        let Some(p) = parent[i] else { continue };
        if size[i] >= SMALL && size[p] + size[i] > BUDGET {
            keep[i] = true;
        } else {
            size[p] += size[i];
        }
        children[p] -= 1;
        if children[p] == 0 {
            ready.push(p);
        }
    }
    keep
}

// A small value factory such as button(action, label) may only reorder
// parameters and add constants. Reuse the already-evaluated arguments.
// No loads through references, moves, checks or cleanup may be skipped.
struct Constructor {
    record: usize,
    fields: Vec<(usize, Operand)>,
}

impl Constructor {
    fn recognize(m: &Mir, types: &Types) -> Option<Self> {
        const MAX_FIELDS: usize = 8;
        let Ty::Struct(record) = m.sig.ret else {
            return None;
        };
        let [bb] = m.blocks.as_slice() else {
            return None;
        };
        if types.lifetime
            || m.sig.params.len() > MAX_FIELDS
            || !types.copy(m.sig.ret)
            || !m.sig.params.iter().all(|&t| types.copy(t))
            || !matches!(bb.term, Some(Term::Return))
            || bb.assigns.len() > MAX_FIELDS + 1
        {
            return None;
        }
        let (Assign(Local(0), Rvalue::Aggregate(_, fields)), copies) = bb.assigns.split_last()?
        else {
            return None;
        };
        if fields.len() > MAX_FIELDS {
            return None;
        }
        let mut values = vec![None; m.locals.len()];
        for (i, slot) in values[1..=m.sig.params.len()].iter_mut().enumerate() {
            *slot = Some(Operand::Copy(Local(i + 1)));
        }
        let resolve = |op, values: &[Option<Operand>]| match op {
            Operand::Const(_) => Some(op),
            Operand::Copy(l) => values[l.0],
            _ => None,
        };
        for Assign(dst, r) in copies {
            let Rvalue::Use(op) = r else { return None };
            values[dst.0] = Some(resolve(*op, &values)?);
        }
        let fields = fields
            .iter()
            .map(|&(i, op)| Some((i, resolve(op, &values)?)))
            .collect::<Option<_>>()?;
        Some(Self { record, fields })
    }

    fn apply(&self, args: &[Operand]) -> Rvalue {
        let fields = self
            .fields
            .iter()
            .map(|&(i, op)| {
                let value = match op {
                    Operand::Copy(l) => args[l.0 - 1],
                    other => other,
                };
                (i, value)
            })
            .collect();
        Rvalue::Aggregate(self.record, fields)
    }
}

impl Live {
    // Follow storage and implicit drop edges too. Mark before visiting fields
    // so that a cycle through a reference is finite.
    fn mark_types(&mut self, types: &Types, m: &Mir, work: &mut Vec<usize>) {
        if let Some(import) = types.callback_imports.get(&m.sig.name) {
            work.extend(import.functions.values().copied());
        }
        let mut pending = Vec::new();
        if let Some(&id) = types.coroutines.get(&m.sig.name) {
            pending.push(Ty::Struct(id));
        }
        for &t in m.locals.iter().chain(&m.sig.params).chain([&m.sig.ret]) {
            if matches!(
                t,
                Ty::Struct(_) | Ty::Ptr(..) | Ty::Ref(..) | Ty::Slice(..) | Ty::Array(..)
            ) {
                pending.push(t);
            }
        }
        for bb in &m.blocks {
            for Assign(_, r) in &bb.assigns {
                match r {
                    Rvalue::Builtin(Builtin::Text(i) | Builtin::CText(i), _, _) => {
                        self.literals[*i] = true
                    }
                    Rvalue::Builtin(Builtin::CAddress(_, target), _, _) => work.push(*target),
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
                Ty::Ptr(i, _) | Ty::Ref(i, _) | Ty::Slice(i, _) | Ty::Array(i, _) => {
                    pending.push(types.elem(i))
                }
                _ => {}
            }
        }
    }
}

pub fn simplify(module: &mut [Mir], types: &Types, release: bool, timings: bool) -> Live {
    let eligible = module.iter().map(|m| scalar(m, types)).collect::<Vec<_>>();
    let constructors = module
        .iter()
        .map(|m| Constructor::recognize(m, types))
        .collect::<Vec<_>>();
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
        noinline: Vec::new(),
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
            if let Some(Term::Call(f, ref args, dst, next)) = bb.term {
                if let Some(factory) = &constructors[f.0] {
                    bb.assigns.push(Assign(dst, factory.apply(args)));
                    bb.term = Some(Term::Goto(next));
                } else {
                    work.push(f.0);
                }
            }
        }
    }
    if release {
        live.noinline = inline_boundaries(module, &live.functions, types);
    }
    if timings {
        eprintln!(
            "MIR constant functions: {folded}\nMIR functions skipped: {}",
            live.functions.iter().filter(|v| !**v).count()
        )
    }
    live
}
