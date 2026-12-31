mod callback;
mod coroutine;
mod lifetime;
mod memory;
mod numeric;
mod pointer;
use crate::{
    mir::*,
    syntax::{Builtin, Heap, Op, Ty, Types, Value},
    typed::Local,
};
use std::fmt::Write;

impl Ty {
    fn extension(self, types: &Types) -> Option<&'static str> {
        types.target.unwrap_or(crate::target::HOST).extension(self)
    }
    pub(crate) fn c_return(self, types: &Types) -> String {
        if self == Ty::Unit {
            return "void".into();
        }
        let ir = self.ir(types);
        if let Some(ext) = self.extension(types) {
            format!("{ext} {ir}")
        } else {
            ir
        }
    }
    pub(crate) fn c_param(self, types: &Types) -> String {
        if matches!(self, Ty::Slice(..)) {
            return format!("ptr, {}", types.layout().word);
        }
        let ir = self.ir(types);
        if let Some(ext) = self.extension(types) {
            format!("{ir} {ext}")
        } else {
            ir
        }
    }
    fn ir(self, types: &Types) -> String {
        match self {
            Ty::Usize | Ty::Isize => types.layout().word.into(),
            Ty::U64 | Ty::I64 => "i64".into(),
            Ty::F32 => "float".into(),
            Ty::F64 => "double".into(),
            Ty::U8 | Ty::I8 => "i8".into(),
            Ty::U16 | Ty::I16 => "i16".into(),
            Ty::Ptr(..) | Ty::CFunction(_) | Ty::Ref(..) => "ptr".into(),
            Ty::Slice(..) => format!("{{ptr, {}}}", types.layout().word),
            Ty::Array(i, n) => format!("[{} x {}]", n.get(), types.elem(i).ir(types)),
            Ty::Bool => "i1".into(),
            Ty::Unit => "i8".into(),
            Ty::Struct(i) if types.nullable.contains_key(&i) => "ptr".into(),
            Ty::Struct(i) => format!("%S{i}"),
            Ty::I32 | Ty::U32 => "i32".into(),
            Ty::Const(_) | Ty::Param(_) | Ty::App(..) => unreachable!("generic type in LLVM"),
            Ty::Opaque(_) => unreachable!("incomplete C type outside a pointer"),
            Ty::Never => unreachable!("no storage for diverging expressions"),
        }
    }
}

struct Writer<'a> {
    sources: Option<&'a crate::Sources>,
    sites: String,
    declarations: std::collections::BTreeSet<String>,
    addressed: Vec<bool>,
    drops: Vec<bool>,
    current: Option<crate::syntax::Span>,
    types: &'a Types,
    out: String,
    projections: Vec<Option<Projection>>,
    registers: Vec<String>,
    id: usize,
}

