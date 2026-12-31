//! Synchronous stdio adapter. The CLI and editor share all semantic queries.
use super::{analyze, offset};
use deox_compiler::{
    diagnostics as dx,
    inspect::{Document, Symbol},
};
use lsp_server::{Connection, ErrorCode, Message, Notification, Request, Response};
use lsp_types::{
    self as lsp,
    notification::{self as note, Notification as _},
    request::{self as req, Request as _},
};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn path(uri: &lsp::Uri) -> Option<PathBuf> {
    let raw = uri.as_str().strip_prefix("file://")?;
    let raw = raw.strip_prefix("localhost").unwrap_or(raw);
    if !raw.starts_with('/') {
        return None;
    }
    let raw = if cfg!(windows) { &raw[1..] } else { raw };
    Some(PathBuf::from(
        percent_decode_str(raw).decode_utf8().ok()?.as_ref(),
    ))
}

fn uri(file: &Path) -> Option<lsp::Uri> {
    if !file.is_absolute() {
        return None;
    }
    let mut path = file.to_str()?.to_owned();
    if cfg!(windows) {
        path = format!("/{}", path.replace('\\', "/"));
    }
    const ESCAPE: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b':')
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    format!("file://{}", utf8_percent_encode(&path, ESCAPE))
        .parse()
        .ok()
}

fn range(r: &dx::Range) -> lsp::Range {
    let pos = |p: &dx::Position| lsp::Position::new(p.line as u32, p.character as u32);
    lsp::Range::new(pos(&r.start), pos(&r.end))
}

fn diagnostic(file: &Path, d: dx::Diagnostic) -> lsp::Diagnostic {
    let here = d.path.as_deref().is_none_or(|s| Path::new(s) == file);
    let mut message = if here {
        d.message
    } else {
        format!("{}: {}", d.path.unwrap(), d.message)
    };
    if let Some(help) = d.help {
        message.push_str("\nhelp: ");
        message.push_str(help);
    }
    lsp::Diagnostic {
        range: d
            .range
            .filter(|_| here)
            .as_ref()
            .map(range)
            .unwrap_or_default(),
        severity: Some(match d.severity {
            dx::Severity::Error => lsp::DiagnosticSeverity::ERROR,
            dx::Severity::Warning => lsp::DiagnosticSeverity::WARNING,
        }),
        code: d.code.map(lsp::NumberOrString::String),
        source: Some("deox".into()),
        message,
        ..Default::default()
    }
}

fn symbol(s: &Symbol) -> lsp::DocumentSymbol {
    let kind = match s.kind {
        "function" => lsp::SymbolKind::FUNCTION,
        "method" => lsp::SymbolKind::METHOD,
        "enum" => lsp::SymbolKind::ENUM,
        "struct" => lsp::SymbolKind::STRUCT,
        "trait" => lsp::SymbolKind::INTERFACE,
        _ => lsp::SymbolKind::TYPE_PARAMETER,
    };
    #[allow(deprecated)]
    lsp::DocumentSymbol {
        name: s.name.clone(),
        detail: Some(s.detail.clone()),
        kind,
        range: range(&s.range),
        selection_range: range(&s.range),
        tags: None,
        deprecated: None,
        children: None,
    }
}

struct Buffer {
    text: String,
    doc: Document,
    version: i32,
}

#[derive(Default)]
struct Server {
    docs: HashMap<lsp::Uri, Buffer>,
    std_dir: Option<PathBuf>,
}

impl Server {
    fn update(
        &mut self,
        uri: lsp::Uri,
        version: i32,
        text: String,
    ) -> Option<lsp::PublishDiagnosticsParams> {
        let file = path(&uri)?;
        let analysis = analyze(&file.to_string_lossy(), &text, self.std_dir.as_deref());
        let diagnostics = analysis
            .diagnostics
            .into_iter()
            .map(|d| diagnostic(&file, d))
            .collect();
        self.docs.insert(
            uri.clone(),
            Buffer {
                text,
                doc: analysis.doc,
                version,
            },
        );
        Some(lsp::PublishDiagnosticsParams::new(
            uri,
            diagnostics,
            Some(version),
        ))
    }

    fn notify(&mut self, n: Notification) -> Option<lsp::PublishDiagnosticsParams> {
        match n.method.as_str() {
            note::DidOpenTextDocument::METHOD => {
                let p: lsp::DidOpenTextDocumentParams = serde_json::from_value(n.params).ok()?;
                let doc = p.text_document;
                self.update(doc.uri, doc.version, doc.text)
            }
            note::DidChangeTextDocument::METHOD => {
                let p: lsp::DidChangeTextDocumentParams = serde_json::from_value(n.params).ok()?;
                let doc = p.text_document;
                if self.docs.get(&doc.uri)?.version >= doc.version {
                    return None;
                }
                // FULL sync only. Never replace the buffer with a range fragment.
                let change = p.content_changes.into_iter().last()?;
                if change.range.is_some() {
                    return None;
                }
                self.update(doc.uri, doc.version, change.text)
            }
            note::DidCloseTextDocument::METHOD => {
                let p: lsp::DidCloseTextDocumentParams = serde_json::from_value(n.params).ok()?;
                let uri = p.text_document.uri;
                self.docs.remove(&uri);
                Some(lsp::PublishDiagnosticsParams::new(uri, vec![], None))
            }
            _ => None,
        }
    }

