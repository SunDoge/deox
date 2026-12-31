//! Keep spelling and comment positions. Only the formatter pays for trivia.
//! Delimiter pairs let us distinguish type arguments, closures, and operators
//! without resolving imports or pruning conditional compilation branches.
use deox_lexer::{Token, with_comments};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Plain,
    Prefix,
    Open,
    Close,
    Attribute,
    Capture,
    ParamStart,
    ParamEnd,
    TypeStart,
    TypeEnd,
    Joined,
    Operator,
}

pub struct Piece<'a> {
    pub text: &'a str,
    pub lines: usize,
    pub role: Role,
    pub mate: usize,
    pub adjacent: bool,
}

impl Piece<'_> {
    pub fn comment(&self) -> bool {
        self.text.starts_with("//")
    }
    pub fn expression_end(&self) -> bool {
        match self.role {
            Role::Close | Role::TypeEnd => true,
            Role::Plain => {
                !matches!(
                    self.text,
                    "if" | "while"
                        | "return"
                        | "in"
                        | "match"
                        | "is"
                        | "else"
                        | "let"
                        | "mut"
                        | "const"
                        | "as"
                        | "for"
                        | "ref"
                        | "move"
                        | "yield"
                        | "break"
                        | "select"
                        | "comptime"
                ) && (self.text == "?"
                    || self.text.starts_with('#') && self.text.len() > 1
                    || self
                        .text
                        .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '"'))
            }
            _ => false,
        }
    }
}

pub fn error(src: &str, at: usize, message: &str) -> String {
    let s = &src[..at];
    format!(
        "{}:{}: {message}",
        s.bytes().filter(|&b| b == b'\n').count() + 1,
        s.rsplit('\n').next().unwrap().chars().count() + 1
    )
}

fn lex(src: &str) -> Result<Vec<Token<'_>>, String> {
    let mut tokens = with_comments(src).map_err(|e| error(src, e.0.start, &e.1))?;
    tokens.pop(); // EOF
    Ok(tokens)
}

fn sensitive(a: &str, b: &str) -> bool {
    matches!(
        (a, b),
        ("<", "<") | (">", ">" | "=") | ("&", "&") | ("|", "|")
    )
}

pub fn parse(src: &str) -> Result<Vec<Piece<'_>>, String> {
    use Role::*;
    let tokens = lex(src)?;
    let mut pieces: Vec<Piece> = Vec::with_capacity(tokens.len());
    let mut stack = vec![];
    let mut end = 0;
    for (i, t) in tokens.iter().enumerate() {
        let mut piece = Piece {
            text: t.text.trim_end_matches('\r'),
            lines: src[end..t.span.start].matches('\n').count(),
            role: Plain,
            mate: i,
            adjacent: t.span.start == end,
        };
        end = t.span.end;
        match t.text {
            "(" | "[" | "{" => {
                if stack.len() >= 128 {
                    return Err(error(src, t.span.start, "nesting limit exceeded"));
                }
                stack.push(i);
                piece.role = Open;
            }
            ")" | "]" | "}" => {
                let Some(open) = stack.pop() else {
                    return Err(error(src, t.span.start, "unexpected closing delimiter"));
                };
                if !matches!(
                    (pieces[open].text, t.text),
                    ("(", ")") | ("[", "]") | ("{", "}")
                ) {
                    return Err(error(src, t.span.start, "mismatched closing delimiter"));
                }
                piece.mate = open;
                pieces[open].mate = i;
                piece.role = if open > 0 && pieces[open - 1].text == "#" {
                    Attribute
                } else {
                    Close
                };
            }
            _ => (),
        }
        pieces.push(piece);
    }
    if let Some(i) = stack.pop() {
        return Err(error(src, tokens[i].span.start, "unclosed delimiter"));
    }
    classify(&mut pieces)?;
    Ok(pieces)
}

