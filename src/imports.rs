//! Optional named imports for the flat declaration space. A name mentioned in
//! this file can trigger a module load. Bare mod/dep still supply implicit
//! implementations and transitive declarations unconditionally.
use crate::lex::Token;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct Imports<'a> {
    pub names: HashMap<&'a str, Vec<&'a str>>,
    pub used: HashSet<&'a str>,
}
fn identifier(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
}

impl<'a> Imports<'a> {
    pub fn scan(tokens: &[Token<'a>], text: &mut String, base: usize) -> Result<Self, String> {
        let mut imports = Self::default();
        if !tokens.iter().any(|t| t.text == "use") {
            return Ok(imports);
        }
        let at = |i: usize| tokens.get(i).map_or("", |t| t.text);
        let mut declared = HashSet::new();
        let mut owners = HashMap::new();
        let mut i = 0;
        let mut depth = 0usize;
        while i < tokens.len() {
            match at(i) {
                "mod" | "dep" if depth == 0 && at(i + 2) == ";" => {
                    declared.insert(at(i + 1));
                    i += 3;
                    continue;
                }
                "use" if depth == 0 && at(i + 2) == "::" => {
                    let start = i;
                    let module = at(i + 1);
                    i += 3;
                    let list = at(i) == "{";
                    if list {
                        i += 1;
                    }
                    loop {
                        let symbol = at(i);
                        if !identifier(symbol) {
                            return Err("expected imported name".into());
                        }
                        if let Some(other) = owners.insert(symbol, module) {
                            return Err(format!(
                                "duplicate import {symbol} from {other} and {module}"
                            ));
                        }
                        imports.names.entry(module).or_default().push(symbol);
                        i += 1;
                        if !list || at(i) != "," {
                            break;
                        }
                        i += 1;
                        if at(i) == "}" {
                            break;
                        }
                    }
                    if list {
                        if at(i) != "}" {
                            return Err("expected '}' after import list".into());
                        }
                        i += 1;
                    }
                    if at(i) != ";" {
                        return Err("expected ';' after use".into());
                    }
                    // Tokens here are ASCII identifiers and punctuation. Leave
                    // comments and line breaks untouched for source locations.
                    for t in &tokens[start..=i] {
                        text.replace_range(
                            base + t.span.start..base + t.span.end,
                            &" ".repeat(t.text.len()),
                        );
                    }
                    i += 1;
                    continue;
                }
                "{" => depth += 1,
                "}" => depth = depth.saturating_sub(1),
                _ => {}
            }
            if identifier(at(i)) {
                imports.used.insert(at(i));
            }
            i += 1;
        }
        if let Some(m) = imports.names.keys().find(|m| !declared.contains(**m)) {
            return Err(format!("use {m} requires mod {m}; or dep {m};"));
        }
        Ok(imports)
    }
}
