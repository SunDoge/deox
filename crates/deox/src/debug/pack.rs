//! One checksummed snapshot per entry point. Keep the last indexed archive
//! and each member's IR key together. An edit can borrow unchanged native object bytes
//! directly from the snapshot, without materializing N files for the linker.
use super::{Codegen, Mode, batch};
use crate::backend::archive;
use crate::cache;
use crate::link::Objects;
use ar_archive_writer::DEFAULT_OBJECT_READER;
use blake3::Hash;
use deox_compiler::{Sources, Timer};
use object::read::archive::ArchiveFile;
use std::{borrow::Cow, collections::HashMap, path::Path};

struct Snapshot<'a> {
    source: Hash,
    keys: &'a [[u8; 32]],
    groups: &'a [[u8; 32]],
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
        let raw = u32::from_le_bytes(*count);
        let count = (raw & 0x7fff_ffff) as usize;
        if count == 0 || count > cache::MAX_UNITS {
            return None;
        }
        let (keys, rest) = rest.split_at_checked(count * 32)?;
        let (groups, archive) =
            rest.split_at_checked(if raw >> 31 == 1 { count * 32 } else { 0 })?;
        archive.starts_with(b"!<arch>\n").then_some(Self {
            source: Hash::from_bytes(*source),
            keys: keys.as_chunks::<32>().0,
            groups: groups.as_chunks::<32>().0,
            archive,
        })
    }

    fn objects(&self) -> Option<HashMap<Hash, &'a [u8]>> {
        let file = ArchiveFile::parse(self.archive).ok()?;
        let mut members = file.members();
        let mut objects = HashMap::with_capacity(self.keys.len());
        for key in self.keys {
            let bytes = members.next()?.ok()?.data(self.archive).ok()?;
            if !crate::cache::native_object(bytes) {
                return None;
            }
            objects.insert(Hash::from_bytes(*key), bytes);
        }
        members.next().is_none().then_some(objects)
    }

    // Edits to constants often leave member sizes and defined symbols intact.
    // In that case every offset and symbol in the archive index is still valid.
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
        let mut bytes = Vec::with_capacity(36 + 32 * (self.keys.len() + self.groups.len()));
        bytes.extend_from_slice(self.source.as_bytes());
        let count = self.keys.len() as u32 | (u32::from(!self.groups.is_empty()) << 31);
        bytes.extend_from_slice(&count.to_le_bytes());
        bytes.extend_from_slice(self.keys.as_flattened());
        bytes.extend_from_slice(self.groups.as_flattened());
        if let Err(e) = cache::publish_prefixed(path, &bytes, self.archive) {
            eprintln!("function cache write skipped: {e}")
        }
    }
}

impl Codegen<'_> {
    pub(super) fn packed(
        &mut self,
        worker: &Path,
        sources: &Sources,
        ir: &Path,
        limit: usize,
        automatic: bool,
        timer: &mut Timer,
    ) -> Result<Objects, String> {
        let output = ir.with_extension("a");
        // A slot selects a candidate. Check either the complete source key
        // or a matching simplified MIR group / complete LLVM unit digest.
        let mut key = self.snapshot(sources, "dxf");
        if let Some(k) = &mut key {
            // An explicit --function-cache can point at the automatic
            // directory. A full hit must respect the requested granularity.
            k.inputs = blake3::Hasher::new()
                .update(k.inputs.as_bytes())
                .update(&limit.to_le_bytes())
                .finalize();
        }
        let cached = key
            .as_ref()
            .and_then(|k| cache::read_entry(&k.path))
            .unwrap_or_default();
        let previous = Snapshot::parse(&cached);
        if let Some(old) = &previous
            && key.as_ref().is_some_and(|k| old.source == k.inputs)
        {
            let len = old.archive.len();
            timer.mark("source + object cache hit");
            return Ok(Objects::archive(output, cached, len));
        }
        let shared = automatic
            .then(|| cache::shared::Store::open(worker, self.kind()))
            .flatten();
        let reused = previous
            .as_ref()
            .and_then(Snapshot::objects)
            .unwrap_or_default();
        let groups = cache::shared::Groups {
            previous: previous
                .as_ref()
                .filter(|_| !reused.is_empty())
                .map(|s| s.groups.to_vec())
                .unwrap_or_default(),
            ..Default::default()
        };
        let code = self.ir(
            sources,
            shared.as_ref(),
            automatic.then_some(&groups),
            timer,
        )?;
        let skip = groups.mask();
        if timer.enabled && skip != 0 {
            eprintln!("IR groups skipped: {}", skip.count_ones());
        }
        let units = crate::partition::partition_dirty(&code, Mode::Function { limit }, skip)
            .ok_or("unexpected generated function format")?;
        let fingerprints = groups.current.get().map(Vec::as_slice).unwrap_or_default();
        if !fingerprints.is_empty() && fingerprints.len() != units.len() {
            return Err("inconsistent debug group count".into());
        }
        if timer.enabled {
            let grouped = code.matches("define ").nth(units.len()).is_some();
            eprintln!(
                "debug cache: {}",
                if grouped { "grouped" } else { "per function" }
            );
        }
        drop(code);
        let mut hits = 0;
        let mut keys = Vec::with_capacity(units.len());
        let mut missing = Vec::new();
        let mut objects = Vec::with_capacity(units.len());
        for (i, unit) in units.iter().enumerate() {
            if unit.is_empty() {
                let key = previous.as_ref().ok_or("missing group snapshot")?.keys[i];
                let object = reused
                    .get(&Hash::from_bytes(key))
                    .ok_or("missing group object")?;
                keys.push(key);
                objects.push(Some(Cow::Borrowed(*object)));
                continue;
            }
            let digest = blake3::hash(unit.as_bytes());
            let object = reused.get(&digest).copied().map(Cow::Borrowed).or_else(|| {
                let bytes = shared.as_ref()?.get(&digest)?;
                hits += 1;
                Some(Cow::Owned(bytes))
            });
            if object.is_none() {
                missing.push(unit.as_str());
            }
            keys.push(*digest.as_bytes());
            objects.push(object);
        }
        if timer.enabled && shared.is_some() {
            eprintln!("global cache: {hits} units reused");
        }
        self.report(timer, units.len(), missing.len());
        let archive = if let Some(old) = &previous
            && old.keys == keys
        {
            timer.mark("object cache hit");
            Cow::Borrowed(old.archive)
        } else {
            timer.mark("function cache lookup");
            let generated = batch(worker, ir, &missing)?;
            if !missing.is_empty() {
                timer.mark("LLVM debug codegen");
            }
            let mut fresh = generated.iter();
            let objects = objects
                .iter()
                .zip(&keys)
                .map(|(hit, key)| {
                    hit.as_deref().unwrap_or_else(|| {
                        let bytes = fresh.next().unwrap().as_slice();
                        if let Some(store) = &shared {
                            store.put(&Hash::from_bytes(*key), bytes);
                        }
                        bytes
                    })
                })
                .collect::<Vec<_>>();
            let patched = previous
                .as_ref()
                .and_then(|old| old.replace_members(&keys, &objects));
            Cow::Owned(match patched {
                Some(bytes) => bytes,
                None => archive(&objects)?,
            })
        };
        if let Some(key) = key {
            Snapshot {
                source: key.inputs,
                keys: &keys,
                groups: fingerprints,
                archive: &archive,
            }
            .save(&key.path);
        }
        timer.mark("function archive");
        let len = archive.len();
        let bytes = match archive {
            Cow::Borrowed(_) => cached,
            Cow::Owned(bytes) => bytes,
        };
        Ok(Objects::archive(output, bytes, len))
    }
}
