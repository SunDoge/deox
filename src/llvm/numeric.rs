use super::*;

impl Writer<'_> {
    pub(super) fn cast(&mut self, from: Ty, to: Ty, x: String) -> String {
        if from == to {
            return x;
        }
        let layout = self.types.layout();
        let t = from.ir(self.types);
        let result = to.ir(self.types);
        let op = match (from.float(), to.float()) {
            (true, true) => {
                if from == Ty::F32 {
                    "fpext"
                } else {
                    "fptrunc"
                }
            }
            (false, true) => {
                if from.signed() {
                    "sitofp"
                } else {
                    "uitofp"
                }
            }
            (true, false) => {
                // LLVM's fptoi is poison outside the range of the truncated
                // result. Use ordered predicates so NaN also fails. At large
                // magnitudes min-1 rounds back to min in the source format.
                let (min, max) = to.limits(layout);
                let lower = if from == Ty::F32 {
                    ((min - 1) as f32) as f64
                } else {
                    (min - 1) as f64
                };
                let pred = if lower == min as f64 { "oge" } else { "ogt" };
                let upper = (max + 1) as f64;
                let lo =
                    self.instruction(format!("fcmp {pred} {t} {x}, 0x{:016X}", lower.to_bits()));
                let hi = self.instruction(format!("fcmp olt {t} {x}, 0x{:016X}", upper.to_bits()));
                let valid = self.instruction(format!("and i1 {lo}, {hi}"));
                self.guard(valid);
                if to.signed() { "fptosi" } else { "fptoui" }
            }
            (false, false) => {
                let (min, max) = from.limits(layout);
                let (dst_min, dst_max) = to.limits(layout);
                if min < dst_min {
                    let valid = self.instruction(format!("icmp sge {t} {x}, {dst_min}"));
                    self.guard(valid);
                }
                if max > dst_max {
                    let pred = if from.signed() { "sle" } else { "ule" };
                    let valid = self.instruction(format!("icmp {pred} {t} {x}, {dst_max}"));
                    self.guard(valid);
                }
                if t == result {
                    return x;
                }
                if from.bits(layout) > to.bits(layout) {
                    "trunc"
                } else if from.signed() {
                    "sext"
                } else {
                    "zext"
                }
            }
        };
        self.instruction(format!("{op} {t} {x} to {result}"))
    }
}

impl Writer<'_> {
    pub(super) fn math(
        &mut self,
        m: &Mir,
        op: crate::math::Math,
        base: Ty,
        x: String,
        tail: &[Operand],
        dst: Ty,
    ) -> String {
        use crate::math::Math::*;
        let t = base.ir(self.types);
        let suffix = if base == Ty::F32 { "f32" } else { "f64" };
        match op {
            Min | Max => {
                let y = self.operand(m, tail[0]).1;
                let cmp = if op == Min { Op::Gt } else { Op::Lt };
                // Prefer the non-NaN operand, and the first on ties (including ±0).
                let swap = if base.float() {
                    let pred = if op == Min { "ogt" } else { "olt" };
                    let better = self.instruction(format!("fcmp {pred} {t} {x}, {y}"));
                    let nan = self.instruction(format!("fcmp uno {t} {x}, {x}"));
                    self.instruction(format!("or i1 {better}, {nan}"))
                } else {
                    self.arithmetic(cmp, base, x.clone(), y.clone())
                };
                self.instruction(format!("select i1 {swap}, {t} {y}, {t} {x}"))
            }
            Clamp => {
                let lo = self.operand(m, tail[0]).1;
                let hi = self.operand(m, tail[1]).1;
                let valid = self.arithmetic(Op::Le, base, lo.clone(), hi.clone());
                self.guard(valid);
                let below = self.arithmetic(Op::Lt, base, x.clone(), lo.clone());
                let above = self.arithmetic(Op::Gt, base, x.clone(), hi.clone());
                let a = self.instruction(format!("select i1 {below}, {t} {lo}, {t} {x}"));
                self.instruction(format!("select i1 {above}, {t} {hi}, {t} {a}"))
            }
            Abs if base.signed() => {
                let neg = self.instruction(format!("icmp slt {t} {x}, 0"));
                let n = self.instruction(format!("sub {t} 0, {x}"));
                self.instruction(format!("select i1 {neg}, {t} {n}, {t} {x}"))
            }
            Abs if !base.float() => x,
            Lerp => {
                let y = self.operand(m, tail[0]).1;
                let s = self.operand(m, tail[1]).1;
                let delta = self.instruction(format!("fsub {t} {y}, {x}"));
                let step = self.instruction(format!("fmul {t} {delta}, {s}"));
                let v = self.instruction(format!("fadd {t} {x}, {step}"));
                let end = self.instruction(format!("fcmp oeq {t} {s}, 1.0"));
                self.instruction(format!("select i1 {end}, {t} {y}, {t} {v}"))
            }
            IsNan => self.instruction(format!("fcmp uno {t} {x}, {x}")),
            IsFinite => {
                let (i, exp) = if base == Ty::F32 {
                    ("i32", 0x7f80_0000u64)
                } else {
                    ("i64", 0x7ff0_0000_0000_0000u64)
                };
                let bits = self.instruction(format!("bitcast {t} {x} to {i}"));
                let top = self.instruction(format!("and {i} {bits}, {exp}"));
                self.instruction(format!("icmp ne {i} {top}, {exp}"))
            }
            ToBits | FromBits => {
                self.instruction(format!("bitcast {t} {x} to {}", dst.ir(self.types)))
            }
            _ => {
                let name = match op {
                    Abs => "fabs",
                    Round => "round",
                    Floor => "floor",
                    Ceil => "ceil",
                    Trunc => "trunc",
                    Sqrt => "sqrt",
                    _ => unreachable!(),
                };
                self.declarations
                    .insert(format!("declare {t} @llvm.{name}.{suffix}({t})"));
                self.instruction(format!("call {t} @llvm.{name}.{suffix}({t} {x})"))
            }
        }
    }
}
