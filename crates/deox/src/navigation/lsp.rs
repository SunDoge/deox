use super::{Analysis, analyze, offset};
use serde_json::{Value as V, json};
use std::{
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
};

fn path(uri: &str) -> Option<PathBuf> {
    let raw = uri.strip_prefix("file://")?;
    let raw = raw
        .strip_prefix("localhost/")
        .or_else(|| raw.strip_prefix('/'))?;
    let mut bytes = Vec::new();
    if !cfg!(windows) {
        bytes.push(b'/')
    }
    let mut it = raw.bytes();
    while let Some(c) = it.next() {
        bytes.push(if c == b'%' {
            let mut digit = || (it.next()? as char).to_digit(16).map(|v| v as u8);
            digit()? * 16 + digit()?
        } else {
            c
        });
    }
    Some(String::from_utf8(bytes).ok()?.into())
}

fn uri(file: &Path) -> Option<String> {
    if !file.is_absolute() {
        return None;
    }
    let mut result = String::from("file://");
    if cfg!(windows) {
        result.push('/')
    }
    for b in file.to_str()?.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) {
            result.push(b as char)
        } else if cfg!(windows) && b == b'\\' {
            result.push('/')
        } else {
            result.push_str(&format!("%{b:02X}"))
        }
    }
    Some(result)
}

fn send(out: &mut impl Write, body: V) -> io::Result<()> {
    let data = body.to_string();
    write!(out, "Content-Length: {}\r\n\r\n{data}", data.len())?;
    out.flush()
}

fn read(input: &mut impl BufRead) -> io::Result<Option<V>> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some((name, n)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            len = n.trim().parse::<usize>().ok();
        }
    }
    let mut data = vec![
        0;
        len.filter(|n| *n <= 32 * 1024 * 1024)
            .ok_or(io::ErrorKind::InvalidData)?
    ];
    input.read_exact(&mut data)?;
    Ok(Some(serde_json::from_slice(&data)?))
}

struct Buffer {
    text: String,
    analysis: Analysis,
}

fn kind(name: &str) -> u8 {
    match name {
        "function" => 12,
        "method" => 6,
        "enum" => 10,
        "struct" => 23,
        "trait" => 11,
        _ => 13,
    }
}

impl Buffer {
    fn request(&self, method: &str, p: &V) -> Option<V> {
        let doc = &self.analysis.doc;
        if method == "textDocument/documentSymbol" {
            return Some(V::Array(
                doc.outline()
                    .iter()
                    .map(|s| {
                        json!({
                            "name":s.name, "kind":kind(s.kind), "detail":s.detail,
                            "range":s.range, "selectionRange":s.range
                        })
                    })
                    .collect(),
            ));
        }
        let pos = &p["position"];
        let at = offset(
            &self.text,
            pos["line"].as_u64()? as usize,
            pos["character"].as_u64()? as usize,
            true,
        )?;
        if method == "textDocument/completion" {
            return Some(V::Array(
                doc.complete(&self.text, at)
                    .iter()
                    .map(|s| json!({"label":s.name,"detail":s.detail}))
                    .collect(),
            ));
        }
        let s = doc.at(at)?;
        match method {
            "textDocument/hover" => Some(json!({"contents":{"kind":"plaintext","value":s.detail}})),
            "textDocument/definition" => {
                Some(json!({"uri":uri(Path::new(&s.path))?,"range":s.range}))
            }
            _ => None,
        }
    }
}

fn serve(mut input: impl BufRead, mut out: impl Write) -> io::Result<()> {
    let mut docs = std::collections::HashMap::<String, Buffer>::new();
    let mut shutdown = false;
    let mut std_dir = None;
    while let Some(msg) = read(&mut input)? {
        let Some(method) = msg["method"].as_str() else {
            continue;
        };
        let p = &msg["params"];
        let key = p["textDocument"]["uri"].as_str().unwrap_or("");
        let id = msg.get("id");
        let result = match method {
            "exit" => break,
            "initialize" => {
                std_dir = p["initializationOptions"]["stdDir"]
                    .as_str()
                    .map(PathBuf::from);
                json!({"capabilities":{"textDocumentSync":1,"hoverProvider":true,"definitionProvider":true,"documentSymbolProvider":true,"completionProvider":{"triggerCharacters":[":"]}}})
            }
            "shutdown" => {
                shutdown = true;
                V::Null
            }
            "textDocument/didClose" => {
                docs.remove(key);
                send(
                    &mut out,
                    json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":key,"diagnostics":[]}}),
                )?;
                continue;
            }
            "textDocument/didOpen" | "textDocument/didChange" if !shutdown => {
                let Some(file) = path(key) else { continue };
                let Some(text) = p["textDocument"]["text"]
                    .as_str()
                    .or_else(|| p["contentChanges"].as_array()?.last()?["text"].as_str())
                else {
                    continue;
                };
                let analysis = analyze(&file.to_string_lossy(), text, std_dir.as_deref());
                let mut messages = vec![];
                for d in &analysis.diagnostics {
                    let here = d.path.as_deref().is_none_or(|s| Path::new(s) == file);
                    let range = if here { d.range.as_ref() } else { None };
                    let message = if here {
                        d.message.clone()
                    } else {
                        format!("{}: {}", d.path.as_deref().unwrap(), d.message)
                    };
                    let severity = match d.severity {
                        deox_compiler::diagnostics::Severity::Error => 1,
                        deox_compiler::diagnostics::Severity::Warning => 2,
                    };
                    let range = range.map_or_else(
                        || json!({"start":{"line":0,"character":0},"end":{"line":0,"character":0}}),
                        |r| json!(r),
                    );
                    let mut diagnostic = json!({"message":message,"source":"deox","severity":severity,"range":range});
                    if let Some(code) = &d.code {
                        diagnostic["code"] = json!(code);
                    }
                    messages.push(diagnostic);
                }
                docs.insert(
                    key.into(),
                    Buffer {
                        text: text.into(),
                        analysis,
                    },
                );
                send(
                    &mut out,
                    json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":key,"version":p["textDocument"]["version"],"diagnostics":messages}}),
                )?;
                continue;
            }
            "textDocument/hover"
            | "textDocument/definition"
            | "textDocument/completion"
            | "textDocument/documentSymbol"
                if !shutdown =>
            {
                docs.get(key)
                    .and_then(|d| d.request(method, p))
                    .unwrap_or(V::Null)
            }
            _ => {
                if let Some(id) = id {
                    send(
                        &mut out,
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
                    )?;
                }
                continue;
            }
        };
        if let Some(id) = id {
            send(&mut out, json!({"jsonrpc":"2.0","id":id,"result":result}))?
        }
    }
    Ok(())
}

pub fn run() -> io::Result<()> {
    serve(io::stdin().lock(), io::stdout().lock())
}
