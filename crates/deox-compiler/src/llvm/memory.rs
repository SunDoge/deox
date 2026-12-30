use super::*;
use crate::syntax::{Heap, Storage};

impl Writer<'_> {
    pub(super) fn memory_globals(&mut self, live: Option<&crate::optimize::Live>) {
        if !self.types.storage.is_empty() && live.is_none_or(|l| l.memory) {
            let word = self.types.layout().word;
            self.declarations.extend([
                format!("declare ptr @calloc({word}, {word})"),
                format!("declare ptr @realloc(ptr, {word})"),
                "declare void @free(ptr)".into(),
            ]);
            let runtime = include_str!("../../../../lib/memory.ll");
            // All integer widths in this template represent counts, byte
            // offsets or pointers. User u64 values are emitted separately.
            if self.types.layout().pointer_bytes == 4 {
                self.out.push_str(
                    &runtime
                        .replace("i64", "i32")
                        .replace("9223372036854775807", "2147483647"),
                );
            } else if self.types.lifetime {
                // Publish runs only after successful growth, even if realloc
                // returns the original address. Failed and no-op reserves keep views.
                let (before, after) = runtime
                    .split_once("publish:\n")
                    .expect("dx.reserve publish block");
                self.out.push_str(before);
                self.out.push_str("publish:\n  %prior = mul i64 %cap, %stride\n  call void @dx_expire(ptr %old, i64 %prior, i32 3)\n");
                self.out.push_str(after);
            } else {
                self.out.push_str(runtime);
            }
        }
        for (id, bytes) in self.types.literals.iter().enumerate() {
            if live.is_some_and(|l| !l.literals[id]) {
                continue;
            }
            let data = bytes
                .iter()
                .map(|v| format!("\\{v:02X}"))
                .collect::<String>();
            writeln!(
                self.out,
                "@text.{id} = private unnamed_addr constant [{} x i8] c\"{data}\"",
                bytes.len()
            )
            .unwrap();
        }
    }
    pub(super) fn stride(&mut self, t: Ty) -> String {
        let word = self.types.layout().word;
        let ty = t.ir(self.types);
        let size = format!("ptrtoint (ptr getelementptr ({ty}, ptr null, {word} 1) to {word})");
        let zero = self.instruction(format!("icmp eq {word} {size}, 0"));
        self.instruction(format!("select i1 {zero}, {word} 1, {word} {size}"))
    }
    pub(super) fn heap(&mut self, m: &Mir, op: Heap, t: Ty, args: &[Operand], dst: Ty) -> String {
        let word = self.types.layout().word;
        use Heap::*;
        let ty = dst.ir(self.types);
        let (base, x) = self.access(m, args[0]);
        match op {
            NewVec | NewString => {
                return self
                    .instruction(format!("insertvalue {ty} zeroinitializer, {word} {x}, 3"));
            }
            Alloc | AllocBox => {
                let n = if op == Alloc {
                    self.operand(m, args[1]).1
                } else {
                    self.stride(self.types.stored(t))
                };
                let ptr = self.instruction(format!("call ptr @dx.alloc({word} {x}, {word} {n})"));
                let raw =
                    self.instruction(format!("insertvalue {ty} zeroinitializer, ptr {ptr}, 0"));
                let fail = self.instruction(format!("icmp eq ptr {ptr}, null"));
                let len = self.instruction(format!("select i1 {fail}, {word} 0, {word} {n}"));
                return self.instruction(format!("insertvalue {ty} {raw}, {word} {len}, 1"));
            }
            Commit => {
                let ptr = self.instruction(format!("extractvalue {base} {x}, 0"));
                return self.instruction(format!("insertvalue {ty} zeroinitializer, ptr {ptr}, 0"));
            }
            Ref(_) => return self.instruction(format!("load ptr, ptr {x}")),
            Valid => {
                let ptr = self.instruction(format!("load ptr, ptr {x}"));
                return self.instruction(format!("icmp ne ptr {ptr}, null"));
            }
            Append => {
                let (slice, v) = self.access(m, args[1]);
                let src = self.instruction(format!("extractvalue {slice} {v}, 0"));
                let n = self.instruction(format!("extractvalue {slice} {v}, 1"));
                let Ty::Ref(i, _) = args[0].ty(m) else {
                    unreachable!()
                };
                let storage = self.types.elem(i);
                if self.types.storage_of(storage) == Some(Storage::Vec) {
                    // Use the actual ABI size for copying. Zero-sized elements
                    // need capacity accounting but no readable source bytes.
                    let elem = self.types.stored(storage).ir(self.types);
                    let size = format!(
                        "ptrtoint (ptr getelementptr ({elem}, ptr null, {word} 1) to {word})"
                    );
                    return self.instruction(format!(
                        "call i1 @dx.extend(ptr {x}, ptr {src}, {word} {n}, {word} {size})"
                    ));
                }
                return self.instruction(format!(
                    "call i1 @dx.append(ptr {x}, ptr {src}, {word} {n})"
                ));
            }
            _ => (),
        }
        let Ty::Ref(i, _) = args[0].ty(m) else {
            unreachable!()
        };
        let storage = self.types.elem(i);
        let record = storage.ir(self.types);
        let element = self.types.stored(storage);
        let elem = element.ir(self.types);
        if op == Reserve {
            let extra = self.operand(m, args[1]).1;
            let stride = self.stride(element);
            return self.instruction(format!(
                "call i1 @dx.reserve(ptr {x}, {word} {extra}, {word} {stride})"
            ));
        }
        let lp = self.instruction(format!("getelementptr {record}, ptr {x}, i32 0, i32 1"));
        if op == Clear {
            if self.types.lifetime {
                let data = self.instruction(format!("load ptr, ptr {x}"));
                let len = self.instruction(format!("load {word}, ptr {lp}"));
                self.line(format!(
                    "call void @dx_expire(ptr {data}, {word} {len}, i32 4)"
                ));
            }
            self.line(format!("store {word} 0, ptr {lp}"));
            return "0".into();
        }
        if matches!(op, Capacity | Limit) {
            let index = if op == Capacity { 2 } else { 3 };
            let cp = self.instruction(format!(
                "getelementptr {record}, ptr {x}, i32 0, i32 {index}"
            ));
            return self.instruction(format!("load {word}, ptr {cp}"));
        }
        let n = self.instruction(format!("load {word}, ptr {lp}"));
        let data = self.instruction(format!("load ptr, ptr {x}"));
        match op {
            View(_) => {
                // An unallocated empty buffer still produces a non-null,
                // aligned slice. No load is permitted until its length grows.
                let empty = self.instruction(format!("icmp eq ptr {data}, null"));
                let sentinel = format!("getelementptr ({{i8, {elem}}}, ptr null, i32 0, i32 1)");
                let data =
                    self.instruction(format!("select i1 {empty}, ptr {sentinel}, ptr {data}"));
                let slice = self.instruction(format!("insertvalue {ty} poison, ptr {data}, 0"));
                self.instruction(format!("insertvalue {ty} {slice}, {word} {n}, 1"))
            }
            Push => {
                let cp = self.instruction(format!("getelementptr {record}, ptr {x}, i32 0, i32 2"));
                let cap = self.instruction(format!("load {word}, ptr {cp}"));
                let ok = self.instruction(format!("icmp ult {word} {n}, {cap}"));
                self.guard(ok);
                let slot =
                    self.instruction(format!("getelementptr {elem}, ptr {data}, {word} {n}"));
                let v = self.operand(m, args[1]).1;
                self.line(format!("store {elem} {v}, ptr {slot}"));
                let next = self.instruction(format!("add {word} {n}, 1"));
                self.line(format!("store {word} {next}, ptr {lp}"));
                "0".into()
            }
            // Consuming iteration reverses once and then pops in source
            // order. The remaining prefix is always owned by the Vec.
            Reverse => {
                let label = self.id;
                let half = self.instruction(format!("lshr {word} {n}, 1"));
                if self.types.lifetime {
                    let stride = self.stride(element);
                    let bytes = self.instruction(format!("mul {word} {n}, {stride}"));
                    self.line(format!(
                        "call void @dx_expire(ptr {data}, {word} {bytes}, i32 2)"
                    ));
                }
                writeln!(
                    self.out,
                    "  br label %rev.init{label}
rev.init{label}:
  br label %rev.test{label}
rev.test{label}:
  %idx{label} = phi {word} [0, %rev.init{label}], [%next{label}, %rev.swap{label}]
  %more{label} = icmp ult {word} %idx{label}, {half}
  br i1 %more{label}, label %rev.swap{label}, label %rev.end{label}
rev.swap{label}:
  %next{label} = add {word} %idx{label}, 1
  %back{label} = sub {word} {n}, %next{label}
  %left{label} = getelementptr {elem}, ptr {data}, {word} %idx{label}
  %right{label} = getelementptr {elem}, ptr {data}, {word} %back{label}
  %a.rev{label} = load {elem}, ptr %left{label}
  %b.rev{label} = load {elem}, ptr %right{label}
  store {elem} %b.rev{label}, ptr %left{label}
  store {elem} %a.rev{label}, ptr %right{label}
  br label %rev.test{label}
rev.end{label}:"
                )
                .unwrap();
                "0".into()
            }
            Replace => {
                let index = self.operand(m, args[1]).1;
                let ok = self.instruction(format!("icmp ult {word} {index}, {n}"));
                self.guard(ok);
                let slot =
                    self.instruction(format!("getelementptr {elem}, ptr {data}, {word} {index}"));
                let new = self.operand(m, args[2]).1;
                if self.types.lifetime {
                    let stride = self.stride(element);
                    self.line(format!(
                        "call void @dx_expire(ptr {slot}, {word} {stride}, i32 4)"
                    ));
                }
                let old = self.instruction(format!("load {elem}, ptr {slot}"));
                self.line(format!("store {elem} {new}, ptr {slot}"));
                old
            }
            Pop => {
                let ok = self.instruction(format!("icmp ne {word} {n}, 0"));
                self.guard(ok);
                let index = self.instruction(format!("sub {word} {n}, 1"));
                self.line(format!("store {word} {index}, ptr {lp}"));
                let slot =
                    self.instruction(format!("getelementptr {elem}, ptr {data}, {word} {index}"));
                if self.types.lifetime {
                    let stride = self.stride(element);
                    self.line(format!(
                        "call void @dx_expire(ptr {slot}, {word} {stride}, i32 4)"
                    ));
                }
                self.instruction(format!("load {elem}, ptr {slot}"))
            }
            _ => unreachable!(),
        }
    }
    pub(super) fn storage_drop(&mut self, id: usize, kind: Storage) {
        let word = self.types.layout().word;
        writeln!(
            self.out,
            "define internal void @destroy.{id}(%S{id} %self) {{\nentry:"
        )
        .unwrap();
        self.line(format!("%data = extractvalue %S{id} %self, 0"));
        let elem = self.types.stored(Ty::Struct(id));
        if let Ty::Struct(child) = elem
            && !self.types.copy(elem)
        {
            if kind == Storage::Vec {
                self.line(format!("%len = extractvalue %S{id} %self, 1"));
                self.line("br label %test".into());
                write!(self.out,"test:\n  %remaining = phi {word} [%len, %entry], [%index, %drop]\n  %empty = icmp eq {word} %remaining, 0\n  br i1 %empty, label %done, label %drop\ndrop:\n  %index = sub {word} %remaining, 1\n").unwrap();
                self.line(format!(
                    "%item = getelementptr %S{child}, ptr %data, {word} %index"
                ));
            }
            let p = if kind == Storage::Vec {
                "%item"
            } else {
                "%data"
            };
            if self.types.movable(elem) {
                self.line(format!("%value = load %S{child}, ptr {p}"));
                self.line(format!("call void @destroy.{child}(%S{child} %value)"));
            } else {
                self.line(format!("call void @destroy.{child}(ptr {p})"));
            }
            if kind == Storage::Vec {
                self.out.push_str("  br label %test\ndone:\n");
            }
        }
        if self.types.lifetime {
            let stride = self.stride(elem);
            let bytes = if kind == Storage::Box {
                stride
            } else {
                let field = if kind == Storage::Allocation { 1 } else { 2 };
                let count = self.instruction(format!("extractvalue %S{id} %self, {field}"));
                self.instruction(format!("mul {word} {stride}, {count}"))
            };
            self.line(format!(
                "call void @dx_expire(ptr %data, {word} {bytes}, i32 6)"
            ));
        }
        self.out
            .push_str("  call void @free(ptr %data)\n  ret void\n}\n");
    }
}

