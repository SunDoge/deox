//! Forward may-analysis. Solve to convergence before classifying reads and drops.
use crate::{Local, mir::*, syntax::*};
const EMPTY: u8 = 1;
const LIVE: u8 = 2;
const MAYBE: u8 = EMPTY | LIVE;

#[derive(Clone, Copy)]
struct Slot {
    bits: u8,
    origin: Option<Span>,
}
const VACANT: Slot = Slot {
    bits: EMPTY,
    origin: None,
};
const FULL: Slot = Slot {
    bits: LIVE,
    origin: None,
};

impl Rvalue {
    pub fn operands(&self, mut f: impl FnMut(Operand)) {
        match self {
            Self::Builtin(_, args, _) => args.iter().copied().for_each(f),
            Self::Address(a, ..) => f(*a),
            Self::End => (),
            Self::Use(a) | Self::Field(a, _) | Self::TagIn(a, _) | Self::Trace(a) => f(*a),
            Self::Add(a, b) | Self::Eq(a, b) => {
                f(*a);
                f(*b)
            }
            Self::Aggregate(_, fields) => {
                for (_, a) in fields {
                    f(*a)
                }
            }
            Self::Clean | Self::Drop(_) => (),
        }
    }
}
impl Term {
    pub fn edges(&self) -> Vec<Bb> {
        match self {
            Self::Goto(n) | Self::Call(_, _, _, n) => vec![*n],
            Self::Branch(_, a, b) => vec![*a, *b],
            Self::Return => vec![],
        }
    }
}
fn access(state: &mut [Slot], op: Operand, err: &mut Option<(Span, Slot)>) {
    if let Operand::Move(l, s) | Operand::Inspect(l, s) = op {
        let slot = &mut state[l.0];
        if slot.bits != LIVE && err.is_none() {
            *err = Some((s, *slot))
        }
        if matches!(op, Operand::Move(..)) {
            *slot = Slot {
                bits: EMPTY,
                origin: Some(s),
            }
        }
    }
}
fn transfer(
    bb: &Basic,
    state: &mut [Slot],
    mut cleanup: impl FnMut(usize, Local, u8),
) -> Option<(Span, Slot)> {
    let mut err = None;
    for (i, Assign(dst, r)) in bb.assigns.iter().enumerate() {
        if matches!(r, Rvalue::End) {
            state[dst.0] = VACANT;
            continue;
        }
        if matches!(r, Rvalue::Clean) {
            cleanup(i, *dst, state[dst.0].bits);
            state[dst.0] = VACANT
        } else {
            r.operands(|op| access(state, op, &mut err));
            state[dst.0] = FULL
        }
    }
    if let Some(Term::Call(_, args, dst, _)) = &bb.term {
        for op in args {
            access(state, *op, &mut err)
        }
        state[dst.0] = FULL;
    }
    err
}

pub struct Plan {
    drops: Vec<Vec<u8>>,
    conditional: Vec<bool>,
}
pub fn analyze(m: &Mir, src: &str) -> Result<Plan> {
    analyze_inner(m, Some(src))
}

// Speculative edits use a separate span namespace. Errors are reported
// by the normal pass with the current source and its original spans.
pub(crate) fn analyze_cached(m: &Mir) -> Result<Plan> {
    analyze_inner(m, None)
}

fn analyze_inner(m: &Mir, src: Option<&str>) -> Result<Plan> {
    let mut entry = vec![VACANT; m.locals.len()];
    entry[1..=m.sig.params.len()].fill(FULL);
    // In a straight chain of calls each block has exactly one predecessor.
    // Stream through it once instead of storing blocks × locals incoming slots.
    let linear = m.linear();
    let mut incoming = if linear {
        vec![]
    } else {
        solve(m, std::mem::take(&mut entry))
    };
    let mut drops = vec![];
    let mut conditional = vec![false; m.locals.len()];
    for (i, bb) in m.blocks.iter().enumerate() {
        for (l, _) in &bb.cancel {
            conditional[l.0] = true;
        }
        let mut points = vec![0; bb.assigns.len()];
        let state = if linear {
            Some(&mut entry)
        } else {
            incoming[i].as_mut()
        };
        if let Some(state) = state {
            let err = transfer(bb, state, |i, l, bits| {
                points[i] = bits;
                conditional[l.0] |= bits == MAYBE
            });
            if let Some((span, slot)) = err {
                let mut msg = if slot.bits == MAYBE {
                    "E0202 possibly moved value"
                } else {
                    "E0201 use after move"
                }
                .to_string();
                if let (Some(s), Some(src)) = (slot.origin, src) {
                    let before = &src[..s.start];
                    let line = before.lines().count()
                        + usize::from(before.ends_with('\n') || before.is_empty());
                    let col = before.rsplit('\n').next().unwrap().chars().count() + 1;
                    msg.push_str(&format!(" (move at {line}:{col})"))
                }
                return Err(span.error(msg));
            }
        }
        drops.push(points)
    }
    Ok(Plan { drops, conditional })
}

