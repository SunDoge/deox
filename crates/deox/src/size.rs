//! Inspect existing artifacts. No linker maps or extra compiler metadata.
use crate::cli::Size;
use object::{Object, ObjectSection, ObjectSymbol, SymbolKind};
use std::{collections::BTreeMap, fs, io};

fn unprefix(name: &str) -> &str {
    name.strip_prefix("__dx.")
        .and_then(|s| s.split_once('.'))
        .map_or(name, |(_, n)| n)
}

fn module(name: &str) -> &str {
    let bare = name.strip_prefix("specialized.").unwrap_or(name);
    if bare.starts_with("impl.") || bare.starts_with("method.") || bare.starts_with("static.") {
        return "<methods>";
    }
    bare.rsplit_once('$')
        .map_or("<local or unknown>", |(m, _)| m)
}

fn generic(name: &str) -> Option<&str> {
    let (base, suffix) = name.rsplit_once('.')?;
    if suffix.parse::<usize>().is_err() || matches!(base, "destroy" | "closure" | "resume") {
        return None;
    }
    Some(base.strip_prefix("specialized.").unwrap_or(base))
}

pub fn report(opts: &Size) -> io::Result<()> {
    let modes = [opts.by_module, opts.by_function, opts.by_generic]
        .into_iter()
        .filter(|x| *x)
        .count();
    if modes > 1 {
        return Err(io::Error::other(
            "choose one grouping: --by-module, --by-function or --by-generic",
        ));
    }
    let data = fs::read(&opts.file)?;
    let file = object::File::parse(&*data)
        .map_err(|e| io::Error::other(format!("{}: {e}", opts.file.display())))?;
    println!(
        "File: {} bytes ({:?}, {:?})",
        data.len(),
        file.format(),
        file.architecture()
    );
    let mut rows = BTreeMap::<&str, (u64, usize)>::new();
    if modes == 0 {
        for section in file.sections() {
            if let Some((_, bytes)) = section.file_range()
                && bytes != 0
            {
                let row = rows
                    .entry(section.name().unwrap_or("<unknown>"))
                    .or_default();
                row.0 = row.0.saturating_add(bytes);
                row.1 += 1;
            }
        }
    } else {
        for symbol in file.symbols() {
            if !symbol.is_definition() || symbol.kind() != SymbolKind::Text || symbol.size() == 0 {
                continue;
            }
            let Ok(name) = symbol.name() else { continue };
            let name = unprefix(name);
            let key = if opts.by_generic {
                let Some(base) = generic(name) else { continue };
                base
            } else if opts.by_module {
                module(name)
            } else {
                name
            };
            let row = rows.entry(key).or_default();
            row.0 = row.0.saturating_add(symbol.size());
            row.1 += 1;
        }
        if rows.is_empty() {
            println!("No matching sized symbols. Use an unstripped binary with symbol sizes.");
            return Ok(());
        }
    }
    let mut rows = rows.into_iter().collect::<Vec<_>>();
    rows.sort_by_key(|(_, (size, _))| std::cmp::Reverse(*size));
    println!(
        "{:>12} {:>8}  {}",
        "bytes",
        "count",
        if modes == 0 {
            "section"
        } else {
            "symbol group"
        }
    );
    for (name, (size, count)) in rows {
        println!("{size:>12} {count:>8}  {}", name.replace('$', "::"));
    }
    Ok(())
}
