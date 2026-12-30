use crate::syntax::*;
impl Builtin {
    pub fn named(name: &str, types: &Types) -> Option<Self> {
        Some(match name {
            ".len" | "len" => Self::Len,
            "assert" => Self::Assert,
            _ => Self::Cast(
                Ty::number_type(name).or_else(|| types.numeric_aliases.get(name).copied())?,
            ),
        })
    }
    pub fn views_first(self) -> bool {
        matches!(
            self,
            Self::Heap(
                Heap::Ref(_)
                    | Heap::View(_)
                    | Heap::Capacity
                    | Heap::Limit
                    | Heap::Reserve
                    | Heap::Push
                    | Heap::Reverse
                    | Heap::Replace
                    | Heap::Pop
                    | Heap::Append
                    | Heap::Clear
                    | Heap::Valid,
                _
            ) | Self::Reborrow(_)
                | Self::Pointer(crate::ffi::Pointer::AsPtr(_))
                | Self::Borrow(_)
                | Self::IndexRef(_)
                | Self::Index
                | Self::SetIndex
                | Self::Load
                | Self::Store
                | Self::Update(_)
                | Self::Len
                | Self::Slice(_)
        )
    }
    pub fn result(self, args: &[Ty], types: &Types) -> std::result::Result<Ty, &'static str> {
        use Builtin::*;
        if args.contains(&Ty::Never) {
            return Ok(Ty::Never);
        }
        match (self, args) {
            (Text(i), []) if i < types.literals.len() => Ok(Ty::Slice(types.intern(Ty::U8), false)),
            (CText(i), []) if i < types.literals.len() => Ok(Ty::Ptr(types.intern(Ty::U8), false)),
            (CAddress(index, _), []) if index < types.c_functions.borrow().len() => {
                Ok(Ty::CFunction(index))
            }
            (CInvoke, [Ty::CFunction(index), rest @ ..]) => {
                let sig = types.c_signature(*index);
                if sig.params != rest {
                    return Err("invalid C function pointer arguments");
                }
                Ok(sig.ret)
            }
            (Pointer(op), args) => op.result(args, types),
            (Heap(op, t), args) => types.heap_result(op, t, args),
            (Len, [ty])
                if matches!(
                    types.storage_of(*ty),
                    Some(Storage::Vec | Storage::String | Storage::Allocation)
                ) =>
            {
                Ok(Ty::Usize)
            }
            (Len, [Ty::Ref(i, _)])
                if matches!(
                    types.storage_of(types.elem(*i)),
                    Some(Storage::Vec | Storage::String | Storage::Allocation)
                ) =>
            {
                Ok(Ty::Usize)
            }
            (Eval, [t]) if types.number(*t) || matches!(t, Ty::Bool | Ty::Unit) => Ok(*t),
            (Math(op), args) => op.result(args, types),
            (Negate, [t]) if t.float() => Ok(*t),
            (Reborrow(m), [Ty::Ref(i, writable)]) if !m || *writable => Ok(Ty::Ref(*i, m)),
            (Reborrow(m), [Ty::Ptr(i, writable)]) if !m || *writable => {
                types.check_pointee(*i)?;
                Ok(Ty::Ref(*i, m))
            }
            (Reborrow(true), [Ty::Ptr(_, false)]) => Err("cannot write through a *const pointer"),
            (Reborrow(_), [t]) if types.core_option_payload(*t).is_some() => {
                Err("unwrap the Option before borrowing the pointee")
            }
            (Borrow(m), [t]) => Ok(Ty::Ref(types.intern(*t), m)),
            (SliceBorrow, [Ty::Ref(i, m)]) => match types.elem(*i) {
                Ty::Slice(element, write) if !m || write => Ok(Ty::Slice(element, *m)),
                _ => Err("expected compatible slice reference"),
            },
            (Load, [Ty::Ref(i, _)]) if types.copy(types.elem(*i)) => Ok(types.elem(*i)),
            (Store, [Ty::Ref(i, true), v]) if types.elem(*i) == *v && types.movable(*v) => {
                Ok(Ty::Unit)
            }
            (Repeat(n), [t]) if types.copy(*t) => {
                Ok(Ty::Array(types.intern(*t), Length::Fixed(n.into())))
            }
            (Array, [first, ..]) if types.copy(*first) && args.iter().all(|a| a == first) => Ok(
                Ty::Array(types.intern(*first), Length::Fixed(args.len() as u64)),
            ),
            (Cast(t), [from]) if types.number(*from) && types.number(t) => Ok(t),
            (Assert, [Ty::Bool]) => Ok(Ty::Unit),
            (Arithmetic(op), [a, b]) if a == b && types.supports(*a, op) => Ok(
                if matches!(op, Op::Lt | Op::Le | Op::Gt | Op::Ge | Op::Eq) {
                    Ty::Bool
                } else {
                    *a
                },
            ),
            (Len, [Ty::Ref(i, _)]) if matches!(types.elem(*i), Ty::Array(..)) => Ok(Ty::Usize),
            (Len, [Ty::Array(..) | Ty::Slice(..)]) => Ok(Ty::Usize),
            (IndexRef(_) | Index | Slice(_) | SetIndex, [base, Ty::Usize, rest @ ..]) => {
                let (i, writable) = match base {
                    Ty::Array(i, _) => (*i, true),
                    Ty::Ref(id, m) => match types.elem(*id) {
                        Ty::Array(i, _) => (i, *m),
                        _ => return Err("not an array reference"),
                    },
                    Ty::Slice(i, m) => (*i, *m),
                    _ if types.core_option_payload(*base).is_some() => {
                        return Err(
                            "unwrap the Option with match, let ... else or ? before indexing",
                        );
                    }
                    _ => return Err("expected array or slice"),
                };
                let t = types.elem(i);
                match (self, rest) {
                    (IndexRef(m), []) if !m || writable => Ok(Ty::Ref(i, m)),
                    (Index, []) if types.copy(t) => Ok(t),
                    (SetIndex, [v]) if writable && *v == t && types.copy(t) => Ok(Ty::Unit),
                    (Slice(m), [Ty::Usize]) if !m || writable => Ok(Ty::Slice(i, m)),
                    _ => Err("invalid slice range, element or mutability"),
                }
            }
            _ => Err("invalid operand types or argument count"),
        }
    }
}
