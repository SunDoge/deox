//! Each source file owns a namespace. Keep offsets into the composite
//! buffer so parser and MIR diagnostics can point back to each original file.
use deox_std::bundled;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
};

pub struct HeaderRequest<'a> {
    pub name: &'a str,
    pub directory: &'a Path,
    pub options: &'a crate::CHeader,
    pub symbols: &'a BTreeSet<String>,
}

pub struct HeaderModule {
    pub source: String,
    pub link: crate::NativeLibraries,
    pub target: crate::target::Target,
}

/// External I/O is opt-in. Embedders can provide pre-fetched or generated
/// packages without allowing compiler library calls to start subprocesses.
pub trait DependencyResolver {
    fn checkout(&mut self, _root: &Path, _spec: &crate::GitDependency) -> Result<PathBuf, String> {
        Err("Git dependencies require a package resolver".into())
    }
    fn header(&mut self, _request: HeaderRequest<'_>) -> Result<HeaderModule, String> {
        Err("C imports require a header resolver".into())
    }
}
struct LocalOnly;
impl DependencyResolver for LocalOnly {}

#[derive(Default)]
struct PendingHeader {
    users: Vec<(usize, String)>,
    symbols: BTreeSet<String>,
}

#[derive(Default)]
pub struct SourceOptions<'a> {
    pub debug: bool,
    pub all: bool,
    pub testing: bool,
    /// Complete directory of Deox standard modules, with no bundled fallback.
    pub std_dir: Option<&'a Path>,
    /// Opt in to structured diagnostics during loading and checking.
    pub diagnostics: Option<crate::diagnostics::Diagnostics>,
}
pub struct Sources {
    pub(crate) inspection: Option<std::sync::OnceLock<crate::inspect::Facts>>,
    pub(crate) diagnostics: Option<crate::diagnostics::Diagnostics>,
    std_dir: Option<PathBuf>,
    testing: bool,
    pub(crate) tests: Vec<crate::TestCase>,
    pub(crate) debug: bool,
    pub(crate) all: bool,
    pub(crate) target: Option<crate::target::Target>,
    pub(crate) text: String,
    pub(crate) files: Vec<(usize, String)>,
    pub(crate) packages: Vec<usize>,
    completed: usize,
    active: Vec<PathBuf>,
    loaded: HashMap<PathBuf, usize>,
    pub(crate) scopes: Vec<crate::imports::Scope>,
    pub(crate) persisted: crate::persist::Schemas,
    roots: Vec<crate::package::Package>,
    pending: BTreeMap<(usize, String), PendingHeader>,
}
impl Sources {
    pub fn uses_std_net(&self) -> bool {
        self.scopes
            .iter()
            .any(|scope| scope.standard && scope.module == "std.net")
    }

