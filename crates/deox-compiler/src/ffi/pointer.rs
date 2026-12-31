//! Raw addresses are non-null and copyable. A dereference first produces a
//! checked reference, so all field accesses use the normal projection rules.
use super::{Ty, Types, layout};
use crate::syntax::{Result, Span};

#[derive(serde::Serialize, serde::Deserialize, Debug, Copy, Clone, PartialEq, Eq)]
pub enum Pointer {
    Address,
    AsPtr(bool),
    Cast(Ty),
    Parts(bool),
    Offset,
    ContextPtr,
    ContextMut(Ty),
    IntoContext,
    TakeContext(Ty),
}

impl Pointer {
    pub const NAMES: &[(&str, Self)] = &[
        ("addr", Self::Address),
        ("into_context", Self::IntoContext),
        ("take_context", Self::TakeContext(Ty::Unit)),
        ("context_ptr", Self::ContextPtr),
        ("context_mut", Self::ContextMut(Ty::Unit)),
        ("as_ptr", Self::AsPtr(false)),
        ("as_mut_ptr", Self::AsPtr(true)),
        ("cast", Self::Cast(Ty::Unit)),
        ("from_raw_parts", Self::Parts(false)),
        ("from_raw_parts_mut", Self::Parts(true)),
        ("offset", Self::Offset),
    ];
    pub fn named(types: &Types, name: &str, args: &[Ty], span: Span) -> Result<Option<Self>> {
        let Some(name) = name.strip_prefix("std$ffi$") else {
            return Ok(None);
        };
        let Some(&(_, op)) = Self::NAMES.iter().find(|(key, _)| *key == name) else {
            return Ok(None);
        };
        Ok(Some(match (op, args) {
            (Self::TakeContext(_), [to]) if !matches!(to, Ty::Const(_)) => {
                let id = types
                    .std_record("Box")
                    .ok_or_else(|| span.error("E0504 import std::memory"))?;
                Self::TakeContext(types.app(id, vec![*to]))
            }
            (Self::TakeContext(_), _) => {
                return Err(span.error("E0504 expected ffi::take_context::<T>(ptr)"));
            }
            (Self::ContextMut(_), [to]) if !matches!(to, Ty::Const(_) | Ty::Unit) => {
                Self::ContextMut(*to)
            }
            (Self::ContextMut(_), _) => {
                return Err(span.error("E0504 expected ffi::context_mut::<T>(ptr)"));
            }
            (Self::Cast(_), [to]) if !matches!(to, Ty::Const(_)) => Self::Cast(*to),
            (Self::Cast(_), _) => return Err(span.error("E0504 expected ffi::cast::<T>(ptr)")),
            (_, []) => op,
            _ => return Err(span.error("E0401 unexpected type arguments")),
        }))
    }

    pub fn result(self, args: &[Ty], types: &Types) -> std::result::Result<Ty, &'static str> {
        use Pointer::*;
        match (self, args) {
            (IntoContext, [t]) if types.storage_of(*t) == Some(crate::syntax::Storage::Box) => {
                Ok(Ty::Ptr(types.intern(Ty::Unit), true))
            }
            (TakeContext(t), [Ty::Ptr(i, true)]) if types.elem(*i) == Ty::Unit => {
                let b = t;
                if types.storage_of(b) != Some(crate::syntax::Storage::Box) {
                    return Err("expected std::memory::Box");
                }
                Ok(b)
            }
            (ContextPtr, [Ty::Ref(_, true)]) => Ok(Ty::Ptr(types.intern(Ty::Unit), true)),
            (ContextMut(t), [Ty::Ptr(i, true)]) if types.elem(*i) == Ty::Unit => {
                Ok(Ty::Ref(types.intern(t), true))
            }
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
            _ => self.core_option_payload(t).filter(|p| p.nonnull_pointer()),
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
