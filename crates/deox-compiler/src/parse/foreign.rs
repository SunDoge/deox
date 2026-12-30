use super::*;

impl Parser<'_> {
    pub(super) fn has_link_name(&self) -> bool {
        self.at("#")
            && self
                .tokens
                .get(self.pos + 2)
                .is_some_and(|t| t.text == "link_name")
    }

    fn link_name(&mut self) -> Result<Option<String>> {
        if !self.has_link_name() {
            return Ok(None);
        }
        for token in ["#", "[", "link_name", "("] {
            self.need(token)?;
        }
        let token = self.cur();
        let Some(name) = token
            .text
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .filter(|s| {
                !s.is_empty()
                    && s.bytes().enumerate().all(|(i, c)| {
                        c == b'_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit())
                    })
            })
        else {
            return Err(token
                .span
                .error("E0504 link_name expects a C identifier in quotes"));
        };
        self.pos += 1;
        self.need(")")?;
        self.need("]")?;
        Ok(Some(name.to_owned()))
    }

    pub(super) fn foreign(&mut self, functions: &mut Vec<Function>, standard: bool) -> Result<()> {
        let alias = self.link_name()?;
        self.need("extern")?;
        self.eat("\"C\"");
        if !self.eat("{") {
            return self.foreign_item(functions, standard, alias);
        }
        if alias.is_some() {
            return Err(self
                .cur()
                .span
                .error("E0504 put link_name on individual imports"));
        }
        while !self.eat("}") {
            let alias = self.link_name()?;
            self.foreign_item(functions, standard, alias)?;
        }
        Ok(())
    }

    fn foreign_item(
        &mut self,
        functions: &mut Vec<Function>,
        standard: bool,
        alias: Option<String>,
    ) -> Result<()> {
        let span = self.cur().span;
        if self.eat("type") {
            if alias.is_some() {
                return Err(span.error("E0504 link_name requires an imported function"));
            }
            self.name()?;
            return self.terminator();
        }
        self.need("fn")?;
        let name = self.name()?;
        let symbol = alias
            .as_deref()
            .unwrap_or_else(|| name.0.rsplit('$').next().unwrap());
        if symbol == "main" || name.0 == "main" {
            return Err(span.error("E0504 cannot import main"));
        }
        let (params, ret) = self.signature(None, false, true, None)?;
        self.terminator()?;
        if standard {
            self.types.system_imports.insert(name.0.clone());
        }
        if name.0 != symbol {
            self.types
                .link_names
                .insert(name.0.clone(), symbol.to_owned());
        }
        self.types.imports.insert(name.0.clone());
        self.types.externals.insert(name.0.clone());
        functions.push(Function {
            trailing: false,
            site: None,
            constant: false,
            attrs: vec![],
            name,
            params,
            ret,
            generics: std::mem::take(&mut self.generics),
            body: Block {
                stmts: vec![],
                tail: None,
                end: span,
            },
        });
        Ok(())
    }
}
