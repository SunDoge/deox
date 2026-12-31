use crate::{
    syntax::{Builtin, Span, Ty, Value},
    typed::{Def, Local, Sig},
};

pub type Bb = usize;

#[derive(serde::Serialize, serde::Deserialize, Debug)]
pub struct Mir {
    pub sig: Sig,
    pub locals: Vec<Ty>,
    pub blocks: Vec<Basic>,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Default)]
pub struct Basic {
    /// Reverse lexical drop order if the call suspends, with liveness bits
    /// assigned during drop elaboration.
    pub cancel: Vec<(Local, Option<Local>)>,
    pub assigns: Vec<Assign>,
    pub term: Option<Term>,
}

#[derive(serde::Serialize, serde::Deserialize, Debug)]
pub struct Assign(pub Local, pub Rvalue);

#[derive(serde::Serialize, serde::Deserialize, Debug, Copy, Clone)]
pub enum Operand {
    Const(Value),
    Copy(Local),
    Move(Local, Span),
    Inspect(Local, Span),
}

#[derive(serde::Serialize, serde::Deserialize, Debug)]
pub enum Rvalue {
    Builtin(Builtin, Vec<Operand>, Span),
    Address(Operand, Vec<usize>, bool, bool),
    End,
    Use(Operand),
    Aggregate(usize, Vec<(usize, Operand)>),
    Field(Operand, Vec<usize>),
    TagIn(Operand, Vec<i32>),
    Trace(Operand),
    Clean,
    Drop(Option<Local>),
    Add(Operand, Operand),
    Eq(Operand, Operand),
}

#[derive(serde::Serialize, serde::Deserialize, Debug)]
pub enum Term {
    Goto(Bb),
    Branch(Operand, Bb, Bb),
    Call(Def, Vec<Operand>, Local, Bb),
    Return,
}

impl Operand {
    pub fn local(self) -> Option<Local> {
        match self {
            Self::Const(_) => None,
            Self::Copy(l) | Self::Inspect(l, _) | Self::Move(l, _) => Some(l),
        }
    }
    pub fn ty(self, m: &Mir) -> Ty {
        match self {
            Self::Const(v) => v.ty(),
            _ => m.locals[self.local().unwrap().0],
        }
    }
}

/// Storage for freshly initialized values, shared by frame layout and codegen.
#[derive(Clone, Copy)]
pub(crate) enum Projection {
    Field(usize, usize, usize),
    Heap(usize),
}

impl Mir {
    pub(crate) fn linear(&self) -> bool {
        self.blocks.iter().enumerate().all(|(i, b)| match b.term {
            Some(Term::Call(_, _, _, n) | Term::Goto(n)) => n == i + 1,
            Some(Term::Return) => i + 1 == self.blocks.len(),
            _ => false,
        })
    }
    pub(crate) fn projections(&self, types: &crate::syntax::Types) -> Vec<Option<Projection>> {
        let mut slots = vec![None; self.locals.len()];
        for bb in &self.blocks {
            for Assign(dst, r) in &bb.assigns {
                if let Rvalue::Builtin(Builtin::Heap(crate::syntax::Heap::Commit, _), args, _) = r {
                    slots[args[1].local().unwrap().0] =
                        Some(Projection::Heap(args[0].local().unwrap().0));
                }
                if let Rvalue::Aggregate(id, values) = r {
                    for &(index, op) in values {
                        if !types.movable(op.ty(self)) {
                            slots[op.local().unwrap().0] =
                                Some(Projection::Field(dst.0, *id, index));
                        }
                    }
                }
            }
        }
        slots
    }
}
