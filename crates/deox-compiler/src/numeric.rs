//! Target-aware scalar rules shared by type checking, CTFE and MIR folding.
use crate::{
    syntax::{Generic, GenericArg, Op, Result, Span, Ty, Types, Value},
    target::TargetLayout,
};

impl GenericArg {
    pub(crate) fn immediate(
        self,
        hint: Option<Ty>,
        layout: TargetLayout,
        span: Span,
    ) -> Result<Ty> {
        let overflow = || span.error("E0003 invalid scalar constant or overflow");
        let value = match self {
            Self::Known(t) => return Ok(t),
            Self::FieldType(_) | Self::Element(_) => {
                return Err(span.error("E0604 expected specialized call"));
            }
            Self::Integer(n, negative, suffix) => {
                let ty = suffix.or(hint.filter(|t| t.numeric())).unwrap_or(Ty::I32);
                if negative && ty.float() {
                    Value::Wide(n).cast(ty, layout).and_then(Value::negate)
                } else if negative && ty.signed() {
                    let v = i64::try_from(-(n as i128)).map_err(|_| overflow())?;
                    Value::I64(v).cast(ty, layout)
                } else if negative {
                    None
                } else {
                    Value::Wide(n).cast(ty, layout)
                }
                .ok_or_else(overflow)?
            }
            Self::Decimal(_, f) if hint == Some(Ty::F32) => {
                if !f32::from_bits(f).is_finite() {
                    return Err(span.error("E0003 f32 literal out of range"));
                }
                Value::F32(f)
            }
            Self::Decimal(d, _) => Value::F64(d),
            Self::Computed(expr) => {
                return Err(expr
                    .span
                    .error("E0604 comptime block requires a function comptime parameter"));
            }
        };
        Ok(Ty::Const(value))
    }
}

