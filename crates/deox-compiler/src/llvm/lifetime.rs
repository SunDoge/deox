//! Preserve handles during ordinary copies, calls and aggregate stores. Decode
//! only where LLVM needs an actual address or when crossing the C ABI.
use super::*;
use crate::syntax::{Heap, Span};

impl Writer<'_> {
    // Only slots whose address can flow into a handle need a runtime end.
    // Frames can also contain references to their own suspended locals.
    pub(super) fn find_borrowed_slots(&mut self, m: &Mir) {
        self.addressed.clear();
        self.addressed
            .extend(m.locals.iter().map(|t| self.types.frame(*t)));
        for Assign(_, r) in m.blocks.iter().flat_map(|b| &b.assigns) {
            let base = match r {
                Rvalue::Address(op, ..) => *op,
                Rvalue::Builtin(Builtin::IndexRef(_) | Builtin::Slice(_), args, _) => args[0],
                _ => continue,
            };
            if let Some(l) = base.local() {
                self.addressed[l.0] = true
            }
        }
    }

    pub(super) fn site(&mut self, span: Option<Span>) -> String {
        let Some(span) = span else {
            return "@dx.unknown".into();
        };
        let (path, src, at) = self.sources.unwrap().location(span.start);
        let before = &src[..at];
        let line = before.bytes().filter(|b| *b == b'\n').count() + 1;
        let col = before.rsplit('\n').next().unwrap().chars().count() + 1;
        let info = format!("{path}:{line}:{col}");
        let name = format!("@dx.site.{}", self.sites.len());
        let bytes = info
            .bytes()
            .map(|b| format!("\\{b:02x}"))
            .collect::<String>();
        writeln!(
            self.sites,
            "{name} = private constant [{} x i8] c\"{bytes}\\00\"",
            info.len() + 1
        )
        .unwrap();
        name
    }

    pub(super) fn access(&mut self, m: &Mir, op: Operand) -> (String, String) {
        let (ty, v) = self.operand(m, op);
        if !self.types.lifetime {
            return (ty, v);
        }
        let span = match op {
            Operand::Move(_, s) | Operand::Inspect(_, s) => Some(s),
            _ => self.current,
        };
        match op.ty(m) {
            Ty::Ref(id, _) | Ty::Slice(id, _) => {
                let site = self.site(span);
                let slice = matches!(op.ty(m), Ty::Slice(..));
                let ptr = if slice {
                    self.instruction(format!("extractvalue {ty} {v}, 0"))
                } else {
                    v.clone()
                };
                let elem = self.types.elem(id).ir(self.types);
                let align = format!(
                    "ptrtoint (ptr getelementptr ({{i8, {elem}}}, ptr null, i32 0, i32 1) to i64)"
                );
                let n = if slice {
                    self.instruction(format!("extractvalue {ty} {v}, 1"))
                } else {
                    "1".into()
                };
                let raw = self.instruction(format!(
                    "call ptr @dx_access(ptr {ptr}, ptr {site}, i64 {align}, i64 {n})"
                ));
                if slice {
                    (
                        ty.clone(),
                        self.instruction(format!("insertvalue {ty} {v}, ptr {raw}, 0")),
                    )
                } else {
                    (ty, raw)
                }
            }
            _ => (ty, v),
        }
    }

    pub(super) fn track(&mut self, m: &Mir, r: &Rvalue, t: Ty, v: String) -> String {
        let (span, root) = match r {
            Rvalue::Address(a, path, ..) => {
                let span = match a {
                    Operand::Inspect(_, s) | Operand::Move(_, s) => Some(*s),
                    _ => None,
                };
                (span, path.is_empty() || !matches!(a.ty(m), Ty::Ref(..)))
            }
            Rvalue::Builtin(
                Builtin::IndexRef(_)
                | Builtin::Slice(_)
                | Builtin::Heap(Heap::View(_) | Heap::Ref(_), _),
                args,
                s,
            ) => (Some(*s), matches!(args[0].ty(m), Ty::Array(..))),
            _ => return v,
        };
        let (Ty::Ref(id, writable) | Ty::Slice(id, writable)) = t else {
            return v;
        };
        let kind = if !root || self.types.frame(self.types.elem(id)) {
            0
        } else if writable {
            2
        } else {
            1
        };
        let site = self.site(span);
        let stride = self.stride(self.types.elem(id));
        let ty = t.ir(self.types);
        let slice = matches!(t, Ty::Slice(..));
        let (ptr, bytes) = if slice {
            let ptr = self.instruction(format!("extractvalue {ty} {v}, 0"));
            let len = self.instruction(format!("extractvalue {ty} {v}, 1"));
            (ptr, self.instruction(format!("mul i64 {len}, {stride}")))
        } else {
            (v.clone(), stride)
        };
        let token = self.instruction(format!(
            "call ptr @dx_borrow(ptr {ptr}, i64 {bytes}, ptr {site}, i32 {kind})"
        ));
        if slice {
            self.instruction(format!("insertvalue {ty} {v}, ptr {token}, 0"))
        } else {
            token
        }
    }

    pub(super) fn expire(&mut self, m: &Mir, i: usize, reason: u8) {
        if !self.addressed[i]
            || m.locals[i] == Ty::Never
            || self.projections.get(i).is_some_and(Option::is_some)
        {
            return;
        }
        let p = self.slot(i);
        let n = self.stride(m.locals[i]);
        self.line(format!(
            "call void @dx_expire(ptr {p}, i64 {n}, i32 {reason})"
        ));
    }
}
