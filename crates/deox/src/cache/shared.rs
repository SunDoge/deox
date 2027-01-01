//! A global action maps a complete LLVM unit and its toolchain to the digest
//! of one native object. Never relocate source paths or frontend identifiers.
use super::{Entries, default_dir, file_identity, publish, read_entry};
use blake3::Hash;
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const DAY: Duration = Duration::from_secs(86400);

pub struct Store {
    base: PathBuf,
    prefix: blake3::Hasher,
}

fn directory(path: &Path) -> Option<()> {
    super::private_dir(path).ok()?;
    path.symlink_metadata().ok()?.is_dir().then_some(())
}

fn touch(path: &Path) {
    if let Ok(f) = File::open(path)
        && let Ok(m) = f.metadata()
        && m.modified()
            .and_then(|t| t.elapsed().map_err(io::Error::other))
            .is_ok_and(|age| age >= DAY)
    {
        let _ = f.set_modified(SystemTime::now());
    }
}

impl Store {
    pub fn open(worker: &Path, kind: &str) -> Option<Self> {
        let base = default_dir().filter(|d| d.is_absolute())?.join("shared-v1");
        let mut prefix = Entries::new(&base, kind, worker.as_os_str(), "-O0")?.prefix;
        file_identity(&mut prefix, &std::env::current_exe().ok()?)?;
        directory(&base)?;
        directory(&base.join("actions"))?;
        directory(&base.join("cas"))?;
        super::maintenance::periodic(&base);
        Some(Self { base, prefix })
    }

    fn action(&self, ir: &Hash) -> PathBuf {
        let key = self.prefix.clone().update(ir.as_bytes()).finalize();
        self.base
            .join("actions")
            .join(format!("{}.dxa", key.to_hex()))
    }

    fn blob(&self, digest: &Hash) -> PathBuf {
        self.base
            .join("cas")
            .join(format!("{}.dxo", digest.to_hex()))
    }

    pub fn get(&self, ir: &Hash) -> Option<Vec<u8>> {
        let action = self.action(ir);
        let digest = Hash::from_bytes(read_entry(&action)?.try_into().ok()?);
        let blob = self.blob(&digest);
        let bytes = read_entry(&blob)?;
        if !crate::cache::native_object(&bytes) || blake3::hash(&bytes) != digest {
            return None;
        }
        touch(&action);
        touch(&blob);
        Some(bytes)
    }

    pub fn put(&self, ir: &Hash, bytes: &[u8]) {
        let digest = blake3::hash(bytes);
        let blob = self.blob(&digest);
        // Atomic publication in dependency order. A racing collector or a
        // failed write merely turns a subsequent lookup into a miss.
        if read_entry(&blob).as_deref() == Some(bytes) || publish(&blob, bytes).is_ok() {
            let _ = publish(&self.action(ir), digest.as_bytes());
        }
    }
}

// A portable frontend index points to a verified project checkpoint. Never
// publish another copy of source text in the global store. Replacing or
// cleaning the originating project simply invalidates the reference.
#[derive(Default)]
pub struct Groups {
    pub previous: Vec<[u8; 32]>,
    pub current: std::sync::OnceLock<Vec<[u8; 32]>>,
}

impl Groups {
    pub fn mask(&self) -> u64 {
        let Some(keys) = self.current.get() else {
            return 0;
        };
        if keys.len() != self.previous.len() {
            return 0;
        }
        keys.iter()
            .zip(&self.previous)
            .enumerate()
            .fold(0, |bits, (i, (a, b))| bits | (u64::from(a == b) << i))
    }
}

pub struct Frontend<'a> {
    pub groups: Option<&'a Groups>,
    pub snapshot: super::Snapshot,
    pub index: Option<PathBuf>,
}

impl Store {
    pub fn frontend(&self, source: Hash) -> PathBuf {
        self.action(&source).with_extension("dxi")
    }
}

impl Frontend<'_> {
    fn coordinates(&self) -> Option<(Hash, Hash)> {
        let path = &self.snapshot.path;
        Some((
            Hash::from_hex(path.parent()?.file_name()?.to_str()?).ok()?,
            Hash::from_hex(path.file_stem()?.to_str()?).ok()?,
        ))
    }

    fn relocate(&self) -> Option<Vec<u8>> {
        let bytes = read_entry(self.index.as_ref()?)?;
        let [project, slot, digest]: [[u8; 32]; 3] = bytes.as_chunks::<32>().0.try_into().ok()?;
        let dir = self
            .snapshot
            .path
            .parent()?
            .parent()?
            .join(Hash::from_bytes(project).to_hex().as_str());
        let path = dir.join(format!("{}.dxm", Hash::from_bytes(slot).to_hex()));
        if dir.is_symlink() || path.is_symlink() || path == self.snapshot.path {
            return None;
        }
        let other = super::Snapshot {
            path,
            inputs: self.snapshot.inputs,
        };
        let data = other.read()?;
        if blake3::hash(&data).as_bytes() != &digest {
            return None;
        }
        // Subsequent edits must keep working after the original checkout goes away.
        let _ = self.snapshot.save(&data);
        Some(data)
    }
}

impl deox_compiler::FrontendCache for Frontend<'_> {
    fn grouped(&self) -> bool {
        self.groups.is_some()
    }
    fn reuse_groups(&self, keys: &[[u8; 32]]) -> u64 {
        let Some(groups) = self.groups else { return 0 };
        groups.current.get_or_init(|| keys.to_vec());
        groups.mask()
    }

    fn load(&self) -> Option<Vec<u8>> {
        self.snapshot.read().or_else(|| self.relocate())
    }

    fn publish(&self, data: &[u8]) {
        if let Err(e) = self.snapshot.save(data) {
            eprintln!("frontend cache write skipped: {e}");
        } else if let Some(path) = &self.index
            && let Some((project, slot)) = self.coordinates()
        {
            let index = [
                *project.as_bytes(),
                *slot.as_bytes(),
                *blake3::hash(data).as_bytes(),
            ];
            let _ = publish(path, index.as_flattened());
        }
    }
}
