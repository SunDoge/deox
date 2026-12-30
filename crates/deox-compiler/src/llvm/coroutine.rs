use super::*;

// State 0 starts the body, b+1 resumes a suspension in block b,
// -1 owns a completed result, -2 is executing (reentrant polls trap),
// -3 has transferred a non-Copy result to the caller.
fn suspensions<'a>(module: &'a [Mir], m: &'a Mir) -> impl Iterator<Item = (usize, &'a Basic)> {
    m.blocks.iter().enumerate().filter(|(_, bb)| {
        matches!(&bb.term, Some(Term::Call(d,..))
            if crate::coroutine::suspends(&module[d.0].sig.name))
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
        let owned = !self.types.copy(m.sig.ret);
        if owned {
            self.line("store i32 -3, ptr %frame".into());
        }
        self.line(format!("ret {ty} {value}"));
        self.out.push_str("}\n");

        writeln!(
            self.out,
            "define internal void @destroy.{id}(ptr %frame) {{\nentry:"
        )
        .unwrap();
        self.slots(m, Some(id));
        self.line("%state = load i32, ptr %frame".into());
        self.line("switch i32 %state, label %invalid [ i32 0, label %fresh".into());
        if owned {
            self.line("i32 -1, label %complete i32 -3, label %done".into());
        } else {
            self.line("i32 -1, label %done".into());
        }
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
        if owned {
            self.out.push_str("complete:\n");
            self.destroy(m, 0, None);
            self.line("br label %done".into());
        }
        for (b, bb) in suspensions(module, m) {
            writeln!(self.out, "cancel{b}:").unwrap();
            for &(l, flag) in &bb.cancel {
                self.destroy(m, l.0, flag);
            }
            self.line("br label %done".into());
        }
        self.out.push_str("done:\n  ret void\n}\n");

        // Manual polling needs a boolean. The executor adapter also needs
        // to distinguish a cooperative yield from registered I/O interest.
        if self.types.exports.contains(name) {
            self.export_coroutine(m, id, name);
        }
        writeln!(
            self.out,
            "define internal i1 @poll.{id}(ptr %frame) {{\nentry:\n  %step = call i8 @step.{id}(ptr %frame)\n  %ready = icmp eq i8 %step, 1\n  ret i1 %ready\n}}"
        ).unwrap();
        writeln!(
            self.out,
            "define internal i8 @step.{id}(ptr %frame) {{\nentry:"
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
        self.out.push_str("  ]\ninvalid:\n  call void @llvm.trap()\n  unreachable\nready:\n  store i32 -1, ptr %frame\n  ret i8 1\n");
    }
    pub(super) fn suspend(
        &mut self,
        m: &Mir,
        b: usize,
        args: &[Operand],
        dst: usize,
        next: usize,
        park: bool,
    ) {
        if args.is_empty() {
            let ptr = self.slot(dst);
            self.line(format!("store i8 0, ptr {ptr}"));
            self.line(format!("store i32 {}, ptr %frame", b + 1));
            self.line(format!("ret i8 {}", if park { 2 } else { 0 }));
            writeln!(self.out, "resume{b}:").unwrap();
        } else {
            self.line(format!("br label %resume{b}"));
            writeln!(self.out, "resume{b}:").unwrap();
            let Ty::Ref(i, _) = args[0].ty(m) else {
                unreachable!()
            };
            let id = self.types.elem(i).head().unwrap();
            let child = self.access(m, args[0]).1;
            let step = self.instruction(format!("call i8 @step.{id}(ptr {child})"));
            let ready = self.instruction(format!("icmp eq i8 {step}, 1"));
            self.line(format!(
                "br i1 {ready}, label %finish{b}, label %pending{b}"
            ));
            writeln!(self.out, "pending{b}:").unwrap();
            self.line(format!("store i32 {}, ptr %frame", b + 1));
            self.line(format!("ret i8 {step}"));
            writeln!(self.out, "finish{b}:").unwrap();
            let ty = m.locals[dst].ir(self.types);
            let value = self.instruction(format!("call {ty} @result.{id}(ptr {child})"));
            let ptr = self.slot(dst);
            self.line(format!("store {ty} {value}, ptr {ptr}"));
        }
        self.line(format!("br label %bb{next}"));
    }

    // Query the compiled layout instead of baking it into a host binding.
    // Private locals can change without invalidating the caller's ABI.
    fn export_coroutine(&mut self, m: &Mir, id: usize, name: &str) {
        let word = self.types.layout().word;
        let mut params = String::new();
        let mut args = String::new();
        for (i, ty) in m.sig.params.iter().enumerate() {
            write!(params, ", {} %a{i}", ty.c_param(self.types)).unwrap();
            write!(args, ", {} %a{i}", ty.ir(self.types)).unwrap();
        }
        let status = Ty::U8.c_return(self.types);
        writeln!(
            self.out,
            "define {word} @{name}__deox_layout(ptr %alignment) {{
entry:
  %p = getelementptr %S{id}, ptr null, i32 1
  %size = ptrtoint ptr %p to {word}
  %q = getelementptr {{ i8, %S{id} }}, ptr null, i32 0, i32 1
  %align = ptrtoint ptr %q to {word}
  store {word} %align, ptr %alignment
  ret {word} %size
}}
define void @{name}__deox_init(ptr %frame{params}) {{
entry:
  call void @{name}(ptr %frame{args})
  ret void
}}
define void @{name}__deox_drop(ptr %frame) {{
entry:
  call void @destroy.{id}(ptr %frame)
  ret void
}}
define {status} @{name}__deox_poll(ptr %frame, ptr %out) {{
entry:
  %step = call i8 @step.{id}(ptr %frame)"
        )
        .unwrap();
        if m.sig.ret != Ty::Unit {
            let ret = m.sig.ret.ir(self.types);
            writeln!(
                self.out,
                "  %ready = icmp eq i8 %step, 1
  br i1 %ready, label %read, label %done
read:
  %value = call {ret} @result.{id}(ptr %frame)
  store {ret} %value, ptr %out
  br label %done
done:"
            )
            .unwrap();
        }
        self.out.push_str("  ret i8 %step\n}\n");
    }
}
