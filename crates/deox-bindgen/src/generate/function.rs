use super::*;
use deox_abi::Function;

// A borrowed slice is one parameter here. The Deox C backend expands it to
// (data, len), and expands a callable to (environment, trampoline).
#[derive(Default)]
struct Call {
    params: Vec<String>,
    args: Vec<String>,
    body: String,
    guards: BTreeSet<String>,
}
impl Call {
    fn pass(&mut self, ty: impl Into<String>, arg: impl Into<String>) {
        self.params.push(ty.into());
        self.args.push(arg.into());
    }
    fn invoke(&mut self, sym: &str, target: &str) {
        writeln!(
            self.body,
            "    let {target}={sym}({});",
            self.args.join(", ")
        )
        .unwrap();
        self.args.clear();
        self.params.clear();
    }
}

fn view(n: &str, mutable: bool) -> String {
    format!("&{}{n}", if mutable { "mut " } else { "" })
}

impl Generator<'_> {
    fn input(&self, ty: &Ty, arg: &str, asynchronous: bool, call: &mut Call) -> Result<String> {
        let dep = match ty {
            Ty::Ref(n, _) | Ty::Slice(n, _) | Ty::Named(n) | Ty::Vec(n) | Ty::Arc(n) => Some(n),
            _ => None,
        };
        if let Some(n) = dep {
            self.dependencies(n, &mut call.guards)?;
        }
        if asynchronous && matches!(ty, Ty::Ref(..) | Ty::Slice(..) | Ty::Str | Ty::Callback(..)) {
            return UnsupportedSnafu {
                reason: "async inputs must be owned",
            }
            .fail();
        }
        let t = match ty {
            Ty::Scalar(n) if scalar(n) => n.clone(),
            Ty::Named(n) => {
                match self.definition(n)?.item {
                    Item::Record(_) => call.pass(format!("&{n}"), format!("&{arg}")),
                    Item::Enum(_) => call.pass("u32", format!("dx_encode_{n}({arg})")),
                    _ => {
                        return UnsupportedSnafu {
                            reason: "pass opaque structs by reference",
                        }
                        .fail();
                    }
                }
                return Ok(n.clone());
            }
            Ty::Ref(n, m) => {
                let ty = view(n, *m);
                if !scalar(n)
                    && matches!(self.definition(n)?.item, Item::Resource | Item::Interface)
                {
                    call.pass("u64", format!("{arg}.handle"));
                    return Ok(ty);
                }
                self.plain(n)?;
                ty
            }
            Ty::Slice(n, m) => {
                self.plain(n)?;
                view(&format!("[{n}]"), *m)
            }
            Ty::Str => "&[u8]".into(),
            Ty::Vec(n) => {
                self.plain(n)?;
                if asynchronous {
                    call.pass(format!("&[{n}]"), format!("{arg}.as_slice()"));
                    return Ok(format!("dx_mem::Vec<{n}>"));
                }
                format!("&[{n}]")
            }
            Ty::String => {
                if asynchronous {
                    call.pass("&[u8]", format!("{arg}.as_bytes()"));
                    return Ok("dx_mem::String".into());
                }
                "&[u8]".into()
            }
            Ty::Arc(n) => {
                call.pass("u64", format!("{arg}.handle"));
                return Ok(format!("{}Shared{n}", if asynchronous { "" } else { "&" }));
            }
            Ty::Callback(input, result, m)
                if input.iter().all(|t| scalar(t)) && (result == "()" || scalar(result)) =>
            {
                format!(
                    "impl Fn{}({})->{result}",
                    if *m { "Mut" } else { "" },
                    input.join(", ")
                )
            }
            _ => {
                return UnsupportedSnafu {
                    reason: format!("input {ty:?}"),
                }
                .fail();
            }
        };
        call.pass(&t, arg);
        Ok(t)
    }

    fn buffer(&mut self, sym: &str, slot: &str, elem: &str, text: bool) -> Result<String> {
        self.plain(elem)?;
        let raw = format!("{sym}_{slot}");
        let helper = format!("dx_buffer_{raw}");
        self.external(&format!("{raw}_len"), &["u64"], "usize")?;
        self.external(
            &format!("{raw}_read"),
            &["u64", &format!("&mut [{elem}]")],
            "u32",
        )?;
        let (ret, convert) = if text {
            ("dx_mem::String".into(), "dx_mem::string(data.as_slice())")
        } else {
            (format!("dx_mem::Vec<{elem}>"), "data")
        };
        let zero = self.zero(elem, 0)?;
        self.helpers.entry(helper.clone()).or_insert_with(|| {
            format!(
                "
fn {helper}(id:u64)->{ret} {{
    let n={raw}_len(id);
    assert(n!=~0usize);
    let mut data=dx_mem::vec::<{elem}>();
    data.reserve(n);
    while data.len()<n {{data.push({zero});}}
    assert({raw}_read(id, data.as_mut_slice())==0);
    {convert}
}}
"
            )
        });
        Ok(format!("{helper}({slot})"))
    }

    // Success and error have independent initialized slots. Only decode the
    // selected one, so an inactive branch never owns an object or allocation.
    fn output(
        &mut self,
        t: &Ty,
        sym: &str,
        slot: &str,
        call: &mut Call,
    ) -> Result<(String, String)> {
        let (high, wire, value) = match t {
            Ty::Unit => return Ok(("()".into(), "()".into())),
            Ty::Scalar(n) if scalar(n) => (n.clone(), n.as_str(), slot.to_owned()),
            Ty::Named(n) => {
                self.dependencies(n, &mut call.guards)?;
                match self.definition(n)?.item {
                    Item::Record(_) => (n.clone(), n.as_str(), slot.to_owned()),
                    Item::Enum(_) => (n.clone(), "u32", format!("dx_decode_{n}({slot})")),
                    Item::Resource => (n.clone(), "u64", format!("{n}({slot})")),
                    _ => {
                        return UnsupportedSnafu {
                            reason: "trait output requires Box<dyn Trait>",
                        }
                        .fail();
                    }
                }
            }
            Ty::String => (
                "dx_mem::String".into(),
                "u64",
                self.buffer(sym, slot, "u8", true)?,
            ),
            Ty::Vec(n) => {
                self.dependencies(n, &mut call.guards)?;
                (
                    format!("dx_mem::Vec<{n}>"),
                    "u64",
                    self.buffer(sym, slot, n, false)?,
                )
            }
            Ty::Dynamic(n) => {
                self.dependencies(n, &mut call.guards)?;
                ensure!(
                    matches!(self.definition(n)?.item, Item::Interface),
                    UnsupportedSnafu {
                        reason: "Box<dyn Trait> requires an exported trait"
                    }
                );
                (n.clone(), "u64", format!("{n}({slot})"))
            }
            Ty::Arc(n) => {
                self.dependencies(n, &mut call.guards)?;
                (format!("Shared{n}"), "u64", format!("Shared{n}({slot})"))
            }
            _ => {
                return UnsupportedSnafu {
                    reason: format!("output {t:?}"),
                }
                .fail();
            }
        };
        writeln!(call.body, "    let mut {slot}={};", self.zero(wire, 0)?).unwrap();
        call.pass(format!("&mut {wire}"), format!("&mut {slot}"));
        Ok((high, value))
    }

    fn finish(
        &mut self,
        call: &mut Call,
        sym: &str,
        ty: &Ty,
        asynchronous: bool,
    ) -> Result<String> {
        if asynchronous {
            self.external(sym, &call.params, "u64")?;
            call.invoke(sym, "request");
            call.body
                .push_str("    let token=dx_task::join(dx_task::from_host(request)).await;\n");
            call.pass("i64", "token");
        }
        self.complete(call, sym, ty, asynchronous)
    }

    fn complete(
        &mut self,
        call: &mut Call,
        sym: &str,
        ty: &Ty,
        asynchronous: bool,
    ) -> Result<String> {
        let (ok_ty, ok) = self.output(
            match ty {
                Ty::Result(t, _) | Ty::Option(t) => t,
                t => t,
            },
            sym,
            "out",
            call,
        )?;
        let (ret, result) = match ty {
            Ty::Option(_) => (
                format!("dx_core::Option<{ok_ty}>"),
                format!(
                    "    assert(status<=1);\n    if status==0 {{dx_core::Option::<{ok_ty}>::Some({ok})}} else {{dx_core::Option::<{ok_ty}>::None()}}"
                ),
            ),
            Ty::Result(_, error) => {
                let (err_ty, err) = self.output(error, sym, "error", call)?;
                let base = format!("dx_core::Result::<{ok_ty},{err_ty}>");
                (
                    format!("dx_core::Result<{ok_ty},{err_ty}>"),
                    format!(
                        "    assert(status<=1);\n    if status==0 {{{base}::Ok({ok})}} else {{{base}::Err({err})}}"
                    ),
                )
            }
            _ => (
                ok_ty,
                format!("    assert(status==0);\n    {ok}")
                    .trim_end()
                    .to_owned(),
            ),
        };
        let raw = if asynchronous {
            format!("{sym}_finish")
        } else {
            sym.into()
        };
        self.external(&raw, &call.params, "u32")?;
        call.invoke(&raw, "status");
        writeln!(call.body, "{result}").unwrap();
        Ok(ret)
    }

    fn emit(
        &mut self,
        name: &str,
        owner: Option<&str>,
        params: &[String],
        ret: &str,
        call: Call,
        asynchronous: bool,
    ) {
        let prefix = if asynchronous { "async " } else { "" };
        self.code.push('\n');
        if let Some(n) = owner {
            writeln!(self.code, "impl {n} {{").unwrap();
        }
        writeln!(
            self.code,
            "pub {prefix}fn {name}({})->{ret} {{",
            params.join(", ")
        )
        .unwrap();
        for sym in call.guards {
            writeln!(
                self.code,
                "    assert({sym}_guard()=={});",
                deox_abi::VERSION
            )
            .unwrap();
        }
        self.code.push_str(&call.body);
        self.code.push_str("}\n");
        if owner.is_some() {
            self.code.push_str("}\n");
        }
    }

    fn stream(&mut self, api: &Export, call: &mut Call, item: &Ty) -> Result<String> {
        let sym = api.symbol();
        let Item::Function(f) = &api.item else {
            unreachable!()
        };
        ensure!(
            !f.asynchronous && f.receiver.is_none(),
            UnsupportedSnafu {
                reason: "stream needs a synchronous constructor"
            }
        );
        let mut n = f.owner.clone().unwrap_or_default();
        for part in api.name.split('_').filter(|s| !s.is_empty()) {
            n.push_str(&part[..1].to_ascii_uppercase());
            n.push_str(&part[1..]);
        }
        n.push_str("Stream");
        self.reserve(&n)?;
        self.handle(&n, &format!("{sym}_drop"))?;
        self.external(&sym, &call.params, "u64")?;
        call.invoke(&sym, "key");
        writeln!(call.body, "    assert(key!=0);\n    {n}(key)").unwrap();
        self.external(&format!("{sym}_next"), &["u64"], "u64")?;
        let mut next = Call::default();
        writeln!(next.body,"    let request={sym}_next(self.handle);\n    let token=dx_task::join(dx_task::from_host(request)).await;").unwrap();
        next.pass("i64", "token");
        let ret = self.complete(&mut next, &sym, &Ty::Option(Box::new(item.clone())), true)?;
        self.emit("next", Some(&n), &["&mut self".into()], &ret, next, true);
        Ok(n)
    }

    pub(super) fn function(&mut self, api: &Export, f: &Function, shared: bool) -> Result<()> {
        let sym = api.symbol();
        let mut call = Call::default();
        let mut params = vec![];
        let mut owner = f.owner.clone();
        if let Some(n) = &f.owner {
            let obj = self.definition(n)?;
            self.dependencies(n, &mut call.guards)?;
            if let Some(receiver) = f.receiver {
                let mutable = receiver == Receiver::Mutable;
                params.push(view("self", mutable));
                match obj.item {
                    Item::Record(_) if !f.asynchronous => call.pass(view(n, mutable), "self"),
                    Item::Resource | Item::Interface => call.pass("u64", "self.handle"),
                    _ => {
                        return UnsupportedSnafu {
                            reason: format!("unsupported receiver {n}"),
                        }
                        .fail();
                    }
                }
            }
            if shared {
                owner = Some(format!("Shared{n}"));
            }
        } else {
            ensure!(
                f.receiver.is_none(),
                UnsupportedSnafu {
                    reason: "receiver without owner"
                }
            );
        }
        for (i, t) in f.inputs.iter().enumerate() {
            let arg = format!("a{i}");
            let ty = self.input(t, &arg, f.asynchronous, &mut call)?;
            params.push(format!("{arg}: {ty}"));
        }
        let ret = if let Ty::Stream(item) = &f.output {
            self.stream(api, &mut call, item)?
        } else {
            self.finish(&mut call, &sym, &f.output, f.asynchronous)?
        };
        self.emit(
            &api.name,
            owner.as_deref(),
            &params,
            &ret,
            call,
            f.asynchronous,
        );
        Ok(())
    }
}
