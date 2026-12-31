//! Collect editor diagnostics directly from source spans, before text rendering.
use serde::Serialize;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct Diagnostics(Arc<Mutex<Vec<Diagnostic>>>);

#[derive(Debug, Serialize)]
pub struct Diagnostic {
    pub path: Option<String>,
    pub range: Option<Range>,
    pub severity: Severity,
    pub code: Option<String>,
    pub message: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Warning,
    Error,
}

#[derive(Debug, Serialize)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

/// Zero-based line and UTF-16 character offset, as in the default LSP encoding.
#[derive(Debug, Serialize)]
pub struct Position {
    pub line: usize,
    pub character: usize,
}

fn position(src: &str, at: usize) -> Position {
    let before = &src[..src.floor_char_boundary(at.min(src.len()))];
    Position {
        line: before.bytes().filter(|b| *b == b'\n').count(),
        character: before
            .rsplit('\n')
            .next()
            .unwrap()
            .trim_end_matches('\r')
            .encode_utf16()
            .count(),
    }
}

impl Diagnostic {
    /// Errors such as file I/O and target selection may have no source span.
    pub fn unlocated(message: &str) -> Self {
        let (code, text) = message
            .split_once(' ')
            .filter(|(prefix, _)| {
                prefix.len() == 5
                    && prefix.starts_with(['E', 'W'])
                    && prefix.as_bytes()[1..].iter().all(u8::is_ascii_digit)
            })
            .map_or((None, message), |(code, text)| {
                (Some(code.to_owned()), text)
            });
        Self {
            path: None,
            range: None,
            severity: Severity::Error,
            code,
            message: text.to_owned(),
        }
    }
}

impl Diagnostics {
    pub fn take(&self) -> Vec<Diagnostic> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }

    pub(crate) fn record(
        &self,
        path: &str,
        src: &str,
        start: usize,
        len: usize,
        message: &str,
        severity: Severity,
    ) {
        let mut item = Diagnostic::unlocated(message);
        item.path = Some(path.to_owned());
        item.range = Some(Range {
            start: position(src, start),
            end: position(src, start.saturating_add(len)),
        });
        item.severity = severity;
        self.0.lock().unwrap().push(item);
    }
}
