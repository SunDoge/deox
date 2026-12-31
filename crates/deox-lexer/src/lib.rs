#[derive(
    serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord,
)]
pub struct Span {
    pub file: u32,
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn after(self) -> Self {
        Self {
            start: self.end,
            ..self
        }
    }

    pub fn to(self, last: Self) -> Self {
        Self {
            end: last.end,
            ..self
        }
    }

    pub fn error(self, msg: impl Into<String>) -> Error {
        Error(self, msg.into())
    }
}

pub struct Error(pub Span, pub String);

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy)]
pub struct Token<'a> {
    pub text: &'a str,
    pub span: Span,
}

pub fn lex(src: &str) -> Result<Vec<Token<'_>>> {
    scan::<false>(src)
}

/// Keep comments as individual tokens for source-preserving tools.
pub fn with_comments(src: &str) -> Result<Vec<Token<'_>>> {
    scan::<true>(src)
}

fn scan<const COMMENTS: bool>(src: &str) -> Result<Vec<Token<'_>>> {
    let b = src.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    loop {
        let start = i;
        let span = |end| Span {
            file: 0,
            start,
            end,
        };
        match b.get(i) {
            None => {
                out.push(Token {
                    text: "",
                    span: span(i),
                });
                break;
            }
            Some(b' ' | b'\t' | b'\r' | b'\n') => {
                i += 1;
                continue;
            }
            Some(b'/') if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1
                }
                if !COMMENTS {
                    continue;
                }
            }
            Some(b'a'..=b'z' | b'A'..=b'Z' | b'_') if !b[i..].starts_with(b"c\"") => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1
                }
            }
            Some(b'0'..=b'9') => {
                // Keep 0..n, 1.method() and hexadecimal 0xe+1 unambiguous.
                if b[i] != b'0' || !matches!(b.get(i + 1), Some(b'x' | b'b' | b'o')) {
                    let digits = |i: &mut usize| {
                        while b.get(*i).is_some_and(|c| c.is_ascii_digit() || *c == b'_') {
                            *i += 1;
                        }
                    };
                    digits(&mut i);
                    if b.get(i) == Some(&b'.')
                        && !b
                            .get(i + 1)
                            .is_some_and(|c| *c == b'.' || *c == b'_' || c.is_ascii_alphabetic())
                    {
                        i += 1;
                        digits(&mut i);
                    }
                    if matches!(b.get(i), Some(b'e' | b'E')) {
                        i += 1;
                        if matches!(b.get(i), Some(b'+' | b'-')) {
                            i += 1;
                        }
                        digits(&mut i);
                    }
                }
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1
                }
            }
            Some(b'"' | b'c') => {
                i += usize::from(b[i] == b'c');
                i += 1;
                loop {
                    match b.get(i) {
                        Some(b'"') => {
                            i += 1;
                            break;
                        }
                        Some(b'\\') => {
                            i += 1;
                            if !matches!(b.get(i), Some(b'\\' | b'"' | b'n' | b'r' | b't' | b'0')) {
                                return Err(span(i).error("E0001 invalid string escape"));
                            }
                            i += 1;
                        }
                        Some(b'\n' | b'\r') | None => {
                            return Err(span(i).error("E0001 unterminated string"));
                        }
                        _ => i += 1,
                    }
                }
            }
            Some(b'(' | b')') => i += 1,
            Some(b'#') if b.get(i + 1) == Some(&b'[') => i += 1,
            Some(b'#') if b.get(i + 1).is_some_and(u8::is_ascii_alphabetic) => {
                i += 1;
                while b
                    .get(i)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                {
                    i += 1;
                }
            }
            Some(b':') if b.get(i + 1) == Some(&b':') => i += 2,
            Some(b'.') if b.get(i + 1) == Some(&b'.') => {
                i += if b.get(i + 2) == Some(&b'=') { 3 } else { 2 }
            }
            Some(b'<') if b.get(i + 1..i + 3) == Some(b"<=") => i += 3,
            Some(b'<' | b'!' | b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^')
                if b.get(i + 1) == Some(&b'=') =>
            {
                i += 2
            }
            Some(b'!' | b'~' | b'^' | b'|' | b'%' | b'/') => i += 1,
            Some(b'-') if b.get(i + 1) == Some(&b'>') => i += 2,
            Some(b'>' | b'[' | b']' | b'&' | b'*' | b'-' | b'<') => i += 1,
            Some(b'=') if matches!(b.get(i + 1), Some(b'=' | b'>')) => i += 2,
            Some(b'?' | b'.' | b'{' | b'}' | b',' | b':' | b';' | b'+' | b'=') => i += 1,
            _ => {
                return Err(span(i + src[i..].chars().next().unwrap().len_utf8())
                    .error("E0001 invalid character"));
            }
        }
        out.push(Token {
            text: &src[start..i],
            span: span(i),
        });
    }
    Ok(out)
}