impl Writer<'_> {
    // Fill the final array slot directly. The element was evaluated once by MIR.
    pub(super) fn repeat(&mut self, m: &Mir, dst: usize, arg: Operand, n: u32) {
        if n == 0 {
            return;
        }
        let ptr = self.slot(dst);
        if matches!(
            arg,
            Operand::Const(
                Value::Int(0)
                    | Value::I8(0)
                    | Value::I16(0)
                    | Value::U16(0)
                    | Value::Isize(0)
                    | Value::U32(0)
                    | Value::I64(0)
                    | Value::Byte(0)
                    | Value::Usize(0)
                    | Value::Wide(0)
                    | Value::F32(0)
                    | Value::F64(0)
                    | Value::Bool(false)
                    | Value::Unit
            )
        ) {
            let t = m.locals[dst].ir(self.types);
            let word = self.types.layout().word;
            self.declarations.insert(format!(
                "declare void @llvm.memset.p0.{word}(ptr, i8, {word}, i1 immarg)"
            ));
            self.line(format!("call void @llvm.memset.p0.{word}(ptr {ptr}, i8 0, {word} ptrtoint (ptr getelementptr ({t}, ptr null, {word} 1) to {word}), i1 false)"));
            return;
        }
        let (t, x) = self.operand(m, arg);
        let word = self.types.layout().word;
        let id = self.id;
        self.id += 1;
        writeln!(
            self.out,
            "  br label %fill.start{id}
fill.start{id}:
  br label %fill{id}
fill{id}:
  %index{id} = phi {word} [0, %fill.start{id}], [%next{id}, %fill{id}]
  %item{id} = getelementptr {t}, ptr {ptr}, {word} %index{id}
  store {t} {x}, ptr %item{id}
  %next{id} = add {word} %index{id}, 1
  %done.fill{id} = icmp eq {word} %next{id}, {n}
  br i1 %done.fill{id}, label %filled{id}, label %fill{id}
filled{id}:"
        )
        .unwrap();
    }
}
