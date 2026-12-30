//! A conservative call index, built before body parsing. Names are resolved
//! later, so a method use keeps every implementation of that name. Preserve
//! declaration indices for overload resolution, closures and Drop glue.
use crate::lex::Token;
use std::collections::{HashMap, HashSet};

pub fn deferred(tokens: &[Token<'_>], formats: &crate::format::Forwards) -> HashMap<usize, usize> {
    let mut candidates = HashMap::<_, Vec<_>>::new();
    let mut work = vec!["main", "drop"];
    let mut skip = HashMap::new();
    let mut implicit = HashMap::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].text != "fn" || i + 1 >= tokens.len() || tokens[i + 1].text == "(" {
            if matches!(tokens[i].text, "(" | "::") && i > 0 {
                work.push(tokens[i - 1].text);
            }
            i += 1;
            continue;
        }
        let name = tokens[i + 1].text;
        let attr = if i > 0 && matches!(tokens[i - 1].text, "async" | "comptime") {
            i - 1
        } else {
            i
        };
        let export = attr >= 4
            && tokens[attr - 4].text == "#"
            && matches!(tokens[attr - 2].text, "export" | "test")
            && tokens[attr - 1].text == "]";
        i += 2;
        let mut brackets = 0usize;
        while i < tokens.len() {
            match tokens[i].text {
                "[" => brackets += 1,
                "]" => brackets = brackets.saturating_sub(1),
                "{" | "}" | "" => break,
                "fn" if tokens.get(i + 1).is_none_or(|t| t.text != "(") => break,
                ";" if brackets == 0 => break,
                _ => {}
            }
            i += 1;
        }
        if tokens.get(i).is_none_or(|t| t.text != "{") {
            continue;
        }
        let start = i;
        // The site mapper and scope methods are called by the expansion.
        // Keep them only when the corresponding declaration is reached.
        let mut j = attr;
        while j > 0 && tokens[j - 1].text == "]" {
            let end = j;
            let mut depth = 1;
            j -= 1;
            while j > 0 && depth > 0 {
                j -= 1;
                match tokens[j].text {
                    "[" => depth -= 1,
                    "]" => depth += 1,
                    _ => {}
                }
            }
            if j == 0 || tokens[j - 1].text != "#" {
                break;
            }
            j -= 1;
            let kind = tokens[j + 2].text;
            if matches!(kind, "component" | "caller_site") {
                let mapper = (end == j + 7).then(|| tokens[j + 4].text);
                implicit.insert(start, (kind == "component", mapper));
            }
        }
        let mut depth = 1;
        i += 1;
        while depth > 0 && i < tokens.len() {
            match tokens[i].text {
                "{" => depth += 1,
                "}" => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        if depth != 0 {
            return HashMap::new();
        }
        if export || tokens[start - 1].text == "type" {
            work.push(name);
        }
        candidates.entry(name).or_default().push(start);
        skip.insert(start, i - 1);
    }
    let mut seen = HashSet::new();
    while let Some(name) = work.pop() {
        if !seen.insert(name) {
            continue;
        }
        if let Some(sink) = formats.named(name) {
            if sink == crate::format::Sink::Discard {
                continue;
            }
            work.extend(["std$render$number", "std$render$boolean"]);
            match sink {
                crate::format::Sink::Stream(_) => {
                    work.extend(["std$io$start", "std$io$put", "std$io$finish"])
                }
                _ => work.extend([
                    "std$fmt$start",
                    "std$fmt$start_in",
                    "std$fmt$put",
                    "std$fmt$stage",
                    "std$fmt$finish",
                ]),
            }
        }
        if formats.contains(name) {
            continue;
        }
        if let Some(starts) = candidates.get(name) {
            for start in starts {
                let end = skip.remove(start).unwrap();
                if let Some((component, mapper)) = implicit.get(start) {
                    if *component {
                        work.extend(["std$component$enter", "std$component$context"]);
                    }
                    work.extend(*mapper);
                }
                let mut discarded = 0usize;
                for (index, pair) in tokens[start + 1..end].windows(2).enumerate() {
                    if discarded > 0 {
                        match pair[1].text {
                            "(" => discarded += 1,
                            ")" => discarded -= 1,
                            _ => {}
                        }
                        continue;
                    }
                    if matches!(pair[1].text, "(" | "::") {
                        let sink = formats.named(pair[0].text);
                        if sink == Some(crate::format::Sink::Discard) && pair[1].text == "(" {
                            discarded = 1;
                            continue;
                        }
                        if matches!(sink, Some(crate::format::Sink::Stream(_))) {
                            let at = start + index + 3;
                            if tokens[at].text == ")"
                                || (tokens[at].text.starts_with('"')
                                    && tokens.get(at + 1).is_some_and(|t| t.text == ")"))
                            {
                                work.push("std$io$send");
                                continue;
                            }
                        }
                        work.push(pair[0].text);
                    }
                }
            }
        }
    }
    skip
}
