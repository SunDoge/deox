//! Raw addresses are non-null and copyable. A dereference first produces a
//! checked reference, so all field accesses use the normal projection rules.
use super::{Ty, Types, layout};
use crate::syntax::{Result, Span};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Pointer {
    Address,
    AsPtr(bool),
    Cast(Ty),
    Parts(bool),
    Offset,
}

impl Pointer {
    pub const NAMES: &[(&str, Self)] = &[
        ("addr", Self::Address),
        ("as_ptr", Self::AsPtr(false)),
        ("as_mut_ptr", Self::AsPtr(true)),
        ("cast", Self::Cast(Ty::Unit)),
        ("from_raw_parts", Self::Parts(false)),
        ("from_raw_parts_mut", Self::Parts(true)),
        ("offset", Self::Offset),
    ];
    pub fn named(name: &str, args: &[Ty], span: Span) -> Result<Option<Self>> {
        let Some(name) = name.strip_prefix("std$ffi$") else {
            return Ok(None);
        };
        let Some(&(_, op)) = Self::NAMES.iter().find(|(key, _)| *key == name) else {
            return Ok(None);
        };
        Ok(Some(match (op, args) {
            (Self::Cast(_), [to]) if !matches!(to, Ty::Const(_)) => Self::Cast(*to),
            (Self::Cast(_), _) => return Err(span.error("E0504 expected ffi::cast::<T>(ptr)")),
            (_, []) => op,
            _ => return Err(span.error("E0401 unexpected type arguments")),
        }))
    }

    pub fn result(self, args: &[Ty], types: &Types) -> std::result::Result<Ty, &'static str> {
        use Pointer::*;
        match (self, args) {
            (Address, [Ty::Ptr(..)]) => Ok(Ty::Usize),
            (AsPtr(m), [Ty::Ref(i, writable) | Ty::Slice(i, writable)]) if !m || *writable => {
                types.check_pointee(*i)?;
                Ok(Ty::Ptr(*i, m))
            }
            (AsPtr(false), [Ty::Ptr(i, _)]) => Ok(Ty::Ptr(*i, false)),
            (Cast(t), [Ty::Ptr(_, m)]) if t == Ty::Unit || types.free(t) || layout(types, t) => {
                Ok(Ty::Ptr(types.intern(t), *m))
            }
            (Parts(m), [Ty::Ptr(i, writable), Ty::Usize]) if !m || *writable => {
                types.check_pointee(*i)?;
                Ok(Ty::Slice(*i, m))
            }
            (Offset, [p @ Ty::Ptr(i, _), Ty::Isize]) => {
                types.check_pointee(*i)?;
                Ok(*p)
            }
            (_, [t, ..]) if types.optional_pointer(*t).is_some() => {
                Err("invalid C pointer. Unwrap the Option with match, let ... else or ? before use")
            }
            _ => Err("invalid C pointer, mutability, element type or argument count"),
        }
    }
}

impl Types {
    // Used both before specialization (ABI validation and comptime layout)
    // and after it (LLVM and binding generators). No other enum gets this ABI.
    pub fn optional_pointer(&self, t: Ty) -> Option<Ty> {
        match t {
            Ty::Struct(id) => self.nullable.get(&id).copied(),
            Ty::App(id, _) if self.records[id].name.0 == "std$core$Option" => {
                let (_, args) = self.try_parts(t, self.records[id].name.1).ok()?;
                let [p] = args.as_slice() else {
                    return None;
                };
                p.nonnull_pointer().then_some(*p)
            }
            _ => None,
        }
    }

    pub fn check_pointee(&self, i: usize) -> std::result::Result<(), &'static str> {
        let t = self.elem(i);
        if self.free(t) || layout(self, t) {
            Ok(())
        } else {
            Err("dereference requires a non-void, C-compatible element type")
        }
    }
}
