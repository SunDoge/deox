//! The package driver is the only part of source loading allowed to run
//! external programs. A plain local build never reads a lockfile or invokes Git.
mod git;
mod lock;

use crate::{cli, headers};
use deox_compiler::{
    Dependency, DependencyResolver, GitDependency, HeaderModule, HeaderRequest, Package,
    SourceOptions, Sources,
    target::{HOST, Target},
};
use git::Source;
use lock::Lock;
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, String>;

pub struct Resolver<'a> {
    policy: &'a cli::Policy,
    target: Target,
    cache: Option<&'a Path>,
    timings: bool,
    workspace: Option<Workspace>,
}

impl<'a> Resolver<'a> {
    pub fn new(
        policy: &'a cli::Policy,
        target: Option<Target>,
        cache: Option<&'a Path>,
        timings: bool,
    ) -> Self {
        Self {
            policy,
            target: target.unwrap_or(HOST),
            cache,
            timings,
            workspace: None,
        }
    }

    pub fn load(mut self, path: &str, text: &str, options: SourceOptions<'_>) -> Result<Sources> {
        let sources = Sources::with_resolver(path, text, options, &mut self)?;
        if let Some(workspace) = self.workspace {
            // Other profiles and test-only imports may still need their pins.
            workspace.finish(self.policy, false)?;
        }
        Ok(sources)
    }
}

impl DependencyResolver for Resolver<'_> {
    fn header(&mut self, request: HeaderRequest<'_>) -> Result<HeaderModule> {
        headers::resolve(request, self.target, self.cache, self.timings)
    }

    fn checkout(&mut self, root: &Path, spec: &GitDependency) -> Result<PathBuf> {
        if self.workspace.is_none() {
            self.workspace = Some(Workspace::open(root, Refresh::None)?);
        }
        self.workspace.as_mut().unwrap().checkout(spec, self.policy)
    }
}

enum Refresh {
    None,
    One(Source),
    All,
}

struct Workspace {
    lock: Lock,
    refresh: Refresh,
    // One snapshot per repository and selector, even if multiple packages
    // refer to it under different aliases or from different subdirectories.
    resolved: BTreeMap<Source, String>,
}

impl Workspace {
    fn open(root: &Path, refresh: Refresh) -> Result<Self> {
        Ok(Self {
            lock: Lock::read(root)?,
            refresh,
            resolved: BTreeMap::new(),
        })
    }

    fn checkout(&mut self, spec: &GitDependency, policy: &cli::Policy) -> Result<PathBuf> {
        let source = Source::new(spec)?;
        if let Some(commit) = self.resolved.get(&source) {
            return git::checkout(&source, Some(commit), &spec.subdir, policy.offline)
                .map(|(_, path)| path);
        }
        let pinned = self.lock.pins.get(&source).map(String::as_str);
        if pinned.is_none() && policy.locked {
            return Err(format!(
                "{} {} is missing from deox.lock (--locked). Run deox fetch",
                source.git, source.reference
            ));
        }
        let refresh = match &self.refresh {
            Refresh::All => true,
            Refresh::One(other) => *other == source,
            Refresh::None => false,
        };
        let pin = if refresh { None } else { pinned };
        let (commit, dir) = git::checkout(&source, pin, &spec.subdir, policy.offline)?;
        if pinned != Some(&commit) {
            eprintln!("pin {} {} -> {}", source.git, source.reference, commit);
        }
        self.resolved.insert(source, commit);
        Ok(dir)
    }

    fn finish(self, policy: &cli::Policy, complete: bool) -> Result<()> {
        let mut pins = if complete {
            BTreeMap::new()
        } else {
            self.lock.pins.clone()
        };
        pins.extend(self.resolved);
        self.lock.save(pins, policy.locked)
    }
}

fn project(input: Option<&Path>) -> Result<Package> {
    if let Some(path) = input {
        if path.file_name().is_none_or(|name| name != "deox.toml") {
            return Err("--manifest-path must name a deox.toml file".into());
        }
        let path = path
            .canonicalize()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Package::load(path.parent().unwrap())
    } else {
        let cwd = env::current_dir().map_err(|e| e.to_string())?;
        let dir = Package::manifest_dir(&cwd)
            .ok_or("cannot find deox.toml in this directory or its parents")?;
        Package::load(dir)
    }
}

fn collect(
    root: Package,
    policy: &cli::Policy,
    refresh: Refresh,
    edit: Option<lock::Edit>,
) -> Result<()> {
    let mut workspace = Workspace::open(&root.directory, refresh)?;
    workspace.lock.edit = edit;
    let mut visited = BTreeSet::new();
    let root_directory = root.directory.clone();
    let mut queue = vec![root];
    while let Some(package) = queue.pop() {
        if !visited.insert(package.directory.clone()) {
            continue;
        }
        for name in package.deps.keys() {
            // Only the application chooses the shared standard library.
            if name == "std" && package.directory != root_directory {
                continue;
            }
            queue.push(package.dependency(name, |spec| workspace.checkout(spec, policy))?);
        }
    }
    let count = workspace.resolved.len();
    workspace.finish(policy, true)?;
    println!(
        "{count} Git {} ready",
        if count == 1 { "source" } else { "sources" }
    );
    Ok(())
}

pub fn fetch(args: &cli::Fetch) -> Result<()> {
    collect(
        project(args.manifest_path.as_deref())?,
        &args.policy,
        Refresh::None,
        None,
    )
}

pub fn update(args: &cli::Update) -> Result<()> {
    let root = project(args.manifest_path.as_deref())?;
    let refresh = if let Some(alias) = &args.package {
        let Some(Dependency::Git(spec)) = root.deps.get(alias) else {
            return Err(format!("{alias} is not a direct Git dependency"));
        };
        Refresh::One(Source::new(spec)?)
    } else {
        Refresh::All
    };
    collect(root, &cli::Policy::default(), refresh, None)
}

pub fn add(args: &cli::Add) -> Result<()> {
    use toml_edit::{DocumentMut, InlineTable, Item, Table, Value};
    let alias = args.package.as_str();
    if !alias.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        || !alias
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        || matches!(alias, "app" | "comptime")
    {
        return Err(format!("invalid dependency name {alias:?}"));
    }
    let dir = project(args.manifest_path.as_deref())?.directory;
    let path = dir.join("deox.toml");
    if path.is_symlink() {
        return Err("cannot edit a symlinked deox.toml".into());
    }
    let before = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let mut doc = before.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    let dependencies = doc
        .entry("dependencies")
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or("expected a [dependencies] table")?;
    if dependencies.contains_key(alias) {
        return Err(format!("dependency {alias} already exists"));
    }
    let mut spec = InlineTable::new();
    spec.insert("git", Value::from(&args.git));
    for (key, option) in [
        ("tag", &args.tag),
        ("branch", &args.branch),
        ("rev", &args.rev),
        ("subdir", &args.subdir),
    ] {
        if let Some(value) = option {
            spec.insert(key, Value::from(value));
        }
    }
    spec.fmt();
    dependencies.insert(alias, Item::Value(Value::InlineTable(spec)));
    let after = doc.to_string();
    let root = Package::from_manifest(&dir, &after)?;
    collect(
        root,
        &cli::Policy::default(),
        Refresh::None,
        Some(lock::Edit { before, after }),
    )
}