impl Writer<'_> {
    fn reg(&mut self) -> String {
        self.id += 1;
        format!("%v{}", self.id)
    }

    fn line(&mut self, s: String) {
        writeln!(self.out, "  {s}").unwrap()
    }

    // Resolve addresses at the point of use: a heap allocation might only
    // exist on one branch or have been created during an earlier poll.
    fn slot(&mut self, i: usize) -> String {
        match self.projections.get(i).copied().flatten() {
            None => format!("%l{i}"),
            Some(Projection::Heap(raw)) => self.instruction(format!("load ptr, ptr %l{raw}")),
            Some(Projection::Field(base, id, index)) => {
                let base = self.slot(base);
                self.instruction(format!(
                    "getelementptr %S{id}, ptr {base}, i32 0, i32 {index}"
                ))
            }
        }
    }
    fn operand(&mut self, m: &Mir, op: Operand) -> (String, String) {
        match op {
            Operand::Const(Value::Bool(v)) => ("i1".into(), v.to_string()),
            Operand::Const(Value::Usize(v)) => (self.types.layout().word.into(), v.to_string()),
            Operand::Const(Value::Isize(v)) => (self.types.layout().word.into(), v.to_string()),
            Operand::Const(Value::I8(v)) => ("i8".into(), v.to_string()),
            Operand::Const(Value::I16(v)) => ("i16".into(), v.to_string()),
            Operand::Const(Value::U16(v)) => ("i16".into(), v.to_string()),
            Operand::Const(Value::Byte(v)) => ("i8".into(), v.to_string()),
            Operand::Const(Value::Wide(v)) => ("i64".into(), v.to_string()),
            Operand::Const(Value::Int(v)) => ("i32".into(), v.to_string()),
            Operand::Const(Value::I64(v)) => ("i64".into(), v.to_string()),
            Operand::Const(Value::U32(v)) => ("i32".into(), v.to_string()),
            Operand::Const(Value::F32(v)) => {
                ("float".into(), format!("bitcast (i32 {v} to float)"))
            }
            Operand::Const(Value::F64(v)) => ("double".into(), format!("0x{v:016X}")),
            Operand::Const(Value::Unit) => ("i8".into(), "0".into()),
            Operand::Move(Local(i), _)
            | Operand::Inspect(Local(i), _)
            | Operand::Copy(Local(i)) => {
                let ty = m.locals[i].ir(self.types);
                if !self.registers.is_empty() && !self.addressed[i] {
                    return (ty, self.registers[i].clone());
                }
                let v = self.reg();
                let p = self.slot(i);
                self.line(format!("{v} = load {ty}, ptr {p}"));
                // Foreign code may have changed a pointer slot through an out argument.
                if m.locals[i].nonnull_pointer() {
                    self.nonnull(&v);
                }
                if self.types.lifetime && matches!(op, Operand::Move(..)) {
                    self.expire(m, i, 2)
                }
                (ty, v)
            }
        }
    }

    fn instruction(&mut self, op: String) -> String {
        let v = self.reg();
        self.line(format!("{v} = {op}"));
        v
    }
    fn guard(&mut self, valid: String) {
        self.id += 1;
        let id = self.id;
        self.line(format!("br i1 {valid}, label %ok{id}, label %trap{id}"));
        writeln!(
            self.out,
            "trap{id}:\n  call void @llvm.trap()\n  unreachable\nok{id}:"
        )
        .unwrap();
    }
    fn arithmetic(&mut self, m: &Mir, op: Op, t: Ty, a: String, rhs: Operand) -> String {
        let b = self.operand(m, rhs).1;
        let ty = t.ir(self.types);
        if t.float() {
            let name = match op {
                Op::Add => "fadd",
                Op::Sub => "fsub",
                Op::Mul => "fmul",
                Op::Div => "fdiv",
                Op::Rem => "frem",
                Op::Eq => "fcmp oeq",
                Op::Lt => "fcmp olt",
                Op::Le => "fcmp ole",
                Op::Gt => "fcmp ogt",
                Op::Ge => "fcmp oge",
                _ => unreachable!("invalid floating-point operation"),
            };
            return self.instruction(format!("{name} {ty} {a}, {b}"));
        }
        // A constant divisor or shift can prove a guard independently of
        // the dividend. Preserve the usual traps for invalid or unknown
        // inputs. An unsigned constant outside i64 conservatively falls back.
        let constant = || match rhs {
            Operand::Const(v) => match v.cast(Ty::I64, self.types.layout()) {
                Some(Value::I64(n)) => Some(n),
                _ => None,
            },
            _ => None,
        };
        let name = match op {
            Op::Div | Op::Rem => {
                let divisor = constant();
                if divisor.is_none_or(|v| v == 0) {
                    let nonzero = self.instruction(format!("icmp ne {ty} {b}, 0"));
                    self.guard(nonzero);
                }
                if t.signed() && divisor.is_none_or(|v| v == -1) {
                    let min = t.limits(self.types.layout()).0;
                    let ok1 = self.instruction(format!("icmp ne {ty} {a}, {min}"));
                    let ok2 = self.instruction(format!("icmp ne {ty} {b}, -1"));
                    let valid = self.instruction(format!("or i1 {ok1}, {ok2}"));
                    self.guard(valid);
                }
                match (op, t.signed()) {
                    (Op::Div, true) => "sdiv",
                    (Op::Div, false) => "udiv",
                    (_, true) => "srem",
                    _ => "urem",
                }
            }
            Op::BitAnd => "and",
            Op::BitOr => "or",
            Op::Xor => "xor",
            Op::Shl | Op::Shr => {
                let bits = t.bits(self.types.layout());
                if constant().is_none_or(|v| !(0..bits as i64).contains(&v)) {
                    let valid = self.instruction(format!("icmp ult {ty} {b}, {bits}"));
                    self.guard(valid);
                }
                if op == Op::Shl {
                    "shl"
                } else if t.signed() {
                    "ashr"
                } else {
                    "lshr"
                }
            }
            Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                let sign = if t.signed() { "s" } else { "u" };
                let cmp = match op {
                    Op::Lt => "lt",
                    Op::Le => "le",
                    Op::Gt => "gt",
                    _ => "ge",
                };
                return self.instruction(format!("icmp {sign}{cmp} {ty} {a}, {b}"));
            }
            Op::Add => "add",
            Op::Sub => "sub",
            Op::Mul => "mul",
            Op::Eq => unreachable!(),
        };
        if t != Ty::Usize || !matches!(op, Op::Add | Op::Mul | Op::Sub) {
            return self.instruction(format!("{name} {ty} {a}, {b}"));
        }
        let pair = self.instruction(format!(
            "call {{{ty}, i1}} @llvm.u{name}.with.overflow.{ty}({ty} {a}, {ty} {b})"
        ));
        let flag = self.instruction(format!("extractvalue {{{ty}, i1}} {pair}, 1"));
        let ok = self.instruction(format!("xor i1 {flag}, true"));
        self.guard(ok);
        self.instruction(format!("extractvalue {{{ty}, i1}} {pair}, 0"))
    }
    fn builtin(&mut self, m: &Mir, op: Builtin, args: &[Operand], dst: Ty) -> String {
        use Builtin::*;
        let word = self.types.layout().word;
        match op {
            Text(i) => {
                return format!("{{ptr @text.{i}, {word} {}}}", self.types.literals[i].len());
            }
            CText(i) => return format!("@text.{i}"),
            CInvoke => return self.c_invoke(m, args, dst),
            Pointer(operation) => return self.pointer(m, operation, args, dst),
            Heap(kind, t) => return self.heap(m, kind, t, args, dst),
            _ => {}
        }
        let base = args[0].ty(m);
        if op == Len {
            if let Ty::Ref(i, _) = base
                && self.types.storage_of(self.types.elem(i)).is_some()
            {
                let ptr = self.access(m, args[0]).1;
                let t = self.types.elem(i).ir(self.types);
                let lp = self.instruction(format!("getelementptr {t}, ptr {ptr}, i32 0, i32 1"));
                return self.instruction(format!("load {word}, ptr {lp}"));
            }
            if self.types.storage_of(base).is_some() {
                let (t, v) = self.access(m, args[0]);
                return self.instruction(format!("extractvalue {t} {v}, 1"));
            }
        }
        let result = dst.ir(self.types);
        if op == Array {
            let mut v = "zeroinitializer".to_string();
            for (i, a) in args.iter().enumerate() {
                let (t, x) = self.operand(m, *a);
                v = self.instruction(format!("insertvalue {result} {v}, {t} {x}, {i}"))
            }
            return v;
        }
        if matches!(op, IndexRef(_) | Len | Slice(_) | Index | SetIndex) {
            let (ptr, len, id) = match base {
                Ty::Ref(i, _) => {
                    let Ty::Array(id, n) = self.types.elem(i) else {
                        unreachable!()
                    };
                    (self.access(m, args[0]).1, n.get().to_string(), id)
                }
                Ty::Array(id, n) => (
                    format!("%l{}", args[0].local().unwrap().0),
                    n.get().to_string(),
                    id,
                ),
                Ty::Slice(id, _) => {
                    let (t, v) = self.access(m, args[0]);
                    (
                        self.instruction(format!("extractvalue {t} {v}, 0")),
                        self.instruction(format!("extractvalue {t} {v}, 1")),
                        id,
                    )
                }
                _ => unreachable!(),
            };
            if op == Len {
                return len;
            }
            let lo = self.operand(m, args[1]).1;
            let elem = self.types.elem(id).ir(self.types);
            let size = if matches!(op, Slice(_)) {
                let hi = self.operand(m, args[2]).1;
                let order = self.instruction(format!("icmp ule {word} {lo}, {hi}"));
                let bound = self.instruction(format!("icmp ule {word} {hi}, {len}"));
                let valid = self.instruction(format!("and i1 {order}, {bound}"));
                self.guard(valid);
                Some(self.instruction(format!("sub {word} {hi}, {lo}")))
            } else {
                let ok = self.instruction(format!("icmp ult {word} {lo}, {len}"));
                self.guard(ok);
                None
            };
            let addr = self.instruction(format!("getelementptr {elem}, ptr {ptr}, {word} {lo}"));
            if let Some(n) = size {
                let first = self.instruction(format!("insertvalue {result} poison, ptr {addr}, 0"));
                return self.instruction(format!("insertvalue {result} {first}, {word} {n}, 1"));
            }
            if matches!(op, IndexRef(_)) {
                return addr;
            }
            if op == SetIndex {
                let v = self.operand(m, args[2]).1;
                self.line(format!("store {elem} {v}, ptr {addr}"));
                return "0".into();
            }
            return self.instruction(format!("load {elem}, ptr {addr}"));
        }
        let (t, x) = if matches!(op, Reborrow(_)) {
            self.operand(m, args[0])
        } else {
            self.access(m, args[0])
        };
        match op {
            Assert => {
                if self.sources.is_some_and(|s| !s.tests.is_empty()) {
                    let site = self.site(self.current);
                    let id = self.id;
                    self.id += 1;
                    self.line(format!("br i1 {x}, label %pass{id}, label %fail{id}"));
                    writeln!(self.out, "fail{id}:\n  call i32 @puts(ptr {site})\n  call void @exit(i32 101)\n  unreachable\npass{id}:").unwrap();
                } else {
                    self.guard(x);
                }
                "0".into()
            }
            Arithmetic(bin) => self.arithmetic(m, bin, base, x, args[1]),
            Math(op) => self.math(op, base, x, dst),
            Cast(to) => self.cast(base, to, x),
            Negate => self.instruction(format!("fneg {t} {x}")),
            Reborrow(_) => {
                if let Ty::Ptr(i, _) = base {
                    self.check_address(&x, self.types.elem(i));
                }
                x
            }
            Load | SliceBorrow => self.instruction(format!("load {result}, ptr {x}")),
            Store => {
                let (ty, v) = self.operand(m, args[1]);
                if let Ty::Struct(id) = args[1].ty(m)
                    && self.drops[id]
                {
                    let old = self.instruction(format!("load {ty}, ptr {x}"));
                    self.line(format!("call void @destroy.{id}({ty} {old})"));
                    if self.types.lifetime {
                        let bytes = self.stride(Ty::Struct(id));
                        self.line(format!(
                            "call void @dx_expire(ptr {x}, {word} {bytes}, i32 1)"
                        ));
                    }
                }
                self.line(format!("store {ty} {v}, ptr {x}"));
                "0".into()
            }
            _ => unreachable!(),
        }
    }
    fn destroy(&mut self, m: &Mir, i: usize, flag: Option<Local>) {
        let Ty::Struct(id) = m.locals[i] else {
            unreachable!()
        };
        if !self.drops[id] {
            return;
        }
        let label = self.id;
        if let Some(l) = flag {
            let bit = self.operand(m, Operand::Copy(l)).1;
            self.line(format!(
                "br i1 {bit}, label %drop{label}, label %done{label}"
            ));
            writeln!(self.out, "drop{label}:").unwrap();
        }
        if !self.types.movable(m.locals[i]) {
            let p = self.slot(i);
            self.line(format!("call void @destroy.{id}(ptr {p})"));
        } else {
            let value = self.operand(m, Operand::Copy(Local(i))).1;
            self.line(format!("call void @destroy.{id}(%S{id} {value})"));
        }
        if self.types.lifetime {
            self.expire(m, i, 1)
        }
        if flag.is_some() {
            self.line(format!("br label %done{label}"));
            writeln!(self.out, "done{label}:").unwrap();
        }
    }
    // Each immovable initializer owns a unique temporary in MIR. Bind it
    // to the field address from the start, including across suspension.
    fn slots(&mut self, m: &Mir, frame: Option<usize>) {
        self.projections.clear();
        if self.types.fixed.is_empty() && self.types.storage.is_empty() {
            for (i, &t) in m.locals.iter().enumerate() {
                if t != Ty::Never {
                    self.line(format!("%l{i} = alloca {}", t.ir(self.types)))
                }
            }
            return;
        }
        self.projections = m.projections(self.types);
        for (i, &t) in m.locals.iter().enumerate() {
            if self.projections[i].is_some() {
                continue;
            }
            if let Some(id) = frame {
                self.line(format!(
                    "%l{i} = getelementptr %S{id}, ptr %frame, i32 0, i32 {}",
                    i + 1
                ));
            } else if t != Ty::Never
                && !(i == 0 && !self.types.movable(m.sig.ret)
                    || i == 1 && m.sig.name.starts_with("drop.") && !self.types.movable(t))
            {
                self.line(format!("%l{i} = alloca {}", t.ir(self.types)));
            }
        }
    }
    fn store(&mut self, i: usize, ty: Ty, value: String) {
        if self.registers.is_empty() || self.addressed[i] {
            let ptr = self.slot(i);
            self.line(format!("store {} {value}, ptr {ptr}", ty.ir(self.types)))
        } else {
            self.registers[i] = value;
        }
    }
    // A straight chain has no join points. Keep temporaries (including
    // builder results) in SSA, and materialize just the slots that can be
    // read through a pointer. Placement and array operations use slots too.
    fn linear_slots(&mut self, m: &Mir) -> bool {
        if !m.linear()
            || m.locals
                .iter()
                .any(|&t| matches!(t, Ty::Never | Ty::Array(..)) || !self.types.movable(t))
        {
            return false;
        }
        self.addressed.clear();
        self.addressed.resize(m.locals.len(), false);
        for Assign(_, r) in m.blocks.iter().flat_map(|b| &b.assigns) {
            let base = match r {
                Rvalue::Address(op, ..) => op,
                Rvalue::Field(op, _) if !matches!(op.ty(m), Ty::Ref(..)) => op,
                Rvalue::Builtin(Builtin::Heap(..), ..) => return false,
                _ => continue,
            };
            self.addressed[base.local().unwrap().0] = true;
        }
        true
    }
    fn function(&mut self, module: &[Mir], m: &Mir, optimize: bool, noinline: bool, skip: bool) {
        let word = self.types.layout().word;
        if self.types.lifetime {
            self.find_borrowed_slots(m);
        }
        let name = &m.sig.name;
        let export = self.types.exports.contains(name);
        let linkage = if export || name == "main" {
            ""
        } else {
            "internal "
        };
        let mut params = m
            .sig
            .params
            .iter()
            .enumerate()
            .map(|(i, t)| {
                if export && matches!(t, Ty::Slice(..)) {
                    format!("ptr %data{i}, {word} %len{i}")
                } else if export {
                    format!("{} %a{i}", t.c_param(self.types))
                } else {
                    format!("{} %a{i}", t.ir(self.types))
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let frame = self.types.coroutines.get(name).copied();
        let direct =
            !skip && optimize && !self.types.lifetime && frame.is_none() && self.linear_slots(m);
        self.registers.clear();
        if let Some(id) = frame {
            self.coroutine(module, m, id, &params);
        } else {
            let hook = name.starts_with("drop.") && !self.types.movable(m.sig.params[0]);
            if hook {
                params = "ptr %l1".into();
            }
            let ret = if export || name == "main" {
                m.sig.ret.c_return(self.types)
            } else if self.types.movable(m.sig.ret) {
                m.sig.ret.ir(self.types)
            } else {
                let sep = if params.is_empty() { "" } else { ", " };
                params = format!("ptr %l0{sep}{params}");
                "void".into()
            };
            let wasm_export = if export && self.types.target.is_some_and(|t| t.wasm()) {
                format!(" \"wasm-export-name\"=\"{name}\"")
            } else {
                String::new()
            };
            let boundary = if noinline { " noinline" } else { "" };
            writeln!(
                self.out,
                "define {linkage}{ret} @{name}({params}){boundary}{wasm_export} {{\nentry:"
            )
            .unwrap();
            if skip {
                // The partitioner needs the signature for calls from dirty groups.
                self.out.push_str("  unreachable\n}\n");
                return;
            }
            if direct {
                self.projections.clear();
                self.registers.resize(m.locals.len(), String::new());
                for (i, t) in m.locals.iter().enumerate() {
                    if self.addressed[i] {
                        self.line(format!("%l{i} = alloca {}", t.ir(self.types)));
                    }
                }
            } else {
                self.slots(m, None);
            }
            if !hook {
                for (i, t) in m.sig.params.iter().enumerate() {
                    if export && matches!(t, Ty::Slice(..)) {
                        let ty = t.ir(self.types);
                        let data =
                            self.instruction(format!("insertvalue {ty} poison, ptr %data{i}, 0"));
                        self.line(format!(
                            "%a{i} = insertvalue {ty} {data}, {word} %len{i}, 1"
                        ));
                    }
                    if export {
                        self.foreign_in(*t, &format!("%a{i}"));
                    }
                    self.store(i + 1, *t, format!("%a{i}"))
                }
            }
            if !direct {
                self.line("br label %bb0".into());
            }
        }
        for (b, bb) in m.blocks.iter().enumerate() {
            if !direct {
                writeln!(self.out, "bb{b}:").unwrap();
            }
            for Assign(Local(i), r) in &bb.assigns {
                if self.sources.is_some() {
                    self.current = match r {
                        Rvalue::Builtin(_, _, s) => Some(*s),
                        _ => None,
                    };
                }
                let value = match *r {
                    Rvalue::Builtin(Builtin::Repeat(n), ref args, _) => {
                        self.repeat(m, *i, args[0], n);
                        continue;
                    }
                    Rvalue::Builtin(Builtin::CAddress(_, target), ..) => {
                        let symbol = &module[target].sig.name;
                        if self.types.c_trampolines.contains(&target) {
                            format!("@c.{symbol}")
                        } else {
                            format!("@{}", self.types.symbol(symbol))
                        }
                    }
                    Rvalue::Builtin(op, ref args, _) => self.builtin(m, op, args, m.locals[*i]),
                    Rvalue::Address(op, ref path, _, _) => {
                        let base = op.local().unwrap().0;
                        if path.is_empty() {
                            self.slot(base)
                        } else {
                            let (t, ptr) = match m.locals[base] {
                                Ty::Ref(id, _) => (self.types.elem(id), self.access(m, op).1),
                                ty => (ty, self.slot(base)),
                            };
                            self.field_address(t, ptr, path)
                        }
                    }
                    Rvalue::End => {
                        self.expire(m, *i, 1);
                        continue;
                    }
                    Rvalue::Clean => unreachable!(),
                    Rvalue::Drop(flag) => {
                        self.destroy(m, *i, flag);
                        continue;
                    }
                    Rvalue::Trace(a) => {
                        let v = self.operand(m, a).1;
                        self.line(format!(
                            "call void @trace({} {v})",
                            Ty::I32.c_param(self.types)
                        ));
                        "0".into()
                    }
                    Rvalue::Aggregate(id, ref fields) if self.types.nullable.contains_key(&id) => {
                        // None has only a tag. Some stores the non-null pointer itself.
                        fields
                            .get(1)
                            .map_or_else(|| "null".into(), |(_, a)| self.operand(m, *a).1)
                    }
                    Rvalue::Aggregate(id, ref fields) if !self.types.movable(Ty::Struct(id)) => {
                        for &(index, op) in fields {
                            if self.types.movable(op.ty(m)) {
                                let (t, v) = self.operand(m, op);
                                let base = self.slot(*i);
                                let ptr = self.instruction(format!(
                                    "getelementptr %S{id}, ptr {base}, i32 0, i32 {index}"
                                ));
                                self.line(format!("store {t} {v}, ptr {ptr}"));
                            }
                        }
                        continue;
                    }
                    Rvalue::Aggregate(id, ref fields) => {
                        let mut current = String::from("zeroinitializer");
                        for (index, a) in fields {
                            let (ty, x) = self.operand(m, *a);
                            let next = self.reg();
                            self.line(format!(
                                "{next} = insertvalue %S{id} {current}, {ty} {x}, {index}"
                            ));
                            current = next
                        }
                        current
                    }
                    Rvalue::Field(a, ref path) => {
                        // Project before loading. Reading a scalar field must not
                        // require a whole-object load of its (possibly fixed) owner.
                        let (root, ptr) = match a.ty(m) {
                            Ty::Ref(id, _) => (self.types.elem(id), self.access(m, a).1),
                            t => (t, self.slot(a.local().unwrap().0)),
                        };
                        if path == &[0] && self.types.optional_pointer(root).is_some() {
                            let raw = self.instruction(format!("load ptr, ptr {ptr}"));
                            let none = self.instruction(format!("icmp eq ptr {raw}, null"));
                            self.instruction(format!("select i1 {none}, i32 1, i32 2"))
                        } else {
                            let field = self.field_address(root, ptr, path);
                            self.instruction(format!(
                                "load {}, ptr {field}",
                                m.locals[*i].ir(self.types)
                            ))
                        }
                    }
                    Rvalue::TagIn(a, ref tags) => {
                        let tag = self.operand(m, a).1;
                        let mut result = None;
                        // Adjacent variants form a single unsigned range test.
                        for run in tags.chunk_by(|a, b| *a + 1 == *b) {
                            let first = run[0];
                            let test = if run.len() == 1 {
                                self.instruction(format!("icmp eq i32 {tag}, {first}"))
                            } else {
                                let offset = self.instruction(format!("sub i32 {tag}, {first}"));
                                self.instruction(format!("icmp ult i32 {offset}, {}", run.len()))
                            };
                            result = Some(match result {
                                None => test,
                                Some(old) => self.instruction(format!("or i1 {old}, {test}")),
                            });
                        }
                        result.expect("verified nonempty tag set")
                    }
                    Rvalue::Use(a) => self.operand(m, a).1,
                    Rvalue::Add(a, c) | Rvalue::Eq(a, c) => {
                        let (ty, x) = self.operand(m, a);
                        let (_, y) = self.operand(m, c);
                        let v = self.reg();
                        let op = if matches!(r, Rvalue::Add(..)) {
                            "add"
                        } else if a.ty(m).float() {
                            "fcmp oeq"
                        } else {
                            "icmp eq"
                        };
                        self.line(format!("{v} = {op} {ty} {x}, {y}"));
                        v
                    }
                };
                if m.locals[*i].nonnull_pointer()
                    && matches!(
                        r,
                        Rvalue::Field(..)
                            | Rvalue::Builtin(
                                Builtin::Load
                                    | Builtin::Index
                                    | Builtin::Heap(Heap::Pop | Heap::Replace, _),
                                ..
                            )
                    )
                {
                    self.nonnull(&value);
                }
                let value = if self.types.lifetime {
                    self.track(m, r, m.locals[*i], value)
                } else {
                    value
                };
                self.store(*i, m.locals[*i], value)
            }
            match bb.term.as_ref().unwrap() {
                Term::Goto(_) if direct => (),
                Term::Goto(n) => self.line(format!("br label %bb{n}")),
                Term::Branch(c, y, n) => {
                    let (_, v) = self.operand(m, *c);
                    self.line(format!("br i1 {v}, label %bb{y}, label %bb{n}"))
                }
                Term::Call(id, args, Local(i), n) => {
                    let f = &module[id.0].sig;
                    let symbol = self.types.symbol(&f.name);
                    if frame.is_some() && crate::coroutine::suspends(&f.name) {
                        self.suspend(m, b, args, *i, *n, f.name == "wait_for_wake");
                        continue;
                    }
                    let c = self.types.imports.contains(&f.name)
                        || (self.types.exports.contains(&f.name) && !self.types.frame(f.ret));
                    let callback =
                        self.types.lifetime && self.types.callback_imports.contains_key(&f.name);
                    let args = args
                        .iter()
                        .zip(&f.params)
                        .map(|(a, param)| {
                            let (t, v) = if c
                                || callback
                                || f.name.starts_with("poll.")
                                || f.name.starts_with("step.")
                                || f.name.starts_with("result.")
                            {
                                self.access(m, *a)
                            } else {
                                self.operand(m, *a)
                            };
                            if c && matches!(param, Ty::Slice(..)) {
                                let ptr = self.instruction(format!("extractvalue {t} {v}, 0"));
                                let len = self.instruction(format!("extractvalue {t} {v}, 1"));
                                format!("ptr {ptr}, {word} {len}")
                            } else if c {
                                format!("{} {v}", param.c_param(self.types))
                            } else {
                                format!("{t} {v}")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    let v = self.reg();
                    let t = if c {
                        f.ret.c_return(self.types)
                    } else {
                        f.ret.ir(self.types)
                    };
                    if !self.types.movable(f.ret) {
                        let ptr = self.slot(*i);
                        let sep = if args.is_empty() { "" } else { ", " };
                        self.line(format!("call void @{symbol}(ptr {ptr}{sep}{args})"));
                    } else if c && f.ret == Ty::Unit {
                        self.line(format!("call void @{symbol}({args})"));
                        self.store(*i, f.ret, "0".into());
                    } else {
                        self.line(format!("{v} = call {t} @{symbol}({args})"));
                        if c {
                            self.foreign_in(f.ret, &v);
                        }
                        self.store(*i, f.ret, v);
                    }
                    if !direct {
                        self.line(format!("br label %bb{n}"))
                    }
                }
                Term::Return
                    if (export && m.sig.ret == Ty::Unit) || !self.types.movable(m.sig.ret) =>
                {
                    self.line("ret void".into())
                }
                Term::Return if frame.is_some() => self.line("br label %ready".into()),
                Term::Return => {
                    let ret = Operand::Copy(Local(0));
                    let (t, v) = if export {
                        self.access(m, ret)
                    } else {
                        self.operand(m, ret)
                    };
                    self.line(format!("ret {t} {v}"))
                }
            }
        }
        self.out.push_str("}\n\n")
    }
}

// A move-only value can have an empty destructor. Compute the transitive
// closure over *inline* fields after move analysis and MIR verification.
// Owners, explicit hooks and coroutine frames always need cleanup. Lifetime
// instrumentation also observes the end of otherwise trivial values.
fn drop_glue(types: &Types, optimize: bool) -> Vec<bool> {
    if !optimize || types.lifetime {
        return types.records.iter().map(|r| !r.copy).collect();
    }
    let mut drops = vec![false; types.records.len()];
    let mut parents = vec![Vec::new(); types.records.len()];
    let mut pending = vec![];
    for (id, r) in types.records.iter().enumerate() {
        if r.arity > 0 || r.copy {
            continue;
        }
        if r.hook.is_some() || types.storage.contains_key(&id) || types.frame(Ty::Struct(id)) {
            pending.push(id);
        } else {
            for (_, field) in &r.fields {
                if let Ty::Struct(child) = *field {
                    parents[child].push(id);
                }
            }
        }
    }
    while let Some(id) = pending.pop() {
        if !drops[id] {
            drops[id] = true;
            pending.extend_from_slice(&parents[id]);
        }
    }
    drops
}

// Fingerprint *after* simplification: changing a callee can fold a caller.
// The immutable frontend index pins the layout and signature universe. The
// current prelude covers literals, live layouts and drop/runtime definitions.
fn reusable(
    module: &[Mir],
    types: &Types,
    live: &crate::optimize::Live,
    prelude: &str,
    cache: &dyn crate::FrontendCache,
    index: blake3::Hash,
) -> Option<Vec<bool>> {
    use crate::DebugGroups;
    if module.len() <= DebugGroups::LIMIT
        || !types.coroutines.is_empty()
        || !types.c_trampolines.is_empty()
        || !types.callback_imports.is_empty()
    {
        return None;
    }
    let first = prelude.matches("define ").count();
    let definitions = module
        .iter()
        .enumerate()
        .filter(|(i, m)| live.functions[*i] && !types.externals.contains(&m.sig.name))
        .collect::<Vec<_>>();
    let count = first + definitions.len();
    if count <= DebugGroups::LIMIT {
        return None;
    }
    let groups = DebugGroups::count(count);
    let mut base = blake3::Hasher::new();
    base.update(index.as_bytes()).update(prelude.as_bytes());
    for &used in &live.functions {
        base.update(&[used as u8]);
    }
    let mut members = vec![Vec::new(); groups];
    let mut membership = vec![0; module.len()];
    for (n, (i, m)) in definitions.into_iter().enumerate() {
        let group = DebugGroups::group(&m.sig.name, first + n, count);
        membership[i] = group;
        members[group].push(m);
    }
    let mut keys = vec![[0; 32]; groups];
    // A key covers the original ordered stream of MIR for exactly one
    // partition. Never let scheduling or CPU count affect the cache format.
    let digest = |start: usize, out: &mut [[u8; 32]]| {
        let mut buf = Vec::new();
        for (key, group) in out.iter_mut().zip(&members[start..]) {
            let mut hash = base.clone();
            for m in group {
                buf.clear();
                bincode::serialize_into(&mut buf, m).ok()?;
                hash.update(&buf);
            }
            *key = *hash.finalize().as_bytes();
        }
        Some(())
    };
    let workers = if count >= 1024 {
        std::thread::available_parallelism().map_or(1, |n| n.get().min(4))
    } else {
        1
    };
    if workers == 1 {
        digest(0, &mut keys)?;
    } else {
        std::thread::scope(|scope| {
            let width = groups.div_ceil(workers);
            let mut tasks = Vec::new();
            for (i, chunk) in keys.chunks_mut(width).enumerate() {
                if i + 1 == groups.div_ceil(width) {
                    digest(i * width, chunk)?;
                } else {
                    tasks.push(
                        std::thread::Builder::new()
                            .spawn_scoped(scope, move || digest(i * width, chunk))
                            .ok()?,
                    );
                }
            }
            for task in tasks {
                task.join().unwrap()?;
            }
            Some(())
        })?;
    }
    let mask = cache.reuse_groups(&keys);
    Some(
        membership
            .into_iter()
            .map(|id| mask & (1 << id) != 0)
            .collect(),
    )
}

pub fn emit(
    module: &[Mir],
    types: &Types,
    live: Option<&crate::optimize::Live>,
    sources: Option<&crate::Sources>,
    groups: Option<(&dyn crate::FrontendCache, blake3::Hash)>,
) -> String {
    let mut w = Writer {
        sources,
        sites: String::new(),
        declarations: Default::default(),
        addressed: vec![],
        drops: drop_glue(types, live.is_some()),
        current: None,
        out: String::new(),
        projections: vec![],
        registers: vec![],
        id: 0,
        types,
    };
    if let Some(target) = types.target {
        writeln!(w.out, "target triple = \"{}\"", target.llvm).unwrap();
    }
    if types.target.is_some_and(|t| t.zig == "wasm32-wasi")
        && module.iter().any(|m| m.sig.name == "main")
    {
        w.out
            .push_str("@__main_void = hidden alias i32 (), ptr @main\n");
    }
    w.out.push_str("declare void @llvm.trap()\n");
    let word = types.layout().word;
    for name in ["add", "sub", "mul"] {
        writeln!(
            w.out,
            "declare {{{word}, i1}} @llvm.u{name}.with.overflow.{word}({word}, {word})"
        )
        .unwrap()
    }
    if types.lifetime {
        w.out.push_str(concat!(
            "declare ptr @dx_borrow(ptr, i64, ptr, i32)\n",
            "declare ptr @dx_access(ptr, ptr, i64, i64)\n",
            "declare void @dx_expire(ptr, i64, i32)\n",
            "@dx.unknown = private constant [8 x i8] c\"unknown\\00\"\n"
        ));
    }
    w.memory_globals(live);
    if types.trace {
        writeln!(w.out, "declare void @trace({})", Ty::I32.c_param(types)).unwrap()
    }
    for (id, r) in types.records.iter().enumerate() {
        if r.arity > 0 || types.nullable.contains_key(&id) || live.is_some_and(|l| !l.records[id]) {
            continue;
        }
        let fields = r
            .fields
            .iter()
            .map(|f| f.1.ir(types))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(w.out, "%S{id} = type {{ {fields} }}").unwrap();
    }
    for (id, r) in types.records.iter().enumerate() {
        if r.arity > 0 || live.is_some_and(|l| !l.records[id]) {
            continue;
        }
        if !w.drops[id] || types.frame(Ty::Struct(id)) {
            continue;
        }
        if let Some(&kind) = types.storage.get(&id) {
            w.storage_drop(id, kind);
            continue;
        }
        let fixed = !types.movable(Ty::Struct(id));
        let arg = if fixed {
            "ptr".into()
        } else {
            format!("%S{id}")
        };
        writeln!(w.out, "define internal void @destroy.{id}({arg} %self) {{").unwrap();
        if let Some(hook) = r.hook {
            w.line(format!("call i8 @{}({arg} %self)", module[hook].sig.name));
        }
        for (i, (_, t)) in r.fields.iter().enumerate() {
            if let Ty::Struct(child) = *t
                && w.drops[child]
            {
                if r.enumeration {
                    if fixed {
                        w.line(format!("%tag{i} = load i32, ptr %self"))
                    } else {
                        w.line(format!("%tag{i} = extractvalue %S{id} %self, 0"));
                    }
                    w.line(format!("%is{i} = icmp eq i32 %tag{i}, {i}"));
                    w.line(format!("br i1 %is{i}, label %active{i}, label %skip{i}"));
                    writeln!(w.out, "active{i}:").unwrap();
                }
                let field = if fixed {
                    let p =
                        w.instruction(format!("getelementptr %S{id}, ptr %self, i32 0, i32 {i}"));
                    if types.movable(*t) {
                        let v = w.instruction(format!("load %S{child}, ptr {p}"));
                        format!("%S{child} {v}")
                    } else {
                        format!("ptr {p}")
                    }
                } else {
                    w.line(format!("%f{i} = extractvalue %S{id} %self, {i}"));
                    format!("%S{child} %f{i}")
                };
                w.line(format!("call void @destroy.{child}({field})"));
                if r.enumeration {
                    w.line(format!("br label %skip{i}"));
                    writeln!(w.out, "skip{i}:").unwrap()
                }
            }
        }
        w.out.push_str("  ret void\n}\n");
    }
    let skip =
        groups.and_then(|(cache, index)| reusable(module, types, live?, &w.out, cache, index));
    for (i, m) in module.iter().enumerate() {
        if live.is_some_and(|used| !used.functions[i]) {
            continue;
        }
        if types.c_trampolines.contains(&i) {
            w.id = 0;
            w.trampoline(&format!("c.{}", m.sig.name), &m.sig, false);
        }
        if let Some(import) = types.callback_imports.get(&m.sig.name) {
            w.callback_import(module, &m.sig, import);
        } else if types.externals.contains(&m.sig.name) {
            if !types.imports.contains(&m.sig.name) {
                continue;
            }
            let params = m
                .sig
                .params
                .iter()
                .map(|t| t.c_param(types))
                .collect::<Vec<_>>()
                .join(", ");
            let ret = m.sig.ret.c_return(types);
            let name = types.symbol(&m.sig.name);
            let import = if types.target.is_some_and(|t| t.web()) {
                format!(" \"wasm-import-module\"=\"env\" \"wasm-import-name\"=\"{name}\"")
            } else {
                String::new()
            };
            w.declarations
                .insert(format!("declare {ret} @{name}({params}){import}"));
        } else {
            // SSA identifiers are local to a function. Edits must not renumber later units.
            w.id = 0;
            let noinline = live.is_some_and(|l| l.noinline.get(i) == Some(&true));
            w.function(
                module,
                m,
                live.is_some(),
                noinline,
                skip.as_ref().is_some_and(|v| v[i]),
            )
        }
    }
    if let Some(s) = sources
        && !s.tests.is_empty()
    {
        w.declarations.extend(
            [
                "declare i32 @atoi(ptr)",
                "declare i32 @puts(ptr)",
                "declare void @exit(i32)",
            ]
            .map(str::to_owned),
        );
        crate::testing::harness(&mut w.out, &s.tests);
    }
    for decl in w.declarations {
        writeln!(w.out, "{decl}").unwrap();
    }
    w.out.push_str(&w.sites);
    w.out
}
