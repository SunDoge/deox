use super::*;

// State 0 starts the body, b+1 resumes a suspension in block b,
// -1 is complete, -2 is executing (reentrant polls trap).
fn suspensions<'a>(module: &'a [Mir], m: &'a Mir) -> impl Iterator<Item = (usize, &'a Basic)> {
    m.blocks.iter().enumerate().filter(|(_, bb)| {
        matches!(&bb.term,
        Some(Term::Call(d,..)) if {
            let name=&module[d.0].sig.name;
            name=="yield_now" || name.starts_with("await.")
        })
    })
}
impl Writer<'_> {
    pub(super) fn coroutine(&mut self, module: &[Mir], m: &Mir, id: usize, params: &str) {
        let name = m.sig.name.strip_prefix("resume.").unwrap();
        let sep = if params.is_empty() { "" } else { ", " };
        writeln!(
            self.out,
            "define internal void @{name}(ptr %frame{sep}{params}) {{\nentry:"
        )
        .unwrap();
        self.line("store i32 0, ptr %frame".into());
        for (i, t) in m.sig.params.iter().enumerate() {
            let p = self.instruction(format!(
                "getelementptr %S{id}, ptr %frame, i32 0, i32 {}",
                i + 2
            ));
            self.line(format!("store {} %a{i}, ptr {p}", t.ir(self.types)));
        }
        self.out.push_str("  ret void\n}\n");
        let ty = m.sig.ret.ir(self.types);
        writeln!(
            self.out,
            "define internal {ty} @result.{id}(ptr %frame) {{\nentry:"
        )
        .unwrap();
        let state = self.instruction("load i32, ptr %frame".into());
        let ready = self.instruction(format!("icmp eq i32 {state}, -1"));
        self.guard(ready);
        let p = self.instruction(format!("getelementptr %S{id}, ptr %frame, i32 0, i32 1"));
        let value = self.instruction(format!("load {ty}, ptr {p}"));
        self.line(format!("ret {ty} {value}"));
        self.out.push_str("}\n");

        writeln!(
            self.out,
            "define internal void @destroy.{id}(ptr %frame) {{\nentry:"
        )
        .unwrap();
        self.slots(m, Some(id));
        self.line("%state = load i32, ptr %frame".into());
        self.line(
            "switch i32 %state, label %invalid [ i32 0, label %fresh i32 -1, label %done".into(),
        );
        for (b, _) in suspensions(module, m) {
            self.line(format!("i32 {}, label %cancel{b}", b + 1));
        }
        self.out
            .push_str("  ]\ninvalid:\n  call void @llvm.trap()\n  unreachable\nfresh:\n");
        for i in (1..=m.sig.params.len()).rev() {
            if matches!(m.locals[i], Ty::Struct(_)) && !self.types.copy(m.locals[i]) {
                self.destroy(m, i, None);
            }
        }
        self.line("br label %done".into());
        for (b, bb) in suspensions(module, m) {
            writeln!(self.out, "cancel{b}:").unwrap();
            for &(l, flag) in &bb.cancel {
                self.destroy(m, l.0, flag);
            }
            self.line("br label %done".into());
        }
        self.out.push_str("done:\n  ret void\n}\n");

        writeln!(
            self.out,
            "define internal i1 @poll.{id}(ptr %frame) {{\nentry:"
        )
        .unwrap();
        self.slots(m, Some(id));
        self.line("%state = load i32, ptr %frame".into());
        self.line("store i32 -2, ptr %frame".into());
        self.line(
            "switch i32 %state, label %invalid [ i32 0, label %bb0 i32 -1, label %ready".into(),
        );
        for (b, _) in suspensions(module, m) {
            self.line(format!("i32 {}, label %resume{b}", b + 1));
        }
        self.out.push_str("  ]\ninvalid:\n  call void @llvm.trap()\n  unreachable\nready:\n  store i32 -1, ptr %frame\n  ret i1 true\n");
    }
    pub(super) fn suspend(&mut self, m: &Mir, b: usize, args: &[Operand], dst: usize, next: usize) {
        if args.is_empty() {
            let ptr = self.slot(dst);
            self.line(format!("store i8 0, ptr {ptr}"));
            self.line(format!("store i32 {}, ptr %frame", b + 1));
            self.line("ret i1 false".into());
            writeln!(self.out, "resume{b}:").unwrap();
        } else {
            self.line(format!("br label %resume{b}"));
            writeln!(self.out, "resume{b}:").unwrap();
            let Ty::Ref(i, _) = args[0].ty(m) else {
                unreachable!()
            };
            let id = self.types.elem(i).head().unwrap();
            let child = self.access(m, args[0]).1;
            let ready = self.instruction(format!("call i1 @poll.{id}(ptr {child})"));
            self.line(format!(
                "br i1 {ready}, label %finish{b}, label %pending{b}"
            ));
            writeln!(self.out, "pending{b}:").unwrap();
            self.line(format!("store i32 {}, ptr %frame", b + 1));
            self.line("ret i1 false".into());
            writeln!(self.out, "finish{b}:").unwrap();
            let ty = m.locals[dst].ir(self.types);
            let value = self.instruction(format!("call {ty} @result.{id}(ptr {child})"));
            let ptr = self.slot(dst);
            self.line(format!("store {ty} {value}, ptr {ptr}"));
        }
        self.line(format!("br label %bb{next}"));
    }
}
