//! A package has one declaration namespace. Keep offsets into the composite
//! buffer so parser and MIR diagnostics can point back to each original file.
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};
pub struct Sources {
    pub(crate) debug: bool,
    pub(crate) all: bool,
    pub(crate) target: Option<crate::target::Target>,
    pub(crate) text: String,
    files: Vec<(usize, String)>,
    pub(crate) packages: Vec<usize>,
    active: HashSet<PathBuf>,
    loaded: HashSet<PathBuf>,
}
impl Sources {
    pub fn with_target(mut self, target: crate::target::Target) -> Self {
        self.target = Some(target);
        self
    }
    pub fn load(path: &str, src: &str) -> Result<Self, String> {
        Self::configured(path, src, true, true)
    }
    pub fn configured(path: &str, src: &str, debug: bool, all: bool) -> Result<Self, String> {
        let mut sources = Self {
            debug,
            all,
            target: None,
            text: String::new(),
            files: vec![],
            packages: vec![],
            active: HashSet::new(),
            loaded: HashSet::new(),
        };
        sources.add(Path::new(path), src, 0)?;
        Ok(sources)
    }
    /// Hash precisely the snapshot seen by parsing and orphan checking,
    /// including file boundaries and the distinction between mod and dep.
    pub fn fingerprint(&self) -> blake3::Hash {
        let mut h = blake3::Hasher::new();
        h.update(&[self.debug as u8, self.all as u8]);
        if let Some(target) = self.target {
            h.update(target.zig.as_bytes());
        }
        h.update(&self.files.len().to_le_bytes());
        for ((offset, path), owner) in self.files.iter().zip(&self.packages) {
            h.update(&offset.to_le_bytes());
            h.update(&owner.to_le_bytes());
            h.update(&path.len().to_le_bytes());
            h.update(path.as_bytes());
        }
        h.update(self.text.as_bytes());
        h.finalize()
    }
    pub fn location(&self, at: usize) -> (&str, &str, usize) {
        let i = self.files.partition_point(|(start, _)| *start <= at) - 1;
        let (start, path) = &self.files[i];
        let end = self.files.get(i + 1).map_or(self.text.len(), |x| x.0 - 1);
        (
            path,
            &self.text[*start..end],
            (at - *start).min(end - *start),
        )
    }
    pub fn file(&self, offset: usize) -> u32 {
        (self.files.partition_point(|(start, _)| *start <= offset) - 1) as u32
    }
    fn add(&mut self, path: &Path, src: &str, package: usize) -> Result<(), String> {
        let key = path.canonicalize().unwrap_or_else(|_| path.to_owned());
        if self.active.contains(&key) || self.active.len() >= 64 {
            return Err(format!(
                "{}: E0505 module cycle or nesting limit",
                path.display()
            ));
        }
        if !self.loaded.insert(key.clone()) {
            return Ok(());
        }
        self.active.insert(key.clone());
        if !self.files.is_empty() {
            self.text.push('\n')
        }
        let derived;
        let src = if src.contains("persist")
            && src.contains("#")
            && let Ok(mut tokens) = crate::lex::lex(src)
        {
            crate::config::select(&mut tokens, self.debug)
                .map_err(|e| format!("{}: {}", path.display(), e.1))?;
            derived = crate::persist::expand(src, &tokens, self.debug)
                .map_err(|e| format!("{}: E1101 {e}", path.display()))?;
            &derived
        } else {
            src
        };
        let start = self.text.len();
        self.packages.push(package);
        self.files.push((start, path.display().to_string()));
        self.text.push_str(src);
        if (src.contains("mod") || src.contains("dep") || src.contains("use"))
            && let Ok(mut tokens) = crate::lex::lex(src)
        {
            crate::config::select(&mut tokens, self.debug)
                .map_err(|err| format!("{}: {}", path.display(), err.1))?;
            let imports = crate::imports::Imports::scan(&tokens, &mut self.text, start)
                .map_err(|e| format!("{}: E0506 {e}", path.display()))?;
            let mut depth = 0usize;
            for window in tokens.windows(3) {
                let [kw, name, semi] = window else {
                    unreachable!()
                };
                match kw.text {
                    "{" => depth += 1,
                    "}" => depth = depth.saturating_sub(1),
                    "mod" | "dep"
                        if depth == 0
                            && semi.text == ";"
                            && name
                                .text
                                .starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') =>
                    {
                        let range = kw.span.start..semi.span.end;
                        let spaces = src.as_bytes()[range.clone()]
                            .iter()
                            .map(|b| if *b == b'\n' { '\n' } else { ' ' })
                            .collect::<String>();
                        self.text
                            .replace_range(start + range.start..start + range.end, &spaces);
                        let requested = imports.names.get(name.text);
                        if !self.all
                            && requested.is_some_and(|list| {
                                list.iter().all(|item| !imports.used.contains(item))
                            })
                        {
                            continue;
                        }
                        let file = path.with_file_name(format!("{}.dx", name.text));
                        let dep = match std::fs::read_to_string(&file) {
                            Ok(body) => body,
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                                let lib = match name.text {
                                    "persist" => include_str!("../lib/persist.dx"),
                                    "memory" => include_str!("../lib/memory.dx"),
                                    "stack" => include_str!("../lib/stack.dx"),
                                    "core" => include_str!("../lib/core.dx"),
                                    "arena" => include_str!("../lib/arena.dx"),
                                    _ => return Err(format!("{}: E0505 {e}", file.display())),
                                };
                                lib.to_owned()
                            }
                            Err(e) => return Err(format!("{}: E0505 {e}", file.display())),
                        };
                        if let Some(names) = requested
                            && let Ok(mut symbols) = crate::lex::lex(&dep)
                        {
                            crate::config::select(&mut symbols, self.debug)
                                .map_err(|e| format!("{}: {}", file.display(), e.1))?;
                            for item in names {
                                if !symbols.windows(2).any(|pair| {
                                    matches!(
                                        pair[0].text,
                                        "fn" | "struct" | "enum" | "trait" | "type"
                                    ) && pair[1].text == *item
                                }) {
                                    return Err(format!(
                                        "{}: E0506 no declaration {item} in {}",
                                        path.display(),
                                        name.text
                                    ));
                                }
                            }
                        }
                        let owner = if kw.text == "dep" {
                            self.files.len()
                        } else {
                            package
                        };
                        self.add(&file, &dep, owner)?;
                    }
                    _ => (),
                }
            }
        }
        self.active.remove(&key);
        Ok(())
    }
}