fn solve(m: &Mir, entry: Vec<Slot>) -> Vec<Option<Vec<Slot>>> {
    let mut incoming = vec![None; m.blocks.len()];
    incoming[0] = Some(entry);
    let mut work = vec![0];
    while let Some(b) = work.pop() {
        let mut state = incoming[b].clone().unwrap();
        transfer(&m.blocks[b], &mut state, |_, _, _| {});
        for n in m.blocks[b].term.as_ref().unwrap().edges() {
            if let Some(old) = &mut incoming[n] {
                let mut changed = false;
                for (x, y) in old.iter_mut().zip(&state) {
                    let bits = x.bits | y.bits;
                    changed |= bits != x.bits;
                    x.bits = bits;
                    if x.origin.is_none() && y.origin.is_some() {
                        x.origin = y.origin;
                        changed = true
                    }
                }
                if changed {
                    work.push(n)
                }
            } else {
                incoming[n] = Some(state.clone());
                work.push(n)
            }
        }
    }
    incoming
}

fn flag(out: &mut Vec<Assign>, flags: &[Option<Local>], l: Local, v: bool) {
    if let Some(f) = flags[l.0] {
        out.push(Assign(f, Rvalue::Use(Operand::Const(Value::Bool(v)))))
    }
}
pub fn elaborate(m: &mut Mir, plan: Plan, lifetime: bool) {
    // Most functions never need a runtime drop flag. Keep their assignment
    // buffers in place, including cleanup at unreachable program points.
    if !plan.conditional.contains(&true) {
        for (bb, points) in m.blocks.iter_mut().zip(plan.drops) {
            let mut bits = points.into_iter();
            bb.assigns.retain_mut(|Assign(_, r)| {
                let state = bits.next().unwrap();
                match r {
                    Rvalue::End => lifetime,
                    Rvalue::Clean if state == LIVE => {
                        *r = Rvalue::Drop(None);
                        true
                    }
                    Rvalue::Clean => false,
                    _ => true,
                }
            });
        }
        return;
    }
    let flags: Vec<_> = plan
        .conditional
        .into_iter()
        .map(|needed| {
            needed.then(|| {
                let id = Local(m.locals.len());
                m.locals.push(Ty::Bool);
                id
            })
        })
        .collect();
    for (b, bb) in m.blocks.iter_mut().enumerate() {
        for (l, f) in &mut bb.cancel {
            *f = flags[l.0];
        }
        let mut out = vec![];
        if b == 0 {
            for i in 0..flags.len() {
                flag(&mut out, &flags, Local(i), i > 0 && i <= m.sig.params.len())
            }
        }
        for (i, Assign(l, r)) in std::mem::take(&mut bb.assigns).into_iter().enumerate() {
            if matches!(r, Rvalue::End) {
                if lifetime {
                    out.push(Assign(l, r));
                }
                continue;
            }
            if matches!(r, Rvalue::Clean) {
                match plan.drops[b][i] {
                    LIVE => out.push(Assign(l, Rvalue::Drop(None))),
                    MAYBE => out.push(Assign(l, Rvalue::Drop(flags[l.0]))),
                    _ => continue,
                }
                flag(&mut out, &flags, l, false);
            } else {
                r.operands(|op| {
                    if let Operand::Move(x, _) = op {
                        flag(&mut out, &flags, x, false)
                    }
                });
                out.push(Assign(l, r));
                flag(&mut out, &flags, l, true)
            }
        }
        if let Some(Term::Call(_, args, dst, _)) = &bb.term {
            for op in args {
                if let Operand::Move(x, _) = op {
                    flag(&mut out, &flags, *x, false)
                }
            }
            // Calls cannot unwind. Only the normal successor observes this bit.
            flag(&mut out, &flags, *dst, true)
        }
        bb.assigns = out;
    }
}
