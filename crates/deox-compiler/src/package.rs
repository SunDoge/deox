//! A package owns a source tree and a set of direct dependencies. The driver
//! supplies immutable checkouts. The compiler never invokes Git or Clang.
use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitDependency {
    pub git: String,
    pub rev: Option<String>,
    pub tag: Option<String>,
    pub branch: Option<String>,
    #[serde(default)]
    pub subdir: PathBuf,
}

#[derive(Debug)]
pub enum Dependency {
    Path(PathBuf),
    Git(GitDependency),
}

#[derive(Clone)]
pub(crate) struct Checkout {
    directory: PathBuf,
    source: GitDependency,
}

impl Checkout {
    // Normalize sibling package paths lexically. A sparse checkout may not
    // have materialized any part of the sibling yet.
    fn relative(&self, dir: &Path) -> Result<PathBuf, String> {
        let outside = || format!("{}: outside Git checkout", dir.display());
        let mut path = PathBuf::new();
        for component in dir
            .strip_prefix(&self.directory)
            .map_err(|_| outside())?
            .components()
        {
            match component {
                Component::Normal(name) => path.push(name),
                Component::CurDir => (),
                Component::ParentDir if path.pop() => (),
                _ => return Err(outside()),
            }
        }
        Ok(path)
    }
}

#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct NativeLibraries {
    pub libraries: Vec<String>,
    pub library_dirs: Vec<PathBuf>,
}

/// A declarative header dependency. Only the driver invokes external tools.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct CHeader {
    pub header: String,
    pub pkg_config: Vec<String>,
    pub include_dirs: Vec<PathBuf>,
    pub defines: Vec<String>,
    pub records: Vec<String>,
    pub opaque: Vec<String>,
    pub nonnull_return: Vec<String>,
    pub nullable_arg: Vec<String>,
    pub libraries: Vec<String>,
    pub library_dirs: Vec<PathBuf>,
    pub sysroot: Option<PathBuf>,
}

#[derive(Default)]
pub struct Package {
    pub resolved: BTreeMap<String, usize>,
    pub root: PathBuf,
    pub deps: BTreeMap<String, Dependency>,
    pub headers: BTreeMap<String, CHeader>,
    pub directory: PathBuf,
    pub link: NativeLibraries,
    pub abi_target: Option<crate::target::Target>,
    pub(crate) checkout: Option<Checkout>,
}
impl Package {
    /// Find the nearest project without needing a valid manifest or its dependencies.
    pub fn manifest_dir(dir: &Path) -> Option<&Path> {
        dir.ancestors().find(|d| d.join("deox.toml").is_file())
    }

    pub fn discover(entry: &Path) -> Result<Self, String> {
        // An in-memory entry may not exist. Resolve its parent so that
        // imports under aliases such as /var and /private/var agree.
        let dir = match entry.canonicalize() {
            Ok(file) => file.parent().unwrap_or(Path::new(".")).to_owned(),
            Err(_) => {
                let file = std::path::absolute(entry).unwrap_or_else(|_| entry.to_owned());
                let parent = file.parent().unwrap_or(Path::new("."));
                parent.canonicalize().unwrap_or_else(|_| parent.to_owned())
            }
        };
        if let Some(root) = Self::manifest_dir(&dir) {
            Self::load(root)
        } else {
            Ok(Self {
                root: dir,
                ..Default::default()
            })
        }
    }
    pub fn load(dir: &Path) -> Result<Self, String> {
        Self::load_in(dir, None)
    }

    pub fn dependency(
        &self,
        name: &str,
        checkout: impl FnOnce(&GitDependency) -> Result<PathBuf, String>,
    ) -> Result<Self, String> {
        let fail = |msg: String| {
            format!(
                "{}: E0508 dependency {name}: {msg}",
                self.directory.join("deox.toml").display()
            )
        };
        let (dir, boundary) = match self.deps.get(name) {
            Some(Dependency::Path(path)) => {
                let dir = self.directory.join(path);
                if let Some(repo) = &self.checkout {
                    let mut spec = repo.source.clone();
                    spec.subdir = repo.relative(&dir).map_err(fail)?;
                    let base = checkout(&spec).map_err(fail)?;
                    if base != repo.directory {
                        return Err(fail("Git snapshot changed during resolution".into()));
                    }
                    (base.join(spec.subdir), Some(repo.clone()))
                } else {
                    (dir, None)
                }
            }
            Some(Dependency::Git(spec)) => {
                let repo = checkout(spec).map_err(fail)?;
                (
                    repo.join(&spec.subdir),
                    Some(Checkout {
                        directory: repo,
                        source: spec.clone(),
                    }),
                )
            }
            None => return Err(format!("E0508 unknown dependency {name}")),
        };
        Self::load_in(&dir, boundary).map_err(fail)
    }

