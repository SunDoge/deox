use super::*;
use crate::ffi::Pointer;

impl Writer<'_> {
    pub(super) fn field_address(&mut self, base: Ty, ptr: String, path: &[usize]) -> String {
        if self.types.optional_pointer(base).is_some() {
            // A borrowed Some payload occupies the entire Option slot.
            debug_assert_eq!(path, &[2]);
            return ptr;
        }
        let ty = base.ir(self.types);
        let indices = path
            .iter()
            .map(|i| format!(", i32 {i}"))
            .collect::<String>();
        self.instruction(format!("getelementptr {ty}, ptr {ptr}, i32 0{indices}"))
    }

    pub(super) fn nonnull(&mut self, ptr: &str) {
        let valid = self.instruction(format!("icmp ne ptr {ptr}, null"));
        self.guard(valid);
    }

    pub(super) fn foreign_in(&mut self, t: Ty, value: &str) {
        match t {
            Ty::Ptr(..) | Ty::CFunction(_) => self.nonnull(value),
            Ty::Ref(i, _) => self.check_address(value, self.types.elem(i)),
            Ty::Slice(i, _) => {
                let ty = t.ir(self.types);
                let ptr = self.instruction(format!("extractvalue {ty} {value}, 0"));
                let n = self.instruction(format!("extractvalue {ty} {value}, 1"));
                self.check_parts(&ptr, self.types.elem(i), &n);
            }
            // Nullable pointers accept either address. Matching the Option
            // selects the valid variant before a payload can be read.
            _ => {}
        }
    }

    fn check_parts(&mut self, ptr: &str, elem: Ty, n: &str) {
        self.check_address(ptr, elem);
        let word = self.types.layout().word;
        let max = self.types.layout().usize_max / 2;
        let stride = self.stride(elem);
        let limit = self.instruction(format!("udiv {word} {max}, {stride}"));
        let valid = self.instruction(format!("icmp ule {word} {n}, {limit}"));
        self.guard(valid);
    }

    // Converting a raw pointer to a Deox view requires a non-null, aligned
    // address. Allocation bounds and the pointee's lifetime remain external.
    pub(super) fn check_address(&mut self, ptr: &str, elem: Ty) {
        let word = self.types.layout().word;
        let ty = elem.ir(self.types);
        if self.types.lifetime {
            let site = self.site(self.current);
            let align = format!(
                "ptrtoint (ptr getelementptr ({{i8, {ty}}}, ptr null, i32 0, i32 1) to i64)"
            );
            self.line(format!(
                "call ptr @dx_access(ptr {ptr}, ptr {site}, i64 {align}, i64 1)"
            ));
            return;
        }
        let nonnull = self.instruction(format!("icmp ne ptr {ptr}, null"));
        let ok = if matches!(elem, Ty::U8 | Ty::I8 | Ty::Bool) {
            nonnull
        } else {
            let align = format!(
                "ptrtoint (ptr getelementptr ({{i8, {ty}}}, ptr null, i32 0, i32 1) to {word})"
            );
            let mask = self.instruction(format!("sub {word} {align}, 1"));
            let addr = self.instruction(format!("ptrtoint ptr {ptr} to {word}"));
            let low = self.instruction(format!("and {word} {addr}, {mask}"));
            let aligned = self.instruction(format!("icmp eq {word} {low}, 0"));
            self.instruction(format!("and i1 {nonnull}, {aligned}"))
        };
        self.guard(ok);
    }

    pub(super) fn pointer(&mut self, m: &Mir, op: Pointer, args: &[Operand], dst: Ty) -> String {
        let word = self.types.layout().word;
        let (ty, ptr) = self.access(m, args[0]);
        match op {
            Pointer::Address => self.instruction(format!("ptrtoint ptr {ptr} to {word}")),
            Pointer::AsPtr(_) if matches!(args[0].ty(m), Ty::Slice(..)) => {
                self.instruction(format!("extractvalue {ty} {ptr}, 0"))
            }
            Pointer::AsPtr(_) | Pointer::Cast(_) | Pointer::ContextPtr => ptr,
            Pointer::IntoContext => self.instruction(format!("extractvalue {ty} {ptr}, 0")),
            Pointer::TakeContext(t) => {
                self.check_address(&ptr, self.types.stored(t));
                let storage = dst.ir(self.types);
                self.instruction(format!(
                    "insertvalue {storage} zeroinitializer, ptr {ptr}, 0"
                ))
            }
            Pointer::ContextMut(t) => {
                self.check_address(&ptr, t);
                ptr
            }
            Pointer::Offset | Pointer::Parts(_) => {
                let Ty::Ptr(i, _) = args[0].ty(m) else {
                    unreachable!()
                };
                let elem = self.types.elem(i);
                let n = self.operand(m, args[1]).1;
                if op == Pointer::Offset {
                    // No inbounds promise for an address supplied by foreign code.
                    let result = self.instruction(format!(
                        "getelementptr {}, ptr {ptr}, {word} {n}",
                        elem.ir(self.types)
                    ));
                    self.nonnull(&result);
                    return result;
                }
                self.check_parts(&ptr, elem, &n);
                let pair = dst.ir(self.types);
                let head =
                    self.instruction(format!("insertvalue {pair} zeroinitializer, ptr {ptr}, 0"));
                self.instruction(format!("insertvalue {pair} {head}, {word} {n}, 1"))
            }
        }
    }
}
