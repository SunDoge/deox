//! Load the C declarations referenced by one package. Only the generated
//! source and include graph are cached. Link inputs come from the manifest
//! and the current pkg-config result, including on a warm build.
use crate::cache;
use deox_bindgen::header::{Options, imported_name};
use deox_compiler::{HeaderModule, HeaderRequest, target::Target};
use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
    time::Instant,
};

fn cache_path(
    directory: Option<&Path>,
    request: &HeaderRequest<'_>,
    input: &Path,
    options: &Options,
    target: Target,
) -> Option<PathBuf> {
    let base = directory.map(Path::to_owned).or_else(cache::default_dir)?;
    let mut h = blake3::Hasher::new();
    cache::file_identity(&mut h, &env::current_exe().ok()?)?;
    let config = serde_json::to_vec(&(
        request.directory,
        request.name,
        request.options,
        request.symbols,
        input,
        &options.include_dir,
        &options.define,
        env::current_dir().ok()?,
    ))
    .ok()?;
    h.update(&config);
    // Existing dependency stamps alone would miss a newly installed
    // header shadowing one further down the include search path.
    for dir in &options.include_dir {
        let present = cache::file_identity(&mut h, dir).is_some();
        h.update(&[present as u8]);
    }
    for name in [
        "CPATH",
        "C_INCLUDE_PATH",
        "SDKROOT",
        "SOURCE_DATE_EPOCH",
        "PATH",
    ] {
        h.update(&[0]);
        h.update(env::var_os(name).unwrap_or_default().as_encoded_bytes());
    }
    let clang = options
        .clang
        .as_deref()
        .map_or(OsStr::new("clang"), Path::as_os_str);
    Some(
        cache::entry(&base, "deox-headers-v1", clang, target.rust, &h.finalize())?
            .with_extension("dxh"),
    )
}

fn stamp(files: &[PathBuf]) -> Option<blake3::Hash> {
    if files.is_empty() {
        return None;
    }
    let mut hash = blake3::Hasher::new();
    for file in files {
        cache::file_identity(&mut hash, file)?;
    }
    Some(hash.finalize())
}

fn restore(key: &Path) -> Option<String> {
    let bytes = cache::read_entry(key)?;
    let (files, revision, source): (Vec<PathBuf>, [u8; 32], String) =
        serde_json::from_slice(&bytes).ok()?;
    (*stamp(&files)?.as_bytes() == revision).then_some(source)
}

pub fn resolve(
    request: HeaderRequest<'_>,
    target: Target,
    cache_dir: Option<&Path>,
    timings: bool,
) -> Result<HeaderModule, String> {
    let start = Instant::now();
    let spec = request.options;
    let local = |p: &PathBuf| request.directory.join(p);
    let path = request.directory.join(&spec.header);
    let input = if path.is_file() {
        path
    } else {
        PathBuf::from(&spec.header)
    };
    let symbols = request
        .symbols
        .iter()
        .map(|s| imported_name(s))
        .collect::<std::collections::BTreeSet<_>>();
    let mut options = Options {
        header: true,
        symbol: symbols.iter().map(|s| s.to_string()).collect(),
        record: spec.records.clone(),
        opaque: spec.opaque.clone(),
        include_dir: spec.include_dirs.iter().map(local).collect(),
        define: spec.defines.clone(),
        nonnull_return: spec
            .nonnull_return
            .iter()
            .filter(|n| symbols.contains(n.as_str()))
            .cloned()
            .collect(),
        nullable_arg: spec
            .nullable_arg
            .iter()
            .filter(|s| s.split_once(':').is_none_or(|(n, _)| symbols.contains(n)))
            .cloned()
            .collect(),
        pkg_config: spec.pkg_config.clone(),
        sysroot: spec.sysroot.as_ref().map(local),
        clang: env::var_os("DEOX_BINDGEN_CLANG").map(PathBuf::from),
        target: Some(target.rust.to_owned()),
        ..Default::default()
    };
    let mut link = options.resolve_libraries()?;
    link.libraries.extend_from_slice(&spec.libraries);
    link.library_dirs
        .extend(spec.library_dirs.iter().map(local));
    let key = cache_path(cache_dir, &request, &input, &options, target);
    let (source, stage) = if let Some(cached) = key.as_deref().and_then(restore) {
        (cached, "cache hit")
    } else {
        let mut files = Vec::new();
        let package = options.translate(&input, Some(request.name), Some(&mut files))?;
        if let Some(key) = &key
            && let Some(revision) = stamp(&files)
            && let Ok(bytes) = serde_json::to_vec(&(&files, revision.as_bytes(), &package.source))
        {
            let _ = cache::publish(key, &bytes);
        }
        (package.source, "translated")
    };
    if timings {
        eprintln!(
            "C header {} {stage}: {:.3} ms",
            request.name,
            start.elapsed().as_secs_f64() * 1000.0
        );
    }
    Ok(HeaderModule {
        source,
        target,
        link,
    })
}
