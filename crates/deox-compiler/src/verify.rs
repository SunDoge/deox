use crate::{
    mir::*,
    syntax::{Builtin, Ty, Types},
    typed::Local,
};

type Check<T> = Result<T, &'static str>;

pub fn verify(module: &[Mir]) -> Result<(), String> {
    verify_types(module, &Types::default())
}
pub fn verify_types(module: &[Mir], types: &Types) -> Result<(), String> {
    for m in module {
        let err = |b: usize, msg: &str| {
            format!("internal MIR error in {} bb{b}: {msg}\n{m:#?}", m.sig.name)
        };
        let external = types.externals.contains(&m.sig.name);
        for &ty in &m.locals {
            match ty {
                Ty::Struct(i) if types.records.get(i).is_none_or(|r| r.arity != 0) => {
                    return Err(err(0, "invalid record ID"));
                }
                Ty::Const(_) | Ty::Param(_) | Ty::App(..) | Ty::Opaque(_) => {
                    return Err(err(0, "unresolved type"));
                }
                Ty::CFunction(i) if i >= types.c_functions.borrow().len() => {
                    return Err(err(0, "invalid C function pointer signature"));
                }
                Ty::Ptr(i, _) | Ty::Ref(i, _) | Ty::Array(i, _) | Ty::Slice(i, _)
                    if i >= types.elements.len() =>
                {
                    return Err(err(0, "invalid element ID"));
                }
                _ => (),
            }
        }
        if m.blocks.is_empty() != external
            || m.locals.first() != Some(&m.sig.ret)
            || m.sig.ret == Ty::Never
            || m.sig.params.contains(&Ty::Never)
            || m.locals.get(1..=m.sig.params.len()) != Some(&m.sig.params)
        {
            return Err(err(0, "invalid signature or entry"));
        }
        if external {
            continue;
        }
        let mut entry = vec![false; m.locals.len()];
        entry[1..=m.sig.params.len()].fill(true);
        // A linear function visits every block exactly once. This also checks
        // targets and signatures, with one shared initialization bitmap.
        if m.linear() {
            for b in 0..m.blocks.len() {
                m.transfer(module, types, b, &mut entry)
                    .map_err(|s| err(b, s))?;
            }
            continue;
        }
        let mut states = vec![None; m.blocks.len()];
        states[0] = Some(entry);
        let mut work = vec![0];
        while let Some(b) = work.pop() {
            let mut live = states[b].clone().unwrap();
            for next in m
                .transfer(module, types, b, &mut live)
                .map_err(|s| err(b, s))?
                .into_iter()
                .flatten()
            {
                // A local must be initialized on every incoming path.
                if let Some(old) = &mut states[next] {
                    let mut changed = false;
                    for (x, y) in old.iter_mut().zip(&live) {
                        changed |= *x && !*y;
                        *x &= *y
                    }
                    if changed {
                        work.push(next)
                    }
                } else {
                    states[next] = Some(live.clone());
                    work.push(next)
                }
            }
        }
        // Reachable blocks were already checked during propagation.
        // Unreachable blocks still need type and target validation.
        for (b, state) in states.iter().enumerate() {
            if state.is_none() {
                m.transfer(module, types, b, &mut vec![true; m.locals.len()])
                    .map_err(|s| err(b, s))?;
            }
        }
    }
    Ok(())
}