    fn cursor(&self, p: lsp::TextDocumentPositionParams) -> Option<(&Buffer, usize)> {
        let b = self.docs.get(&p.text_document.uri)?;
        let pos = p.position;
        Some((
            b,
            offset(&b.text, pos.line as usize, pos.character as usize, true)?,
        ))
    }

    fn request(&self, r: Request) -> Response {
        // Each arm decodes the parameter type specified by lsp-types.
        macro_rules! params {
            ($method:ty) => {
                match serde_json::from_value::<<$method as lsp::request::Request>::Params>(r.params)
                {
                    Ok(p) => p,
                    Err(e) => {
                        return Response::new_err(
                            r.id,
                            ErrorCode::InvalidParams as i32,
                            e.to_string(),
                        )
                    }
                }
            };
        }
        match r.method.as_str() {
            req::DocumentSymbolRequest::METHOD => {
                let p = params!(req::DocumentSymbolRequest);
                let result = self.docs.get(&p.text_document.uri).map(|b| {
                    lsp::DocumentSymbolResponse::Nested(
                        b.doc.outline().into_iter().map(symbol).collect(),
                    )
                });
                Response::new_ok(r.id, result)
            }
            req::Completion::METHOD => {
                let p = params!(req::Completion);
                let result = self.cursor(p.text_document_position).map(|(b, at)| {
                    lsp::CompletionResponse::Array(
                        b.doc
                            .complete(&b.text, at)
                            .into_iter()
                            .map(|s| lsp::CompletionItem {
                                label: s.name.clone(),
                                detail: Some(s.detail.clone()),
                                ..Default::default()
                            })
                            .collect(),
                    )
                });
                Response::new_ok(r.id, result)
            }
            req::HoverRequest::METHOD => {
                let p = params!(req::HoverRequest);
                let result = self
                    .cursor(p.text_document_position_params)
                    .and_then(|(b, at)| b.doc.at(at))
                    .map(|s| lsp::Hover {
                        contents: lsp::HoverContents::Markup(lsp::MarkupContent {
                            kind: lsp::MarkupKind::PlainText,
                            value: s.detail.clone(),
                        }),
                        range: None,
                    });
                Response::new_ok(r.id, result)
            }
            req::GotoDefinition::METHOD => {
                let p = params!(req::GotoDefinition);
                let result = self
                    .cursor(p.text_document_position_params)
                    .and_then(|(b, at)| b.doc.at(at))
                    .and_then(|s| {
                        Some(lsp::Location::new(
                            uri(Path::new(&s.path))?,
                            range(&s.range),
                        ))
                    });
                Response::new_ok(r.id, result)
            }
            req::Formatting::METHOD => {
                let p = params!(req::Formatting);
                let Some(b) = self.docs.get(&p.text_document.uri) else {
                    return Response::new_ok(r.id, ());
                };
                let formatted = match deox_fmt::format(&b.text) {
                    Ok(text) => text,
                    Err(e) => return Response::new_err(r.id, ErrorCode::RequestFailed as i32, e),
                };
                let mut edits = vec![];
                if formatted != b.text {
                    let end = lsp::Position::new(
                        b.text.matches('\n').count() as u32,
                        b.text.rsplit('\n').next().unwrap().encode_utf16().count() as u32,
                    );
                    edits.push(lsp::TextEdit::new(
                        lsp::Range::new(Default::default(), end),
                        formatted,
                    ));
                }
                Response::new_ok(r.id, edits)
            }
            _ => Response::new_err(r.id, ErrorCode::MethodNotFound as i32, r.method),
        }
    }
}

pub fn run() -> Result<()> {
    let (connection, threads) = Connection::stdio();
    let capabilities = lsp::ServerCapabilities {
        position_encoding: Some(lsp::PositionEncodingKind::UTF16),
        text_document_sync: Some(lsp::TextDocumentSyncKind::FULL.into()),
        hover_provider: Some(lsp::HoverProviderCapability::Simple(true)),
        definition_provider: Some(lsp::OneOf::Left(true)),
        document_symbol_provider: Some(lsp::OneOf::Left(true)),
        document_formatting_provider: Some(lsp::OneOf::Left(true)),
        completion_provider: Some(lsp::CompletionOptions {
            trigger_characters: Some(vec![":".into()]),
            ..Default::default()
        }),
        ..Default::default()
    };
    let init = connection.initialize(serde_json::to_value(capabilities)?)?;
    let mut server = Server {
        std_dir: init["initializationOptions"]["stdDir"]
            .as_str()
            .map(PathBuf::from),
        ..Default::default()
    };
    for msg in &connection.receiver {
        match msg {
            Message::Request(r) => {
                if connection.handle_shutdown(&r)? {
                    break;
                }
                connection.sender.send(server.request(r).into())?;
            }
            Message::Notification(n) => {
                if let Some(params) = server.notify(n) {
                    connection.sender.send(
                        Notification::new(note::PublishDiagnostics::METHOD.into(), params).into(),
                    )?;
                }
            }
            Message::Response(_) => {}
        }
    }
    drop(connection);
    threads.join()?;
    Ok(())
}
