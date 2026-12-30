use super::*;
use crate::syntax::{Heap, Storage};

impl Writer<'_> {
    pub(super) fn memory_globals(&mut self) {
        if !self.types.storage.is_empty() {
            let runtime = include_str!("../../lib/memory.ll");
            if self.types.lifetime {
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
        let ty = t.ir(self.types);
        let size = format!("ptrtoint (ptr getelementptr ({ty}, ptr null, i64 1) to i64)");
        let zero = self.instruction(format!("icmp eq i64 {size}, 0"));
        self.instruction(format!("select i1 {zero}, i64 1, i64 {size}"))
    }
    pub(super) fn heap(&mut self, m: &Mir, op: Heap, t: Ty, args: &[Operand], dst: Ty) -> String {
        use Heap::*;
        let ty = dst.ir(self.types);
        let (base, x) = self.access(m, args[0]);
        match op {
            NewVec | NewString => {
                return self.instruction(format!("insertvalue {ty} zeroinitializer, i64 {x}, 3"));
            }
            Alloc | AllocBox => {
                let n = if op == Alloc {
                    self.operand(m, args[1]).1
                } else {
                    self.stride(self.types.stored(t))
                };
                let ptr = self.instruction(format!("call ptr @dx.alloc(i64 {x}, i64 {n})"));
                let raw =
                    self.instruction(format!("insertvalue {ty} zeroinitializer, ptr {ptr}, 0"));
                let fail = self.instruction(format!("icmp eq ptr {ptr}, null"));
                let len = self.instruction(format!("select i1 {fail}, i64 0, i64 {n}"));
                return self.instruction(format!("insertvalue {ty} {raw}, i64 {len}, 1"));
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
                return self
                    .instruction(format!("call i1 @dx.append(ptr {x}, ptr {src}, i64 {n})"));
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
                "call i1 @dx.reserve(ptr {x}, i64 {extra}, i64 {stride})"
            ));
        }
        let lp = self.instruction(format!("getelementptr {record}, ptr {x}, i32 0, i32 1"));
        if op == Clear {
            if self.types.lifetime {
                let data = self.instruction(format!("load ptr, ptr {x}"));
                let len = self.instruction(format!("load i64, ptr {lp}"));
                self.line(format!(
                    "call void @dx_expire(ptr {data}, i64 {len}, i32 4)"
                ));
            }
            self.line(format!("store i64 0, ptr {lp}"));
            return "0".into();
        }
        if matches!(op, Capacity | Limit) {
            let index = if op == Capacity { 2 } else { 3 };
            let cp = self.instruction(format!(
                "getelementptr {record}, ptr {x}, i32 0, i32 {index}"
            ));
            return self.instruction(format!("load i64, ptr {cp}"));
        }
        let n = self.instruction(format!("load i64, ptr {lp}"));
        let data = self.instruction(format!("load ptr, ptr {x}"));
        match op {
            View(_) => {
                let slice = self.instruction(format!("insertvalue {ty} poison, ptr {data}, 0"));
                self.instruction(format!("insertvalue {ty} {slice}, i64 {n}, 1"))
            }
            Push => {
                let cp = self.instruction(format!("getelementptr {record}, ptr {x}, i32 0, i32 2"));
                let cap = self.instruction(format!("load i64, ptr {cp}"));
                let ok = self.instruction(format!("icmp ult i64 {n}, {cap}"));
                self.guard(ok);
                let slot = self.instruction(format!("getelementptr {elem}, ptr {data}, i64 {n}"));
                let v = self.operand(m, args[1]).1;
                self.line(format!("store {elem} {v}, ptr {slot}"));
                let next = self.instruction(format!("add i64 {n}, 1"));
                self.line(format!("store i64 {next}, ptr {lp}"));
                "0".into()
            }
            // Consuming iteration reverses once and then pops in source
            // order. The remaining prefix is always owned by the Vec.
            Reverse => {
                let label = self.id;
                let half = self.instruction(format!("lshr i64 {n}, 1"));
                if self.types.lifetime {
                    let stride = self.stride(element);
                    let bytes = self.instruction(format!("mul i64 {n}, {stride}"));
                    self.line(format!(
                        "call void @dx_expire(ptr {data}, i64 {bytes}, i32 2)"
                    ));
                }
                writeln!(
                    self.out,
                    "  br label %rev.init{label}
rev.init{label}:
  br label %rev.test{label}
rev.test{label}:
  %idx{label} = phi i64 [0, %rev.init{label}], [%next{label}, %rev.swap{label}]
  %more{label} = icmp ult i64 %idx{label}, {half}
  br i1 %more{label}, label %rev.swap{label}, label %rev.end{label}
rev.swap{label}:
  %next{label} = add i64 %idx{label}, 1
  %back{label} = sub i64 {n}, %next{label}
  %left{label} = getelementptr {elem}, ptr {data}, i64 %idx{label}
  %right{label} = getelementptr {elem}, ptr {data}, i64 %back{label}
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
            Pop => {
                let ok = self.instruction(format!("icmp ne i64 {n}, 0"));
                self.guard(ok);
                let index = self.instruction(format!("sub i64 {n}, 1"));
                self.line(format!("store i64 {index}, ptr {lp}"));
                let slot =
                    self.instruction(format!("getelementptr {elem}, ptr {data}, i64 {index}"));
                if self.types.lifetime {
                    let stride = self.stride(element);
                    self.line(format!(
                        "call void @dx_expire(ptr {slot}, i64 {stride}, i32 4)"
                    ));
                }
                self.instruction(format!("load {elem}, ptr {slot}"))
            }
            _ => unreachable!(),
        }
    }
    pub(super) fn storage_drop(&mut self, id: usize, kind: Storage) {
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
                self.out.push_str("test:\n  %remaining = phi i64 [%len, %entry], [%index, %drop]\n  %empty = icmp eq i64 %remaining, 0\n  br i1 %empty, label %done, label %drop\ndrop:\n  %index = sub i64 %remaining, 1\n");
                self.line(format!(
                    "%item = getelementptr %S{child}, ptr %data, i64 %index"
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
                self.instruction(format!("mul i64 {stride}, {count}"))
            };
            self.line(format!(
                "call void @dx_expire(ptr %data, i64 {bytes}, i32 6)"
            ));
        }
        self.out
            .push_str("  call void @free(ptr %data)\n  ret void\n}\n");
    }
}
