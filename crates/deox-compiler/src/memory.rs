//! Opaque storage layouts and the type rules shared by checking and MIR verification.
use crate::{syntax::*, typed::ExprT};

impl Heap {
    pub fn named(name: &str) -> Option<Self> {
        use Heap::*;
        Some(match name {
            "mem_alloc" => Alloc,
            "mem_valid" => Valid,
            "mem_vec" => NewVec,
            "mem_string" => NewString,
            "mem_view" => View(false),
            "mem_view_mut" => View(true),
            "mem_ref" => Ref(false),
            "mem_ref_mut" => Ref(true),
            "mem_capacity" => Capacity,
            "mem_limit" => Limit,
            "mem_reserve" => Reserve,
            "mem_push" => Push,
            "mem_pop" => Pop,
            "mem_replace" => Replace,
            "mem_reverse" => Reverse,
            "mem_append" => Append,
            "mem_clear" => Clear,
            "std$memory$boxed" | "std$memory$box_in" => BoxInit(false),
            "std$memory$try_box_in" => BoxInit(true),
            _ => return None,
        })
    }
}
impl Types {
    pub fn std_record(&self, name: &str) -> Option<usize> {
        let module = if name == "Option" { "core" } else { "memory" };
        self.record(&format!("std${module}${name}"))
            .or_else(|| self.record(name))
    }
    pub fn storage_fields(&mut self, name: &Name, arity: usize) -> Result<Vec<(Name, Ty)>> {
        let id = self.records.len();
        let kind = match (name.0.strip_prefix("std$memory$").unwrap_or(&name.0), arity) {
            ("Allocation", 0) => Storage::Allocation,
            ("Box", 1) => Storage::Box,
            ("Vec", 1) => {
                self.move_bounds.insert(id, vec![0]);
                Storage::Vec
            }
            ("String", 0) => Storage::String,
            _ => return Err(name.1.error("E1001 unknown storage layout")),
        };
        self.storage.insert(id, kind);
        let elem = if arity == 1 { Ty::Param(0) } else { Ty::U8 };
        let count = match kind {
            Storage::Box => 1,
            Storage::Allocation => 2,
            _ => 4,
        };
        let mut fields = vec![(
            Name("$data".into(), name.1),
            Ty::Ref(self.intern(elem), true),
        )];
        for i in 1..count {
            fields.push((Name(format!("${i}"), name.1), Ty::Usize));
        }
        Ok(fields)
    }
    pub fn storage_of(&self, t: Ty) -> Option<Storage> {
        self.storage.get(&t.head()?).copied()
    }
    pub fn stored(&self, t: Ty) -> Ty {
        if let Ty::App(..) = t {
            return self.args(t)[0];
        }
        let Ty::Ref(i, _) = self.records[t.head().unwrap()].fields[0].1 else {
            unreachable!()
        };
        self.elem(i)
    }
    pub fn heap_expr(
        &self,
        op: Heap,
        explicit: Vec<Ty>,
        mut args: Vec<ExprT>,
        s: Span,
    ) -> Result<ExprT> {
        let err = || s.error("E1001 invalid memory arguments or missing import std::memory");
        let named = |name: &str| self.std_record(name).ok_or_else(err);
        let mut ty = Ty::Unit;
        if op == Heap::NewVec {
            if explicit.len() != 1 {
                return Err(err());
            }
            ty = self.app(named("Vec")?, explicit);
        } else if !explicit.is_empty() {
            return Err(err());
        }
        match op {
            Heap::Alloc => ty = Ty::Struct(named("Allocation")?),
            Heap::NewString => ty = Ty::Struct(named("String")?),
            Heap::BoxInit(fallible) => {
                let value = args.last().ok_or_else(err)?.info;
                if value == Ty::Never {
                    return Err(err());
                }
                ty = self.app(named("Box")?, vec![value]);
                if self.storage_of(ty) != Some(Storage::Box)
                    || self.storage_of(Ty::Struct(named("Allocation")?))
                        != Some(Storage::Allocation)
                {
                    return Err(err());
                }
                let limit = if args.len() == 1 && !fallible {
                    let zero = Expr {
                        span: s,
                        kind: Kind::Lit(Value::Int(0)),
                        info: Ty::I32,
                    };
                    Expr {
                        span: s,
                        kind: Kind::Builtin(Builtin::Cast(Ty::Usize), vec![zero]),
                        info: Ty::Usize,
                    }
                } else if args.len() == 2 {
                    let a = args.remove(0);
                    let id = named("Allocator")?;
                    if a.info != Ty::Struct(id)
                        || self.records[id].fields.first().map(|f| f.1) != Some(Ty::Usize)
                    {
                        return Err(err());
                    }
                    Expr {
                        span: s,
                        info: Ty::Usize,
                        kind: Kind::Field(Box::new(a), "limit".into(), 0),
                    }
                } else {
                    return Err(err());
                };
                args.insert(0, limit);
                let info = if fallible {
                    let option = self.app(named("Option")?, vec![ty]);
                    self.try_parts(option, s)?;
                    option
                } else {
                    ty
                };
                return Ok(Expr {
                    span: s,
                    info,
                    kind: Kind::Builtin(Builtin::Heap(op, ty), args),
                });
            }
            _ => (),
        }
        let ts = args.iter().map(|a| a.info).collect::<Vec<_>>();
        let info = self
            .heap_result(op, ty, &ts)
            .map_err(|msg| s.error(format!("E1001 {op:?}: {msg}")))?;
        Ok(Expr {
            info,
            span: s,
            kind: Kind::Builtin(Builtin::Heap(op, ty), args),
        })
    }