    fn load_in(dir: &Path, checkout: Option<Checkout>) -> Result<Self, String> {
        let dir = dir
            .canonicalize()
            .map_err(|e| format!("{}: E0508 {e}", dir.display()))?;
        let path = dir.join("deox.toml");
        let fail = |msg: String| format!("{}: E0508 {msg}", path.display());
        if let Some(boundary) = &checkout
            && (!dir.starts_with(&boundary.directory) || path.is_symlink())
        {
            return Err(fail("outside Git checkout".into()));
        }
        let text = fs::read_to_string(&path).map_err(|e| fail(e.to_string()))?;
        Self::parse(dir, checkout, &text)
    }

    /// Validate a prospective manifest without modifying the project.
    pub fn from_manifest(dir: &Path, text: &str) -> Result<Self, String> {
        Self::parse(dir.canonicalize().map_err(|e| e.to_string())?, None, text)
    }

    fn parse(dir: PathBuf, checkout: Option<Checkout>, text: &str) -> Result<Self, String> {
        let path = dir.join("deox.toml");
        let fail = |msg: String| format!("{}: E0508 {msg}", path.display());
        let manifest = text
            .parse::<toml::Table>()
            .map_err(|e| fail(e.to_string()))?;
        let abi_target = manifest
            .get("abi")
            .map(|abi| {
                let name = abi
                    .get("target")
                    .and_then(toml::Value::as_str)
                    .ok_or_else(|| fail("expected a string for abi.target".into()))?;
                crate::target::Target::parse(name).map_err(fail)
            })
            .transpose()?;
        let mut link = match manifest.get("link") {
            Some(value) => value
                .clone()
                .try_into::<NativeLibraries>()
                .map_err(|e| fail(e.to_string()))?,
            None => NativeLibraries::default(),
        };
        for path in &mut link.library_dirs {
            *path = dir.join(&*path);
        }
        let mut deps = BTreeMap::new();
        let mut headers = BTreeMap::new();
        if let Some(values) = manifest.get("dependencies") {
            for (name, def) in values
                .as_table()
                .ok_or_else(|| fail("expected [dependencies]".into()))?
            {
                if name == "app" || (name == "std" && def.get("git").is_none()) {
                    return Err(fail(format!("reserved package {name}")));
                }
                if ["path", "git", "header"]
                    .iter()
                    .filter(|key| def.get(**key).is_some())
                    .count()
                    != 1
                {
                    return Err(fail(format!(
                        "dependency {name} requires exactly one of path, git or header"
                    )));
                }
                if def.get("git").is_some() {
                    let spec = def
                        .clone()
                        .try_into::<GitDependency>()
                        .map_err(|e| fail(format!("Git dependency {name}: {e}")))?;
                    let refs = [&spec.rev, &spec.tag, &spec.branch];
                    if refs.iter().filter(|v| v.is_some()).count() > 1
                        || refs
                            .iter()
                            .any(|v| v.as_ref().is_some_and(String::is_empty))
                    {
                        return Err(fail(format!(
                            "Git dependency {name}: select at most one nonempty rev, tag or branch"
                        )));
                    }
                    if spec
                        .subdir
                        .components()
                        .any(|p| !matches!(p, Component::Normal(_) | Component::CurDir))
                    {
                        return Err(fail(format!(
                            "Git dependency {name}: subdir must stay inside the checkout"
                        )));
                    }
                    deps.insert(name.clone(), Dependency::Git(spec));
                    continue;
                }
                if def.get("header").is_some() {
                    let options = def
                        .clone()
                        .try_into::<CHeader>()
                        .map_err(|e| fail(format!("C dependency {name}: {e}")))?;
                    if options.header.is_empty() {
                        return Err(fail(format!("empty header for {name}")));
                    }
                    headers.insert(name.clone(), options);
                    continue;
                }
                let relative = def
                    .get("path")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| fail(format!("expected local path for {name}")))?;
                if def.as_table().is_none_or(|t| t.len() != 1) || relative.is_empty() {
                    return Err(fail(format!("expected only a nonempty path for {name}")));
                }
                if checkout.is_some() && Path::new(relative).is_absolute() {
                    return Err(fail(format!(
                        "dependency {name}: absolute path in a Git checkout"
                    )));
                }
                deps.insert(name.clone(), Dependency::Path(relative.into()));
            }
        }
        let root = if dir.join("src").is_dir() {
            dir.join("src")
        } else {
            dir.clone()
        };
        let root = root.canonicalize().map_err(|e| fail(e.to_string()))?;
        if checkout
            .as_ref()
            .is_some_and(|base| !root.starts_with(&base.directory))
        {
            return Err(fail("source directory outside Git checkout".into()));
        }
        Ok(Self {
            resolved: BTreeMap::new(),
            root,
            deps,
            headers,
            directory: dir,
            link,
            abi_target,
            checkout,
        })
    }
}