impl Mir {
    fn transfer(
        &self,
        module: &[Mir],
        types: &Types,
        b: Bb,
        live: &mut [bool],
    ) -> Check<[Option<Bb>; 2]> {
        let local = |l: Local| {
            self.locals
                .get(l.0)
                .copied()
                .filter(|t| *t != Ty::Never)
                .ok_or("invalid local")
        };
        let read = |op: Operand, state: &[bool]| match op {
            Operand::Const(v) => Ok(v.ty()),
            Operand::Copy(l) | Operand::Move(l, _) | Operand::Inspect(l, _) => {
                let t = local(l)?;
                if !state[l.0] {
                    Err("uninitialized read")
                } else {
                    Ok(t)
                }
            }
        };
        let bb = &self.blocks[b];
        for Assign(dst, r) in &bb.assigns {
            let ty = match *r {
                Rvalue::Builtin(op, ref args, _) => {
                    if let Builtin::CAddress(i, target) = op {
                        let sig = &module.get(target).ok_or("invalid C function target")?.sig;
                        let registered = types.c_functions.borrow();
                        let (expected, _) = registered.get(i).ok_or("invalid C signature")?;
                        let skip = usize::from(types.c_trampolines.contains(&target));
                        if sig.ret != expected.ret
                            || sig.params.get(skip..) != Some(&expected.params)
                        {
                            return Err("mismatched C function pointer signature");
                        }
                    }
                    let mut small = [Ty::Unit; 4];
                    let mut large;
                    let ts = if args.len() <= small.len() {
                        &mut small[..args.len()]
                    } else {
                        large = vec![Ty::Unit; args.len()];
                        large.as_mut_slice()
                    };
                    for (ty, &arg) in ts.iter_mut().zip(args) {
                        *ty = read(arg, live)?;
                    }
                    op.result(ts, types)?
                }
                Rvalue::Address(a, ref path, mutable, _) => {
                    let mut t = read(a, live)?;
                    if let Ty::Ref(id, _) = t
                        && !path.is_empty()
                    {
                        t = types.elem(id)
                    }
                    for i in path {
                        let Ty::Struct(id) = t else {
                            return Err("invalid borrow");
                        };
                        t = types
                            .records
                            .get(id)
                            .and_then(|r| r.fields.get(*i))
                            .ok_or("invalid field")?
                            .1
                    }
                    Ty::Ref(types.intern(t), mutable)
                }
                Rvalue::End if types.lifetime => {
                    local(*dst)?;
                    continue;
                }
                Rvalue::End | Rvalue::Clean => return Err("unexpanded cleanup"),
                Rvalue::Drop(f) => {
                    let t = local(*dst)?;
                    if !matches!(t, Ty::Struct(_)) || types.copy(t) {
                        return Err("drop of non-resource local");
                    }
                    if let Some(l) = f {
                        if read(Operand::Copy(l), live)? != Ty::Bool {
                            return Err("invalid drop flag");
                        }
                    } else {
                        read(Operand::Copy(*dst), live)?;
                    }
                    live[dst.0] = false;
                    continue;
                }
                Rvalue::Trace(a) => {
                    if !types.trace || read(a, live)? != Ty::I32 {
                        return Err("invalid trace");
                    }
                    Ty::Unit
                }
                Rvalue::Field(a, ref path) => {
                    let mut t = read(a, live)?;
                    if let Ty::Ref(id, _) = t
                        && !path.is_empty()
                    {
                        t = types.elem(id)
                    }
                    for i in path {
                        let Ty::Struct(id) = t else {
                            return Err("invalid field access");
                        };
                        t = types
                            .records
                            .get(id)
                            .and_then(|r| r.fields.get(*i))
                            .ok_or("invalid field")?
                            .1;
                    }
                    // Writable descriptors may be projected for a load,
                    // store or reborrow. Typed HIR rejects by-value field moves.
                    // A ? branch consumes the whole tagged value, transferring
                    // its single active payload without dropping it twice.
                    let consumes_variant = matches!(a, Operand::Move(..))
                        && path.len() == 1
                        && path[0] > 0
                        && a.ty(self).head().is_some_and(|id| {
                            types.records[id].enumeration && types.records[id].hook.is_none()
                        });
                    if !consumes_variant
                        && !types.copy(t)
                        && !matches!(t, Ty::Ref(..) | Ty::Slice(..))
                    {
                        return Err("field move");
                    }
                    t
                }
                Rvalue::Aggregate(id, ref fields) => {
                    let r = types.records.get(id).ok_or("invalid struct")?;
                    let mut seen = vec![false; r.fields.len()];
                    for (i, a) in fields {
                        if r.fields.get(*i).ok_or("unknown field")?.1 != read(*a, live)? || seen[*i]
                        {
                            return Err("invalid initializer");
                        }
                        seen[*i] = true
                    }
                    if r.enumeration {
                        let Some((0, Operand::Const(crate::syntax::Value::Int(tag)))) =
                            fields.first()
                        else {
                            return Err("invalid enum tag");
                        };
                        let idx = *tag as usize;
                        if idx == 0
                            || idx >= seen.len()
                            || fields.len() != 1 + usize::from(seen[idx])
                            || (!seen[idx] && r.fields[idx].1 != Ty::Unit)
                        {
                            return Err("invalid variant payload");
                        }
                    } else if seen.contains(&false) {
                        return Err("incomplete struct");
                    }
                    Ty::Struct(id)
                }
                Rvalue::Use(a) => read(a, live)?,
                Rvalue::Add(a, c) => {
                    if read(a, live)? != Ty::I32 || read(c, live)? != Ty::I32 {
                        return Err("invalid add");
                    }
                    Ty::I32
                }
                Rvalue::TagIn(a, ref tags) => {
                    if read(a, live)? != Ty::I32 || tags.is_empty() {
                        return Err("invalid enum tag test");
                    }
                    Ty::Bool
                }
                Rvalue::Eq(a, c) => {
                    let t = read(a, live)?;
                    if (!t.numeric() && !matches!(t, Ty::Bool | Ty::Ptr(..))) || t != read(c, live)?
                    {
                        return Err("invalid eq");
                    }
                    Ty::Bool
                }
            };
            if local(*dst)? != ty {
                return Err("invalid assignment");
            }
            let mut duplicate = false;
            r.operands(|op| {
                if let Some(l) = op.local() {
                    duplicate |= !live[l.0];
                    if matches!(op, Operand::Move(..)) {
                        live[l.0] = false
                    }
                }
            });
            if duplicate {
                return Err("use after move in rvalue");
            }
            live[dst.0] = true;
        }
        for &(l, flag) in &bb.cancel {
            let t = local(l)?;
            if !matches!(bb.term, Some(Term::Call(..)))
                || !types.coroutines.contains_key(&self.sig.name)
                || !matches!(t, Ty::Struct(_))
                || types.copy(t)
                || read(
                    Operand::Copy(flag.ok_or("missing cancellation flag")?),
                    live,
                )? != Ty::Bool
            {
                return Err("invalid cancellation cleanup");
            }
        }
        let edges = match bb.term.as_ref().ok_or("missing terminator")? {
            Term::Goto(n) => [Some(*n), None],
            Term::Branch(c, y, n) => {
                if read(*c, live)? != Ty::Bool {
                    return Err("invalid condition");
                }
                [Some(*y), Some(*n)]
            }
            Term::Call(id, args, dst, n) => {
                let sig = &module.get(id.0).ok_or("unknown callee")?.sig;
                if local(*dst)? != sig.ret || args.len() != sig.params.len() {
                    return Err("invalid call");
                }
                for (a, t) in args.iter().zip(&sig.params) {
                    if read(*a, live)? != *t {
                        return Err("invalid argument");
                    }
                    if let Operand::Move(l, _) = a {
                        live[l.0] = false
                    }
                }
                live[dst.0] = true;
                [Some(*n), None]
            }
            Term::Return => {
                read(Operand::Copy(Local(0)), live)?;
                [None, None]
            }
        };
        if edges.iter().flatten().any(|n| *n >= self.blocks.len()) {
            return Err("invalid target");
        }
        Ok(edges)
    }
}
