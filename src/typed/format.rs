use super::*;
use crate::format::{Sink, Style};

type Statements = Vec<Stmt<Local, Def, Ty>>;

fn literal(span: Span, v: Value) -> ExprT {
    Expr {
        span,
        info: v.ty(),
        kind: Kind::Lit(v),
    }
}
fn builtin(span: Span, info: Ty, op: Builtin, args: Vec<ExprT>) -> ExprT {
    Expr {
        span,
        info,
        kind: Kind::Builtin(op, args),
    }
}

impl Checker<'_> {
    fn fmt_call(&mut self, name: &str, args: Vec<ExprT>, span: Span) -> Result<ExprT> {
        // The format expansion is a caller inside the respective std module.
        let def = self
            .defs
            .get(name)
            .ok_or_else(|| span.error(format!("E1302 missing helper {name}")))?;
        self.call(Name(name.into(), def.span), args, vec![], span, false, None)
    }
    fn fmt_local(&mut self, stmts: &mut Statements, value: ExprT, mutable: bool) -> ExprT {
        let id = Local(self.locals.len());
        self.locals.push(value.info);
        let read = Expr {
            span: value.span,
            info: value.info,
            kind: Kind::Read(id),
        };
        stmts.push(Stmt::Let(id, mutable, value));
        read
    }
    fn fmt_buffer(&mut self, stmts: &mut Statements, span: Span, len: u32) -> ExprT {
        let array = Ty::Array(self.types.intern(Ty::U8), Length::Fixed(len.into()));
        self.fmt_local(
            stmts,
            builtin(
                span,
                array,
                Builtin::Repeat(len),
                vec![literal(span, Value::Byte(0))],
            ),
            true,
        )
    }
    fn fmt_reference(&self, value: ExprT) -> ExprT {
        let span = value.span;
        if matches!(value.info, Ty::Ref(_, true)) {
            builtin(span, value.info, Builtin::Reborrow(true), vec![value])
        } else {
            builtin(
                span,
                Ty::Ref(self.types.intern(value.info), true),
                Builtin::Borrow(true),
                vec![value],
            )
        }
    }
    fn fmt_arg(
        &mut self,
        mut arg: ExprT,
        style: Style,
        stmts: &mut Statements,
        scratch: &mut Option<ExprT>,
    ) -> Result<ExprT> {
        let span = arg.span;
        let bytes = Ty::Slice(self.types.intern(Ty::U8), false);
        let base = if let Ty::Ref(i, _) = arg.info {
            self.types.elem(i)
        } else {
            arg.info
        };
        if style == Style::Display && self.types.storage_of(base) == Some(Storage::String) {
            // A temporary owner must stay alive until the corresponding put.
            if !matches!(arg.kind, Kind::Read(_) | Kind::Field(..)) && arg.info == base {
                arg = self.fmt_local(stmts, arg, false);
            }
            self.auto_borrow(&mut arg, Ty::Ref(self.types.intern(base), false))?;
            let view = builtin(
                span,
                bytes,
                Builtin::Heap(Heap::View(false), Ty::Unit),
                vec![arg],
            );
            return Ok(self.fmt_local(stmts, view, false));
        }
        if matches!(arg.info, Ty::Ref(..)) && self.types.copy(base) {
            arg = builtin(span, base, Builtin::Load, vec![arg]);
        }
        if style == Style::Display && base == bytes {
            return Ok(self.fmt_local(stmts, arg, false));
        }
        // Capture values left-to-right before writing anything. This also
        // makes calls in arguments run exactly once, even for signed minima.
        let arg = self.fmt_local(stmts, arg, false);
        if style == Style::Display && base == Ty::Bool {
            return self.fmt_call("std$render$boolean", vec![arg], span);
        }
        if !base.numeric()
            || matches!(style, Style::Fixed(_)) && !base.float()
            || matches!(style, Style::Radix(..)) && !base.integer()
        {
            return Err(span.error(format!(
                "E1302 incompatible format {:?} for {}",
                style,
                self.types.show(base)
            )));
        }
        let buf = scratch.get_or_insert_with(|| self.fmt_buffer(stmts, span, 384));
        let buffer = self.fmt_reference(buf.clone());
        if base.float() {
            let places = if let Style::Fixed(p) = style {
                p as i32
            } else {
                -1
            };
            let value = builtin(span, Ty::F64, Builtin::Cast(Ty::F64), vec![arg]);
            return self.fmt_call(
                "std$render$decimal",
                vec![
                    buffer,
                    value,
                    literal(span, Value::Int(places)),
                    literal(span, Value::Bool(base == Ty::F32)),
                ],
                span,
            );
        }
        let (radix, upper) = if let Style::Radix(r, u) = style {
            (r, u)
        } else {
            (10, false)
        };
        let (name, wide) = if base.signed() {
            ("std$render$signed", Ty::I64)
        } else {
            ("std$render$integer", Ty::U64)
        };
        let value = builtin(span, wide, Builtin::Cast(wide), vec![arg]);
        self.fmt_call(
            name,
            vec![
                buffer,
                value,
                literal(span, Value::Wide(radix)),
                literal(span, Value::Bool(upper)),
            ],
            span,
        )
    }
    pub(super) fn format(
        &mut self,
        sink: Sink,
        args: Vec<Expr<Name, Name, Height>>,
        span: Span,
    ) -> Result<ExprT> {
        if let Sink::Stream(fd) = sink
            && args.len() == 1
            && matches!(args[0].kind, Kind::Builtin(Builtin::Text(_), _))
        {
            let text = self.expr(args.into_iter().next().unwrap())?;
            return self.fmt_call(
                "std$io$send",
                vec![literal(span, Value::Int(fd)), text],
                span,
            );
        }
        let mut args = args.into_iter();
        let mut stmts = vec![];
        let init = match sink {
            Sink::Stream(fd) => {
                self.fmt_call("std$io$start", vec![literal(span, Value::Int(fd))], span)?
            }
            Sink::String => self.fmt_call("std$fmt$start", vec![], span)?,
            Sink::StringIn => {
                let a = self.expr(args.next().unwrap())?;
                self.fmt_call("std$fmt$start_in", vec![a], span)?
            }
            Sink::Append => {
                let mut dest = self.expr(args.next().unwrap())?;
                if !matches!(dest.info,Ty::Ref(i,true) if self.types.storage_of(self.types.elem(i))==Some(Storage::String))
                {
                    return Err(dest.span.error("E1302 fmt.write requires &mut String"));
                }
                let ty = dest.info;
                self.auto_borrow(&mut dest, ty)?;
                dest
            }
        };
        let out = self.fmt_local(&mut stmts, init, true);
        let stream = matches!(sink, Sink::Stream(_));
        let buffer = stream.then(|| self.fmt_buffer(&mut stmts, span, 512));
        let put = if stream { "std$io$put" } else { "std$fmt$put" };
        let mut scratch = None;
        let mut pieces = vec![];
        let mut stage = false;
        for piece in args {
            let data = if let Kind::Builtin(Builtin::Show(style), mut arg) = piece.kind {
                let arg = self.project(arg.pop().unwrap(), true)?;
                let data = self.fmt_arg(arg, style, &mut stmts, &mut scratch)?;
                // An earlier append can invalidate a slice into the very
                // string being extended. Stage only this multi-piece case.
                stage |= sink == Sink::Append
                    && !pieces.is_empty()
                    && matches!(data.kind, Kind::Read(_));
                data
            } else {
                self.expr(piece)?
            };
            pieces.push(data);
        }
        let target = if stage {
            let tmp =
                self.fmt_call("std$fmt$stage", vec![self.fmt_reference(out.clone())], span)?;
            self.fmt_local(&mut stmts, tmp, true)
        } else {
            out.clone()
        };
        for data in pieces {
            let mut params = vec![self.fmt_reference(target.clone())];
            if let Some(v) = &buffer {
                params.push(self.fmt_reference(v.clone()));
            }
            params.push(data);
            stmts.push(Stmt::Discard(self.fmt_call(put, params, span)?));
        }
        let tail = if let Some(buffer) = buffer {
            self.fmt_call(
                "std$io$finish",
                vec![self.fmt_reference(out), self.fmt_reference(buffer)],
                span,
            )?
        } else if stage {
            self.fmt_call(
                "std$fmt$finish",
                vec![self.fmt_reference(out), target],
                span,
            )?
        } else if sink == Sink::Append {
            literal(span, Value::Unit)
        } else {
            out
        };
        Ok(Expr {
            span,
            info: tail.info,
            kind: Kind::Inline(Block {
                stmts,
                tail: Some(Box::new(tail)),
                end: span,
            }),
        })
    }
}
