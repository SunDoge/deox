//! Reuse the pinned Clang plan. Only data, never linker arguments or
//! commands, comes from the local build cache.
use crate::cache;
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};
const PLAN: &str = include_str!(concat!(env!("OUT_DIR"), "/link.args"));

fn plan() -> Option<&'static str> {
    let mut args = PLAN.lines();
    let identity = args.next()?;
    let exe = Path::new(args.next()?);
    let bin = exe.parent()?;
    if env::var_os("CONDA_PREFIX").as_deref() != Some(bin.parent()?.as_os_str())
        || crate::toolchain::OVERRIDES
            .iter()
            .any(|name| env::var_os(name).is_some())
        || env::split_paths(&env::var_os("PATH")?)
            .map(|p| p.join("clang"))
            .find(|p| p.is_file())?
            != bin.join("clang")
        || crate::toolchain::identity(bin)? != identity
        || args
            .clone()
            .any(|a| a.ends_with(".o") && !Path::new(a).is_file())
    {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        let sdk = args.skip_while(|arg| *arg != "-syslibroot").nth(1)?;
        if !Path::new(sdk).join("SDKSettings.json").is_file() {
            return None;
        }
    }
    Some(PLAN.split_once('\n')?.1)
}
pub fn pinned() -> bool {
    plan().is_some()
}

/// Development workers are only valid with the verified Pixi toolchain.
/// Dist workers are shipped under the same prefix as the current executable.
pub fn worker(configured: &str) -> Option<PathBuf> {
    let path = Path::new(configured);
    let path = if path.is_absolute() {
        let _ = plan()?;
        path.to_owned()
    } else {
        env::current_exe()
            .ok()?
            .parent()?
            .parent()?
            .join("libexec/deox")
            .join(path)
    };
    path.is_file().then_some(path)
}

fn wild() -> Option<PathBuf> {
    if env::var_os("DEOX_USE_BFD").is_some() {
        return None;
    }
    let path = PathBuf::from(option_env!("DEOX_WILD")?);
    path.is_file().then_some(path)
}

// The binary distribution cannot embed the build host's sysroot. Ask the
// current system driver for its plan and fingerprint search paths as for Pixi.
fn system_plan() -> Option<String> {
    if !cfg!(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_env = "gnu"
    )) || !PLAN.is_empty()
        || crate::toolchain::OVERRIDES
            .iter()
            .any(|k| env::var_os(k).is_some())
    {
        return None;
    }
    let probe = Command::new("clang")
        .args(["-###", "/dev/null", "-lm", "-lpthread", "-o", "DEOX_OUTPUT"])
        .output()
        .ok()?;
    let log = String::from_utf8(probe.stderr).ok()?;
    if !probe.status.success() || log.contains("Configuration file:") {
        return None;
    }
    let args = crate::toolchain::link_args(&log, Path::new("/usr/bin/ld"))?;
    Some(args.join("\n"))
}

// A CLI invocation has a single toolchain. Overlap the probe with codegen.
static SYSTEM: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

pub fn prefetch() {
    if PLAN.is_empty() && cfg!(target_os = "linux") {
        let _ = std::thread::Builder::new().spawn(|| {
            SYSTEM.get_or_init(system_plan);
        });
    }
}

// Function snapshots already contain the archive. Keep the validated buffer
// alive until a cache miss actually requires a file for the linker.
pub enum Objects {
    Files(Vec<PathBuf>),
    Archive {
        path: PathBuf,
        bytes: Vec<u8>,
        start: usize,
    },
}

impl Objects {
    // In a cached snapshot the archive follows its source and member keys.
    pub fn archive(path: PathBuf, bytes: Vec<u8>, len: usize) -> Self {
        Self::Archive {
            path,
            start: bytes.len() - len,
            bytes,
        }
    }

    pub fn paths(&self) -> &[PathBuf] {
        match self {
            Self::Files(paths) => paths,
            Self::Archive { path, .. } => std::slice::from_ref(path),
        }
    }

