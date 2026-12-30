//! The Rust adapter borrows the callback for this call only. The Deox
//! specialization owns the closure and drops its final (possibly mutated)
//! captures after control returns. No heap allocation or global registry.
use super::*;
use crate::{syntax::CallbackImport, typed::Sig};

impl Writer<'_> {
    pub(super) fn trampoline(&mut self, name: &str, target: &Sig, environment: bool) {
        let types = self.types;
        let mut params = if environment {
            String::from("ptr %env")
        } else {
            String::new()
        };
        let mut args = String::from("ptr %env");
        for (i, t) in target.params.iter().enumerate().skip(1) {
            if !params.is_empty() {
                params.push_str(", ");
            }
            write!(params, "{} %a{i}", t.c_param(types)).unwrap();
            write!(args, ", {} %a{i}", t.ir(types)).unwrap();
        }
        let ret = target.ret.ir(types);
        writeln!(
            self.out,
            "define internal {} @{name}({params}) {{\nentry:",
            target.ret.c_return(types)
        )
        .unwrap();
        if environment {
            self.nonnull("%env");
        } else {
            // Plain C callbacks have no environment parameter, and the
            // closure cannot capture anything. Still supply a real receiver.
            self.line("%env = alloca i8".into());
        }
        for (i, t) in target.params.iter().enumerate().skip(1) {
            self.foreign_in(*t, &format!("%a{i}"));
        }
        self.line(format!("%value = call {ret} @{}({args})", target.name));
        if target.ret == Ty::Unit {
            self.line("ret void".into());
        } else {
            self.line(format!("ret {ret} %value"));
        }
        self.out.push_str("}\n");
    }

    pub(super) fn callback_import(&mut self, module: &[Mir], sig: &Sig, import: &CallbackImport) {
        let types = self.types;
        let name = &sig.name;
        let word = types.layout().word;
        for (&i, &target) in &import.functions {
            self.trampoline(&format!("callback.{name}.{i}"), &module[target].sig, true);
        }
        let params = sig
            .params
            .iter()
            .enumerate()
            .map(|(i, t)| format!("{} %a{i}", t.ir(types)))
            .collect::<Vec<_>>()
            .join(", ");
        let ret = sig.ret.ir(types);
        writeln!(
            self.out,
            "define internal {ret} @{name}({params}) {{\nentry:"
        )
        .unwrap();
        let mut wire = vec![];
        let mut args = vec![];
        for (i, t) in sig.params.iter().enumerate() {
            let ty = t.ir(types);
            if import.functions.contains_key(&i) {
                self.line(format!("%env{i} = alloca {ty}"));
                self.line(format!("store {ty} %a{i}, ptr %env{i}"));
                wire.push("ptr, ptr".into());
                args.push(format!("ptr %env{i}, ptr @callback.{name}.{i}"));
            } else {
                wire.push(t.c_param(types));
                if matches!(t, Ty::Slice(..)) {
                    self.line(format!("%data{i} = extractvalue {ty} %a{i}, 0"));
                    self.line(format!("%len{i} = extractvalue {ty} %a{i}, 1"));
                    args.push(format!("ptr %data{i}, {word} %len{i}"));
                } else {
                    args.push(format!("{} %a{i}", t.c_param(types)));
                }
            }
        }
        let callee = format!(
            "{} @{}",
            sig.ret.c_return(types),
            types.symbol(&import.symbol)
        );
        self.declarations
            .insert(format!("declare {callee}({})", wire.join(", ")));
        let (assign, value) = if sig.ret == Ty::Unit {
            ("", "0")
        } else {
            ("%value = ", "%value")
        };
        self.line(format!("{assign}call {callee}({})", args.join(", ")));
        self.foreign_in(sig.ret, value);
        for &i in import.functions.keys().rev() {
            if let Ty::Struct(id) = sig.params[i]
                && !types.copy(sig.params[i])
            {
                self.line(format!("%end{i} = load %S{id}, ptr %env{i}"));
                self.line(format!("call void @destroy.{id}(%S{id} %end{i})"));
            }
        }
        self.line(format!("ret {ret} {value}"));
        self.out.push_str("}\n");
    }

    pub(super) fn c_invoke(&mut self, m: &Mir, args: &[Operand], ret: Ty) -> String {
        let callee = self.operand(m, args[0]).1;
        let args = args[1..]
            .iter()
            .map(|&arg| {
                let value = self.operand(m, arg).1;
                format!("{} {value}", arg.ty(m).c_param(self.types))
            })
            .collect::<Vec<_>>()
            .join(", ");
        let call = format!("call {} {callee}({args})", ret.c_return(self.types));
        if ret == Ty::Unit {
            self.line(call);
            "0".into()
        } else {
            let value = self.instruction(call);
            self.foreign_in(ret, &value);
            value
        }
    }
}
