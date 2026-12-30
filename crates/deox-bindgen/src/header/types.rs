use super::{Result, clang::*, dx_name};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq)]
pub enum Position {
    Input { nullable: bool },
    Output { nonnull: bool },
    Field,
    Pointee,
}

// Peel type sugar at one level only. In "const T **", the outer pointer
// still points to writable storage. Nullability also belongs to one level.
struct Layer<'a> {
    node: &'a Value,
    alias: Option<&'a str>,
    constant: bool,
    nullable: Option<bool>,
}
impl<'a> Layer<'a> {
    fn read(mut node: &'a Value) -> Result<Self> {
        let mut alias = None;
        let mut constant = false;
        let mut nullable = None;
        loop {
            match kind(node) {
                "QualType" => {
                    for q in node["qualifiers"].as_str().unwrap_or("").split_whitespace() {
                        match q {
                            "const" => constant = true,
                            "restrict" | "__restrict" | "__restrict__" => {}
                            _ => return Err(format!("unsupported C qualifier {q}")),
                        }
                    }
                }
                "AttributedType" => {
                    // JSON omits the attribute kind. Isolate the spelling
                    // inserted by this node, including for (* _Nullable)(...)
                    // where the return and parameters carry their own tags.
                    let spelling = spelling_of(node);
                    let inner = spelling_of(child(node)?);
                    let prefix = spelling
                        .bytes()
                        .zip(inner.bytes())
                        .take_while(|(a, b)| a == b)
                        .count();
                    let attr = spelling
                        .get(prefix..)
                        .and_then(|s| s.strip_suffix(inner.get(prefix..)?))
                        .map(str::trim);
                    match attr {
                        Some("_Nonnull") => nullable = Some(false),
                        Some("_Nullable") => nullable = Some(true),
                        Some("_Null_unspecified") => (),
                        _ => return Err(format!("unsupported C type attribute on {spelling}")),
                    }
                }
                "TypedefType" | "PredefinedSugarType" => {
                    let name = node["decl"]["name"]
                        .as_str()
                        .unwrap_or_else(|| spelling_of(node));
                    // Prefer a known public width alias over a private typedef.
                    if alias.is_none() || alias_type(name).is_some() {
                        alias = Some(name);
                    }
                }
                "ElaboratedType" | "ParenType" | "AdjustedType" | "DecayedType"
                | "TypeOfExprType" => {
                    node = children(node).last().ok_or("incomplete adjusted type")?;
                    continue;
                }
                _ => break,
            }
            node = child(node)?;
        }
        Ok(Self {
            node,
            alias,
            constant,
            nullable,
        })
    }
}

fn alias_type(name: &str) -> Option<&'static str> {
    Some(match name.trim_start_matches('_') {
        "size_t" | "uintptr_t" => "usize",
        "ssize_t" | "intptr_t" | "ptrdiff_t" => "isize",
        "int8_t" => "i8",
        "uint8_t" => "u8",
        "int16_t" => "i16",
        "uint16_t" => "u16",
        "int32_t" => "i32",
        "uint32_t" => "u32",
        "int64_t" => "i64",
        "uint64_t" => "u64",
        "wchar_t" => "ffi::wchar_t",
        _ => return None,
    })
}

pub(super) fn builtin(name: &str) -> Result<&'static str> {
    Ok(match name {
        "_Bool" | "bool" => "bool",
        "char" => "ffi::c_char",
        "unsigned char" => "u8",
        "signed char" => "i8",
        "short" | "short int" => "i16",
        "unsigned short" | "unsigned short int" => "u16",
        "int" => "i32",
        "unsigned int" => "u32",
        "long" | "long int" => "ffi::c_long",
        "unsigned long" | "unsigned long int" => "ffi::c_ulong",
        "long long" | "long long int" => "i64",
        "unsigned long long" | "unsigned long long int" => "u64",
        "float" => "f32",
        "double" => "f64",
        _ => return Err(format!("unsupported C scalar {name}")),
    })
}

fn enum_name(layer: &Layer<'_>) -> Result<String> {
    if let Some(tag) = layer.node["decl"]["name"]
        .as_str()
        .filter(|n| super::identifier(n))
    {
        Ok(format!("enum {tag}"))
    } else if let Some(name) = layer.alias.filter(|n| super::identifier(n)) {
        Ok(name.to_owned())
    } else {
        Err("anonymous C enum requires a named typedef".into())
    }
}

