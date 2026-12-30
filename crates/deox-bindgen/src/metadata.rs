//! Decode object sections without loading or running an SDK. An archive may
//! contain many unrelated Rust objects and SDK namespaces.
use deox_abi::{Export, Item, MAGIC, SECTION, VERSION};
use object::{
    Object, ObjectKind, ObjectSection, ObjectSymbol,
    read::{
        ReadCache, ReadRef,
        archive::{ArchiveFile, ArchiveOffset},
    },
};
use std::collections::{BTreeMap, BTreeSet};

use snafu::{OptionExt, ResultExt, Snafu, ensure};

#[derive(Debug, Snafu)]
pub enum Error {
    #[snafu(display("invalid native object: {source}"))]
    Object { source: object::Error },
    #[snafu(display("invalid Deox metadata: {source}"))]
    Json { source: serde_json::Error },
    #[snafu(display("{message}"))]
    Invalid { message: String },
    #[snafu(display("unsupported Deox ABI version {version}, expected {VERSION}"))]
    Version { version: u32 },
    #[snafu(display("select --namespace from {names:?}"))]
    Ambiguous { names: Vec<String> },
    #[snafu(display("missing namespace '{name}'"))]
    Namespace { name: String },
}

#[derive(Default)]
struct Reader {
    target: Option<String>,
    items: Vec<Export>,
    symbols: BTreeSet<String>,
}

impl Reader {
    fn symbol(&mut self, name: &[u8]) {
        let name = name.strip_prefix(b"_").unwrap_or(name);
        if name.starts_with(b"dx_v")
            && let Ok(name) = std::str::from_utf8(name)
        {
            self.symbols.insert(name.to_owned());
        }
    }

    fn object<'data>(&mut self, data: impl ReadRef<'data>) -> Result<(), Error> {
        let Ok(file) = object::File::parse(data) else {
            return Ok(());
        };
        if file.kind() == ObjectKind::Dynamic {
            // Only the dynamic exports are usable by a client. Debug builds
            // may also have a much larger, private symbol table.
            for symbol in file.exports().context(ObjectSnafu)? {
                self.symbol(symbol.name());
            }
        } else {
            for symbol in file.symbols() {
                if symbol.is_definition()
                    && symbol.is_global()
                    && let Ok(name) = symbol.name_bytes()
                {
                    self.symbol(name);
                }
            }
        }
        for section in file.sections() {
            if !matches!(section.name(), Ok(SECTION | "__deox")) {
                continue;
            }
            let target = format!(
                "{:?}-{:?}-{:?}-{}",
                file.format(),
                file.architecture(),
                file.endianness(),
                if file.is_64() { 64 } else { 32 }
            );
            if self.target.get_or_insert_with(|| target.clone()) != &target {
                return InvalidSnafu {
                    message: "mixed target ABIs",
                }
                .fail();
            }
            self.records(section.data().context(ObjectSnafu)?)?;
        }
        Ok(())
    }

    fn records(&mut self, mut data: &[u8]) -> Result<(), Error> {
        while !data.is_empty() {
            data = data.trim_ascii_start();
            if data.is_empty() {
                break;
            }
            if data[0] == 0 {
                data = &data[1..];
                continue;
            }
            let rest = data.strip_prefix(MAGIC).context(InvalidSnafu {
                message: "invalid Deox metadata magic",
            })?;
            let (len, rest) = rest.split_first_chunk::<4>().context(InvalidSnafu {
                message: "truncated metadata length",
            })?;
            let size = u32::from_le_bytes(*len) as usize;
            if size > 1024 * 1024 {
                return InvalidSnafu {
                    message: "oversized Deox metadata",
                }
                .fail();
            }
            let (bytes, rest) = rest.split_at_checked(size).context(InvalidSnafu {
                message: "truncated Deox metadata",
            })?;
            let api: Export = serde_json::from_slice(bytes).context(JsonSnafu)?;
            ensure!(
                api.version == VERSION,
                VersionSnafu {
                    version: api.version
                }
            );
            self.items.push(api);
            data = rest;
        }
        Ok(())
    }
}

