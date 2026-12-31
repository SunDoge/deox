pub use deox_lexer::{Error, Result, Span};

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Hash, Eq)]
pub enum Ty {
    I8,
    I16,
    U16,
    Isize,
    I32,
    I64,
    U32,
    F32,
    F64,
    Bool,
    Never,
    Unit,
    Param(usize),
    // Only legal in a specialization argument list, never in storage.
    Const(Value),
    App(usize, usize),
    Struct(usize),
    // Incomplete C type. Only valid as the immediate target of a pointer.
    Opaque(usize),
    U8,
    Usize,
    U64,
    // A non-null C address. Unlike a reference it never carries a loan token.
    Ptr(usize, bool),
    // A non-null, fixed-prototype C function pointer, with no environment.
    CFunction(usize),
    Ref(usize, bool),
    Slice(usize, bool),
    Array(usize, Length),
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Div,
    Rem,
    Gt,
    Ge,
    BitAnd,
    BitOr,
    Xor,
    Shl,
    Shr,
    Mul,
    Sub,
    Lt,
    Le,
    Add,
    Eq,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Hash, Eq, PartialEq)]
pub enum Value {
    Unit,
    I8(i8),
    I16(i16),
    U16(u16),
    Isize(i64),
    Int(i32),
    I64(i64),
    U32(u32),
    // Float identity in memoization and specialization keys is bitwise.
    // Language comparisons use IEEE equality, including for zeros and NaNs.
    F32(u32),
    F64(u64),
    Byte(u8),
    Wide(u64),
    Usize(u64),
    Bool(bool),
}

impl Value {
    pub fn binary(self, op: Op, rhs: Self) -> Option<Self> {
        self.binary_for(op, rhs, crate::target::HOST.layout())
    }
    // Shared by mandatory CTFE and optional MIR folding. None preserves
    // a runtime trap when the expression is not a mandatory constant.
    pub fn binary_for(
        self,
        op: Op,
        rhs: Self,
        layout: crate::target::TargetLayout,
    ) -> Option<Self> {
        if self.ty().float() {
            return self.float_binary(op, rhs);
        }
        if op == Op::Eq {
            return Some(Self::Bool(self == rhs));
        }
        macro_rules! compute {
            ($a:expr,$b:expr,$ty:ty,$kind:ident,$checked:expr) => {{
                let a = $a;
                let b = $b;
                Some(match op {
                    Op::Add => Self::$kind(
                        (if $checked {
                            a.checked_add(b)?
                        } else {
                            a.wrapping_add(b)
                        }) as _,
                    ),
                    Op::Sub => Self::$kind(
                        (if $checked {
                            a.checked_sub(b)?
                        } else {
                            a.wrapping_sub(b)
                        }) as _,
                    ),
                    Op::Mul => Self::$kind(
                        (if $checked {
                            a.checked_mul(b)?
                        } else {
                            a.wrapping_mul(b)
                        }) as _,
                    ),
                    Op::Div => Self::$kind(a.checked_div(b)? as _),
                    Op::Rem => Self::$kind(a.checked_rem(b)? as _),
                    Op::BitAnd => Self::$kind((a & b) as _),
                    Op::BitOr => Self::$kind((a | b) as _),
                    Op::Xor => Self::$kind((a ^ b) as _),
                    Op::Shl | Op::Shr => {
                        if b as u64 >= <$ty>::BITS as u64 {
                            return None;
                        }
                        Self::$kind((if op == Op::Shl { a << b } else { a >> b }) as _)
                    }
                    Op::Lt => Self::Bool(a < b),
                    Op::Le => Self::Bool(a <= b),
                    Op::Gt => Self::Bool(a > b),
                    Op::Ge => Self::Bool(a >= b),
                    Op::Eq => unreachable!(),
                })
            }};
        }
        match (self, rhs) {
            (Self::I8(a), Self::I8(b)) => compute!(a, b, i8, I8, false),
            (Self::I16(a), Self::I16(b)) => compute!(a, b, i16, I16, false),
            (Self::U16(a), Self::U16(b)) => compute!(a, b, u16, U16, false),
            (Self::Isize(a), Self::Isize(b)) if layout.pointer_bytes == 4 => {
                compute!(
                    i32::try_from(a).ok()?,
                    i32::try_from(b).ok()?,
                    i32,
                    Isize,
                    false
                )
            }
            (Self::Isize(a), Self::Isize(b)) => compute!(a, b, i64, Isize, false),
            (Self::Int(a), Self::Int(b)) => compute!(a, b, i32, Int, false),
            (Self::I64(a), Self::I64(b)) => compute!(a, b, i64, I64, false),
            (Self::U32(a), Self::U32(b)) => compute!(a, b, u32, U32, false),
            (Self::Byte(a), Self::Byte(b)) => compute!(a, b, u8, Byte, false),
            (Self::Wide(a), Self::Wide(b)) => compute!(a, b, u64, Wide, false),
            (Self::Usize(a), Self::Usize(b)) if layout.pointer_bytes == 4 => compute!(
                u32::try_from(a).ok()?,
                u32::try_from(b).ok()?,
                u32,
                Usize,
                true
            ),
            (Self::Usize(a), Self::Usize(b)) => compute!(a, b, u64, Usize, true),
            _ => None,
        }
    }
    pub fn ty(self) -> Ty {
        match self {
            Self::Unit => Ty::Unit,
            Self::I8(_) => Ty::I8,
            Self::I16(_) => Ty::I16,
            Self::U16(_) => Ty::U16,
            Self::Isize(_) => Ty::Isize,
            Self::Int(_) => Ty::I32,
            Self::I64(_) => Ty::I64,
            Self::U32(_) => Ty::U32,
            Self::F32(_) => Ty::F32,
            Self::F64(_) => Ty::F64,
            Self::Byte(_) => Ty::U8,
            Self::Wide(_) => Ty::U64,
            Self::Usize(_) => Ty::Usize,
            Self::Bool(_) => Ty::Bool,
        }
    }
}

