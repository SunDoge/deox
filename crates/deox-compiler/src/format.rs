//! Formatting is opt-in for stream forwarders and standard sinks. Parse
//! templates while literals are mutable, then type-check and expand ordinary
//! calls in typed/format.rs. No format string or varargs cross the ABI.
use crate::syntax::*;

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sink {
    Stream(i32),
    Discard,
    String,
    StringIn,
    Append,
}
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Display,
    Radix(u64, bool),
    Fixed(u8),
}
type Ast = Expr<Name, Name, Height>;

// A forwarding function splices its argument into one literal at the call
// site. It carries no runtime representation and never needs a temporary
// String. Empty declarations suppress evaluation (e.g. release logging).
#[derive(serde::Serialize, serde::Deserialize, Default, Debug, Clone)]
pub(crate) struct Forwards(std::collections::HashMap<String, Forward>);
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
struct Forward {
    sink: Sink,
    before: Vec<u8>,
    after: Vec<u8>,
}
impl Forwards {
    pub fn contains(&self, name: &str) -> bool {
        !self.0.is_empty() && self.0.contains_key(name)
    }
    pub fn named(&self, name: &str) -> Option<Sink> {
        use Sink::*;
        Some(match name {
            "std$io$print" => Stream(1),
            "std$io$eprint" => Stream(2),
            "std$fmt$format" => String,
            "std$fmt$format_in" => StringIn,
            "std$fmt$write" => Append,
            _ => self.0.get(name)?.sink,
        })
    }
    pub fn define(&mut self, types: &Types, f: Function) -> Result<()> {
        let span = f.name.1;
        let error = || {
            span.error("E1303 #[format] requires fn(text: &[u8]) forwarding text once with {} to a stream, or an empty body")
        };
        let [(param, Ty::Slice(i, false))] = f.params.as_slice() else {
            return Err(error());
        };
        if types.elem(*i) != Ty::U8
            || f.site.is_some()
            || !f.generics.is_empty()
            || f.constant
            || !f.attrs.is_empty()
            || f.ret != Ty::Unit
            || f.name.0 == "main"
        {
            return Err(error());
        }
        let body = match (f.body.stmts.as_slice(), f.body.tail.as_deref()) {
            ([], Some(e)) | ([Stmt::Discard(e)], None) => Some(e),
            ([], None) => None,
            _ => return Err(error()),
        };
        let forward = if let Some(body) = body {
            let Kind::Builtin(Builtin::Format(sink @ (Sink::Stream(_) | Sink::Discard)), pieces) =
                &body.kind
            else {
                return Err(error());
            };
            let mut before = vec![];
            let mut after = vec![];
            let mut found = false;
            for p in pieces {
                match &p.kind {
                    Kind::Builtin(Builtin::Text(id), _) => {
                        let dest = if found { &mut after } else { &mut before };
                        dest.extend_from_slice(&types.literals[*id]);
                    }
                    Kind::Builtin(Builtin::Show(Style::Display), args)
                        if !found
                            && matches!(&args[0].kind,Kind::Read(name) if name.0==param.0) =>
                    {
                        found = true
                    }
                    _ => return Err(error()),
                }
            }
            if !found {
                return Err(error());
            }
            Forward {
                sink: *sink,
                before,
                after,
            }
        } else {
            Forward {
                sink: Sink::Discard,
                before: vec![],
                after: vec![],
            }
        };
        if self.0.insert(f.name.0, forward).is_some() {
            return Err(span.error("E0107 duplicate function"));
        }
        Ok(())
    }
}

fn style(spec: &[u8], span: Span) -> Result<Style> {
    Ok(match spec {
        b"" => Style::Display,
        b":x" => Style::Radix(16, false),
        b":X" => Style::Radix(16, true),
        b":b" => Style::Radix(2, false),
        b":o" => Style::Radix(8, false),
        [b':', b'.', digits @ ..]
            if !digits.is_empty() && digits.iter().all(u8::is_ascii_digit) =>
        {
            let p = std::str::from_utf8(digits)
                .unwrap()
                .parse::<u8>()
                .ok()
                .filter(|p| *p <= 18)
                .ok_or_else(|| span.error("E1301 expected precision from 0 to 18"))?;
            Style::Fixed(p)
        }
        _ => return Err(span.error("E1301 expected {}, {:x}, {:X}, {:b}, {:o} or {:.N}")),
    })
}

pub(crate) fn expand(
    types: &mut Types,
    forwards: &Forwards,
    n: Name,
    args: Vec<Ast>,
    explicit: Vec<GenericArg>,
) -> Result<Kind<Name, Name, Height>> {
    let Some(sink) = forwards.named(&n.0) else {
        return Ok(Kind::Call(n, args, explicit));
    };
    let (prefix, suffix) = match forwards.0.get(&n.0) {
        Some(f) => (f.before.as_slice(), f.after.as_slice()),
        _ => (&[][..], &[][..]),
    };
    if !explicit.is_empty() {
        return Err(n.1.error("E1301 unexpected format type arguments"));
    }
    let mut args = args.into_iter();
    let mut out = Vec::new();
    if matches!(sink, Sink::StringIn | Sink::Append) {
        out.push(
            args.next()
                .ok_or_else(|| n.1.error("E1301 missing allocator or destination"))?,
        );
    }
    let mut chunks = Vec::new();
    let mut bytes = prefix.to_vec();
    let text = |bytes: &mut Vec<u8>, chunks: &mut Vec<Ast>, types: &mut Types, span| {
        if !bytes.is_empty() {
            let i = types.literals.len();
            types.literals.push(std::mem::take(bytes));
            chunks.push(Expr {
                kind: Kind::Builtin(Builtin::Text(i), vec![]),
                span,
                info: 1,
            });
        }
    };
    if let Some(template) = args.next() {
        let Kind::Builtin(Builtin::Text(id), _) = template.kind else {
            return Err(template
                .span
                .error("E1301 expected a literal format string; use \"{}\" for dynamic text"));
        };
        let span = template.span;
        let input = types.literals[id].clone();
        let mut i = 0;
        while i < input.len() {
            let c = input[i];
            i += 1;
            if matches!(c, b'{' | b'}') && input.get(i) == Some(&c) {
                bytes.push(c);
                i += 1;
            } else if c == b'{' {
                let end = i + input[i..]
                    .iter()
                    .position(|b| *b == b'}')
                    .ok_or_else(|| span.error("E1301 unclosed '{' in format string"))?;
                let s = style(&input[i..end], span)?;
                i = end + 1;
                text(&mut bytes, &mut chunks, types, span);
                let arg = args
                    .next()
                    .ok_or_else(|| span.error("E1301 missing format argument"))?;
                chunks.push(Expr {
                    info: arg.info,
                    span: arg.span,
                    kind: Kind::Builtin(Builtin::Show(s), vec![arg]),
                });
            } else if c == b'}' {
                return Err(span.error("E1301 unmatched '}' in format string; escape it as '}}'"));
            } else {
                bytes.push(c);
            }
        }
    } else if suffix != b"\n" || !prefix.is_empty() {
        return Err(n.1.error("E1301 expected a literal format string"));
    }
    if let Some(extra) = args.next() {
        return Err(extra.span.error("E1301 unused format argument"));
    }
    bytes.extend_from_slice(suffix);
    text(&mut bytes, &mut chunks, types, n.1);
    out.extend(chunks);
    Ok(Kind::Builtin(Builtin::Format(sink), out))
}
