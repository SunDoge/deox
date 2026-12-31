//! The scalar intrinsics in std::math are overloaded by operand type. The
//! checker and MIR verifier share the signature rules. CTFE and MIR folding
//! share evaluation, including domain failures that must trap at runtime.
use crate::syntax::{Ty, Types, Value};

#[derive(serde::Serialize, serde::Deserialize, Debug, Copy, Clone, PartialEq, Eq)]
pub enum Math {
    Abs,
    Round,
    Floor,
    Ceil,
    Trunc,
    Sqrt,
    ToBits,
    FromBits,
}

impl Math {
    pub(crate) const NAMES: &[(&str, Self)] = &[
        ("abs", Self::Abs),
        ("round", Self::Round),
        ("floor", Self::Floor),
        ("ceil", Self::Ceil),
        ("trunc", Self::Trunc),
        ("sqrt", Self::Sqrt),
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
    pub(crate) fn result(self, args: &[Ty], types: &Types) -> Result<Ty, &'static str> {
        use Math::*;
        let &[t] = args else {
            return Err("expected one argument");
        };
        match self {
            Abs if types.number(t) => Ok(t),
            FromBits => match t {
                Ty::U32 => Ok(Ty::F32),
                Ty::U64 => Ok(Ty::F64),
                _ => Err("expected u32 or u64"),
            },
            _ if !types.floating(t) => Err("expected f32 or f64"),
            ToBits => match t {
                Ty::F32 => Ok(Ty::U32),
                Ty::F64 => Ok(Ty::U64),
                _ => Err("expected a concrete float"),
            },
            _ => Ok(t),
        }
    }

    pub(crate) fn eval(self, x: Value, layout: crate::target::TargetLayout) -> Option<Value> {
        use Math::*;
        use Value::*;
        match self {
            Abs => {
                return Some(match x {
                    I8(v) => I8(v.wrapping_abs()),
                    I16(v) => I16(v.wrapping_abs()),
                    Isize(v) if layout.pointer_bytes == 4 => {
                        Isize((v as i32).wrapping_abs() as i64)
                    }
                    Isize(v) => Isize(v.wrapping_abs()),
                    Int(v) => Int(v.wrapping_abs()),
                    I64(v) => I64(v.wrapping_abs()),
                    F32(v) => F32(v & !(1 << 31)),
                    F64(v) => F64(v & !(1 << 63)),
                    _ => x,
                });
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
