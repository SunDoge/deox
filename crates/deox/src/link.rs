//! Reuse the pinned Clang plan. Only data, never linker arguments or
//! commands, comes from the local build cache.
use crate::cache;
use std::{
    env, fs,
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
};
const PLAN: &str = include_str!(concat!(env!("OUT_DIR"), "/link.args"));

fn plan() -> Option<(&'static Path, std::str::Lines<'static>)> {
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
    Some((exe, args))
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

pub fn direct(
    objects: &[PathBuf],
    output: &Path,
    dir: Option<&Path>,
    entry: &Path,
    mode: &str,
) -> Option<Result<bool, String>> {
    let (bfd, args) = plan()?;
    let mut cmd = if let Some(path) = wild() {
        let mut c = Command::new(path);
        c.args(["--no-threads", "--no-fork"]);
        c
    } else {
        Command::new(bfd)
    };
    for arg in args {
        match arg {
            "/dev/null" if packed(objects) => cmd
                .arg("--whole-archive")
                .args(objects)
                .arg("--no-whole-archive"),
            "/dev/null" => cmd.args(objects),
            "DEOX_OUTPUT" => cmd.arg(output),
            v => cmd.arg(v),
        };
    }
    let key = dir.and_then(|d| link_key(d, &cmd, objects, entry, mode));
    Some(run(cmd, key, objects, output))
}

pub fn packed(objects: &[PathBuf]) -> bool {
    matches!(objects, [one] if one.extension().is_some_and(|ext| ext == "a"))
}

// Overwrite the last successful link for this entry point and build mode.
// Only the checked input digest authorizes a hit, even for concurrent builds.
struct LinkKey {
    path: PathBuf,
    inputs: blake3::Hash,
}

fn link_key(
    dir: &Path,
    cmd: &Command,
    objects: &[PathBuf],
    entry: &Path,
    mode: &str,
) -> Option<LinkKey> {
    if env::vars_os().any(|(k, _)| k.as_encoded_bytes().starts_with(b"WILD_")) {
        return None;
    }
    let mut h = blake3::Hasher::new();
    h.update(PLAN.as_bytes());
    h.update(&[packed(objects) as u8]);
    // A new library in an earlier -L directory can change resolution even
    // when every previously selected library is still intact.
    let mut next = false;
    for arg in PLAN.lines() {
        if next || arg.starts_with("-L") && arg.len() > 2 {
            let path = if next { arg } else { &arg[2..] };
            stamp(&mut h, Path::new(path))?;
        }
        next = arg == "-L";
    }
    for obj in objects {
        h.update(blake3::hash(&fs::read(obj).ok()?).as_bytes());
    }
    let source = entry.canonicalize().ok()?;
    let slot = blake3::hash(source.as_os_str().as_encoded_bytes());
    Some(LinkKey {
        path: cache::entry(dir, "deox-link-v2", cmd.get_program(), mode, &slot)?
            .with_extension("dxe"),
        inputs: h.finalize(),
    })
}
fn stamp(h: &mut blake3::Hasher, p: &Path) -> Option<()> {
    let m = p.metadata().ok()?;
    for n in [
        m.dev(),
        m.ino(),
        m.len(),
        m.ctime() as u64,
        m.ctime_nsec() as u64,
    ] {
        h.update(&n.to_le_bytes());
    }
    Some(())
}
fn fingerprint(deps: &[u8]) -> Option<blake3::Hash> {
    let mut h = blake3::Hasher::new();
    for path in std::str::from_utf8(deps).ok()?.lines() {
        stamp(&mut h, Path::new(path))?;
    }
    Some(h.finalize())
}
fn restore(k: &LinkKey, out: &Path) -> Option<()> {
    let data = cache::read_matching_entry(&k.path, &k.inputs)?;
    let (digest, rest) = data.split_at_checked(32)?;
    let end = rest.iter().position(|b| *b == 0)?;
    let elf = &rest[end + 1..];
    if digest != fingerprint(&rest[..end])?.as_bytes() || !elf.starts_with(b"\x7fELF") {
        return None;
    }
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o777)
        .open(out)
        .ok()?;
    if f.write_all(elf).is_err() {
        let _ = fs::remove_file(out);
        return None;
    }
    Some(())
}
fn save(k: &LinkKey, depfile: &Path, objects: &[PathBuf], out: &Path) -> Option<()> {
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
    let mut data = k.inputs.as_bytes().to_vec();
    data.extend_from_slice(fingerprint(paths.as_bytes())?.as_bytes());
    data.extend_from_slice(paths.as_bytes());
    data.push(0);
    data.extend(fs::read(out).ok()?);
    cache::publish(&k.path, &data).ok()
}
fn run(
    mut cmd: Command,
    key: Option<LinkKey>,
    objects: &[PathBuf],
    out: &Path,
) -> Result<bool, String> {
    let deps = out.with_extension("d");
    if let Some(k) = &key {
        if restore(k, out).is_some() {
            return Ok(true);
        }
        cmd.arg(format!("--dependency-file={}", deps.display()));
    }
    let status = cmd.status().map_err(|e| format!("linker: {e}"))?;
    if !status.success() {
        return Err(format!("linker failed ({status})"));
    }
    if let Some(k) = key {
        save(&k, &deps, objects, out);
    }
    Ok(false)
}
