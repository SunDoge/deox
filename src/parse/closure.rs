use super::*;

impl Parser<'_> {
    pub(super) fn callable(&mut self) -> Result<Callable> {
        let mutable = self.eat("FnMut");
        if !mutable {
            self.need("Fn")?;
        }
        let params = self.list(|p| p.ty())?;
        let ret = if self.eat("->") { self.ty()? } else { Ty::Unit };
        Ok(Callable {
            mutable,
            params,
            ret,
        })
    }

    // Only a list of captures followed by a pipe starts a closure. Other
    // bracketed expressions continue through the ordinary array parser.
    pub(super) fn closure_start(&self) -> bool {
        let mut i = self.pos + 1;
        let token = |i| self.tokens.get(i).map_or("", |t: &Token| t.text);
        while token(i) != "]" {
            if token(i) == "&" {
                i += 1;
            }
            if matches!(token(i), "move" | "mut") && !matches!(token(i + 1), "," | "]") {
                i += 1;
            }
            if !token(i).starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
                return false;
            }
            i += 1;
            match token(i) {
                "," => i += 1,
                "]" => break,
                _ => return false,
            }
        }
        if token(i + 1) != "|" || self.tokens[i + 1].newline {
            return false;
        }
        // An indexed call followed by boolean or bitwise OR is not a
        // trailing argument. Require a parameter list and a body opener.
        i += 2;
        let mut brackets = 0usize;
        while token(i) != "|" {
            match token(i) {
                "[" => brackets += 1,
                "]" if brackets > 0 => brackets -= 1,
                ";" if brackets > 0 => (),
                "" | "{" | "}" | ";" | "=" | "]" => return false,
                _ => (),
            }
            i += 1;
        }
        token(i) == "|" && matches!(token(i + 1), "{" | "->")
    }

    pub(super) fn closure(&mut self, span: Span, depth: usize) -> Result<Ast> {
        let mut captures = vec![];
        while !self.eat("]") {
            let mode = if self.eat("&") {
                Capture::Borrow(self.eat("mut"))
            } else if self.eat("mut") {
                Capture::Mutable
            } else if self.at("move") && !matches!(self.tokens[self.pos + 1].text, "," | "]") {
                self.pos += 1;
                Capture::Move
            } else {
                Capture::Copy
            };
            let name = self.name()?;
            captures.push((name, mode));
            if !self.eat(",") {
                self.need("]")?;
                break;
            }
        }
        self.need("|")?;
        let mut params = vec![];
        let mut names = vec![];
        while !self.eat("|") {
            names.push(self.name()?);
            params.push(if self.eat(":") { self.ty()? } else { Ty::Never });
            if !self.eat(",") {
                self.need("|")?;
                break;
            }
        }
        let result = if self.eat("->") {
            Some(self.ty()?)
        } else {
            None
        };
        let body = self.block(depth + 1)?;
        let height = 1 + block_height(&body);
        let id = self.names.len() + self.types.closures.len();
        self.types.closures.push(Closure {
            captures,
            params,
            result,
            generics: self.generics.len(),
            span,
            target: Default::default(),
        });
        let lambda = node(Kind::Lambda(names, body), span, height);
        Ok(node(
            Kind::Builtin(Builtin::Closure(id), vec![lambda]),
            span,
            height,
        ))
    }
}