// Parsed expressions carry a tree height. Resolution replaces it with the type.
pub type Height = usize;

pub struct Program {
    pub functions: Vec<Function>,
    pub types: Types,
}
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum Capture {
    Copy,
    Move,
    Mutable,
    Borrow(bool),
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Callable {
    pub mutable: bool,
    pub params: Vec<Ty>,
    pub ret: Ty,
}

#[derive(serde::Serialize, serde::Deserialize, Debug)]
pub struct Closure {
    pub span: Span,
    pub captures: Vec<(Name, Capture)>,
    pub params: Vec<Ty>,
    pub result: Option<Ty>,
    pub generics: usize,
    #[serde(with = "once")]
    pub target: std::cell::OnceCell<(usize, Callable)>,
}

mod once {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::cell::OnceCell;
    pub fn serialize<S: Serializer, T: Serialize>(
        v: &OnceCell<T>,
        s: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        v.get().serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        d: D,
    ) -> std::result::Result<OnceCell<T>, D::Error> {
        Ok(Option::<T>::deserialize(d)?
            .map(OnceCell::from)
            .unwrap_or_default())
    }
}

/// One specialization of a native import. Its callable parameters are
/// lowered to environment/trampoline pairs only at the C boundary.
#[derive(serde::Serialize, serde::Deserialize, Debug)]
pub struct CallbackImport {
    pub symbol: String,
    pub functions: std::collections::BTreeMap<usize, usize>,
}

// Keep IDs in discovery order. Tiny modules can use the dense array alone.
// For larger programs, bound lookup cost for both element types and lists
// of type arguments without changing IDs when the index is populated.
#[derive(serde::Serialize, serde::Deserialize, Debug)]
#[serde(bound(deserialize = "T: serde::Deserialize<'de>"))]
pub struct Interner<T> {
    values: std::cell::RefCell<Vec<T>>,
    #[serde(skip)]
    index: std::cell::RefCell<std::collections::HashMap<T, usize>>,
}

impl<T> Default for Interner<T> {
    fn default() -> Self {
        Self {
            values: Default::default(),
            index: Default::default(),
        }
    }
}

impl<T: Clone + Eq + std::hash::Hash> Interner<T> {
    pub fn intern(&self, value: T) -> usize {
        let mut values = self.values.borrow_mut();
        if values.len() < 24 {
            return values.iter().position(|v| *v == value).unwrap_or_else(|| {
                values.push(value);
                values.len() - 1
            });
        }
        let mut index = self.index.borrow_mut();
        if index.is_empty() {
            index.extend(values.iter().cloned().enumerate().map(|(id, v)| (v, id)));
        }
        *index.entry(value).or_insert_with_key(|key| {
            values.push(key.clone());
            values.len() - 1
        })
    }
    pub(crate) fn prefix_of(&self, other: &Self) -> bool {
        other.values.borrow().starts_with(&self.values.borrow())
    }
    pub fn get(&self, id: usize) -> T {
        self.values.borrow()[id].clone()
    }
    pub(crate) fn len(&self) -> usize {
        self.values.borrow().len()
    }
}

#[derive(Debug)]
pub(crate) struct FieldAttribute {
    pub namespace: String,
    pub key: Option<String>,
    pub value: Option<Vec<u8>>,
    pub span: Span,
}

#[derive(serde::Serialize, serde::Deserialize, Default, Debug)]
pub struct Types {
    #[serde(skip)]
    pub(crate) facts: Option<Box<std::cell::RefCell<crate::inspect::Facts>>>,
    // State needed to parse an edited function independently of its siblings.
    pub(crate) specialized: std::collections::HashSet<usize>,
    // Compile-time only. Materialize queried strings during monomorphization.
    #[serde(skip)]
    pub(crate) field_attrs: std::collections::HashMap<usize, Vec<FieldAttribute>>,
    pub(crate) parser_extensions: bool,
    pub(crate) formats: crate::format::Forwards,
    pub(crate) body_literals: std::collections::HashMap<usize, std::ops::Range<usize>>,
    pub visibility: crate::imports::Visibility,
    pub deferred: std::collections::HashSet<usize>,
    #[serde(skip)]
    pub target: Option<crate::target::Target>,
    pub closures: Vec<Closure>,
    pub closure_base: usize,
    pub callable_params: std::collections::HashMap<usize, Callable>,
    pub factory_calls: std::collections::HashMap<usize, Vec<String>>,
    pub equalities: std::collections::HashMap<usize, std::collections::BTreeMap<String, Ty>>,
    pub trait_returns: std::collections::HashMap<usize, Vec<Name>>,
    pub callable_returns: std::collections::HashMap<usize, Callable>,
    pub record_params: Vec<Vec<Option<Ty>>>,
    pub literals: Vec<Vec<u8>>,
    pub storage: std::collections::HashMap<usize, Storage>,
    pub fixed: std::collections::HashSet<usize>,
    pub move_bounds: std::collections::HashMap<usize, Vec<usize>>,
    pub coroutines: std::collections::BTreeMap<String, usize>,
    pub imports: std::collections::HashSet<String>,
    pub link_names: std::collections::HashMap<String, String>,
    pub numeric_aliases: std::collections::HashMap<String, Ty>,
    pub opaque: Vec<Name>,
    pub c_functions: std::cell::RefCell<Vec<(Callable, Span)>>,
    pub c_trampolines: std::collections::BTreeSet<usize>,
    pub callback_imports: std::collections::HashMap<String, CallbackImport>,
    pub system_imports: std::collections::HashSet<String>,
    pub exports: std::collections::HashSet<String>,
    pub tests: std::collections::HashSet<String>,
    pub c_records: std::collections::BTreeSet<usize>,
    // Specializations of std::core::Option<*const/mut T> use the null niche.
    pub nullable: std::collections::HashMap<usize, Ty>,
    pub externals: std::collections::HashSet<String>,
    pub apps: Interner<Vec<Ty>>,
    pub traits: std::collections::BTreeMap<String, Trait>,
    pub implementations: std::collections::HashMap<(String, Ty), Implementation>,
    pub env: std::cell::RefCell<Generics>,
    pub elements: Interner<Ty>,
    // Names declared in source. Later synthetic layouts and closure frames
    // have IDs but cannot be resolved by spelling a name in a program.
    pub record_names: std::collections::HashMap<String, usize>,
    pub records: Vec<Record>,
    pub trace: bool,
    pub lifetime: bool,
}
#[derive(serde::Serialize, serde::Deserialize, Debug)]
pub struct Record {
    pub enumeration: bool,
    pub arity: usize,
    pub name: Name,
    pub fields: Vec<(Name, Ty)>,
    pub copy: bool,
    pub hook: Option<usize>,
}
impl Types {
    pub fn symbol<'a>(&'a self, name: &'a str) -> &'a str {
        self.link_names.get(name).map_or(name, String::as_str)
    }
    pub fn closure(&self, id: usize) -> Option<&Closure> {
        self.closures.get(id.checked_sub(self.closure_base)?)
    }
    pub fn intern(&self, t: Ty) -> usize {
        self.elements.intern(t)
    }
    pub fn elem(&self, id: usize) -> Ty {
        self.elements.get(id)
    }
    pub(crate) fn field_bytes(&self, t: Ty, index: FieldIndex, span: Span) -> Result<&[u8]> {
        let fields = self.reflected_fields(t, span)?;
        match index {
            FieldIndex::Known(i) => Ok(fields[i].0.0.as_bytes()),
            FieldIndex::Attribute(i, k) => self.field_attrs[&fields[i].0.1.start][k]
                .value
                .as_deref()
                .ok_or_else(|| span.error("E0606 expected string attribute")),
            FieldIndex::Slot(_) => Err(span.error("E0606 expected concrete field")),
        }
    }

    pub fn reflected_fields(&self, t: Ty, s: Span) -> Result<&[(Name, Ty)]> {
        if let Some(i) = t.head()
            && !self.records[i].enumeration
            && !self.storage.contains_key(&i)
        {
            return Ok(&self.records[i].fields);
        }
        Err(s.error("E0604 fields requires a non-opaque struct"))
    }

    // Storage owns its data pointer. Only its elements can carry external
    // borrows. In particular a String copied from a view never borrows it.
    pub fn factory(&self, id: usize) -> bool {
        self.callable_returns.contains_key(&id) || self.trait_returns.contains_key(&id)
    }
    pub fn references(&self, t: Ty) -> bool {
        fn borrowed(
            types: &Types,
            t: Ty,
            depth: usize,
            seen: &mut std::collections::HashSet<Ty>,
        ) -> bool {
            if depth > 64 {
                return true;
            }
            match t {
                Ty::Ref(..) | Ty::Slice(..) => true,
                Ty::Array(i, _) => borrowed(types, types.elem(i), depth + 1, seen),
                Ty::Struct(i) | Ty::App(i, _) => {
                    if !seen.insert(t) {
                        return false;
                    }
                    let args = types.args(t);
                    if types.storage.contains_key(&i) {
                        return borrowed(types, types.stored(t), depth + 1, seen);
                    }
                    types.records[i]
                        .fields
                        .iter()
                        .any(|(_, ty)| borrowed(types, types.subst(*ty, &args), depth + 1, seen))
                }
                _ => false,
            }
        }
        borrowed(self, t, 0, &mut Default::default())
    }
    pub fn frame(&self, t: Ty) -> bool {
        matches!(t,Ty::Struct(i) if self.coroutines.values().any(|&id|id==i))
    }
    pub fn copy(&self, t: Ty) -> bool {
        match t {
            Ty::Param(i) => self.env.borrow().get(i).is_some_and(|g| g.implies("Copy")),
            Ty::App(..) => crate::traits::Solver::default()
                .prove(self, &self.env.borrow(), "Copy", t)
                .is_ok(),
            Ty::Struct(i) => self.records[i].copy,
            Ty::Ref(_, true) | Ty::Slice(_, true) => false,
            Ty::Array(i, _) => self.copy(self.elem(i)),
            _ => true,
        }
    }
    pub fn record(&self, name: &str) -> Option<usize> {
        self.record_names.get(name).copied()
    }
}
pub struct Function {
    pub trailing: bool,
    pub site: Option<SiteAttr>,
    pub attrs: Vec<Expr<Name, Name, Height>>,
    pub constant: bool,
    pub generics: Generics,
    pub name: Name,
    pub params: Vec<(Name, Ty)>,
    pub ret: Ty,
    pub body: Block<Name, Name, Height>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct SiteAttr {
    pub component: bool,
    pub mapper: Option<Name>,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct Name(pub String, pub Span);

#[derive(Clone)]
pub struct Block<L, D, T> {
    pub stmts: Vec<Stmt<L, D, T>>,
    pub tail: Option<Box<Expr<L, D, T>>>,
    pub end: Span,
}

#[derive(Clone)]
pub enum Stmt<L, D, T> {
    While(Expr<L, D, T>, Block<L, D, T>),
    Jump(bool, Span),
    Let(L, bool, Expr<L, D, T>),
    Set(L, Expr<L, D, T>),
    Return(Expr<L, D, T>),
    // An implicit statement boundary after a control-flow block. Check
    // that it produces no value before lowering it as a discard.
    BlockExpr(Expr<L, D, T>),
    Discard(Expr<L, D, T>),
}

#[derive(Clone)]
pub struct Expr<L, D, T> {
    pub kind: Kind<L, D, T>,
    pub span: Span,
    pub info: T,
}

#[derive(Clone)]
pub enum GenericArg {
    FieldType(Name),
    Element(Ty),
    Known(Ty),
    // Preserve the magnitude (including signed MIN) and both decimal
    // precisions until the corresponding parameter type is known.
    Integer(u64, bool, Option<Ty>),
    Decimal(u64, u32),
    // This stays in the caller's scope until the relevant instance is selected.
    Computed(Box<Expr<Name, Name, Height>>),
}

#[derive(Clone)]
pub enum Kind<L, D, T> {
    Try(Block<L, D, T>, Option<Ty>),
    // Whether the propagation target is the function instead of a local try.
    Question(Box<Expr<L, D, T>>, bool),
    Lambda(Vec<L>, Block<L, D, T>),
    Inline(Block<L, D, T>),
    Match(Box<Expr<L, D, T>>, Vec<Arm<L, D, T>>),
    Is(Box<Expr<L, D, T>>, Vec<VariantTest>),
    Builtin(Builtin, Vec<Expr<L, D, T>>),
    Field(Box<Expr<L, D, T>>, String, usize),
    Construct(usize, Vec<(usize, Expr<L, D, T>)>),
    Trace(Box<Expr<L, D, T>>),
    Lit(Value),
    Read(L),
    Call(D, Vec<Expr<L, D, T>>, Vec<GenericArg>),
    Binary(Op, Box<Expr<L, D, T>>, Box<Expr<L, D, T>>),
    If(Box<Expr<L, D, T>>, Block<L, D, T>, Block<L, D, T>),
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldIndex {
    Attribute(usize, usize),
    Slot(usize),
    Known(usize),
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    // Context-sensitive syntax eliminated during type checking.
    Closure(usize),
    Number(u64, Option<Ty>),
    Decimal(u64, u32),
    Negate,
    Math(crate::math::Math),
    For(bool),
    Update(Op),
    Hint(Ty),
    Complement,
    Text(usize),
    CText(usize),
    // Index into the C signature table and the referenced function.
    CAddress(usize, usize),
    CInvoke,
    Pointer(crate::ffi::Pointer),
    Format(crate::format::Sink),
    Show(crate::format::Style),
    Heap(Heap, Ty),
    Eval,
    Param(usize),
    Property(Property, Ty),
    Fields { owner: Ty, init: bool },
    FieldName(Ty, FieldIndex),
    FieldSize(Ty, usize),
    Size(Ty),
    Same(Ty, Ty),
    Chosen(bool),
    Array,
    Repeat(u32),
    Borrow(bool),
    Reborrow(bool),
    Load,
    Store,
    Slice(bool),
    IndexRef(bool),
    IndexPlace,
    SliceBorrow,
    Index,
    SetIndex,
    Len,
    Cast(Ty),
    Assert,
    Arithmetic(Op),
    // Internal to parsing/type checking and MIR construction respectively.
    Select,
    SelectDrop,
}
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Storage {
    Allocation,
    Box,
    Vec,
    String,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heap {
    Alloc,
    AllocBox,
    Valid,
    NewVec,
    NewString,
    View(bool),
    Ref(bool),
    Capacity,
    Limit,
    Reserve,
    Push,
    Pop,
    Reverse,
    Replace,
    Append,
    Clear,
    BoxInit(bool),
    Commit,
}

impl Ty {
    pub fn nonnull_pointer(self) -> bool {
        matches!(self, Ty::Ptr(..) | Ty::CFunction(_))
    }

    pub fn check_kind(self, expected: Option<Ty>, env: &Generics, span: Span) -> Result<()> {
        let actual = match self {
            Ty::Const(v) => Some(v.ty()),
            Ty::Param(i) => env.get(i).and_then(|g| g.value),
            _ => None,
        };
        if actual != expected {
            return Err(span.error("E0604 type/comptime argument mismatch"));
        }
        Ok(())
    }
    pub fn numeric(self) -> bool {
        self.integer() || self.float()
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Property {
    Copy,
    Move,
    Align,
    Fields,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Length {
    Fixed(u64),
    Param(usize),
}
impl Length {
    pub fn arg(self) -> Ty {
        match self {
            Self::Fixed(n) => Ty::Const(Value::Usize(n)),
            Self::Param(i) => Ty::Param(i),
        }
    }
    pub fn get(self) -> u64 {
        let Self::Fixed(n) = self else {
            unreachable!("unspecialized length")
        };
        n
    }
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct Generic {
    pub name: Name,
    pub bounds: Vec<Name>,
    pub value: Option<Ty>,
}
pub type Generics = Vec<Generic>;
impl Generic {
    pub fn inferred(&self) -> bool {
        self.name.0.starts_with("$impl")
    }
}
#[derive(serde::Serialize, serde::Deserialize, Debug)]
pub struct Trait {
    pub associated: Vec<String>,
    pub span: Span,
    pub methods: std::collections::BTreeMap<String, Prototype>,
}
#[derive(serde::Serialize, serde::Deserialize, Debug)]
pub struct Prototype {
    pub default: Option<usize>,
    pub params: Vec<Ty>,
    pub ret: Ty,
}
#[derive(serde::Serialize, serde::Deserialize, Debug)]
pub struct Implementation {
    pub associated: std::collections::BTreeMap<String, Ty>,
    pub span: Span,
    pub generics: Generics,
    pub permutation: Vec<usize>,
    pub methods: std::collections::BTreeMap<String, usize>,
}

#[derive(Clone)]
pub struct VariantTest {
    pub name: Name,
    pub payload: bool,
    pub index: usize,
}

#[derive(Clone)]
pub struct Arm<L, D, T> {
    pub name: Name,
    pub index: usize,
    pub binding: Option<L>,
    pub borrow: bool,
    pub body: Block<L, D, T>,
}
