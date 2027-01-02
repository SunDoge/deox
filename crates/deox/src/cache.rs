//! Module object cache. Keys refer to the actual backend, never the requested
//! fallback policy. Source indices store ordered object digests only.
mod maintenance;
mod project;
pub mod shared;
pub use maintenance::manage;
pub use project::{Strategy, clean};

use deox_compiler::Timer;
use std::{
    env,
    ffi::OsStr,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(path)
}

pub fn default_dir() -> Option<PathBuf> {
    env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .filter(|p| !p.is_empty())
                .map(|p| PathBuf::from(p).join(".cache"))
        })
        .map(|p| p.join("deox"))
}

fn resolve(exe: &OsStr) -> Option<PathBuf> {
    let path = Path::new(exe);
    if path.components().count() > 1 {
        return path.canonicalize().ok();
    }
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(path))
        .map(|p| {
            if cfg!(windows) && p.extension().is_none() {
                p.with_extension("exe")
            } else {
                p
            }
        })
        .find(|p| p.is_file())?
        .canonicalize()
        .ok()
}
pub fn file_identity(hash: &mut blake3::Hasher, path: &Path) -> Option<()> {
    hash.update(path.as_os_str().as_encoded_bytes());
    stamp(hash, path)
}

#[cfg(not(unix))]
pub fn stamp(hash: &mut blake3::Hasher, path: &Path) -> Option<()> {
    // No Unix inode/ctime pair. Hash the file rather than trusting mtime.
    hash.update_reader(fs::File::open(path).ok()?).ok()?;
    Some(())
}

#[cfg(unix)]
pub fn stamp(hash: &mut blake3::Hasher, path: &Path) -> Option<()> {
    use std::os::unix::fs::MetadataExt;
    let metadata = path.metadata().ok()?;
    for number in [
        metadata.dev(),
        metadata.ino(),
        metadata.size(),
        metadata.ctime() as u64,
        metadata.ctime_nsec() as u64,
    ] {
        hash.update(&number.to_le_bytes());
    }
    Some(())
}

pub fn entry(
    dir: &Path,
    kind: &str,
    tool: &OsStr,
    opt: &str,
    ir: &blake3::Hash,
) -> Option<PathBuf> {
    Some(Entries::new(dir, kind, tool, opt)?.entry(ir))
}

