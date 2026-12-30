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
    pub(super) fn math(&mut self, op: crate::math::Math, base: Ty, x: String, dst: Ty) -> String {
        use crate::math::Math::*;
        let t = base.ir(self.types);
        let suffix = if base == Ty::F32 { "f32" } else { "f64" };
        match op {
            Abs if base.signed() => {
                let neg = self.instruction(format!("icmp slt {t} {x}, 0"));
                let n = self.instruction(format!("sub {t} 0, {x}"));
                self.instruction(format!("select i1 {neg}, {t} {n}, {t} {x}"))
            }
            Abs if !base.float() => x,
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
