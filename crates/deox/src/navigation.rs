//! Single-entry navigation for both CLI and editor requests.
pub mod lsp;
use crate::cli;
use deox_compiler::{
    SourceOptions, Sources,
    diagnostics::{Diagnostic, Diagnostics},
    inspect::Document,
};
use std::{io, path::Path};

struct Analysis {
    doc: Document,
    diagnostics: Vec<Diagnostic>,
}

fn analyze(file: &str, text: &str, std_dir: Option<&Path>) -> Analysis {
    let sink = Diagnostics::default();
    let mut doc = None;
    let result = Sources::with_options(
        file,
        text,
        SourceOptions {
            debug: true,
            all: true,
            std_dir,
            diagnostics: Some(sink.clone()),
            ..Default::default()
        },
    )
    .and_then(|sources| {
        let (index, result) = sources.inspect();
        doc = Some(index);
        result
    });
    let mut diagnostics = sink.take();
    if let Err(message) = result
        && diagnostics.is_empty()
    {
        diagnostics.push(Diagnostic::unlocated(&message));
    }
    Analysis {
        doc: doc.unwrap_or_else(|| Document::outline_only(file, text)),
        diagnostics,
    }
}

fn offset(text: &str, line: usize, column: usize, utf16: bool) -> Option<usize> {
    let start = if line == 0 {
        0
    } else {
        text.match_indices('\n').nth(line - 1)?.0 + 1
    };
    let row = text[start..].split('\n').next()?.trim_end_matches('\r');
    let mut col = 0;
    for (i, c) in row.char_indices() {
        if col == column {
            return Some(start + i);
        }
        col += if utf16 { c.len_utf16() } else { 1 };
    }
    (col == column).then_some(start + row.len())
}

pub fn query(opts: &cli::Query) -> Result<(), Box<dyn std::error::Error>> {
    let text = if opts.stdin {
        io::read_to_string(io::stdin().lock())?
    } else {
        crate::read_source(&opts.file)?
    };
    let analysis = analyze(&opts.file, &text, opts.std_dir.as_deref());
    let doc = analysis.doc;
    if !opts.json
        && let Some(issue) = analysis.diagnostics.first()
    {
        eprintln!("navigation: {}", issue.message);
    }
    let symbols = if let Some(pos) = &opts.at {
        let at = pos
            .split_once(':')
            .and_then(|(row, col)| {
                offset(
                    &text,
                    row.parse::<usize>().ok()?.checked_sub(1)?,
                    col.parse::<usize>().ok()?.checked_sub(1)?,
                    false,
                )
            })
            .ok_or("expected a valid one-based LINE:COLUMN")?;
        if opts.complete {
            doc.complete(&text, at)
        } else {
            doc.at(at).into_iter().collect()
        }
    } else if opts.complete {
        return Err("--complete requires --at LINE:COLUMN".into());
    } else {
        doc.outline()
    };
    if opts.json {
        println!("{}", serde_json::to_string(&symbols)?)
    } else {
        for s in symbols {
            let pos = &s.range.start;
            println!("{}:{}:{}  {}", s.path, pos.line + 1, s.column + 1, s.detail);
        }
    }
    Ok(())
}
