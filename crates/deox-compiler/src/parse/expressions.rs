use super::*;

pub(super) fn node(kind: Kind<Name, Name, Height>, span: Span, info: usize) -> Ast {
    Expr { kind, span, info }
}
pub(super) fn literal(v: Value, span: Span) -> Ast {
    node(Kind::Lit(v), span, 1)
}
pub(super) fn tail(e: Ast) -> Block<Name, Name, Height> {
    Block {
        stmts: vec![],
        end: e.span,
        tail: Some(Box::new(e)),
    }
}
pub(super) fn decimal(tok: Token) -> Result<Option<Kind<Name, Name, Height>>> {
    let text = tok.text;
    if text.starts_with("0x") || text.starts_with("0b") || text.starts_with("0o") {
        return Ok(None);
    }
    let (raw, ty) = if let Some(raw) = text.strip_suffix("f32") {
        (raw, Some(Ty::F32))
    } else if let Some(raw) = text.strip_suffix("f64") {
        (raw, Some(Ty::F64))
    } else if !text.ends_with("size") && text.contains(['.', 'e', 'E']) {
        (text, None)
    } else {
        return Ok(None);
    };
    let raw = raw.replace('_', "");
    let err = || {
        tok.span
            .error("E0003 invalid floating-point literal or overflow")
    };
    let d = raw.parse::<f64>().map_err(|_| err())?;
    if !d.is_finite() {
        return Err(err());
    }
    // Parse at both widths to avoid double rounding contextual f32 literals.
    let single = raw.parse::<f32>().map_err(|_| err())?;
    Ok(Some(match ty {
        Some(Ty::F32) if !single.is_finite() => return Err(err()),
        Some(Ty::F32) => Kind::Lit(Value::F32(single.to_bits())),
        Some(Ty::F64) => Kind::Lit(Value::F64(d.to_bits())),
        _ => Kind::Builtin(Builtin::Decimal(d.to_bits(), single.to_bits()), vec![]),
    }))
}

