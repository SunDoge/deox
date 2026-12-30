//! Optional intraprocedural reference provenance. Aliases are conservative:
//! fields of one aggregate share an origin set. A move invalidates views of
//! its slot, but a reference stored in that slot keeps its own provenance.
use crate::{mir::*, syntax::*};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Origin {
    owner: usize,
    span: Span,
    temporary: bool,
    heap: bool,
    dead: bool,
    // Direct stack borrows can distinguish disjoint top-level fields.
    direct: Option<(Option<usize>, bool)>,
    conflict: bool,
}
type Origins = BTreeSet<Origin>;
// Only a few locals usually carry views. In particular a chain of builder
// calls can have thousands of short-lived scalar or record temporaries.
type State = BTreeMap<usize, Origins>;
type Warnings = BTreeSet<(Span, &'static str)>;

fn assign(state: &mut State, dst: usize, origins: Origins) {
    if origins.is_empty() {
        state.remove(&dst);
    } else {
        state.insert(dst, origins);
    }
}

// A view into a separately allocated buffer follows direct ownership
// transfers. An address of the handle itself still dies with the old slot.
fn update_views(state: &mut State, owner: usize, new_owner: Option<usize>) {
    for set in state.values_mut() {
        if !set.iter().any(|o| o.owner == owner && o.heap && !o.dead) {
            continue;
        }
        *set = set
            .iter()
            .map(|o| {
                if o.owner != owner || !o.heap || o.dead {
                    return *o;
                }
                match new_owner {
                    Some(id) => Origin { owner: id, ..*o },
                    None => Origin { dead: true, ..*o },
                }
            })
            .collect();
    }
}

fn invalidate(state: &mut State, owner: usize, warnings: &mut Warnings) {
    state.remove(&owner);
    for set in state.values_mut() {
        if !set.iter().any(|o| o.owner == owner && !o.dead) {
            continue;
        }
        *set = set
            .iter()
            .map(|o| {
                if o.owner == owner {
                    if o.temporary {
                        warnings.insert((o.span, "W0302 reference escapes temporary"));
                    }
                    Origin { dead: true, ..*o }
                } else {
                    *o
                }
            })
            .collect()
    }
}

fn use_operand(state: &mut State, op: Operand, out: &mut Origins, warnings: &mut Warnings) {
    let Some(l) = op.local() else { return };
    for o in state.get(&l.0).into_iter().flatten() {
        if o.conflict {
            let span = match op {
                Operand::Inspect(_, s) | Operand::Move(_, s) => s,
                _ => o.span,
            };
            warnings.insert((span, "W0304 use after conflicting borrow"));
        }
        if o.dead {
            let span = match op {
                Operand::Inspect(_, s) | Operand::Move(_, s) => s,
                _ => o.span,
            };
            warnings.insert((span, "W0303 use of invalidated reference"));
        }
        out.insert(*o);
    }
    if matches!(op, Operand::Move(..)) {
        invalidate(state, l.0, warnings)
    }
}

pub fn analyze(m: &Mir, types: &Types, borrow: bool) -> Vec<Error> {
    // No instruction can originate a local view. Propagation alone leaves
    // every provenance set empty, including after a call or a control-flow join.
    if !m
        .blocks
        .iter()
        .flat_map(|b| &b.assigns)
        .any(|Assign(_, r)| {
            matches!(
                r,
                Rvalue::Address(..) | Rvalue::Builtin(Builtin::IndexRef(_) | Builtin::Slice(_), ..)
            )
        })
    {
        return vec![];
    }
    // As in Move analysis, straight-line MIR needs just one working state.
    let mut references = vec![None; m.locals.len()];
    let mut holds_view =
        |i: usize| *references[i].get_or_insert_with(|| types.references(m.locals[i]));
    let linear = m.linear();
    let mut incoming = if linear {
        vec![]
    } else {
        let mut inputs = vec![None; m.blocks.len()];
        inputs[0] = Some(State::new());
        inputs
    };
    let mut state = State::new();
    let mut work = vec![0];
    let mut warnings = Warnings::new();
    while let Some(b) = work.pop() {
        if !linear {
            state.clone_from(incoming[b].as_ref().unwrap());
        }
        let bb = &m.blocks[b];
        for Assign(dst, r) in &bb.assigns {
            if matches!(r, Rvalue::Clean | Rvalue::End) {
                invalidate(&mut state, dst.0, &mut warnings);
                continue;
            }
            if let Rvalue::Use(Operand::Move(src, _)) = r
                && types.storage_of(m.locals[src.0]).is_some()
            {
                update_views(&mut state, src.0, Some(dst.0));
            }
            let mut origins = Origins::new();
            r.operands(|op| use_operand(&mut state, op, &mut origins, &mut warnings));
            match r {
                Rvalue::Address(Operand::Inspect(l, s), path, writable, tmp)
                    if path.is_empty() || !matches!(m.locals[l.0], Ty::Ref(..)) =>
                {
                    let field = path.first().copied();
                    if borrow {
                        // Warn on subsequent use, so a borrow whose last use
                        // preceded the conflict needs no lexical lifetime rule.
                        for set in state.values_mut() {
                            let overlaps = |o: &Origin| {
                                o.owner == l.0
                                    && !o.heap
                                    && !o.dead
                                    && !o.conflict
                                    && o.direct.is_some_and(|(old, exclusive)| {
                                        (*writable || exclusive)
                                            && (old.is_none() || field.is_none() || old == field)
                                    })
                            };
                            if set.iter().any(overlaps) {
                                *set = set
                                    .iter()
                                    .map(|o| {
                                        if overlaps(o) {
                                            Origin {
                                                conflict: true,
                                                ..*o
                                            }
                                        } else {
                                            *o
                                        }
                                    })
                                    .collect();
                            }
                        }
                    }
                    origins.clear();
                    origins.insert(Origin {
                        owner: l.0,
                        span: *s,
                        temporary: *tmp,
                        direct: Some((field, *writable)),
                        conflict: false,
                        dead: false,
                        heap: false,
                    });
                }
                Rvalue::Builtin(Builtin::IndexRef(_) | Builtin::Slice(_), args, s)
                    if matches!(args[0].ty(m), Ty::Array(..)) =>
                {
                    origins.insert(Origin {
                        owner: args[0].local().unwrap().0,
                        span: *s,
                        direct: None,
                        conflict: false,
                        temporary: !matches!(args[0], Operand::Inspect(..)),
                        dead: false,
                        heap: false,
                    });
                }
                _ => (),
            }
            if !holds_view(dst.0) {
                origins.clear()
            }
            assign(&mut state, dst.0, origins);
        }
        let term = bb.term.as_ref().unwrap();
        match term {
            Term::Call(_, args, dst, _) => {
                let mut origins = Origins::new();
                for op in args {
                    use_operand(&mut state, *op, &mut origins, &mut warnings)
                }
                if let Some(receiver) = args.first()
                    && let Ty::Ref(i, writable) = receiver.ty(m)
                    && let Some(storage) = types.storage_of(types.elem(i))
                {
                    if matches!(m.locals[dst.0], Ty::Slice(..) | Ty::Ref(..)) {
                        origins = origins
                            .into_iter()
                            .map(|o| Origin { heap: true, ..o })
                            .collect();
                    } else if writable && matches!(storage, Storage::Vec | Storage::String) {
                        // Calls taking a writable container may resize it.
                        for o in &origins {
                            update_views(&mut state, o.owner, None);
                        }
                    }
                }
                if !holds_view(dst.0) {
                    origins.clear()
                }
                assign(&mut state, dst.0, origins);
            }
            Term::Return => {
                for origin in state.get(&0).into_iter().flatten() {
                    warnings.insert((origin.span, "W0301 returning reference to local storage"));
                }
            }
            _ => (),
        }
        if linear {
            if b + 1 < m.blocks.len() {
                work.push(b + 1);
            }
            continue;
        }
        for next in term.edges() {
            if let Some(known) = &mut incoming[next] {
                let mut changed = false;
                for (&local, new) in &state {
                    let old = known.entry(local).or_default();
                    let n = old.len();
                    old.extend(new);
                    changed |= old.len() != n
                }
                if changed {
                    work.push(next)
                }
            } else {
                incoming[next] = Some(state.clone());
                work.push(next)
            }
        }
    }
    warnings.into_iter().map(|(s, msg)| s.error(msg)).collect()
}