pub(super) fn collect_enums(node: &Value, enums: &mut BTreeSet<String>) -> Result<()> {
    let layer = Layer::read(node)?;
    match kind(layer.node) {
        "EnumType" => {
            enums.insert(enum_name(&layer)?);
        }
        "PointerType" | "ConstantArrayType" | "FunctionProtoType" => {
            for t in children(layer.node) {
                collect_enums(t, enums)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub struct Types {
    records: BTreeMap<String, String>,
    pub opaque: BTreeMap<String, String>,
    pub enums: BTreeMap<String, String>,
    pub aliases: BTreeSet<(&'static str, &'static str)>,
}
impl Types {
    pub fn new(selection: &Selection, enums: BTreeMap<String, String>) -> Result<Self> {
        let mut records = BTreeMap::new();
        for r in &selection.records {
            if selection.opaque.contains_key(&r.tag)
                || records.insert(r.tag.clone(), dx_name(&r.name)).is_some()
            {
                return Err(format!("multiple names selected for {}", r.tag));
            }
        }
        Ok(Self {
            records,
            opaque: selection.opaque.clone(),
            enums,
            aliases: Default::default(),
        })
    }

    pub fn enum_scalar(&self, name: &str) -> Result<&str> {
        self.enums
            .get(name)
            .map(String::as_str)
            .ok_or_else(|| format!("unknown enum representation for {name}"))
    }

    // A familiar typedef spelling must never silently change the wire type.
    // Check its canonical builtin against Deox's target-specific definitions.
    pub fn scalar(&mut self, text: &str, alias: Option<&str>) -> Result<&'static str> {
        let actual = builtin(text)?;
        let Some(public) = alias.and_then(alias_type) else {
            return Ok(actual);
        };
        if actual != public {
            self.aliases.insert((actual, public));
        }
        Ok(public)
    }

    pub fn render(&mut self, node: &Value, position: Position) -> Result<String> {
        self.convert(Layer::read(node)?, position)
    }

    fn callback(&mut self, proto: &Value) -> Result<String> {
        let (result, params) = prototype(proto)?;
        let params = params
            .iter()
            .map(|arg| self.render(arg, Position::Input { nullable: false }))
            .collect::<Result<Vec<_>>>()?
            .join(", ");
        let ret = self.render(result, Position::Output { nonnull: false })?;
        let mut ty = format!("extern \"C\" fn({params})");
        if ret != "()" {
            ty.push_str(" -> ");
            ty.push_str(&ret);
        }
        Ok(ty)
    }

    fn convert(&mut self, layer: Layer<'_>, position: Position) -> Result<String> {
        let node = layer.node;
        let text = spelling_of(node);
        if kind(node) != "PointerType"
            && matches!(
                position,
                Position::Input { nullable: true } | Position::Output { nonnull: true }
            )
        {
            return Err(format!("nullability specified for non-pointer {text}"));
        }
        match kind(node) {
            "EnumType" => Ok(self.enum_scalar(&enum_name(&layer)?)?.to_owned()),
            "BuiltinType" if text == "void" => Ok("()".into()),
            "BuiltinType" => {
                if text == "char" && position == Position::Pointee {
                    return Ok("u8".into());
                }
                Ok(self.scalar(text, layer.alias)?.into())
            }
            "PointerType" => {
                let target = Layer::read(child(node)?)?;
                let ptr = if matches!(
                    kind(target.node),
                    "FunctionProtoType" | "FunctionNoProtoType"
                ) {
                    self.callback(target.node)?
                } else {
                    let qualifier = if target.constant { "const" } else { "mut" };
                    let ty = self.convert(target, Position::Pointee)?;
                    format!("*{qualifier} {ty}")
                };
                let nullable = match (position, layer.nullable) {
                    (Position::Input { nullable: true }, Some(false))
                    | (Position::Output { nonnull: true }, Some(true)) => {
                        return Err(format!(
                            "overriding explicit nullability of {text} is not allowed"
                        ));
                    }
                    (_, Some(value)) => value,
                    (Position::Input { nullable }, None) => nullable,
                    (Position::Output { nonnull }, None) => !nonnull,
                    (Position::Pointee | Position::Field, None) => true,
                };
                Ok(if nullable {
                    format!("core::Option<{ptr}>")
                } else {
                    ptr
                })
            }
            "RecordType" => {
                if matches!(position, Position::Output { .. } | Position::Input { .. }) {
                    return Err(format!("passing {text} by value requires a C wrapper"));
                }
                if let Some(name) = self.records.get(text) {
                    return Ok(name.clone());
                }
                let name = layer
                    .alias
                    .or_else(|| node["decl"]["name"].as_str())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| format!("anonymous {text} requires a named typedef"))?;
                if position != Position::Pointee {
                    return Err(format!("embedded {text} also requires --record {name}"));
                }
                Ok(self
                    .opaque
                    .entry(text.into())
                    .or_insert_with(|| dx_name(name))
                    .clone())
            }
            "ConstantArrayType" => {
                let size = node["size"]
                    .as_u64()
                    .filter(|n| *n > 0 && *n <= u32::MAX.into())
                    .ok_or_else(|| format!("invalid array size for {text}"))?;
                let inner = self.render(child(node)?, Position::Field)?;
                Ok(format!("[{inner};{size}]"))
            }
            _ => Err(format!("unsupported {} {text}", kind(node))),
        }
    }
}
