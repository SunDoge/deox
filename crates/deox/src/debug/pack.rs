//! One checksummed snapshot per entry point. Keep the last indexed archive
//! and each member's IR key together. An edit can borrow unchanged ELF bytes
//! directly from the snapshot, without materializing N files for the linker.
use super::{Codegen, Mode, batch, partition};
use crate::backend::archive;
use crate::cache;
use ar_archive_writer::DEFAULT_OBJECT_READER;
use blake3::Hash;
use deox_compiler::{Sources, Timer};
use object::read::archive::ArchiveFile;
use std::{
    borrow::Cow,
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

struct Snapshot<'a> {
    source: Hash,
    keys: &'a [[u8; 32]],
    archive: &'a [u8],
}

fn symbols(object: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut names = vec![];
    let valid = (DEFAULT_OBJECT_READER.get_symbols)(object, &mut |name| {
        names.push(name.to_vec());
        Ok(())
    })
    .ok()?;
    valid.then_some(names)
}

impl<'a> Snapshot<'a> {
    fn parse(bytes: &'a [u8]) -> Option<Self> {
        let (source, rest) = bytes.split_first_chunk::<32>()?;
        let (count, rest) = rest.split_first_chunk::<4>()?;
        let count = u32::from_le_bytes(*count) as usize;
        if count == 0 || count > cache::MAX_UNITS {
            return None;
        }
        let (keys, archive) = rest.split_at_checked(count * 32)?;
        archive.starts_with(b"!<arch>\n").then_some(Self {
            source: Hash::from_bytes(*source),
            keys: keys.as_chunks::<32>().0,
            archive,
        })
    }

    fn objects(&self) -> Option<HashMap<Hash, &'a [u8]>> {
        let file = ArchiveFile::parse(self.archive).ok()?;
        let mut members = file.members();
        let mut objects = HashMap::with_capacity(self.keys.len());
        for key in self.keys {
            let bytes = members.next()?.ok()?.data(self.archive).ok()?;
            if !bytes.starts_with(b"\x7fELF") {
                return None;
            }
            objects.insert(Hash::from_bytes(*key), bytes);
        }
        members.next().is_none().then_some(objects)
    }

    // Edits to constants often leave member sizes and defined symbols intact.
    // In that case every offset and symbol in the GNU index is still valid.
    // Rebuild normally on a changed layout, symbol list or member count.
    fn replace_members(&self, keys: &[[u8; 32]], objects: &[&[u8]]) -> Option<Vec<u8>> {
        if self.keys.len() != keys.len() {
            return None;
        }
        let file = ArchiveFile::parse(self.archive).ok()?;
        let mut members = file.members();
        let mut edits = vec![];
        for (i, key) in keys.iter().enumerate() {
            let member = members.next()?.ok()?;
            if self.keys[i] != *key {
                let old = member.data(self.archive).ok()?;
                let new = objects[i];
                if old.len() != new.len() || symbols(old)? != symbols(new)? {
                    return None;
                }
                edits.push((member.file_range().0 as usize, new));
            }
        }
        let mut patched = self.archive.to_vec();
        for (offset, new) in edits {
            patched[offset..offset + new.len()].copy_from_slice(new);
        }
        Some(patched)
    }

    fn save(&self, path: &Path) {
        let mut bytes = Vec::with_capacity(36 + 32 * self.keys.len() + self.archive.len());
        bytes.extend_from_slice(self.source.as_bytes());
        bytes.extend_from_slice(&(self.keys.len() as u32).to_le_bytes());
        bytes.extend_from_slice(self.keys.as_flattened());
        bytes.extend_from_slice(self.archive);
        if let Err(e) = cache::publish(path, &bytes) {
            eprintln!("function cache write skipped: {e}")
        }
    }
}

impl Codegen<'_> {
    fn snapshot_key(&self, sources: &Sources) -> Option<(PathBuf, Hash)> {
        let kind = if sources.tests().is_empty() {
            self.kind()
        } else {
            "LLVM debug tests"
        };
        let entries = cache::Entries::new(self.dir?, kind, self.worker.as_os_str(), "-O0")?;
        // This key only selects a candidate, never authorizes a hit. Even
        // concurrent builds can share a directory: compare either the full
        // source/driver fingerprint or each complete, verified unit's IR.
        let root = fs::canonicalize(sources.location(0).0).ok()?;
        let file = entries
            .entry(&blake3::hash(root.as_os_str().as_encoded_bytes()))
            .with_extension("dxf");
        Some((file, cache::source_key(sources, self.trace, kind)?))
    }

    pub(super) fn packed(
        &mut self,
        sources: &Sources,
        ir: &Path,
        timer: &mut Timer,
    ) -> Result<PathBuf, String> {
        let output = ir.with_extension("a");
        let key = self.snapshot_key(sources);
        let cached = key.as_ref().and_then(|(path, _)| cache::read_entry(path));
        let previous = cached.as_deref().and_then(Snapshot::parse);
        if let Some(old) = &previous
            && key.as_ref().is_some_and(|(_, id)| old.source == *id)
        {
            fs::write(&output, old.archive).map_err(|e| e.to_string())?;
            timer.mark("source + object cache hit");
            return Ok(output);
        }
        let code = self.ir(sources, timer)?;
        let units =
            partition(&code, Mode::Function).ok_or("unexpected generated function format")?;
        let reused = previous
            .as_ref()
            .and_then(Snapshot::objects)
            .unwrap_or_default();
        let mut keys = Vec::with_capacity(units.len());
        let mut missing = Vec::new();
        let mut objects = Vec::with_capacity(units.len());
        for unit in &units {
            let digest = blake3::hash(unit.as_bytes());
            let object = reused.get(&digest).copied();
            if object.is_none() {
                missing.push(unit.as_str());
            }
            keys.push(*digest.as_bytes());
            objects.push(object);
        }
        self.report(timer, units.len(), missing.len());
        let archive = if let Some(old) = &previous
            && old.keys == keys
        {
            timer.mark("object cache hit");
            Cow::Borrowed(old.archive)
        } else {
            timer.mark("function cache lookup");
            let generated = batch(self.worker, ir, &missing)?;
            timer.mark("LLVM debug codegen");
            let mut fresh = generated.iter();
            let objects = objects
                .into_iter()
                .map(|hit| hit.unwrap_or_else(|| fresh.next().unwrap().as_slice()))
                .collect::<Vec<_>>();
            let patched = previous
                .as_ref()
                .and_then(|old| old.replace_members(&keys, &objects));
            Cow::Owned(match patched {
                Some(bytes) => bytes,
                None => archive(&objects)?,
            })
        };
        fs::write(&output, &archive).map_err(|e| e.to_string())?;
        if let Some((path, source)) = key {
            Snapshot {
                source,
                keys: &keys,
                archive: &archive,
            }
            .save(&path);
        }
        timer.mark("function archive");
        Ok(output)
    }
}