pub(super) fn number(tok: Token) -> Result<(u64, Option<Ty>)> {
    let mut s = tok.text;
    let mut ty = None;
    for (suffix, t) in [
        ("usize", Ty::Usize),
        ("isize", Ty::Isize),
        ("i8", Ty::I8),
        ("u16", Ty::U16),
        ("i16", Ty::I16),
        ("i32", Ty::I32),
        ("i64", Ty::I64),
        ("u32", Ty::U32),
        ("u64", Ty::U64),
        ("u8", Ty::U8),
    ] {
        if let Some(raw) = s.strip_suffix(suffix) {
            s = raw;
            ty = Some(t);
            break;
        }
    }
    let (base, digits) = if let Some(s) = s.strip_prefix("0x") {
        (16, s)
    } else if let Some(s) = s.strip_prefix("0b") {
        (2, s)
    } else if let Some(s) = s.strip_prefix("0o") {
        (8, s)
    } else {
        (10, s)
    };
    let digits = if digits.contains('_') {
        std::borrow::Cow::Owned(digits.replace('_', ""))
    } else {
        std::borrow::Cow::Borrowed(digits)
    };
    let value = u64::from_str_radix(&digits, base)
        .map_err(|_| tok.span.error("E0003 invalid integer literal or overflow"))?;
    Ok((value, ty))
}
impl Parser<'_> {
    pub(super) fn adjacent(&self, a: &str, b: &str) -> bool {
        self.at(a)
            && self
                .tokens
                .get(self.pos + 1)
                .is_some_and(|t| t.text == b && t.span.start == self.cur().span.end)
    }
    pub(super) fn infix(&self) -> Option<(&'static str, Op, u8, usize)> {
        if self.adjacent(">", ">") {
            if self.tokens.get(self.pos + 2).is_some_and(|t| t.text == "=") {
                return None;
            }
            return Some((">>", Op::Shr, 8, 2));
        }
        for (a, b, name, op, bp) in [
            ("<", "<", "<<", Op::Shl, 8),
            (">", "=", ">=", Op::Ge, 3),
            ("&", "&", "&&", Op::BitAnd, 2),
            ("|", "|", "||", Op::BitOr, 1),
        ] {
            if self.adjacent(a, b) {
                return Some((name, op, bp, 2));
            }
        }
        let token = self.cur();
        Some(match token.text {
            "*" => ("*", Op::Mul, 10, 1),
            "/" => ("/", Op::Div, 10, 1),
            "%" => ("%", Op::Rem, 10, 1),
            "+" => ("+", Op::Add, 9, 1),
            "-" => ("-", Op::Sub, 9, 1),
            "&" => ("&", Op::BitAnd, 6, 1),
            "^" => ("^", Op::Xor, 5, 1),
            "|" => ("|", Op::BitOr, 4, 1),
            "<" => ("<", Op::Lt, 3, 1),
            "<=" => ("<=", Op::Le, 3, 1),
            ">" => (">", Op::Gt, 3, 1),
            "==" => ("==", Op::Eq, 3, 1),
            "!=" => ("!=", Op::Eq, 3, 1),
            // A local item named `is` may already carry a module prefix.
            // Only a bare spelling in infix position is the operator.
            name if (name == "is" || name.ends_with("$is"))
                && !self.types.visibility.qualified.contains(&token.span.start) =>
            {
                ("is", Op::Eq, 3, 1)
            }
            _ => return None,
        })
    }
    pub(super) fn assignment_op(&mut self) -> Option<Option<Op>> {
        let op = match self.cur().text {
            "=" => None,
            "+=" => Some(Op::Add),
            "-=" => Some(Op::Sub),
            "*=" => Some(Op::Mul),
            "/=" => Some(Op::Div),
            "%=" => Some(Op::Rem),
            "&=" => Some(Op::BitAnd),
            "|=" => Some(Op::BitOr),
            "^=" => Some(Op::Xor),
            "<<=" => Some(Op::Shl),
            ">" if self.adjacent(">", ">")
                && self.tokens.get(self.pos + 2).is_some_and(|t| t.text == "=") =>
            {
                self.pos += 2;
                Some(Op::Shr)
            }
            _ => return None,
        };
        self.pos += 1;
        Some(op)
    }
    pub(super) fn assignment(
        &mut self,
        e: Ast,
        d: usize,
        op: Option<Op>,
    ) -> Result<Stmt<Name, Name, Height>> {
        let rhs = self.expr(0, d)?;
        let span = e.span;
        let h = 1 + e.info.max(rhs.info);
        if let Kind::Read(n) = &e.kind {
            return Ok(Stmt::Set(
                n.clone(),
                if let Some(op) = op {
                    node(Kind::Binary(op, Box::new(e), Box::new(rhs)), span, h)
                } else {
                    rhs
                },
            ));
        }
        let ptr = match e.kind {
            Kind::Builtin(Builtin::Load, mut args) => args.remove(0),
            Kind::Builtin(Builtin::Index, args) => {
                node(Kind::Builtin(Builtin::IndexRef(true), args), span, h)
            }
            Kind::Field(..) => node(Kind::Builtin(Builtin::Borrow(true), vec![e]), span, h),
            _ => return Err(span.error("E0002 invalid assignment target")),
        };
        Ok(Stmt::Discard(node(
            Kind::Builtin(op.map_or(Builtin::Store, Builtin::Update), vec![ptr, rhs]),
            span,
            h,
        )))
    }
}