    pub fn with_target(mut self, target: crate::target::Target) -> Self {
        self.target = Some(target);
        self
    }
    pub(crate) fn validate_abi(&self) -> Result<(), String> {
        let target = self.target.unwrap_or(crate::target::HOST);
        for package in &self.roots {
            if let Some(abi) = package.abi_target
                && abi.rust != target.rust
            {
                return Err(format!(
                    "{}: E0508 package ABI targets {}, compiling for {}. Regenerate bindings for --target {}",
                    package.root.display(),
                    abi.rust,
                    target.rust,
                    target.zig,
                ));
            }
        }
        Ok(())
    }
    pub fn load(path: &str, src: &str) -> Result<Self, String> {
        Self::configured(path, src, true, true)
    }
    pub fn configured(path: &str, src: &str, debug: bool, all: bool) -> Result<Self, String> {
        Self::with_options(
            path,
            src,
            SourceOptions {
                debug,
                all,
                ..Default::default()
            },
        )
    }
    pub fn for_tests(path: &str, src: &str, debug: bool) -> Result<Self, String> {
        Self::with_options(
            path,
            src,
            SourceOptions {
                debug,
                testing: true,
                ..Default::default()
            },
        )
    }
    pub fn tests(&self) -> &[crate::TestCase] {
        &self.tests
    }
    /// Canonical project directory. Without a manifest only test suites and
    /// programs using other local modules form a project. Importing std alone
    /// leaves a standalone source file independent of its surrounding directory.
    pub fn project_dir(&self) -> Option<&Path> {
        let package = self.roots.first()?;
        if !package.directory.as_os_str().is_empty() {
            Some(&package.directory)
        } else if self.testing || self.packages.iter().skip(1).any(|&p| p == 0) {
            Some(&package.root)
        } else {
            None
        }
    }
    pub fn with_options(path: &str, src: &str, options: SourceOptions<'_>) -> Result<Self, String> {
        Self::with_resolver(path, src, options, &mut LocalOnly)
    }
    pub fn with_resolver(
        path: &str,
        src: &str,
        options: SourceOptions<'_>,
        resolver: &mut dyn DependencyResolver,
    ) -> Result<Self, String> {
        let SourceOptions {
            debug,
            all,
            testing,
            std_dir,
            diagnostics,
        } = options;
        let std_dir = std_dir
            .map(|dir| {
                if !dir.is_dir() {
                    return Err(format!(
                        "{}: E0505 invalid standard library directory",
                        dir.display()
                    ));
                }
                dir.canonicalize()
                    .map_err(|e| format!("{}: E0505 {e}", dir.display()))
            })
            .transpose()?;
        let mut sources = Self {
            inspection: None,
            diagnostics,
            std_dir,
            testing,
            tests: vec![],
            debug,
            all,
            target: None,
            text: String::new(),
            files: vec![],
            packages: vec![],
            completed: 0,
            active: vec![],
            loaded: HashMap::new(),
            scopes: vec![],
            persisted: Default::default(),
            roots: vec![],
            pending: BTreeMap::new(),
        };
        sources.add(Path::new(path), src, 0, None, resolver)?;
        // A file containing only extern declarations may still rely on an
        // entry [link] or [abi] table. Synthetic, in-memory programs must
        // not inherit the invoking process's project manifest.
        if sources.roots.is_empty() && Path::new(path).is_file() {
            sources.load_manifest()?;
        }
        sources.headers(resolver)?;
        sources.qualify_modules();
        Ok(sources)
    }
    pub fn native_libraries(&self) -> impl Iterator<Item = &crate::NativeLibraries> {
        self.roots.iter().map(|p| &p.link)
    }

    fn load_manifest(&mut self) -> Result<(), String> {
        if self.roots.is_empty() {
            self.roots.push(crate::package::Package::discover(Path::new(
                &self.files[0].1,
            ))?);
        }
        Ok(())
    }

