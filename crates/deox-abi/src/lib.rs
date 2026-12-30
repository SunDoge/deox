//! Shared schema for the Rust export macro and offline Deox binding generator.
//! This crate runs on the build host. Neither libdeox nor the target SDK needs
//! JSON or a parser at run time.
use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;
pub const MAGIC: &[u8; 4] = b"DXAB";
pub const SECTION: &str = ".deox";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Export {
    pub version: u32,
    pub namespace: String,
    pub name: String,
    pub item: Item,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Item {
    Record(Vec<(String, String)>),
    Resource,
    Enum(Vec<String>),
    Interface,
    Function(Function),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Function {
    pub owner: Option<String>,
    pub receiver: Option<Receiver>,
    pub inputs: Vec<Ty>,
    pub output: Ty,
    pub asynchronous: bool,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Receiver {
    Shared,
    Mutable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ty {
    Unit,
    Scalar(String),
    Named(String),
    Ref(String, bool),
    Slice(String, bool),
    Str,
    String,
    Vec(String),
    Arc(String),
    Dynamic(String),
    Option(Box<Ty>),
    Result(Box<Ty>, Box<Ty>),
    Callback(Vec<String>, String, bool),
    Stream(Box<Ty>),
}

pub fn scalar(s: &str) -> bool {
    matches!(
        s,
        "i8" | "u8"
            | "i16"
            | "u16"
            | "bool"
            | "u32"
            | "i32"
            | "isize"
            | "usize"
            | "u64"
            | "i64"
            | "f32"
            | "f64"
    )
}

pub fn identifier(s: &str) -> bool {
    s.as_bytes()
        .first()
        .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        && !matches!(
            s,
            "_" | "self"
                | "as"
                | "break"
                | "continue"
                | "type"
                | "fn"
                | "extern"
                | "struct"
                | "impl"
                | "import"
                | "if"
                | "else"
                | "for"
                | "while"
                | "return"
                | "let"
                | "mut"
                | "pub"
                | "match"
                | "enum"
                | "trait"
                | "async"
                | "await"
                | "try"
                | "true"
                | "false"
                | "null"
                | "comptime"
        )
}

impl Export {
    pub fn bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("ABI metadata is serializable")
    }

    // Names are signature-specific. A stale client must not silently call a
    // function with a different argument count, receiver, return type or ABI.
    pub fn symbol(&self) -> String {
        let owner = match &self.item {
            Item::Function(f) => f.owner.as_deref().unwrap_or(""),
            _ => "type",
        };
        let id = blake3::hash(&self.bytes()).to_hex();
        format!(
            "dx_v{}_{}_{}_{}_{}",
            self.version,
            self.namespace,
            owner,
            self.name,
            &id[..24]
        )
    }
}
