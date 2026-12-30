//! Expand debug snapshots into ordinary Deox methods. Never serialize raw
//! addresses or record padding. Original declarations retain their offsets.
use crate::lex::Token;
use std::{collections::BTreeMap, fmt::Write};

/// The same wire keys used by save/restore, grouped by entry-point record.
/// A host can prepare a partial snapshot before running any application code.
pub type Schemas = BTreeMap<String, Vec<String>>;

fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

pub fn expand(
    src: &str,
    tokens: &[Token<'_>],
    debug: bool,
    mut schemas: Option<&mut Schemas>,
) -> Result<String, String> {
    let text = |i: usize| tokens.get(i).map_or("", |t| t.text);
    let mut result = src.to_owned();
    let mut erase = |a: usize, b: usize| {
        let range = tokens[a].span.start..tokens[b].span.end;
        let blank = src[range.clone()]
            .bytes()
            .map(|b| if b == b'\n' { '\n' } else { ' ' })
            .collect::<String>();
        result.replace_range(range, &blank);
    };
    let mut methods = String::new();
    for i in 0..tokens.len() {
        if (text(i), text(i + 1), text(i + 2), text(i + 3)) != ("#", "[", "persist", "]") {
            continue;
        }
        let attr = i;
        let i = i + usize::from(text(i + 4) == "pub");
        let name = text(i + 5);
        if text(i + 4) != "struct" || !ident(name) || text(i + 6) != "{" {
            return Err("expected a non-generic struct after #[persist]".into());
        }
        erase(attr, attr + 3);
        let mut save = String::new();
        let mut validate = String::new();
        let mut restore = String::new();
        let mut keys = std::collections::HashSet::new();
        let mut fields = schemas
            .as_deref_mut()
            .filter(|_| debug)
            .map(|s| s.entry(name.to_owned()).or_default());
        let mut k = i + 7;
        while text(k) != "}" {
            let transient = text(k) == "#"
                && text(k + 1) == "["
                && text(k + 2) == "transient"
                && text(k + 3) == "]";
            let mut alias = None;
            if transient {
                erase(k, k + 3);
                k += 4;
            } else if text(k) == "#"
                && text(k + 1) == "["
                && text(k + 2) == "rename"
                && text(k + 3) == "("
                && text(k + 5) == ")"
                && text(k + 6) == "]"
            {
                alias = Some(
                    text(k + 4)
                        .strip_prefix('"')
                        .and_then(|s| s.strip_suffix('"'))
                        .filter(|s| ident(s))
                        .ok_or("expected #[rename(\"old_name\")]")?,
                );
                erase(k, k + 6);
                k += 7;
            }
            if text(k) == "pub" {
                k += 1;
            }
            let field = text(k);
            if !ident(field) || text(k + 1) != ":" {
                return Err(format!("invalid field in {name}"));
            }
            k += 2;
            if text(k + 1) == "::" && text(k + 2) == "String" {
                k += 2;
            }
            let ty = text(k);
            let mut depth = 0usize;
            let start = k;
            while !matches!(text(k), "" | "}") && (depth > 0 || text(k) != ",") {
                match text(k) {
                    "<" | "[" | "(" => depth += 1,
                    ">" | "]" | ")" => depth = depth.saturating_sub(1),
                    _ => {}
                }
                k += 1;
            }
            let simple = k == start + 1;
            if text(k) == "," {
                k += 1;
            }
            if transient || !debug {
                continue;
            }
            let label = alias.unwrap_or(field);
            let key = format!("{name}.{label}:{ty}");
            if key.len() > 255 || !keys.insert(label) {
                return Err(format!("duplicate or long snapshot key {label}"));
            }
            if !simple
                || !matches!(
                    ty,
                    "i32"
                        | "i64"
                        | "u32"
                        | "f32"
                        | "f64"
                        | "bool"
                        | "usize"
                        | "u64"
                        | "u8"
                        | "String"
                )
            {
                return Err(format!(
                    "unsupported snapshot field {name}.{field}, use #[transient]"
                ));
            }
            let encode = match ty {
                "String" => format!(
                    "let bytes{k}=(&self.{field}).as_bytes();dx_persist::dx_put_field(&mut out,\"{key}\",bytes{k}.len());for i in 0usize..bytes{k}.len() {{out.push(bytes{k}[i]);}}"
                ),
                _ => {
                    let width = match ty {
                        "i32" | "f32" | "u32" => 4,
                        "bool" | "u8" => 1,
                        _ => 8,
                    };
                    let value = match ty {
                        "i32" => format!(
                            "if self.{field}<0 {{0xffff_ffffu64-u64(~self.{field})}} else {{u64(self.{field})}}"
                        ),
                        "i64" => format!(
                            "if self.{field}<0 {{~u64(~self.{field})}} else {{u64(self.{field})}}"
                        ),
                        "f32" | "f64" => format!("u64(dx_math::to_bits(self.{field}))"),
                        "bool" => format!("if self.{field} {{1u64}} else {{0u64}}"),
                        _ => format!("u64(self.{field})"),
                    };
                    format!(
                        "dx_persist::dx_put_field(&mut out,\"{key}\",{width});dx_persist::dx_put_word(&mut out,{value},{width});"
                    )
                }
            };
            writeln!(save, "{encode}").unwrap();
            writeln!(
                validate,
                "let pos{k}=dx_persist::dx_find_field(data,\"{key}\");"
            )
            .unwrap();
            if let Some(fields) = &mut fields {
                fields.push(key);
            }
            let lookup = format!(
                "if pos{k}!=0 {{let p=pos{k};let n=usize(dx_persist::dx_read_word(&data[p..p+4]));let b=&data[p+4..p+4+n];"
            );
            // Stage owned strings while validating. Invalid UTF-8 must leave
            // the original state intact, just like a malformed scalar.
            if ty == "String" {
                writeln!(validate, "let mut text{k}=dx_memory::String::new();\n{lookup}if !text{k}.try_push_str(b) {{return false;}} }}").unwrap();
                writeln!(restore, "if pos{k}!=0 {{self.{field}=text{k};}}").unwrap();
                continue;
            }
            let check = match ty {
                "i32" | "u32" | "f32" => "n!=4",
                "u8" => "n!=1",
                "bool" => "n!=1 || b[0]>1u8",
                "u64" | "i64" | "f64" => "n!=8",
                "usize" => "n!=8 || dx_persist::dx_read_word(b)>u64(~0usize)",
                _ => unreachable!(),
            };
            writeln!(validate, "{lookup}if {check} {{return false;}} }}").unwrap();
            let value = match ty {
                "i32" => {
                    "i32(dx_persist::dx_read_word(b) & 0x7fff_ffffu64) | ((i32(b[3]) >> 7) << 31)"
                }
                "i64" => {
                    "i64(dx_persist::dx_read_word(b) & 0x7fff_ffff_ffff_ffffu64) | ((i64(b[7]) >> 7) << 63)"
                }
                "u32" => "u32(dx_persist::dx_read_word(b))",
                "f32" => "dx_math::from_bits(u32(dx_persist::dx_read_word(b)))",
                "f64" => "dx_math::from_bits(dx_persist::dx_read_word(b))",
                "u8" => "b[0]",
                "bool" => "b[0]==1u8",
                "usize" => "usize(dx_persist::dx_read_word(b))",
                _ => "dx_persist::dx_read_word(b)",
            };
            writeln!(restore, "{lookup}self.{field}={value}; }}").unwrap();
        }
        if debug {
            writeln!(
                methods,
                "impl {name} {{
                fn save(&self)->dx_memory::Vec<u8> {{
                    let mut out=dx_memory::Vec::<u8>::new();
                    out.push(68u8);out.push(88u8);out.push(1u8);
                    {save}out
                }}
                fn restore(&mut self,data:&[u8])->bool {{
                    if !dx_persist::dx_snapshot_valid(data) {{return false;}}
                    {validate}{restore}true
                }}
            }}"
            )
            .unwrap();
        }
    }
    if !methods.is_empty() {
        result.push_str("\nimport std::persist as dx_persist; import std::memory as dx_memory;\n");
        if methods.contains("dx_math::") {
            result.push_str("import std::math as dx_math;\n");
        }
        result.push_str(&methods);
    }
    Ok(result)
}
