//! A package owns a source tree and a set of direct local dependencies.
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
};

pub struct Package {
    pub resolved: BTreeMap<String, usize>,
    pub root: PathBuf,
    pub deps: HashMap<String, PathBuf>,
    pub abi_target: Option<crate::target::Target>,
}
impl Package {
    pub fn discover(entry: &Path) -> Result<Self, String> {
        let file = entry
            .canonicalize()
            .unwrap_or_else(|_| std::path::absolute(entry).unwrap_or_else(|_| entry.to_owned()));
        let dir = file.parent().unwrap_or(Path::new("."));
        if let Some(root) = dir.ancestors().find(|d| d.join("deox.toml").is_file()) {
            Self::load(root)
        } else {
            Ok(Self {
                resolved: BTreeMap::new(),
                root: dir.to_owned(),
                deps: HashMap::new(),
                abi_target: None,
            })
        }
    }
    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join("deox.toml");
        let fail = |msg: String| format!("{}: E0508 {msg}", path.display());
        let text = fs::read_to_string(&path).map_err(|e| fail(e.to_string()))?;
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
        let mut deps = HashMap::new();
        if let Some(values) = manifest.get("dependencies") {
            for (name, def) in values
                .as_table()
                .ok_or_else(|| fail("expected [dependencies]".into()))?
            {
                if matches!(name.as_str(), "std" | "app") {
                    return Err(fail(format!("reserved package {name}")));
                }
                let relative = def
                    .get("path")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| fail(format!("expected local path for {name}")))?;
                deps.insert(name.clone(), dir.join(relative));
            }
        }
        let root = if dir.join("src").is_dir() {
            dir.join("src")
        } else {
            dir.to_owned()
        };
        Ok(Self {
            resolved: BTreeMap::new(),
            root: root.canonicalize().map_err(|e| fail(e.to_string()))?,
            deps,
            abi_target,
        })
    }
}