    pub fn materialize(&self) -> Result<(), String> {
        if let Self::Archive { path, bytes, start } = self {
            fs::write(path, &bytes[*start..]).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

pub fn direct(
    inputs: &Objects,
    output: &Path,
    dir: Option<&Path>,
    entry: &Path,
    mode: &str,
    previous: Option<&Path>,
) -> Option<Result<bool, String>> {
    let objects = inputs.paths();
    let recipe = if let Some(recipe) = plan() {
        recipe
    } else {
        dir?;
        SYSTEM.get_or_init(system_plan).as_deref()?
    };
    let mut args = recipe.lines();
    let bfd = Path::new(args.next()?);
    let mut cmd = if let Some(path) = wild().filter(|_| !PLAN.is_empty()) {
        let mut c = Command::new(path);
        c.args(["--no-threads", "--no-fork"]);
        c
    } else {
        Command::new(bfd)
    };
    for arg in args {
        match arg {
            "/dev/null" if cfg!(target_os = "macos") && packed(objects) => {
                cmd.arg("-force_load").args(objects)
            }
            "/dev/null" if packed(objects) => cmd
                .arg("--whole-archive")
                .args(objects)
                .arg("--no-whole-archive"),
            "/dev/null" => cmd.args(objects),
            "DEOX_OUTPUT" => cmd.arg(output),
            v => cmd.arg(v),
        };
    }
    let key = dir.and_then(|d| link_key(d, &cmd, inputs, entry, mode, recipe));
    let result = run(cmd, key, inputs, output, previous);
    // Older system linkers may not understand --dependency-file.
    if result.is_err() && PLAN.is_empty() {
        return None;
    }
    Some(result)
}

pub fn packed(objects: &[PathBuf]) -> bool {
    matches!(objects, [one] if one.extension().is_some_and(|ext| ext == "a"))
}

// Overwrite the last successful link for this entry point and build mode.
fn link_key(
    dir: &Path,
    cmd: &Command,
    inputs: &Objects,
    entry: &Path,
    mode: &str,
    recipe: &str,
) -> Option<cache::Snapshot> {
    if env::vars_os().any(|(k, _)| k.as_encoded_bytes().starts_with(b"WILD_")) {
        return None;
    }
    let mut h = blake3::Hasher::new();
    h.update(recipe.as_bytes());
    h.update(&[packed(inputs.paths()) as u8]);
    // A new library in an earlier -L directory can change resolution even
    // when every previously selected library is still intact.
    let mut next = false;
    for arg in recipe.lines() {
        if next || arg.starts_with("-L") && arg.len() > 2 {
            let path = if next { arg } else { &arg[2..] };
            cache::stamp(&mut h, Path::new(path))?;
        }
        next = arg == "-L";
    }
    match inputs {
        Objects::Archive { bytes, start, .. } => {
            h.update(blake3::hash(&bytes[*start..]).as_bytes());
        }
        Objects::Files(objects) => {
            for obj in objects {
                let mut digest = blake3::Hasher::new();
                digest.update_reader(fs::File::open(obj).ok()?).ok()?;
                h.update(digest.finalize().as_bytes());
            }
        }
    }
    let source = entry.canonicalize().ok()?;
    let slot = blake3::hash(source.as_os_str().as_encoded_bytes());
    Some(cache::Snapshot {
        path: cache::entry(dir, "deox-link-v2", cmd.get_program(), mode, &slot)?
            .with_extension("dxe"),
        inputs: h.finalize(),
    })
}
fn fingerprint(deps: &[u8]) -> Option<blake3::Hash> {
    let mut h = blake3::Hasher::new();
    for path in std::str::from_utf8(deps).ok()?.lines() {
        cache::stamp(&mut h, Path::new(path))?;
    }
    Some(h.finalize())
}
fn restore(k: &cache::Snapshot, out: &Path, previous: Option<&Path>) -> Option<()> {
    let data = k.read()?;
    let (digest, rest) = data.split_at_checked(32)?;
    let end = rest.iter().position(|b| *b == 0)?;
    if digest != fingerprint(&rest[..end])?.as_bytes() {
        return None;
    }
    let saved = &rest[end + 1..];
    let bytes;
    let executable = if saved.len() == 32 {
        let path = previous?;
        if !path.symlink_metadata().ok()?.is_file() {
            return None;
        }
        bytes = fs::read(path).ok()?;
        if blake3::hash(&bytes).as_bytes() != saved {
            return None;
        }
        bytes.as_slice()
    } else {
        saved
    };
    if !cache::native_object(executable) {
        return None;
    }
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o777);
    }
    let mut f = options.write(true).create_new(true).open(out).ok()?;
    if f.write_all(executable).is_err() {
        let _ = fs::remove_file(out);
        return None;
    }
    Some(())
}
// ld64 emits a version followed by tagged, NUL-terminated paths. A failed
// library lookup also matters: a new file there could shadow an existing input.
fn darwin_paths(data: &[u8], objects: &[PathBuf], out: &Path) -> Option<String> {
    let mut records = data
        .strip_prefix(&[0])?
        .strip_suffix(&[0])?
        .split(|&b| b == 0);
    records.next()?.strip_prefix(b"@(#)PROGRAM:ld")?;
    let objects = objects
        .iter()
        .map(std::path::absolute)
        .collect::<Result<std::collections::HashSet<_>, _>>()
        .ok()?;
    let mut deps = std::collections::BTreeSet::new();
    let mut output_seen = false;
    let mut input_seen = false;
    for record in records {
        let (&tag, bytes) = record.split_first()?;
        let name = std::str::from_utf8(bytes).ok()?;
        if name.contains(['\n', '\r']) {
            return None;
        }
        let path = Path::new(name);
        match tag {
            0x10 if path.is_absolute() => {
                if !objects.contains(path) {
                    deps.insert(path);
                    input_seen = true;
                }
            }
            0x11 if path.is_absolute() && !path.try_exists().ok()? => {
                // ld64 probes many names in the same SDK search directory.
                // Its stamp covers new entries, so only stat that parent once.
                let parent = path.parent()?;
                if !deps.contains(parent) {
                    deps.insert(parent.ancestors().find(|p| p.is_dir())?);
                }
            }
            0x40 if path == out => output_seen = true,
            _ => return None,
        }
    }
    if !output_seen || !input_seen {
        return None;
    }
    let mut paths = String::new();
    for p in deps {
        paths.push_str(p.to_str()?);
        paths.push('\n');
    }
    Some(paths)
}

fn save(
    k: &cache::Snapshot,
    depfile: &Path,
    objects: &[PathBuf],
    out: &Path,
    compact: bool,
) -> Option<()> {
    let paths = if cfg!(target_os = "macos") {
        darwin_paths(&fs::read(depfile).ok()?, objects, out)?
    } else {
        let rules = fs::read_to_string(depfile).ok()?.replace("\\\n", " ");
        let line = rules
            .lines()
            .next()?
            .strip_prefix(out.to_str()?)?
            .strip_prefix(':')?;
        if line.contains('\\') {
            return None;
        }
        let deps = line
            .split_ascii_whitespace()
            .map(Path::new)
            .filter(|p| !objects.iter().any(|o| o == p))
            .collect::<std::collections::BTreeSet<_>>();
        if deps.is_empty() || deps.iter().any(|p| !p.is_absolute()) {
            return None;
        }
        let mut paths = String::new();
        for p in deps {
            paths.push_str(p.to_str()?);
            paths.push('\n')
        }
        paths
    };
    let mut data = fingerprint(paths.as_bytes())?.as_bytes().to_vec();
    data.extend_from_slice(paths.as_bytes());
    data.push(0);
    // Automatic projects already have a copy of the binary. Keep only a
    // receipt and revalidate its contents before staging the next output.
    if compact {
        let mut h = blake3::Hasher::new();
        h.update_reader(fs::File::open(out).ok()?).ok()?;
        data.extend_from_slice(h.finalize().as_bytes());
    } else {
        data.extend(fs::read(out).ok()?);
    }
    k.save(&data).ok()
}
fn run(
    mut cmd: Command,
    key: Option<cache::Snapshot>,
    inputs: &Objects,
    out: &Path,
    previous: Option<&Path>,
) -> Result<bool, String> {
    let deps = out.with_extension("d");
    if let Some(k) = &key {
        if restore(k, out, previous).is_some() {
            return Ok(true);
        }
        if cfg!(target_os = "macos") {
            cmd.arg("-dependency_info").arg(&deps);
        } else {
            cmd.arg(format!("--dependency-file={}", deps.display()));
        }
    }
    inputs.materialize()?;
    let status = cmd.status().map_err(|e| format!("linker: {e}"))?;
    if !status.success() {
        return Err(format!("linker failed ({status})"));
    }
    if let Some(k) = key {
        save(&k, &deps, inputs.paths(), out, previous.is_some());
    }
    Ok(false)
}