impl Parser<'_> {
    pub(super) fn pattern(&mut self) -> Result<(Name, Option<Name>, bool)> {
        if self.at(".") {
            return Err(self
                .cur()
                .span
                .error("E0501 qualify variants with 'Enum::Variant'"));
        }
        let mut name = self.name()?;
        if self.eat("::") {
            name.0 = format!("{}::{}", name.0, self.name()?.0)
        } else if name.0 != "_" {
            return Err(name.1.error("E0501 qualify patterns with 'Enum::Variant'"));
        }
        let mut borrow = false;
        let binding = if self.eat("(") {
            borrow = self.eat("ref");
            let n = self.name()?;
            self.need(")")?;
            Some(n)
        } else {
            None
        };
        Ok((name, binding, borrow))
    }

    pub(super) fn is_patterns(&mut self) -> Result<Vec<VariantTest>> {
        let grouped = self.eat("(");
        let mut patterns = vec![];
        loop {
            if grouped && self.at(")") {
                return Err(self.cur().span.error("E0501 expected an enum pattern"));
            }
            let (name, binding, borrow) = self.pattern()?;
            if name.0 == "_" {
                return Err(name.1.error("E0501 expected 'Enum::Variant' after 'is'"));
            }
            if let Some(n) = &binding
                && (borrow || n.0 != "_")
            {
                return Err(n
                    .1
                    .error("E0501 'is' cannot bind variables, use (_) or 'if let'"));
            }
            patterns.push(VariantTest {
                name,
                payload: binding.is_some(),
                index: 0,
            });
            if grouped && self.adjacent("|", "|") {
                return Err(self
                    .cur()
                    .span
                    .error("E0501 separate 'is' patterns with a single '|'"));
            }
            if !grouped || !self.eat("|") {
                break;
            }
        }
        if grouped {
            self.need(")")?;
        }
        if self.at("|") && !self.adjacent("|", "|") {
            return Err(self
                .cur()
                .span
                .error("E0501 enclose multiple 'is' patterns in parentheses"));
        }
        Ok(patterns)
    }

    pub(super) fn pattern_test(&mut self, d: usize, decl: bool) -> Result<(Option<Name>, Ast)> {
        let (name, binding, borrow) = self.pattern()?;
        if decl && borrow {
            return Err(name.1.error("E0503 use if let for borrowed patterns"));
        }
        self.need("=")?;
        let value = self.expr_mode(0, d + 1, ExprMode::BeforeBlock)?;
        let yes = if decl {
            let x = binding
                .clone()
                .filter(|n| n.0 != "_")
                .ok_or_else(|| name.1.error("E0501 let else requires a binding"))?;
            tail(node(Kind::Read(x), name.1, 1))
        } else {
            self.block(d + 1)?
        };
        let no = if decl || self.at("else") {
            self.need("else")?;
            self.block(d + 1)?
        } else {
            Block {
                stmts: vec![],
                tail: None,
                end: yes.end,
            }
        };
        let span = name.1.to(no.end);
        let height = 1 + value.info.max(block_height(&yes)).max(block_height(&no));
        let fallback = Name(if decl { "$diverge" } else { "$else" }.into(), no.end);
        let arms = vec![
            Arm {
                name,
                binding: binding.clone(),
                index: 0,
                borrow,
                body: yes,
            },
            Arm {
                name: fallback,
                binding: None,
                index: 0,
                borrow: false,
                body: no,
            },
        ];
        Ok((
            binding,
            node(Kind::Match(Box::new(value), arms), span, height),
        ))
    }

    pub(super) fn for_loop(&mut self, d: usize, span: Span) -> Result<Ast> {
        let names = if self.eat("(") {
            let i = self.name()?;
            self.need(",")?;
            let x = self.name()?;
            self.need(")")?;
            vec![i, x]
        } else {
            vec![self.name()?]
        };
        self.need("in")?;
        let mut source = self.expr_mode(0, d + 1, ExprMode::BeforeBlock)?;
        if names.len() == 2 {
            let Kind::Call(n, mut args, _) = source.kind else {
                return Err(span.error("E0205 expected .enumerate()"));
            };
            if n.0 != ".enumerate" || args.len() != 1 {
                return Err(span.error("E0205 expected .enumerate()"));
            }
            source = args.remove(0);
        }
        let mut args = vec![source];
        let inclusive = self.at("..=");
        if self.eat("..") || self.eat("..=") {
            args.push(self.expr_mode(0, d + 1, ExprMode::BeforeBlock)?);
        }
        let body = self.block(d + 1)?;
        let end = body.end;
        args.push(node(Kind::Lambda(names, body), span, 1));
        Ok(node(
            Kind::Builtin(Builtin::For(inclusive), args),
            span.to(end),
            1,
        ))
    }
}
