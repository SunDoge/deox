//! Type functions normalize to existing types. They never acquire a runtime ABI.
use super::*;
use crate::typed::ExprT;
use std::collections::HashMap;

enum Choice {
    Type(Ty),
    If(Box<ExprT>, Box<Choice>, Box<Choice>),
}

pub(super) struct TypeFn {
    params: Generics,
    body: Choice,
    instances: HashMap<Vec<Ty>, Ty>,
}

impl Parser<'_> {
    pub(super) fn type_function(&mut self) -> Result<bool> {
        let start = self.pos;
        self.eat("comptime");
        if !self.eat("fn") || self.tokens.get(self.pos + 1).is_none_or(|t| t.text != "(") {
            self.pos = start;
            return Ok(false);
        }
        let mut iter = self.tokens[self.pos + 2..]
            .iter()
            .skip_while(|t| t.text != ")");
        if iter.nth(2).is_none_or(|t| t.text != "type") {
            self.pos = start;
            return Ok(false);
        }
        let name = self.name()?;
        if self.names.contains(&name.0.as_str())
            || self.aliases.contains_key(name.0.as_str())
            || self.type_fns.contains_key(&name.0)
        {
            return Err(name.1.error("E0107 duplicate type function"));
        }
        self.list(|p| {
            p.need("comptime")?;
            let name = p.name()?;
            if p.generics.iter().any(|g| g.name.0 == name.0) {
                return Err(name.1.error("E0401 duplicate type parameter"));
            }
            p.need(":")?;
            let value = if p.eat("type") {
                None
            } else {
                let ty = scalar(p.cur())?;
                p.pos += 1;
                Some(ty)
            };
            p.generics.push(Generic {
                name,
                bounds: vec![],
                value,
            });
            Ok(())
        })?;
        self.need("->")?;
        self.need("type")?;
        let body = self.choice(0)?;
        self.type_fns.insert(
            name.0,
            TypeFn {
                params: self.generics.clone(),
                body,
                instances: HashMap::new(),
            },
        );
        Ok(true)
    }

    fn choice(&mut self, depth: usize) -> Result<Choice> {
        if depth >= 64 {
            return Err(self.cur().span.error("E0603 type function nesting limit"));
        }
        self.need("{")?;
        let choice = if self.eat("comptime") {
            self.need("if")?;
            let cond = self.expr_mode(0, 0, ExprMode::BeforeBlock)?;
            let predicate = crate::typed::predicate(cond, &self.generics, &self.types)?;
            let yes = self.choice(depth + 1)?;
            self.need("else")?;
            let no = self.choice(depth + 1)?;
            Choice::If(Box::new(predicate), Box::new(yes), Box::new(no))
        } else {
            Choice::Type(self.ty()?)
        };
        self.need("}")?;
        Ok(choice)
    }

    pub(super) fn type_call(&mut self, d: usize) -> Result<Ty> {
        let token = self.cur();
        self.pos += 1;
        let args = self.list(|p| p.argument(d))?;
        let f = self.type_fns.get_mut(token.text).unwrap();
        if f.params.len() != args.len() {
            return Err(token.span.error("E0604 type function argument count"));
        }
        let args = args
            .into_iter()
            .zip(&f.params)
            .map(|(arg, param)| {
                let ty = arg.immediate(param.value, self.types.layout(), token.span)?;
                ty.check_kind(param.value, &self.generics, token.span)?;
                Ok(ty)
            })
            .collect::<Result<Vec<_>>>()?;
        if let Some(t) = f.instances.get(&args) {
            return Ok(*t);
        }
        let mut branch = &f.body;
        loop {
            match branch {
                Choice::Type(t) => {
                    let ty = self.types.subst(*t, &args);
                    if !self.types.bounded(ty, &mut 8192, 0) {
                        return Err(token.span.error("E0603 type function expansion limit"));
                    }
                    f.instances.insert(args, ty);
                    return Ok(ty);
                }
                Choice::If(condition, yes, no) => {
                    if args.iter().any(|t| self.types.free(*t)) {
                        return Err(token
                            .span
                            .error("E0604 conditional type function requires concrete arguments"));
                    }
                    let result = self.ct.constant(&self.types, &[], &[], &args, condition)?;
                    branch = if result == Value::Bool(true) { yes } else { no }
                }
            }
        }
    }
}