// All units in one invocation share tool identity, environment and lockfile.
// Compute that prefix once even when there are thousands of function units.
pub struct Entries<'a> {
    dir: &'a Path,
    prefix: blake3::Hasher,
}
impl<'a> Entries<'a> {
    pub fn new(dir: &'a Path, kind: &str, tool: &OsStr, opt: &str) -> Option<Self> {
        let path = resolve(tool)?;

        let mut hash = blake3::Hasher::new();
        for val in [
            "deox-object-v2",
            env!("CARGO_PKG_VERSION"),
            env::consts::ARCH,
            env::consts::OS,
            kind,
            opt,
        ] {
            hash.update(val.as_bytes());
            hash.update(&[0]);
        }
        hash.update(include_bytes!("../../../pixi.lock"));
        file_identity(&mut hash, &path)?;
        for name in [
            "CONDA_PREFIX",
            "LD_LIBRARY_PATH",
            "CLANG_CONFIG_FILE_SYSTEM_DIR",
            "CLANG_CONFIG_FILE_USER_DIR",
            "CCC_OVERRIDE_OPTIONS",
            #[cfg(target_os = "macos")]
            "MACOSX_DEPLOYMENT_TARGET",
            #[cfg(target_os = "macos")]
            "SDKROOT",
            #[cfg(target_os = "macos")]
            "DEVELOPER_DIR",
            "DEOX_CACHE_EPOCH",
        ] {
            hash.update(&[0]);
            hash.update(env::var_os(name).unwrap_or_default().as_encoded_bytes());
        }
        Some(Self { dir, prefix: hash })
    }
    pub fn entry(&self, ir: &blake3::Hash) -> PathBuf {
        let mut hash = self.prefix.clone();
        hash.update(ir.as_bytes());
        self.dir.join(format!("{}.dxo", hash.finalize().to_hex()))
    }
}
fn checksum(path: &Path, prefix: &[u8], data: &[u8]) -> blake3::Hash {
    let mut h = blake3::Hasher::new();
    h.update(path.file_name().unwrap().as_encoded_bytes());
    h.update(prefix);
    h.update(data);
    h.finalize()
}
pub fn read_entry(entry: &Path) -> Option<Vec<u8>> {
    read_prefixed(entry, &[])
}
// A stable path selects the most recent snapshot. Its input digest must
// still match. Check the header before reading a potentially large executable.
pub struct Snapshot {
    pub path: PathBuf,
    pub inputs: blake3::Hash,
}
impl Snapshot {
    pub fn read(&self) -> Option<Vec<u8>> {
        read_prefixed(&self.path, self.inputs.as_bytes())
    }
    pub fn save(&self, data: &[u8]) -> io::Result<()> {
        publish_prefixed(&self.path, self.inputs.as_bytes(), data)
    }
}
fn read_prefixed(entry: &Path, prefix: &[u8]) -> Option<Vec<u8>> {
    // Another build may replace the path, so use one descriptor throughout.
    let mut file = fs::File::open(entry).ok()?;
    let mut header = [0; 64];
    let header = &mut header[..32 + prefix.len()];
    file.read_exact(header).ok()?;
    let (digest, key) = header.split_at(32);
    if key != prefix {
        return None;
    }
    let mut data = Vec::new();
    file.read_to_end(&mut data).ok()?;
    (checksum(entry, prefix, &data).as_bytes() == digest).then_some(data)
}
// Cache keys already include the host OS and architecture. Reject entries
// that do not contain the object format expected by the native linker.
pub fn native_object(bytes: &[u8]) -> bool {
    if cfg!(windows) {
        matches!(
            object::FileKind::parse(bytes),
            Ok(object::FileKind::Coff | object::FileKind::CoffBig)
        )
    } else if cfg!(target_os = "macos") {
        matches!(
            object::FileKind::parse(bytes),
            Ok(object::FileKind::MachO64)
        )
    } else {
        bytes.starts_with(b"\x7fELF")
    }
}