fn classify(p: &mut [Piece<'_>]) -> Result<(), String> {
    use Role::*;
    let mut angles: Vec<(usize, usize)> = vec![];
    let mut depth = 0;
    let mut in_binding = false;
    let mut annotation = false;
    for i in 0..p.len() {
        if angles.len() + depth > 128 {
            return Err("nesting limit exceeded".into());
        }
        let prev = i.checked_sub(1).map_or("", |j| p[j].text);
        let before = i.checked_sub(2).map_or("", |j| p[j].text);
        // Only split consecutive > and = inside a binding's type annotation.
        // In an expression a capitalized identifier may be a constant.
        match p[i].text {
            "let" => {
                in_binding = true;
                annotation = false;
            }
            ":" if in_binding => annotation = true,
            "=" | ";" | "{" | "}" => {
                in_binding = false;
                annotation = false;
            }
            _ => {}
        }
        match p[i].text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => {
                angles.retain(|&(_, level)| level < depth);
                depth -= 1;
            }
            "&" if prev == "&" && p[i].adjacent => angles.retain(|&(_, level)| level < depth),
            ";" | "|" | "=" | "==" | "!=" | "=>" => angles.retain(|&(_, level)| level < depth),
            "<" if matches!(prev, "::" | "impl")
                || matches!(before, "fn" | "struct" | "enum" | "type" | "trait")
                || (prev.starts_with(|c: char| c.is_ascii_uppercase())
                    && !p.get(i + 1).is_some_and(|t| t.text == "<")) =>
            {
                angles.push((i, depth))
            }
            ">" if angles.last().is_some_and(|&(_, level)| level == depth) => {
                if !annotation
                    && p.get(i + 1)
                        .is_some_and(|next| next.text == "=" && next.adjacent)
                {
                    angles.retain(|&(_, level)| level < depth);
                    continue;
                }
                let (open, _) = angles.pop().unwrap();
                p[open].mate = i;
                p[i].mate = open;
                p[open].role = TypeStart;
                p[i].role = TypeEnd;
            }
            _ => (),
        }
    }
    // A capture list must be followed by a parameter list and a body.
    // An indexed expression followed by | or || is still an expression.
    for i in 1..p.len() {
        if p[i - 1].text != "]" || p[i].text != "|" {
            continue;
        }
        let mut j = i + 1;
        while j < p.len() && !matches!(p[j].text, "|" | "{" | "}" | ";" | "=" | "]" | ")") {
            j = p[j].mate.max(j) + 1;
        }
        if j + 1 < p.len() && p[j].text == "|" && p[j + 1].text == "{" {
            let open = p[i - 1].mate;
            p[open].role = Capture;
            p[i].mate = j;
            p[j].mate = i;
            p[i].role = ParamStart;
            p[j].role = ParamEnd;
        }
    }
    for i in 0..p.len() {
        if p[i].role != Plain || p[i].comment() {
            continue;
        }
        if i > 0
            && p[i].adjacent
            && sensitive(p[i - 1].text, p[i].text)
            && !matches!(p[i - 1].role, TypeEnd | TypeStart | Joined)
        {
            p[i - 1].role = Operator;
            p[i].role = Joined;
            continue;
        }
        if i >= 2
            && p[i].text == "="
            && p[i - 1].role == Joined
            && p[i - 1].text == ">"
            && p[i - 2].text == ">"
        {
            p[i].role = Joined;
            continue;
        }
        if matches!(p[i].text, "!" | "~" | "*" | "&" | "-") {
            let prev = p[..i].iter().rev().find(|x| !x.comment());
            if prev.is_none_or(|x| !x.expression_end() || x.text == "}") {
                p[i].role = Prefix;
            }
        }
    }
    Ok(())
}

// Re-lex before returning formatted text. Adjacent pairs such as
// a && b and a & &b have identical raw tokens but different meanings.
pub fn verify(original: &[Piece<'_>], output: &str) -> Result<(), String> {
    let tokens = lex(output)?;
    if original.len() == tokens.len()
        && original.iter().zip(&tokens).enumerate().all(|(i, (p, t))| {
            p.text == t.text.trim_end_matches('\r')
                && (i == 0
                    || !sensitive(original[i - 1].text, p.text)
                    || (original[i - 1].role == Role::TypeEnd && p.text == "=")
                    || p.role == Role::ParamEnd
                    || p.adjacent == (tokens[i - 1].span.end == t.span.start))
        })
    {
        Ok(())
    } else {
        Err("formatting would change tokens or operator boundaries".into())
    }
}
