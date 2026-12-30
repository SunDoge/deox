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
        let mut apps = self.apps.borrow_mut();
        // Small modules avoid allocating a second table. Once the number of
        // distinct argument lists grows, bound lookup cost per specialization.
        const LINEAR: usize = 24;
        let j = if apps.len() < LINEAR {
            apps.iter().position(|x| *x == args).unwrap_or_else(|| {
                apps.push(args);
                apps.len() - 1
            })
        } else {
            let mut index = self.app_index.borrow_mut();
            if index.is_empty() {
                index.extend(apps.iter().cloned().enumerate().map(|(id, v)| (v, id)))
            }
            *index.entry(args).or_insert_with_key(|key| {
                apps.push(key.clone());
                apps.len() - 1
            })
        };
        Ty::App(i, j)
    }
    pub fn args(&self, t: Ty) -> Vec<Ty> {
        if let Ty::App(_, j) = t {
            self.apps.borrow()[j].clone()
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
            if imp.methods.len() != tr.methods.len() {
                return Err(imp.span.error("E0401 missing or extra method"));
            }
            for (method, proto) in &tr.methods {
                let index = imp
                    .methods
                    .get(method)
                    .ok_or_else(|| imp.span.error(format!("E0401 missing method {method}")))?;
                let f = &items[*index];
                if !proto
                    .params
                    .iter()
                    .map(|t| self.subst(*t, &[receiver]))
                    .eq(f.params.iter().map(|a| a.1))
                    || self.subst(proto.ret, &[receiver]) != f.ret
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
                    if !matches!(b.0.as_str(), "Drop" | "Copy" | "Move" | "Number" | "Float")
                        && !self.traits.contains_key(&b.0)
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
                self.prove(types, env, &bound.0, *arg)?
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
        let updated = crate::parse::parse(
            "trait Count{} impl Count for i32{}",
            |_| 0,
            None,
            true,
            true,
            false,
            &[],
        )
        .ok()
        .unwrap();
        assert!(
            Solver::default()
                .prove(&updated.types, &vec![], "Count", Ty::I32)
                .is_ok()
        )
    }
}