pub fn restore(entry: &Path, obj: &Path) -> bool {
    read_entry(entry).is_some_and(|data| native_object(&data) && fs::write(obj, data).is_ok())
}
pub fn publish(entry: &Path, data: &[u8]) -> io::Result<()> {
    publish_prefixed(entry, &[], data)
}
// read_entry with an empty prefix returns the concatenated prefix and data.
pub(crate) fn publish_prefixed(entry: &Path, prefix: &[u8], data: &[u8]) -> io::Result<()> {
    fs::create_dir_all(entry.parent().unwrap())?;
    let tmp = entry.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = (|| {
        file.write_all(checksum(entry, prefix, data).as_bytes())?;
        file.write_all(prefix)?;
        file.write_all(data)?;
        fs::rename(&tmp, entry)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
pub struct Objects<'a> {
    pub dir: Option<&'a Path>,
    pub opt: &'a str,
    pub obj: &'a Path,
}
impl Objects<'_> {
    pub fn codegen(
        &self,
        kind: &str,
        tool: &OsStr,
        ir: &Path,
        timer: &mut Timer,
        generate: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let key = self.dir.and_then(|dir| {
            entry(
                dir,
                kind,
                tool,
                self.opt,
                &blake3::hash(&fs::read(ir).ok()?),
            )
        });
        if let Some(k) = &key {
            if restore(k, self.obj) {
                timer.mark("object cache hit");
                return Ok(());
            }
            timer.mark("object cache miss")
        }
        generate()?;
        timer.mark(kind);
        if let Some(k) = key {
            if let Err(e) = fs::read(self.obj).and_then(|data| publish(&k, &data)) {
                eprintln!("cache write skipped: {e}")
            }
            timer.mark("object cache write")
        }
        Ok(())
    }
}

pub const MAX_UNITS: usize = 4096;

pub fn source_key(
    sources: &deox_compiler::Sources,
    trace: bool,
    backend: &str,
) -> Option<blake3::Hash> {
    let mut hash = blake3::Hasher::new();
    hash.update(b"deox-sources-v2");
    hash.update(backend.as_bytes());
    stamp(&mut hash, &env::current_exe().ok()?)?;
    hash.update(&[trace as u8]);
    hash.update(sources.fingerprint().as_bytes());
    Some(hash.finalize())
}

// The ABI description is independent of codegen and link flags. The
// source key also pins the exact compiler that checked these declarations.
fn binding_snapshot(
    sources: &deox_compiler::Sources,
    dir: Option<&Path>,
    kind: &str,
    ext: &str,
) -> Option<Snapshot> {
    let root = fs::canonicalize(sources.location(0).0).ok()?;
    let slot = blake3::hash(root.as_os_str().as_encoded_bytes());
    Some(Snapshot {
        path: dir?.join(format!("{}.{ext}", slot.to_hex())),
        inputs: source_key(sources, false, kind)?,
    })
}

pub fn c_interface(
    sources: &deox_compiler::Sources,
    c: &mut deox_compiler::CInterface,
    dir: Option<&Path>,
    timer: &mut Timer,
) -> Result<(), String> {
    let snapshot = binding_snapshot(sources, dir, "C interface", "dxc");
    if c.header.is_empty() {
        if let Some(saved) = snapshot
            .as_ref()
            .and_then(Snapshot::read)
            .and_then(|data| serde_json::from_slice(&data).ok())
        {
            *c = saved;
            timer.mark("C interface cache hit");
            return Ok(());
        }
        *c = sources.c_interface(timer)?;
    }
    if let Some(snapshot) = snapshot
        && let Err(e) = snapshot.save(&serde_json::to_vec(c).map_err(|e| e.to_string())?)
    {
        eprintln!("C interface cache write skipped: {e}");
    }
    Ok(())
}

pub fn bindings(
    sources: &deox_compiler::Sources,
    generated: String,
    dir: Option<&Path>,
    timer: &mut Timer,
) -> Result<Vec<u8>, String> {
    let snapshot = binding_snapshot(sources, dir, "Rust bindings", "dxr");
    let data = if generated.is_empty() {
        if let Some(bytes) = snapshot.as_ref().and_then(Snapshot::read) {
            timer.mark("bindings cache hit");
            return Ok(bytes);
        }
        sources.rust_bindings(timer, false)?.into_bytes()
    } else {
        generated.into_bytes()
    };
    if let Some(k) = snapshot
        && let Err(e) = k.save(&data)
    {
        eprintln!("bindings cache write skipped: {e}")
    }
    Ok(data)
}

// The index contains only a validated IR digest, never paths or executables.
// Tool, optimization, epoch and object checksum checks still apply on hits.
pub struct Index {
    path: PathBuf,
}
impl Index {
    pub fn new(
        dir: &Path,
        sources: &deox_compiler::Sources,
        trace: bool,
        backend: &str,
    ) -> Option<Self> {
        let digest = source_key(sources, trace, backend)?;
        Some(Self {
            path: dir.join(format!("{}.dxi", digest.to_hex())),
        })
    }
    pub fn digest(&self) -> Option<blake3::Hash> {
        blake3::Hash::from_slice(&read_entry(&self.path)?).ok()
    }
    pub fn restore(&self, opt: &str, obj: &Path) -> bool {
        let Some(digest) = self.digest() else {
            return false;
        };
        entry(
            self.path.parent().unwrap(),
            "LLVM codegen",
            OsStr::new("clang"),
            opt,
            &digest,
        )
        .is_some_and(|k| restore(&k, obj))
    }
    pub fn restore_all(&self, ir: &Path, entries: &Entries<'_>) -> Option<Vec<PathBuf>> {
        let keys = read_entry(&self.path)?;
        if keys.is_empty() || !keys.len().is_multiple_of(32) || keys.len() > MAX_UNITS * 32 {
            return None;
        }
        keys.as_chunks::<32>()
            .0
            .iter()
            .enumerate()
            .map(|(i, bytes)| {
                let digest = blake3::Hash::from_slice(bytes).ok()?;
                let k = entries.entry(&digest);
                let obj = ir.with_extension(format!("{i}.o"));
                restore(&k, &obj).then_some(obj)
            })
            .collect()
    }
    pub fn save(&self, ir: &str) {
        self.save_keys(blake3::hash(ir.as_bytes()).as_bytes())
    }
    pub fn save_keys(&self, keys: &[u8]) {
        if let Err(e) = publish(&self.path, keys) {
            eprintln!("source index write skipped: {e}")
        }
    }
}

// Both native LLVM paths use the ordered IR digests to restore a complete
// build, or recompile only missed units. Publish a new index after success.
pub struct Units<'a> {
    entries: Option<Entries<'a>>,
    index: Option<Index>,
}