    pub fn heap_result(
        &self,
        op: Heap,
        t: Ty,
        args: &[Ty],
    ) -> std::result::Result<Ty, &'static str> {
        use Heap::*;
        match (op, args) {
            (Alloc, [Ty::Usize, Ty::Usize]) if self.storage_of(t) == Some(Storage::Allocation) => {
                return Ok(t);
            }
            (AllocBox, [Ty::Usize]) if self.storage_of(t) == Some(Storage::Box) => {
                return self
                    .std_record("Allocation")
                    .map(Ty::Struct)
                    .ok_or("missing allocation");
            }
            (NewString, [Ty::Usize]) if self.storage_of(t) == Some(Storage::String) => {
                return Ok(t);
            }
            (NewVec, [Ty::Usize]) if self.storage_of(t) == Some(Storage::Vec) => return Ok(t),
            (Commit, [raw, value])
                if self.storage_of(*raw) == Some(Storage::Allocation)
                    && self.storage_of(t) == Some(Storage::Box)
                    && self.stored(t) == *value =>
            {
                return Ok(t);
            }
            _ => (),
        }
        let [Ty::Ref(i, mutable), rest @ ..] = args else {
            return Err("expected storage reference");
        };
        let target = self.elem(*i);
        let kind = self.storage_of(target).ok_or("unknown storage")?;
        let elem = self.stored(target);
        let vector = kind == Storage::Vec;
        let buffer = vector || kind == Storage::String;
        match (op, rest) {
            (Valid, []) if kind == Storage::Allocation => Ok(Ty::Bool),
            (View(m), [])
                if kind != Storage::Box && (!m || *mutable && kind != Storage::String) =>
            {
                Ok(Ty::Slice(self.intern(elem), m))
            }
            (Ref(m), []) if kind == Storage::Box && (!m || *mutable) => {
                Ok(Ty::Ref(self.intern(elem), m))
            }
            (Capacity | Limit, []) if buffer => Ok(Ty::Usize),
            (Reserve, [Ty::Usize]) if *mutable && buffer => Ok(Ty::Bool),
            (Push, [x]) if *mutable && vector && *x == elem => Ok(Ty::Unit),
            (Replace, [Ty::Usize, x]) if *mutable && vector && *x == elem => Ok(elem),
            (Reverse, []) if *mutable && vector => Ok(Ty::Unit),
            (Pop, []) if *mutable && vector => Ok(elem),
            (Append, [Ty::Slice(j, false)])
                if *mutable && buffer && self.elem(*j) == elem && self.copy(elem) =>
            {
                Ok(Ty::Bool)
            }
            (Clear, []) if *mutable && kind == Storage::String => Ok(Ty::Unit),
            _ => Err("invalid element type, arity or mutability"),
        }
    }
}
