use crate::syntax::*;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
};

impl Types {
    pub fn bounded(&self, t: Ty, budget: &mut usize, depth: usize) -> bool {
        if *budget == 0 || depth >= 96 {
            return false;
        }
        *budget -= 1;
        match t {
            Ty::App(..) => self
                .args(t)
                .into_iter()
                .all(|a| self.bounded(a, budget, depth + 1)),
            Ty::Ptr(i, _) | Ty::Ref(i, _) | Ty::Array(i, _) | Ty::Slice(i, _) => {
                self.bounded(self.elem(i), budget, depth + 1)
            }
            _ => true,
        }
    }

    pub fn app(&self, i: usize, args: Vec<Ty>) -> Ty {
        if args.is_empty() {
            return Ty::Struct(i);
        }
        Ty::App(i, self.apps.intern(args))
    }
    pub fn args(&self, t: Ty) -> Vec<Ty> {
        if let Ty::App(_, j) = t {
            self.apps.get(j)
        } else {
            vec![]
        }
    }
    pub fn subst(&self, t: Ty, params: &[Ty]) -> Ty {
        match t {
            Ty::Param(i) => params[i],
            Ty::App(i, _) => self.app(
                i,
                self.args(t)
                    .into_iter()
                    .map(|a| self.subst(a, params))
                    .collect(),
            ),
            Ty::Ref(i, m) => Ty::Ref(self.intern(self.subst(self.elem(i), params)), m),
            Ty::Ptr(i, m) => Ty::Ptr(self.intern(self.subst(self.elem(i), params)), m),
            Ty::Slice(i, m) => Ty::Slice(self.intern(self.subst(self.elem(i), params)), m),
            Ty::Array(i, n) => {
                let length = match self.subst(n.arg(), params) {
                    Ty::Param(j) => Length::Param(j),
                    Ty::Const(Value::Usize(v)) => Length::Fixed(v),
                    _ => return Ty::Never,
                };
                Ty::Array(self.intern(self.subst(self.elem(i), params)), length)
            }
            _ => t,
        }
    }
    pub fn free(&self, t: Ty) -> bool {
        match t {
            Ty::Param(_) | Ty::Array(_, Length::Param(_)) => true,
            Ty::Array(i, _) | Ty::Slice(i, _) | Ty::Ref(i, _) | Ty::Ptr(i, _) => {
                self.free(self.elem(i))
            }
            Ty::App(..) => self.args(t).into_iter().any(|arg| self.free(arg)),
            _ => false,
        }
    }
    pub fn show(&self, t: Ty) -> String {
        match t {
            Ty::Struct(i) => self.records[i].name.0.clone(),
            Ty::Opaque(i) => self.opaque[i].0.clone(),
            Ty::App(i, _) => format!(
                "{}<{}>",
                self.records[i].name.0,
                self.args(t)
                    .into_iter()
                    .map(|a| self.show(a))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Ty::Param(i) => format!("T{i}"),
            Ty::Ptr(i, m) => format!(
                "*{} {}",
                if m { "mut" } else { "const" },
                self.show(self.elem(i))
            ),
            Ty::Ref(i, m) => format!(
                "&{}{}",
                if m { "mut " } else { "" },
                self.show(self.elem(i))
            ),
            _ => format!("{t:?}"),
        }
    }
    pub fn infer(&self, pattern: Ty, actual: Ty, bindings: &mut [Option<Ty>]) -> bool {
        if actual == Ty::Never {
            return true;
        }
        match (pattern, actual) {
            (Ty::Param(_), Ty::Opaque(_)) => false,
            (Ty::Param(i), t) => *bindings[i].get_or_insert(t) == t,
            (Ty::Ptr(i, a), Ty::Ptr(j, b))
            | (Ty::Ref(i, a), Ty::Ref(j, b))
            | (Ty::Slice(i, a), Ty::Slice(j, b))
                if a == b =>
            {
                self.infer(self.elem(i), self.elem(j), bindings)
            }
            (Ty::Array(i, n), Ty::Array(j, m)) => {
                self.infer(n.arg(), m.arg(), bindings)
                    && self.infer(self.elem(i), self.elem(j), bindings)
            }
            (Ty::App(i, _), Ty::App(j, _)) if i == j => self
                .args(pattern)
                .into_iter()
                .zip(self.args(actual))
                .all(|(p, a)| self.infer(p, a, bindings)),
            _ => pattern == actual,
        }
    }
    pub fn implementation(&self, name: &str, receiver: Ty) -> Option<(&Implementation, Vec<Ty>)> {
        let id = receiver.constructor();
        let entry = self.implementations.get(&(name.to_string(), id))?;
        let mut bindings = vec![Ty::Never; entry.generics.len()];
        for (param, arg) in entry.permutation.iter().zip(self.args(receiver)) {
            bindings[*param] = arg
        }
        Some((entry, bindings))
    }
    pub fn projection(
        &self,
        env: &Generics,
        name: &str,
        receiver: Ty,
        item: &str,
    ) -> std::result::Result<Ty, String> {
        let missing = || format!("missing {name}::{item}");
        if let Ty::Param(i) = receiver {
            let bound = env[i]
                .bounds
                .iter()
                .find(|b| b.0 == name)
                .ok_or_else(missing)?;
            return self
                .equalities
                .get(&bound.1.start)
                .and_then(|items| items.get(item))
                .copied()
                .ok_or_else(|| format!("specify {name}<{item} = T>"));
        }
        let (imp, args) = self.implementation(name, receiver).ok_or_else(missing)?;
        Ok(self.subst(*imp.associated.get(item).ok_or_else(missing)?, &args))
    }

    pub fn validate_impls(&self, items: &[Function]) -> Result<()> {
        for ((name, id), imp) in &self.implementations {
            if name == "Drop" || name == "Copy" {
                continue;
            }
            let tr = self
                .traits
                .get(name)
                .ok_or_else(|| imp.span.error(format!("E0401 unknown trait {name}")))?;
            let receiver = match *id {
                Ty::Struct(n) => {
                    self.app(n, imp.permutation.iter().map(|i| Ty::Param(*i)).collect())
                }
                ty => ty,
            };
            if imp.associated.len() != tr.associated.len()
                || tr
                    .associated
                    .iter()
                    .any(|n| !imp.associated.contains_key(n))
            {
                return Err(imp.span.error("E0401 missing or extra associated type"));
            }
            let mut substitutions = vec![receiver];
            substitutions.extend(tr.associated.iter().map(|name| imp.associated[name]));
            if imp.methods.keys().any(|m| !tr.methods.contains_key(m)) {
                return Err(imp.span.error("E0401 missing or extra method"));
            }
            for (method, proto) in &tr.methods {
                let Some(index) = imp.methods.get(method) else {
                    if proto.default.is_some() {
                        continue;
                    }
                    return Err(imp.span.error(format!("E0401 missing method {method}")));
                };
                let f = &items[*index];
                if !proto
                    .params
                    .iter()
                    .map(|t| self.subst(*t, &substitutions))
                    .eq(f.params.iter().map(|a| a.1))
                    || self.subst(proto.ret, &substitutions) != f.ret
                {
                    return Err(f.name.1.error("E0401 method signature mismatch"));
                }
            }
        }
        for g in items
            .iter()
            .map(|f| &f.generics)
            .chain(self.implementations.values().map(|i| &i.generics))
        {
            for param in g {
                for b in &param.bounds {
                    if let Some(items) = self.equalities.get(&b.1.start)
                        && items.keys().any(|n| {
                            self.traits
                                .get(&b.0)
                                .is_none_or(|tr| !tr.associated.contains(n))
                        })
                    {
                        return Err(b.1.error("E0401 unknown associated type constraint"));
                    }
                    if !matches!(
                        b.0.as_str(),
                        "Drop" | "Copy" | "Move" | "Owned" | "Number" | "Float"
                    ) && !self.traits.contains_key(&b.0)
                    {
                        return Err(b.1.error("E0401 unknown bound"));
                    }
                }
            }
        }
        Ok(())
    }
}
impl Ty {
    pub fn constructor(self) -> Ty {
        if let Ty::App(i, _) = self {
            Ty::Struct(i)
        } else {
            self
        }
    }
    pub fn head(self) -> Option<usize> {
        match self {
            Self::Struct(i) | Self::App(i, _) => Some(i),
            _ => None,
        }
    }
}

type Goal = (String, Ty);
type Proof = std::result::Result<(), String>;
// A solver borrows one immutable implementation table. Dropping that snapshot
// discards every positive and negative entry, including missing implementations.
#[derive(Default)]
pub struct Solver {
    cache: RefCell<HashMap<Goal, Proof>>,
    active: RefCell<HashSet<Goal>>,
    pub queries: Cell<usize>,
    pub hits: Cell<usize>,
    pub bodies: Cell<usize>,
}
impl Solver {
    pub fn prove(&self, types: &Types, env: &Generics, name: &str, t: Ty) -> Proof {
        self.queries.set(self.queries.get() + 1);
        let key = (name.to_owned(), t);
        let concrete = !types.free(t);
        if concrete && let Some(proof) = self.cache.borrow().get(&key) {
            self.hits.set(self.hits.get() + 1);
            return proof.clone();
        }
        let depth = self.active.borrow().len();
        if depth >= 64 || !self.active.borrow_mut().insert(key.clone()) {
            return Err("constraint recursion limit".into());
        }
        let label = format!("{}: {name}", types.show(t));
        let result = if let Ty::Param(i) = t {
            if env[i].implies(name) {
                Ok(())
            } else {
                Err(format!("{}: {name} (missing bound)", env[i].name.0))
            }
        } else if name == "Owned" {
            if types.references(t) || !concrete {
                Err(format!(
                    "{label} (contains a borrow or an unconstrained type)"
                ))
            } else {
                Ok(())
            }
        } else if name == "Move" {
            if types.proves_move(t, env) {
                Ok(())
            } else {
                Err(format!("{label} (immovable)"))
            }
        } else if name == "Number" && t.numeric()
            || name == "Float" && t.float()
            || name == "Copy" && !matches!(t, Ty::Struct(_) | Ty::App(..)) && types.copy(t)
        {
            Ok(())
        } else if let Some((imp, args)) = types.implementation(name, t) {
            self.bounds(types, env, &imp.generics, &args)
                .map_err(|s| format!("{label} -> {s}"))
        } else {
            Err(format!("{label} (no implementation)"))
        };
        self.active.borrow_mut().remove(&key);
        if concrete {
            self.cache.borrow_mut().insert(key, result.clone());
        }
        result
    }
    pub fn bounds(&self, types: &Types, env: &Generics, generics: &Generics, args: &[Ty]) -> Proof {
        for (g, arg) in generics.iter().zip(args) {
            for bound in &g.bounds {
                self.prove(types, env, &bound.0, *arg)?;
                if let Some(items) = types.equalities.get(&bound.1.start) {
                    for (item, expected) in items {
                        let actual = types.projection(env, &bound.0, *arg, item)?;
                        if actual != types.subst(*expected, args) {
                            return Err(format!(
                                "associated type mismatch for {}::{item}",
                                bound.0
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn negative_cache_lives_only_for_one_snapshot() {
        let solver = Solver::default();
        let types = Types::default();
        for _ in 0..2 {
            assert!(solver.prove(&types, &vec![], "Count", Ty::I32).is_err())
        }
        assert_eq!(solver.hits.get(), 1);
        let src = crate::Sources::load("trait.dx", "trait Count{} impl Count for i32{}").unwrap();
        let updated = crate::parse::parse(&src, false).ok().unwrap();
        assert!(
            Solver::default()
                .prove(&updated.types, &vec![], "Count", Ty::I32)
                .is_ok()
        )
    }
}
