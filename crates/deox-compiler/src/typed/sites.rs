//! Inject a scalar site constant after checking source arguments. A custom
//! mapper is an ordinary comptime call in the caller's evaluation context.
use super::*;
use crate::{imports::Scope, site::Identity};

#[derive(Clone, Copy)]
pub(super) struct Injection {
    callee: u64,
    mapper: Option<Def>,
}

pub(super) fn resolve(
    items: &[Function],
    types: &Types,
    scopes: &[Scope],
    defs: &mut HashMap<String, Signature>,
) -> Result<()> {
    for f in items {
        let Some(attr) = &f.site else { continue };
        let mapper = if let Some(name) = &attr.mapper {
            let error = || {
                name.1
                    .error("E0605 expected comptime fn site_mapper(u64, u64, u64, u32) -> u64")
            };
            let s = defs.get(&name.0).ok_or_else(error)?;
            crate::imports::visible(&types.visibility, s.span, name.1)?;
            let function = &items[s.id.0];
            if !function.constant
                || function.site.is_some()
                || !s.generics.is_empty()
                || s.params != [Ty::U64, Ty::U64, Ty::U64, Ty::U32]
                || s.ret != Ty::U64
            {
                return Err(error());
            }
            Some(s.id)
        } else {
            None
        };
        defs.get_mut(&f.name.0).unwrap().site = Some(Injection {
            callee: Identity::definition(f, types, scopes).qualified(),
            mapper,
        });
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct CallSites {
    pub caller: Identity,
    ordinals: HashMap<u64, u32>,
}

impl CallSites {
    pub fn argument(&mut self, injection: Injection, sites: &mut Vec<Site>, span: Span) -> ExprT {
        let Injection { callee, mapper } = injection;
        let next = self.ordinals.entry(callee).or_default();
        let ordinal = *next;
        *next += 1;
        let lit = |value: Value| Expr {
            span,
            info: value.ty(),
            kind: Kind::Lit(value),
        };
        let Some(mapper) = mapper else {
            return lit(Value::Wide(self.caller.site(callee, ordinal)));
        };
        let id = Def(sites.len());
        sites.push(Site::Direct(mapper, vec![], vec![]));
        let args = vec![
            lit(Value::Wide(self.caller.module)),
            lit(Value::Wide(self.caller.function)),
            lit(Value::Wide(callee)),
            lit(Value::U32(ordinal)),
        ];
        let call = Expr {
            span,
            info: Ty::U64,
            kind: Kind::Call(id, args, vec![]),
        };
        Expr {
            span,
            info: Ty::U64,
            kind: Kind::Builtin(Builtin::Eval, vec![call]),
        }
    }
}