pub enum Batch {
    Debug,
    Optimized,
}

impl<'a> Units<'a> {
    pub fn new(
        dir: Option<&'a Path>,
        sources: &deox_compiler::Sources,
        trace: bool,
        kind: &str,
        tool: &OsStr,
        opt: &str,
    ) -> Self {
        let entries = dir.and_then(|d| Entries::new(d, kind, tool, opt));
        let index = dir
            .filter(|_| entries.is_some())
            .and_then(|d| Index::new(d, sources, trace, kind));
        Self { entries, index }
    }

    pub fn restore(&self, ir: &Path, timer: &mut Timer) -> Option<Vec<PathBuf>> {
        let paths = self
            .index
            .as_ref()?
            .restore_all(ir, self.entries.as_ref()?)?;
        timer.mark("source + object cache hit");
        Some(paths)
    }

    pub fn compile(
        self,
        ir: &Path,
        units: &[impl AsRef<str>],
        batch: Batch,
        timer: &mut Timer,
        generate: impl FnOnce(&[&str]) -> Result<Vec<Vec<u8>>, String>,
    ) -> Result<Vec<PathBuf>, String> {
        let mut paths = vec![];
        let mut keys = vec![];
        let mut missing = vec![];
        let mut jobs = vec![];
        for (i, unit) in units.iter().enumerate() {
            let obj = ir.with_extension(format!("{i}.o"));
            paths.push(obj.clone());
            let key = self.entries.as_ref().map(|e| {
                let hash = blake3::hash(unit.as_ref().as_bytes());
                keys.extend_from_slice(hash.as_bytes());
                e.entry(&hash)
            });
            if key.as_ref().is_some_and(|k| restore(k, &obj)) {
                continue;
            }
            missing.push(unit.as_ref());
            jobs.push((key, obj));
        }
        let (label, stage) = match batch {
            Batch::Debug => ("debug", "LLVM debug codegen"),
            Batch::Optimized => ("optimized", "LLVM codegen"),
        };
        if timer.enabled {
            eprintln!(
                "{label} units: {} reused, {} compiled",
                units.len() - missing.len(),
                missing.len()
            );
        }
        if missing.is_empty() {
            timer.mark("object cache hit");
        } else {
            let data = generate(&missing)?;
            timer.mark(stage);
            if data.len() != jobs.len() {
                return Err("LLVM codegen returned an incomplete batch".into());
            }
            for ((key, obj), data) in jobs.into_iter().zip(data) {
                fs::write(obj, &data).map_err(|e| e.to_string())?;
                if let Some(k) = key
                    && let Err(e) = publish(&k, &data)
                {
                    eprintln!("cache write skipped: {e}");
                }
            }
        }
        if let Some(idx) = self.index {
            idx.save_keys(&keys)
        }
        Ok(paths)
    }
}
