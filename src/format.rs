//! Formatting is syntax only for qualified standard-library functions. Parse
//! templates while literals are mutable, then type-check and expand ordinary
//! calls in typed/format.rs. No format string or varargs cross the ABI.
use crate::syntax::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sink {
    Stream(i32),
    String,
    StringIn,
    Append,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Display,
    Radix(u64, bool),
    Fixed(u8),
}
type Ast = Expr<Name, Name, Height>;

pub(crate) fn named(name: &str) -> Option<(Sink, bool, &'static str)> {
    use Sink::*;
    Some(match name {
        "std$io$print" => (Stream(1), false, ""),
        "std$io$println" => (Stream(1), true, ""),
        "std$io$eprint" => (Stream(2), false, ""),
        "std$io$eprintln" => (Stream(2), true, ""),
        "std$log$debug" => (Stream(2), true, "[DEBUG] "),
        "std$log$info" => (Stream(2), true, "[INFO] "),
        "std$log$warn" => (Stream(2), true, "[WARN] "),
        "std$log$error" => (Stream(2), true, "[ERROR] "),
        "std$fmt$format" => (String, false, ""),
        "std$fmt$format_in" => (StringIn, false, ""),
        "std$fmt$write" => (Append, false, ""),
        _ => return None,
    })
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
    n: Name,
    args: Vec<Ast>,
    explicit: Vec<Ty>,
) -> Result<Kind<Name, Name, Height>> {
    let Some((sink, line, prefix)) = named(&n.0) else {
        return Ok(Kind::Call(n, args, explicit));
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
    let mut bytes = prefix.as_bytes().to_vec();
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
    } else if !line || !prefix.is_empty() {
        return Err(n.1.error("E1301 expected a literal format string"));
    }
    if let Some(extra) = args.next() {
        return Err(extra.span.error("E1301 unused format argument"));
    }
    if line {
        bytes.push(b'\n');
    }
    text(&mut bytes, &mut chunks, types, n.1);
    out.extend(chunks);
    if n.0 == "std$log$debug" && !types.debug {
        return Ok(Kind::Lit(Value::Unit));
    }
    Ok(Kind::Builtin(Builtin::Format(sink), out))
}
