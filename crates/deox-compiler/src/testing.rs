//! Discover tests before resolving imports, so disabled test bodies cannot
//! pull dependencies into production builds. Keep original offsets intact.
use crate::{lex::lex, syntax::Result};
use std::{borrow::Cow, fmt::Write};

pub struct TestCase {
    pub name: String,
    pub line: usize,
    symbol: String,
}

pub(crate) fn prefix(id: usize) -> String {
    format!("test{id}$")
}

pub(crate) fn select<'a>(
    src: &'a str,
    path: &str,
    debug: bool,
    run: bool,
    file: usize,
    cases: &mut Vec<TestCase>,
) -> Result<Cow<'a, str>> {
    if !src.contains('#') || !src.contains("test") {
        return Ok(Cow::Borrowed(src));
    }
    let mut tokens = lex(src)?;
    crate::config::select(&mut tokens, debug, |_| run)?;
    let at = |i: usize| tokens.get(i).map_or("", |t| t.text);
    let mut result = Cow::Borrowed(src);
    let mut i = 0;
    let mut depth = 0usize;
    let mut line = 1;
    let mut counted = 0;
    while i < tokens.len() {
        if (at(i), at(i + 1), at(i + 2), at(i + 3)) != ("#", "[", "test", "]") {
            match at(i) {
                "{" => depth += 1,
                "}" => depth = depth.saturating_sub(1),
                _ => (),
            }
            i += 1;
            continue;
        }
        let span = tokens[i].span;
        let name = at(i + 5);
        let mut open = i + 8;
        if (at(open), at(open + 1), at(open + 2)) == ("->", "(", ")") {
            open += 3;
        }
        if depth != 0
            || at(i + 4) != "fn"
            || name == "main"
            || !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            || at(i + 6) != "("
            || at(i + 7) != ")"
            || at(open) != "{"
        {
            return Err(span.error("E1201 expected top-level #[test] fn name() returning ()"));
        }
        i = open + 1;
        depth = 1;
        while depth > 0 {
            match at(i) {
                "" => return Err(span.error("E1201 unterminated test body")),
                "{" => depth += 1,
                "}" => depth -= 1,
                _ => (),
            }
            i += 1;
        }
        if run {
            line += src[counted..span.start]
                .bytes()
                .filter(|b| *b == b'\n')
                .count();
            counted = span.start;
            cases.push(TestCase {
                name: format!("{path}::{name}"),
                line,
                symbol: format!("{}{name}", prefix(file)),
            });
        } else {
            let range = span.start..tokens[i - 1].span.end;
            let spaces = src[range.clone()]
                .bytes()
                .map(|b| if b == b'\n' { '\n' } else { ' ' })
                .collect::<String>();
            result.to_mut().replace_range(range, &spaces);
        }
    }
    Ok(result)
}

// The CLI invokes the same executable once per case. Test symbols are
// private to this executable and contain the file id, just like modules.
pub(crate) fn harness(out: &mut String, cases: &[TestCase]) {
    out.push_str(
        "declare i32 @atoi(ptr)\ndeclare i32 @puts(ptr)\ndeclare void @exit(i32) noreturn\n",
    );
    out.push_str(
        "define i32 @main(i32 %argc, ptr %argv) {\nentry:
  %valid = icmp eq i32 %argc, 2
  br i1 %valid, label %select, label %bad
select:
  %arg = getelementptr ptr, ptr %argv, i32 1
  %text = load ptr, ptr %arg
  %index = call i32 @atoi(ptr %text)
  switch i32 %index, label %bad [\n",
    );
    for i in 0..cases.len() {
        writeln!(out, "    i32 {i}, label %case{i}").unwrap();
    }
    out.push_str("  ]\nbad:\n  ret i32 2\n");
    for (i, case) in cases.iter().enumerate() {
        writeln!(out, "case{i}:\n  call i8 @{}()\n  ret i32 0", case.symbol).unwrap();
    }
    out.push_str("}\n");
}