    // Merge all references to one header dependency before translating it.
    // This gives all users of a package the same opaque handle identities.
    fn headers(&mut self, resolver: &mut dyn DependencyResolver) -> Result<(), String> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let first = self.roots.len();
        for ((parent, name), pending) in std::mem::take(&mut self.pending) {
            let package = &self.roots[parent];
            let options = &package.headers[&name];
            let directory = &package.directory;
            let module = resolver
                .header(HeaderRequest {
                    directory,
                    name: &name,
                    options,
                    symbols: &pending.symbols,
                })
                .map_err(|e| {
                    format!(
                        "{}: E0508 C dependency {name} ({}): {e}",
                        directory.join("deox.toml").display(),
                        options.header
                    )
                })?;
            let owner = self.roots.len();
            // A virtual path below a regular file cannot collide with a local module.
            let root = directory.join("deox.toml").join(&name);
            let path = root.join("lib.dx");
            self.roots[parent].resolved.insert(name, owner);
            self.roots.push(crate::package::Package {
                root,
                link: module.link,
                abi_target: Some(module.target),
                ..Default::default()
            });
            let child = self.add(&path, &module.source, owner, None, resolver)?;
            for (user, alias) in pending.users {
                self.scopes[user].aliases.insert(alias, child);
            }
        }
        // Generated modules only import standard modules. Put types and
        // aliases before the client declarations without reordering siblings.
        let mut order = (0..self.scopes.len()).collect::<Vec<_>>();
        order.sort_unstable_by_key(|&i| {
            let rank = match self.packages[i] {
                usize::MAX => 0,
                owner if owner >= first => 1,
                _ => 2,
            };
            (rank, self.scopes[i].order)
        });
        for (order, id) in order.into_iter().enumerate() {
            self.scopes[id].order = order;
        }
        Ok(())
    }
    // A dependency may be reached through several parents. Pick the shortest
    // logical path (then lexical order), independent of DFS/import order.
    fn qualify_modules(&mut self) {
        if self.roots.is_empty() {
            return;
        }
        let mut names = vec![String::new(); self.roots.len()];
        names[0] = "app".into();
        let mut queue = std::collections::VecDeque::from([0]);
        while let Some(parent) = queue.pop_front() {
            for (alias, &child) in &self.roots[parent].resolved {
                if names[child].is_empty() {
                    names[child] = format!("{}/{alias}", names[parent]);
                    queue.push_back(child);
                }
            }
        }
        for (scope, &owner) in self.scopes.iter_mut().zip(&self.packages).skip(1) {
            if let Some(name) = names.get(owner) {
                scope.module = format!("{name}:{}", scope.module);
            }
        }
    }
    /// Hash precisely the snapshot seen by parsing and orphan checking,
    /// including file boundaries and package ownership and alias bindings.
    pub fn fingerprint(&self) -> blake3::Hash {
        self.input_key(true)
    }
    /// A frontend checkpoint contains file numbers and spans, not absolute
    /// paths. Scope module names and aliases below are part of its identity.
    /// Keep the normal source/diagnostic fingerprint path-sensitive.
    pub fn frontend_fingerprint(&self) -> blake3::Hash {
        let mut hash = blake3::Hasher::new();
        hash.update(self.input_key(false).as_bytes());
        for (offset, _) in &self.files {
            hash.update(&offset.to_le_bytes());
        }
        hash.update(self.text.as_bytes());
        hash.finalize()
    }
    pub(crate) fn input_key(&self, include_text: bool) -> blake3::Hash {
        let mut h = blake3::Hasher::new();
        h.update(&[self.debug as u8, self.all as u8, self.testing as u8]);
        if let Some(target) = self.target {
            h.update(target.zig.as_bytes());
        }
        for (id, package) in self.roots.iter().enumerate() {
            if let Some(target) = package.abi_target {
                h.update(b"abi-target");
                h.update(&id.to_le_bytes());
                h.update(target.zig.as_bytes());
            }
        }
        h.update(&self.files.len().to_le_bytes());
        for ((offset, path), owner) in self.files.iter().zip(&self.packages) {
            if include_text {
                h.update(&offset.to_le_bytes());
            }
            h.update(&owner.to_le_bytes());
            let name = if include_text {
                path.as_str()
            } else {
                Path::new(path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(path)
            };
            h.update(&name.len().to_le_bytes());
            h.update(name.as_bytes());
        }
        for scope in &self.scopes {
            h.update(&scope.order.to_le_bytes());
            h.update(&[scope.testing as u8, scope.standard as u8]);
            let mut declared = scope.declared.iter().collect::<Vec<_>>();
            declared.sort_unstable();
            h.update(&declared.len().to_le_bytes());
            for name in declared {
                h.update(&name.len().to_le_bytes());
                h.update(name.as_bytes());
            }
            h.update(&scope.module.len().to_le_bytes());
            h.update(scope.module.as_bytes());
            let mut aliases = scope.aliases.iter().collect::<Vec<_>>();
            aliases.sort_unstable();
            h.update(&aliases.len().to_le_bytes());
            for (name, id) in aliases {
                h.update(&name.len().to_le_bytes());
                h.update(name.as_bytes());
                h.update(&id.to_le_bytes());
            }
        }
        if include_text {
            h.update(self.text.as_bytes());
        }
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
    fn add(
        &mut self,
        path: &Path,
        src: &str,
        package: usize,
        standard: Option<&str>,
        resolver: &mut dyn DependencyResolver,
    ) -> Result<usize, String> {
        let key = if standard.is_some() && self.std_dir.is_none() {
            path.to_owned()
        } else {
            path.canonicalize().unwrap_or_else(|_| path.to_owned())
        };
        self.add_resolved(path, key, src, package, standard, resolver)
    }
    fn add_resolved(
        &mut self,
        path: &Path,
        key: PathBuf,
        src: &str,
        package: usize,
        standard: Option<&str>,
        resolver: &mut dyn DependencyResolver,
    ) -> Result<usize, String> {
        if self.active.contains(&key) || self.active.len() >= 64 {
            return Err(format!(
                "{}: E0505 module cycle or nesting limit: {} -> {}",
                path.display(),
                self.active
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(" -> "),
                path.display()
            ));
        }
        if let Some(&id) = self.loaded.get(&key) {
            if self.packages[id] != package {
                return Err(format!(
                    "{}: E0508 conflicting package owners",
                    path.display()
                ));
            }
            return Ok(id);
        }
        let id = self.files.len();
        self.loaded.insert(key.clone(), id);
        self.active.push(key);
        if !self.files.is_empty() {
            self.text.push('\n')
        }
        let local_tests = self.testing && package == 0;
        let filename = path.display().to_string();
        let record = |e: &crate::lex::Error| {
            if let Some(sink) = &self.diagnostics {
                sink.record(
                    &path.display().to_string(),
                    src,
                    e.0.start,
                    e.0.end.saturating_sub(e.0.start),
                    &e.1,
                    crate::diagnostics::Severity::Error,
                );
            }
        };
        let selected =
            crate::testing::select(src, &filename, self.debug, local_tests, id, &mut self.tests)
                .inspect_err(record)
                .map_err(|e| {
                    let line = src[..e.0.start].bytes().filter(|b| *b == b'\n').count() + 1;
                    format!("{}:{line}: {}", path.display(), e.1)
                })?;
        let src = selected.as_ref();
        let derived;
        let src = if src.contains("persist")
            && src.contains("#")
            && let Ok(mut tokens) = crate::lex::lex(src)
        {
            crate::config::select(&mut tokens, self.debug, |_| local_tests)
                .inspect_err(record)
                .map_err(|e| format!("{}: {}", path.display(), e.1))?;
            derived = crate::persist::expand(
                src,
                &tokens,
                self.debug,
                (id == 0).then_some(&mut self.persisted),
            )
            .map_err(|e| format!("{}: E1101 {e}", path.display()))?;
            &derived
        } else {
            src
        };
        let start = self.text.len();
        self.packages.push(package);
        self.files.push((start, filename));
        self.text.push_str(src);
        self.scopes.push(Default::default());
        if (local_tests
            || id != 0
            || src.contains("import")
            || src.contains("pub")
            || src.contains("use "))
            && let Ok(mut tokens) = crate::lex::lex(src)
        {
            crate::config::select(&mut tokens, self.debug, |_| local_tests)
                .inspect_err(record)
                .map_err(|e| format!("{}: {}", path.display(), e.1))?;
            let prefix = if local_tests {
                crate::testing::prefix(id)
            } else if let Some(name) = standard {
                format!("std${}$", name.replace("::", "$"))
            } else if id == 0 && !tokens.iter().any(|t| t.text == "import") {
                String::new()
            } else {
                format!("dx{id}$")
            };
            let (scope, imports) = crate::imports::scan(&tokens, &mut self.text, start, &prefix)
                .inspect_err(record)
                .map_err(|e| crate::diagnostic(&self.files[id].1, src, e.0.start, &e.1))?;
            self.scopes[id] = scope;
            self.scopes[id].testing = local_tests;
            for import in imports {
                if !self.all && !import.used && !(local_tests && import.path[0] == "app") {
                    continue;
                }
                let name = &import.path[0];
                if name != "std" && package != usize::MAX {
                    self.load_manifest()?;
                    if self.roots[package].headers.contains_key(name) {
                        if import.path.len() != 1 {
                            return Err(format!("E0508 C dependency {name} has no submodules"));
                        }
                        let pending = self.pending.entry((package, name.clone())).or_default();
                        pending
                            .symbols
                            .extend(crate::imports::members(&tokens, &import.alias));
                        pending.users.push((id, import.alias));
                        continue;
                    }
                }
                let child = self.import(package, &import.path, resolver)?;
                self.scopes[id].aliases.insert(import.alias, child);
            }
        }
        self.scopes[id].module = if let Some(name) = standard {
            format!("std.{}", name.replace("::", "."))
        } else if id == 0 {
            "app".into()
        } else {
            let owner = &self.roots[package];
            let relative = path
                .strip_prefix(&owner.root)
                .expect("validated package path");
            relative.to_string_lossy().replace('\\', "/")
        };
        self.scopes[id].order = self.completed;
        self.completed += 1;
        self.active.pop();
        Ok(id)
    }
    fn standard(
        &mut self,
        name: &str,
        resolver: &mut dyn DependencyResolver,
    ) -> Result<usize, String> {
        // Resolve the root project's pin lazily, even if a dependency is the
        // first to use std. An explicit --std-dir always wins for local work.
        if self.std_dir.is_none() {
            if self.roots.is_empty() && Path::new(&self.files[0].1).is_file() {
                self.load_manifest()?;
            }
            if let Some(root) = self.roots.first()
                && root.deps.contains_key("std")
            {
                let package =
                    root.dependency("std", |spec| resolver.checkout(&root.directory, spec))?;
                self.std_dir = Some(package.root);
            }
        }
        let Some(root) = &self.std_dir else {
            let key = format!("std::{name}");
            let src = bundled(name).ok_or_else(|| format!("E0505 unknown module {key}"))?;
            return self.add(Path::new(&key), src, usize::MAX, Some(name), resolver);
        };
        let file = root.join(name.replace("::", "/")).with_extension("dx");
        let path = file
            .canonicalize()
            .map_err(|e| format!("{}: E0505 {e}", file.display()))?;
        if !path.starts_with(root) {
            return Err(format!(
                "{}: E0508 outside standard library",
                path.display()
            ));
        }
        if !self.active.contains(&path)
            && let Some(&id) = self.loaded.get(&path)
            && self.packages[id] == usize::MAX
        {
            return Ok(id);
        }
        let src =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: E0505 {e}", path.display()))?;
        // Keep the logical filename (including an in-tree alias) in the
        // source fingerprint. Use the verified path for cycle checks.
        self.add_resolved(&file, path, &src, usize::MAX, Some(name), resolver)
    }
    fn import(
        &mut self,
        package: usize,
        parts: &[String],
        resolver: &mut dyn DependencyResolver,
    ) -> Result<usize, String> {
        let (name, tail) = parts.split_first().unwrap();
        if name == "std" {
            if tail.is_empty() {
                return Err("E0505 expected a module after std::".into());
            }
            let module = tail.join("::");
            // Formatting expands into calls to these private helpers.
            if matches!(module.as_str(), "io" | "fmt") {
                self.standard("render", resolver)?;
            }
            return self.standard(&module, resolver);
        }
        if package == usize::MAX {
            return Err("E0508 standard library cannot import application code".into());
        }
        let owner = if name == "app" {
            package
        } else if let Some(&child) = self.roots[package].resolved.get(name) {
            child
        } else {
            let dep = self.roots[package].dependency(name, |spec| {
                resolver.checkout(&self.roots[0].directory, spec)
            })?;
            let child = self
                .roots
                .iter()
                .position(|p| p.root == dep.root)
                .unwrap_or_else(|| {
                    self.roots.push(dep);
                    self.roots.len() - 1
                });
            self.roots[package].resolved.insert(name.clone(), child);
            child
        };
        let root = &self.roots[owner].root;
        let mut path = root.clone();
        if tail.is_empty() {
            path.push("lib")
        } else {
            path.extend(tail);
        }
        path.set_extension("dx");
        let key = path
            .canonicalize()
            .map_err(|e| format!("{}: E0505 {e}", path.display()))?;
        // A nested project must be reached through its declared dependency.
        if !key.starts_with(root)
            || key
                .parent()
                .unwrap()
                .ancestors()
                .take_while(|d| *d != root)
                .any(|dir| dir.join("deox.toml").is_file())
        {
            return Err(format!("{}: E0508 outside package", key.display()));
        }
        if !self.active.contains(&key)
            && let Some(&id) = self.loaded.get(&key)
            && self.packages[id] == owner
        {
            return Ok(id);
        }
        let src =
            std::fs::read_to_string(&key).map_err(|e| format!("{}: E0505 {e}", key.display()))?;
        self.add_resolved(&key, key.clone(), &src, owner, None, resolver)
    }
}
