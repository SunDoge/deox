//! Select profile branches before looking up modules or parsing function bodies.
//! Preserve original byte spans so diagnostics always refer to the source file.
use crate::{lex::Token, syntax::Result};

pub fn select(
    tokens: &mut Vec<Token<'_>>,
    debug: bool,
    testing: impl Fn(u32) -> bool,
) -> Result<()> {
    if !tokens.iter().any(|t| t.text == "build") {
        return Ok(());
    }
    let mut ends = vec![0; tokens.len()];
    let mut stack = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        match t.text {
            "{" => stack.push(i),
            "}" => {
                if let Some(start) = stack.pop() {
                    ends[start] = i;
                }
            }
            _ => {}
        }
    }
    let mut output = Vec::with_capacity(tokens.len());
    let mut i = 0;
    let mut depth = 0usize;
    let mut selected: Vec<(usize, usize, bool)> = vec![];
    while i < tokens.len() {
        if let Some(&(end, resume, block)) = selected.last()
            && i == end
        {
            if block {
                // The closing brace still belongs to the chosen branch, but
                // a missing terminator goes after the entire conditional.
                let mut close = tokens[end];
                close.span.end = tokens[resume - 1].span.end;
                output.push(close);
            }
            selected.pop();
            i = resume;
            continue;
        }
        let mut token = tokens[i];
        let text = |n: usize| tokens.get(n).map_or("", |t| t.text);
        let conditional = matches!(
            (text(i), text(i + 1)),
            ("if", "comptime") | ("comptime", "if")
        );
        let start = if conditional { i + 2 } else { i };
        if text(start) == "build"
            && text(start + 1) == "::"
            && matches!(text(start + 2), "debug" | "release" | "test")
        {
            let yes = match text(start + 2) {
                "test" => testing(token.span.file),
                "debug" => debug,
                _ => !debug,
            };
            let open = start + 3;
            if conditional && text(open) == "{" {
                let close = ends[open];
                if close == 0 {
                    return Err(token.span.error("E0002 unterminated build condition"));
                }
                let other = close + 2;
                let has_else = text(close + 1) == "else";
                if has_else && (text(other) != "{" || ends[other] == 0) {
                    return Err(tokens[close + 1]
                        .span
                        .error("E0002 expected build else block"));
                }
                let resume = if has_else { ends[other] + 1 } else { close + 1 };
                let block = depth != 0;
                let chosen = if yes || !has_else { open } else { other };
                if block {
                    token.text = "$selected";
                    output.push(token);
                    output.push(tokens[chosen]);
                }
                selected.push((ends[chosen], resume, block));
                i = if yes || has_else { chosen + 1 } else { close };
                continue;
            }
            if !conditional {
                token.text = if yes { "true" } else { "false" };
                token.span.end = tokens[start + 2].span.end;
                i += 2;
            }
        }
        match token.text {
            "{" => depth += 1,
            "}" => depth = depth.saturating_sub(1),
            _ => {}
        }
        output.push(token);
        i += 1;
    }
    *tokens = output;
    Ok(())
}