pub struct Library {
    pub namespace: String,
    pub target: String,
    pub items: Vec<Export>,
    pub symbols: BTreeSet<String>,
}

pub fn decode(
    data: impl std::io::Read + std::io::Seek,
    namespace: Option<&str>,
) -> Result<Library, Error> {
    let cache = ReadCache::new(data);
    let mut reader = Reader::default();
    if cache.read_bytes_at(0, 8) == Ok(b"!<arch>\n") {
        let file = ArchiveFile::parse(&cache).context(ObjectSnafu)?;
        if let Some(symbols) = file.symbols().context(ObjectSnafu)? {
            // Rust staticlibs include the standard library and every transitive
            // dependency. Only visit objects advertising SDK symbols, and
            // verify their definitions in the actual objects.
            let mut offsets = BTreeSet::new();
            for symbol in symbols {
                let symbol = symbol.context(ObjectSnafu)?;
                let name = symbol.name();
                if name.strip_prefix(b"_").unwrap_or(name).starts_with(b"dx_v") {
                    offsets.insert(symbol.offset().0);
                }
            }
            for offset in offsets {
                let member = file.member(ArchiveOffset(offset)).context(ObjectSnafu)?;
                let (start, len) = member.file_range();
                reader.object(cache.range(start, len))?;
            }
        } else {
            for member in file.members() {
                let (start, len) = member.context(ObjectSnafu)?.file_range();
                reader.object(cache.range(start, len))?;
            }
        }
    } else {
        reader.object(&cache)?
    }
    let Some(target) = reader.target else {
        return InvalidSnafu {message:"no Deox metadata. Provide a native staticlib, cdylib or object built with #[deox_ffi::export]"}.fail();
    };
    let mut groups: BTreeMap<String, Vec<Export>> = BTreeMap::new();
    for api in reader.items {
        groups.entry(api.namespace.clone()).or_default().push(api)
    }
    let name = match namespace {
        Some(n) => n.to_string(),
        None if groups.len() == 1 => groups.keys().next().unwrap().clone(),
        None => {
            return AmbiguousSnafu {
                names: groups.into_keys().collect::<Vec<_>>(),
            }
            .fail();
        }
    };
    let mut items = groups
        .remove(&name)
        .context(NamespaceSnafu { name: &name })?;
    items.sort_by_cached_key(Export::symbol);
    let mut unique = BTreeSet::new();
    for api in &items {
        let owner = match &api.item {
            Item::Function(f) => f.owner.as_deref(),
            _ => None,
        };
        if !unique.insert((owner, &api.name)) {
            return InvalidSnafu {
                message: format!("duplicate export {}", api.name),
            }
            .fail();
        }
        if !reader.symbols.contains(&format!("{}_meta", api.symbol())) {
            return InvalidSnafu {
                message: format!("metadata does not match export {}", api.name),
            }
            .fail();
        }
    }
    Ok(Library {
        namespace: name,
        target,
        items,
        symbols: reader.symbols,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_truncation_and_version_mismatch() {
        let mut r = Reader::default();
        assert!(r.records(b"DXAB\x12\0\0\0oops").is_err());
        assert!(r.records(b"DXAB\xff\xff\xff\xff").is_err());
        assert!(r.records(b"unknown").is_err());
        let desc = Export {
            namespace: "n".into(),
            name: "T".into(),
            version: VERSION + 1,
            item: Item::Resource,
        }
        .bytes();
        let len = (desc.len() as u32).to_le_bytes();
        let bytes = [MAGIC.as_slice(), &len, &desc].concat();
        assert!(
            r.records(&bytes)
                .unwrap_err()
                .to_string()
                .contains("version")
        );
        assert!(decode(std::io::Cursor::new(b"not a library"), None).is_err());
    }
}
