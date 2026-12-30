//! Call sites are sampled in the unspecialized caller. Never hash a file offset,
//! a definition index, an absolute path, or an instantiated symbol name.
use crate::{imports::Scope, syntax::*};

#[derive(Clone, Copy, Default)]
pub(crate) struct Identity {
    pub module: u64,
    pub function: u64,
}

fn hash(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(blake3::hash(bytes).as_bytes()[..8].try_into().unwrap())
}

impl Identity {
    pub fn definition(f: &Function, types: &Types, scopes: &[Scope]) -> Self {
        let module = |span: Span| scopes[span.file as usize].module.as_str();
        let record = |id: usize| {
            let n = &types.records[id].name;
            format!("{}::{}", module(n.1), source_name(&n.0))
        };
        let name = f.name.0.strip_prefix("resume.").unwrap_or(&f.name.0);
        let path = match name.split_once('.') {
            Some((kind @ ("method" | "static"), rest)) => {
                let (owner, method) = rest.split_once('.').unwrap();
                format!("{kind}.{}.{method}", record(owner.parse().unwrap()))
            }
            Some(("drop", owner)) => format!("drop.{}", record(owner.parse().unwrap())),
            Some(("impl", rest)) => {
                let (tr, rest) = rest.split_once('.').unwrap();
                let (_, method) = rest.split_once('.').unwrap();
                let mut ty = f.params[0].1;
                if let Ty::Ref(i, _) = ty {
                    ty = types.elem(i)
                }
                let ty = ty.head().map_or_else(|| format!("{ty:?}"), record);
                let owner = module(types.traits[tr].span);
                format!("impl.{owner}::{}.{ty}.{method}", source_name(tr))
            }
            _ => source_name(name).to_owned(),
        };
        Self {
            module: hash(module(f.name.1).as_bytes()),
            function: hash(path.as_bytes()),
        }
    }

    pub fn qualified(self) -> u64 {
        let mut bytes = [0; 16];
        bytes[..8].copy_from_slice(&self.module.to_le_bytes());
        bytes[8..].copy_from_slice(&self.function.to_le_bytes());
        hash(&bytes)
    }

    pub fn site(self, callee: u64, ordinal: u32) -> u64 {
        let mut buf = [0; 28];
        buf[..8].copy_from_slice(&self.module.to_le_bytes());
        buf[8..16].copy_from_slice(&self.function.to_le_bytes());
        buf[16..24].copy_from_slice(&callee.to_le_bytes());
        buf[24..].copy_from_slice(&ordinal.to_le_bytes());
        hash(&buf)
    }
}

fn source_name(name: &str) -> &str {
    name.rsplit('$').next().unwrap()
}

// #[component] is a scoped reborrow of the context parameter. Expand only
// the prologue. Returning, propagating an error and dropping the scope are
// ordinary language operations, and no extra callback is specialized.
pub(crate) fn expand_components(types: &Types, items: &mut [Function]) -> Result<()> {
    for f in items {
        if !f.site.as_ref().is_some_and(|a| a.component) {
            continue;
        }
        let span = f.name.1;
        // A mutable receiver is itself the context. A component value can
        // instead supply the context after self, as in show(self, ui: &mut Ui).
        let context = usize::from(
            f.name.0.starts_with("method.") && !matches!(f.params[0].1, Ty::Ref(_, true)),
        );
        if f.constant || !matches!(f.params.get(context), Some((_, Ty::Ref(_, true)))) {
            return Err(span.error("E0605 #[component] expects a runtime function with &mut T first or after self or &self, where T: std::component::ComponentScope"));
        }
        if types.deferred.contains(&span.start) {
            continue;
        }
        if !types.traits.contains_key("std$component$ComponentScope") {
            return Err(span.error(
                "E0605 import std::component and implement ComponentScope for the context",
            ));
        }
        let expr = |kind| Expr {
            kind,
            span,
            info: 1,
        };
        let read = |name: &str| expr(Kind::Read(Name(name.into(), span)));
        let call = |name: &str, args| expr(Kind::Call(Name(name.into(), span), args, vec![]));
        let target = std::mem::replace(&mut f.params[context].0, Name("$context".into(), span));
        let enter = call("std$component$enter", vec![read("$context"), read("$site")]);
        let guard = expr(Kind::Builtin(Builtin::Borrow(true), vec![read("$guard")]));
        let borrow = call("std$component$context", vec![guard]);
        f.body.stmts.splice(
            0..0,
            [
                Stmt::Let(Name("$guard".into(), span), true, enter),
                Stmt::Let(target, false, borrow),
            ],
        );
    }
    Ok(())
}