impl Ty {
    pub(crate) fn number_type(name: &str) -> Option<Self> {
        Some(match name {
            "u8" => Self::U8,
            "i8" => Self::I8,
            "i16" => Self::I16,
            "u16" => Self::U16,
            "isize" => Self::Isize,
            "i32" => Self::I32,
            "u32" => Self::U32,
            "i64" => Self::I64,
            "u64" => Self::U64,
            "usize" => Self::Usize,
            "f32" => Self::F32,
            "f64" => Self::F64,
            _ => return None,
        })
    }
    pub(crate) fn integer(self) -> bool {
        matches!(
            self,
            Self::U8
                | Self::I8
                | Self::U16
                | Self::I16
                | Self::I32
                | Self::U32
                | Self::I64
                | Self::U64
                | Self::Usize
                | Self::Isize
        )
    }
    pub(crate) fn float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }
    pub(crate) fn signed(self) -> bool {
        matches!(
            self,
            Self::I8 | Self::I16 | Self::I32 | Self::I64 | Self::Isize
        )
    }
    pub(crate) fn supports(self, op: Op) -> bool {
        self.integer()
            || self.float() && !matches!(op, Op::BitAnd | Op::BitOr | Op::Xor | Op::Shl | Op::Shr)
    }
    pub(crate) fn bits(self, layout: TargetLayout) -> usize {
        match self {
            Self::U8 | Self::I8 => 8,
            Self::U16 | Self::I16 => 16,
            Self::I32 | Self::U32 | Self::F32 => 32,
            Self::I64 | Self::U64 | Self::F64 => 64,
            Self::Usize | Self::Isize => layout.pointer_bytes * 8,
            _ => unreachable!("expected a number"),
        }
    }
    pub(crate) fn limits(self, layout: TargetLayout) -> (i128, i128) {
        debug_assert!(self.integer());
        let bits = self.bits(layout);
        if self.signed() {
            let upper = 1i128 << (bits - 1);
            (-upper, upper - 1)
        } else {
            (0, (1i128 << bits) - 1)
        }
    }
}
impl Value {
    pub(crate) fn float_binary(self, op: Op, rhs: Self) -> Option<Self> {
        macro_rules! binary {
            ($a:expr,$b:expr,$ty:ty,$v:ident) => {{
                let a = <$ty>::from_bits($a);
                let b = <$ty>::from_bits($b);
                let x = match op {
                    Op::Add => a + b,
                    Op::Sub => a - b,
                    Op::Div => a / b,
                    Op::Mul => a * b,
                    Op::Rem => a % b,
                    Op::Eq => return Some(Self::Bool(a == b)),
                    Op::Lt => return Some(Self::Bool(a < b)),
                    Op::Le => return Some(Self::Bool(a <= b)),
                    Op::Gt => return Some(Self::Bool(a > b)),
                    Op::Ge => return Some(Self::Bool(a >= b)),
                    _ => return None,
                };
                Some(Self::$v(x.to_bits()))
            }};
        }
        match (self, rhs) {
            (Self::F32(a), Self::F32(b)) => binary!(a, b, f32, F32),
            (Self::F64(a), Self::F64(b)) => binary!(a, b, f64, F64),
            _ => None,
        }
    }
    pub(crate) fn negate(self) -> Option<Self> {
        match self {
            Self::F32(x) => Some(Self::F32(x ^ (1 << 31))),
            Self::F64(x) => Some(Self::F64(x ^ (1 << 63))),
            _ => None,
        }
    }
    pub(crate) fn cast(self, to: Ty, layout: TargetLayout) -> Option<Self> {
        if self.ty() == to {
            return Some(self);
        }
        macro_rules! convert {
            ($n:expr) => {{
                let x = $n;
                match to {
                    Ty::F32 => return Some(Self::F32((x as f32).to_bits())),
                    Ty::F64 => return Some(Self::F64((x as f64).to_bits())),
                    _ => x as i128,
                }
            }};
        }
        // All integer types fit i128. Reject non-finite input before Rust's
        // saturating float cast can turn NaN into a valid integer zero.
        let n = match self {
            Self::Int(x) => convert!(x),
            Self::I8(x) => convert!(x),
            Self::I16(x) => convert!(x),
            Self::U16(x) => convert!(x),
            Self::I64(x) | Self::Isize(x) => convert!(x),
            Self::Byte(x) => convert!(x),
            Self::U32(x) => convert!(x),
            Self::Wide(x) | Self::Usize(x) => convert!(x),
            Self::F32(bits) => {
                let x = f32::from_bits(bits);
                if to.integer() && !x.is_finite() {
                    return None;
                }
                convert!(x)
            }
            Self::F64(bits) => {
                let x = f64::from_bits(bits);
                if to.integer() && !x.is_finite() {
                    return None;
                }
                convert!(x)
            }
            _ => return None,
        };
        if !to.integer() {
            return None;
        }
        let (min, max) = to.limits(layout);
        if !(min..=max).contains(&n) {
            return None;
        }
        Some(match to {
            Ty::I8 => Self::I8(n as i8),
            Ty::I16 => Self::I16(n as i16),
            Ty::U16 => Self::U16(n as u16),
            Ty::Isize => Self::Isize(n as i64),
            Ty::I32 => Self::Int(n as i32),
            Ty::I64 => Self::I64(n as i64),
            Ty::U32 => Self::U32(n as u32),
            Ty::U8 => Self::Byte(n as u8),
            Ty::U64 => Self::Wide(n as u64),
            Ty::Usize => Self::Usize(n as u64),
            _ => unreachable!(),
        })
    }
}

impl Generic {
    pub(crate) fn implies(&self, bound: &str) -> bool {
        self.bounds.iter().any(|b| {
            b.0 == bound
                || matches!(
                    (b.0.as_str(), bound),
                    ("Float", "Number") | ("Float" | "Number", "Copy" | "Move") | ("Copy", "Move")
                )
        })
    }
}

impl Types {
    fn parameter_has(&self, t: Ty, bound: &str) -> bool {
        matches!(t,Ty::Param(i) if self.env.borrow().get(i).is_some_and(|g|g.implies(bound)))
    }
    pub(crate) fn numeric_param(&self, t: Ty) -> bool {
        self.parameter_has(t, "Number")
    }
    pub(crate) fn number(&self, t: Ty) -> bool {
        t.numeric() || self.numeric_param(t)
    }
    pub(crate) fn floating(&self, t: Ty) -> bool {
        t.float() || self.parameter_has(t, "Float")
    }
    pub(crate) fn supports(&self, t: Ty, op: Op) -> bool {
        t.supports(op) || (self.numeric_param(t) && Ty::F32.supports(op))
    }
}
