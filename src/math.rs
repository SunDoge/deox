//! The scalar intrinsics in std.math are overloaded by operand type. The
//! checker and MIR verifier share the signature rules. CTFE and MIR folding
//! share evaluation, including domain failures that must trap at runtime.
use crate::{
    syntax::{Op, Ty, Value},
    target::TargetLayout,
};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Math {
    Min,
    Max,
    Clamp,
    Abs,
    Round,
    Floor,
    Ceil,
    Trunc,
    Sqrt,
    Lerp,
    IsNan,
    IsFinite,
    ToBits,
    FromBits,
}

impl Math {
    pub(crate) const NAMES: &[(&str, Self)] = &[
        ("min", Self::Min),
        ("max", Self::Max),
        ("clamp", Self::Clamp),
        ("abs", Self::Abs),
        ("round", Self::Round),
        ("floor", Self::Floor),
        ("ceil", Self::Ceil),
        ("trunc", Self::Trunc),
        ("sqrt", Self::Sqrt),
        ("lerp", Self::Lerp),
        ("is_nan", Self::IsNan),
        ("is_finite", Self::IsFinite),
        ("to_bits", Self::ToBits),
        ("from_bits", Self::FromBits),
    ];
    pub(crate) fn named(name: &str) -> Option<Self> {
        let name = name.strip_prefix("std$math$")?;
        Self::NAMES
            .iter()
            .find_map(|(n, op)| (*n == name).then_some(*op))
    }
    pub(crate) fn input_hint(self, hint: Option<Ty>) -> Option<Ty> {
        match self {
            Self::FromBits => match hint {
                Some(Ty::F32) => Some(Ty::U32),
                Some(Ty::F64) => Some(Ty::U64),
                _ => None,
            },
            Self::ToBits => match hint {
                Some(Ty::U32) => Some(Ty::F32),
                Some(Ty::U64) => Some(Ty::F64),
                _ => None,
            },
            _ => hint.filter(|t| t.numeric()),
        }
    }
    pub(crate) fn result(self, args: &[Ty]) -> Result<Ty, &'static str> {
        use Math::*;
        let count = match self {
            Min | Max => 2,
            Clamp | Lerp => 3,
            _ => 1,
        };
        if args.len() != count {
            return Err("wrong number of arguments");
        }
        let t = args[0];
        if !t.numeric() || args.iter().any(|a| *a != t) {
            return Err("expected numbers of the same type");
        }
        match self {
            Min | Max | Clamp | Abs => Ok(t),
            FromBits => match t {
                Ty::U32 => Ok(Ty::F32),
                Ty::U64 => Ok(Ty::F64),
                _ => Err("expected u32 or u64"),
            },
            _ if !t.float() => Err("expected f32 or f64"),
            ToBits => Ok(if t == Ty::F32 { Ty::U32 } else { Ty::U64 }),
            IsNan | IsFinite => Ok(Ty::Bool),
            _ => Ok(t),
        }
    }

    pub(crate) fn eval(self, args: &[Value], layout: TargetLayout) -> Option<Value> {
        use Math::*;
        use Value::*;
        let x = args[0];
        let cmp = |a: Value, op, b| a.binary_for(op, b, layout) == Some(Bool(true));
        match self {
            Min | Max => {
                let y = args[1];
                let swap =
                    !cmp(x, Op::Eq, x) || cmp(x, if self == Min { Op::Gt } else { Op::Lt }, y);
                return Some(if swap { y } else { x });
            }
            Clamp => {
                let (lo, hi) = (args[1], args[2]);
                if !cmp(lo, Op::Le, hi) {
                    return None;
                }
                return Some(if cmp(x, Op::Lt, lo) {
                    lo
                } else if cmp(x, Op::Gt, hi) {
                    hi
                } else {
                    x
                });
            }
            Abs => {
                return Some(match x {
                    Int(v) => Int(v.wrapping_abs()),
                    I64(v) => I64(v.wrapping_abs()),
                    F32(v) => F32(v & !(1 << 31)),
                    F64(v) => F64(v & !(1 << 63)),
                    _ => x,
                });
            }
            Lerp => {
                let (y, t) = (args[1], args[2]);
                let one = Int(1).cast(t.ty(), layout)?;
                if cmp(t, Op::Eq, one) {
                    return Some(y);
                }
                let delta = y.binary_for(Op::Sub, x, layout)?;
                return x.binary_for(Op::Add, delta.binary_for(Op::Mul, t, layout)?, layout);
            }
            ToBits => {
                return match x {
                    F32(v) => Some(U32(v)),
                    F64(v) => Some(Wide(v)),
                    _ => None,
                };
            }
            FromBits => {
                return match x {
                    U32(v) => Some(F32(v)),
                    Wide(v) => Some(F64(v)),
                    _ => None,
                };
            }
            _ => {}
        }
        macro_rules! unary {
            ($v:expr,$ty:ty,$kind:ident) => {{
                let a = <$ty>::from_bits($v);
                let result = match self {
                    IsNan => return Some(Bool(a.is_nan())),
                    IsFinite => return Some(Bool(a.is_finite())),
                    Round => a.round(),
                    Floor => a.floor(),
                    Ceil => a.ceil(),
                    Trunc => a.trunc(),
                    Sqrt => a.sqrt(),
                    _ => return None,
                };
                Some($kind(result.to_bits()))
            }};
        }
        match x {
            F32(v) => unary!(v, f32, F32),
            F64(v) => unary!(v, f64, F64),
            _ => None,
        }
    }
}
