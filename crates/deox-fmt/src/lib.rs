//! Source-only formatting. No name resolution, dependency fetching or cfg selection.
mod tokens;
use dprint_core::formatting::{
    self as fmt, Arena, PrintItems, PrintOptions, Signal, conditions, ir_helpers,
};
use tokens::{Piece, Role::*};

pub fn format(src: &str) -> Result<String, String> {
    let pieces = tokens::parse(src)?;
    if pieces.is_empty() {
        return Ok(String::new());
    }
    let arena = Arena::new();
    let indent = 4;
    let mut items = sequence(&arena, &pieces, 0, pieces.len(), indent);
    items.push_signal(Signal::NewLine);
    let output = fmt::print(
        items,
        PrintOptions {
            max_width: 100,
            indent_width: indent,
            use_tabs: false,
            new_line_text: "\n",
            output_capacity: src.len(),
        },
    );
    tokens::verify(&pieces, &output)?;
    Ok(output)
}

// An inner list that overflows is retried with one entry per line.
// A trailing comma or a comment requests that layout unconditionally.
fn list<'a>(
    arena: &'a Arena,
    p: &[Piece<'a>],
    open: usize,
    end: usize,
    indent: u8,
) -> PrintItems<'a> {
    use ir_helpers::*;
    let mut first = open + 1;
    let mut i = first;
    let mut ranges = Vec::new();
    while i < end {
        if p[i].comment() {
            let inner = sequence(arena, p, open + 1, end, indent);
            return surround_with_new_lines(with_indent(inner));
        }
        if p[i].text == "," {
            ranges.push(first..i + 1);
            first = i + 1;
        }
        i = p[i].mate.max(i) + 1;
    }
    if ranges.is_empty() {
        return sequence(arena, p, first, end, indent);
    }
    if first < end {
        ranges.push(first..end);
    }
    let values = ranges
        .into_iter()
        .map(|r| GeneratedValue::from_items(sequence(arena, p, r.start, r.end, indent)));
    gen_separated_values(
        |_| values,
        GenSeparatedValuesOptions {
            prefer_hanging: false,
            force_use_new_lines: first == end,
            max_blank_lines: 0,
            indent_width: indent,
            single_line_options: SingleLineOptions::same_line_maybe_space_separated(arena),
            multi_line_options: MultiLineOptions::surround_newlines_indented(),
            force_possible_newline_at_start: false,
        },
    )
    .items
}

fn sequence<'a>(
    arena: &'a Arena,
    p: &[Piece<'a>],
    start: usize,
    end: usize,
    indent: u8,
) -> PrintItems<'a> {
    let mut out = PrintItems::new(arena);
    let mut i = start;
    let top = start == 0;
    let block = top || p[start - 1].text == "{";
    while i < end {
        let cur = &p[i];
        if i != start {
            let prev = &p[i - 1];
            if cur.comment() && cur.lines == 0 {
                out.push_space();
            } else if prev.comment()
                || cur.comment()
                || prev.role == Attribute
                || (block && prev.text == ";")
                || (prev.text == "}" && starts_statement(cur))
            {
                out.push_signal(Signal::NewLine);
                if cur.lines > 1 || (top && prev.text == "}" && !cur.comment()) {
                    out.push_signal(Signal::NewLine);
                }
                if prev.comment()
                    && i >= start + 2
                    && matches!(
                        p[i - 2].text,
                        "=" | "+" | "-" | "*" | "/" | "|" | "&" | "=>"
                    )
                {
                    out.push_signal(Signal::SingleIndent);
                }
            } else if prev.text == "," {
                out.push_signal(Signal::NewLine);
            } else if space(prev, cur) {
                if block
                    && cur.mate <= i
                    && (prev.role == Joined
                        || matches!(
                            prev.text,
                            "+" | "-" | "=" | "==" | "!=" | "*" | "/" | "|" | "&" | "^" | "=>"
                        ))
                {
                    out.push_signal(Signal::SpaceOrNewLine);
                    out.push_condition(conditions::single_indent_if_start_of_line(arena));
                } else {
                    out.push_space();
                }
            } else if cur.text == "." && prev.expression_end() {
                out.push_signal(Signal::PossibleNewLine);
                out.push_condition(conditions::single_indent_if_start_of_line(arena));
            }
        }
        if cur.text.contains('\t') {
            out.extend(ir_helpers::gen_from_string(arena, cur.text));
        } else {
            out.push_str(cur.text);
        }
        if cur.mate > i {
            let close = cur.mate;
            if close > i + 1 {
                if cur.text == "{" {
                    let inner = sequence(arena, p, i + 1, close, indent);
                    if i > start
                        && matches!(p[i - 1].text, "comptime" | "|")
                        && p[i + 1..close]
                            .iter()
                            .all(|x| !x.comment() && !matches!(x.text, ";" | "{"))
                    {
                        out.push_space();
                        out.extend(inner);
                        out.push_space();
                    } else {
                        out.extend(ir_helpers::surround_with_new_lines(
                            ir_helpers::with_indent(inner),
                        ));
                    }
                } else {
                    out.extend(list(arena, p, i, close, indent));
                }
            }
            out.push_str(p[close].text);
            i = close;
        }
        i += 1;
    }
    out
}

fn starts_statement(cur: &Piece) -> bool {
    cur.text != "else"
        && (cur
            .text
            .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '"')
            || matches!(cur.text, "#" | "*"))
}

fn space(a: &Piece, b: &Piece) -> bool {
    if b.role == Joined {
        return false;
    }
    if matches!(b.text, "," | ";" | ":" | "::" | "." | "?" | ".." | "..=")
        || matches!(a.text, "::" | "." | "#" | ".." | "..=")
    {
        return false;
    }
    if a.role == TypeEnd && b.role == TypeEnd {
        return !b.adjacent;
    }
    if a.role == TypeStart || b.role == TypeStart || b.role == TypeEnd {
        return false;
    }
    if a.role == ParamStart || b.role == ParamEnd {
        return false;
    }
    if a.role == Prefix {
        return a.text == "&" && b.text == "&" && !b.adjacent;
    }
    if b.role == Capture {
        return true;
    }
    if matches!(b.text, "(" | "[") {
        return !a.expression_end() && a.text != "fn";
    }
    true
}
