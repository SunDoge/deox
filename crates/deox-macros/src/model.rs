use deox_abi::{Function, Receiver, Ty, identifier, scalar};
use syn::{
    Error, FnArg, GenericArgument, Ident, PathArguments, PathSegment, Result, ReturnType,
    Signature, Type, TypeParamBound, spanned::Spanned,
};

pub fn name(id: &Ident) -> Result<String> {
    let text = id.to_string();
    if !identifier(&text) {
        return Err(Error::new(
            id.span(),
            "expected an identifier usable in Deox",
        ));
    }
    Ok(text)
}

fn fail<T>(ty: &Type) -> Result<T> {
    Err(Error::new_spanned(
        ty,
        "unsupported Deox ABI type. Use a scalar, #[repr(C)] record, exported object or supported buffer",
    ))
}

fn simple(ty: &Type, owner: Option<&str>) -> Result<String> {
    if let Type::Path(path) = ty
        && let Some(id) = path.path.get_ident()
    {
        if id == "Self" {
            return owner
                .map(str::to_owned)
                .ok_or_else(|| Error::new(id.span(), "Self needs an exported impl"));
        }
        let n = name(id)?;
        if !matches!(
            n.as_str(),
            "i8" | "i16"
                | "u16"
                | "isize"
                | "i128"
                | "u128"
                | "char"
                | "str"
                | "String"
                | "Vec"
                | "Box"
                | "Arc"
                | "Option"
                | "Result"
        ) {
            return Ok(n);
        }
    }
    fail(ty)
}

fn one_trait(
    bounds: &syn::punctuated::Punctuated<TypeParamBound, syn::Token![+]>,
) -> Result<&PathSegment> {
    let mut item = None;
    for bound in bounds {
        match bound {
            TypeParamBound::Trait(t) if item.is_none() => item = t.path.segments.last(),
            TypeParamBound::Lifetime(l) if l.ident == "static" => (),
            _ => return Err(Error::new_spanned(bound, "expected one exported trait")),
        }
    }
    item.ok_or_else(|| Error::new_spanned(bounds, "expected a trait"))
}

fn leaf(ty: &Type, owner: Option<&str>) -> Result<Ty> {
    match ty {
        Type::Tuple(t) if t.elems.is_empty() => Ok(Ty::Unit),
        Type::Path(p) if p.path.is_ident("String") => Ok(Ty::String),
        Type::Path(p) if p.path.segments.len() == 1 => {
            let seg = &p.path.segments[0];
            if let PathArguments::AngleBracketed(args) = &seg.arguments {
                let a = args.args.iter().collect::<Vec<_>>();
                match (seg.ident.to_string().as_str(), a.as_slice()) {
                    ("Vec", [GenericArgument::Type(t)]) => return Ok(Ty::Vec(simple(t, owner)?)),
                    ("Arc", [GenericArgument::Type(t)]) => return Ok(Ty::Arc(simple(t, owner)?)),
                    ("Box", [GenericArgument::Type(Type::TraitObject(t))]) => {
                        let bound = one_trait(&t.bounds)?;
                        if bound.arguments.is_empty() {
                            return Ok(Ty::Dynamic(name(&bound.ident)?));
                        }
                    }
                    _ => (),
                }
                return fail(ty);
            }
            let name = simple(ty, owner)?;
            if scalar(&name) {
                Ok(Ty::Scalar(name))
            } else {
                Ok(Ty::Named(name))
            }
        }
        _ => fail(ty),
    }
}

fn cb_scalar(t: &Type) -> Result<String> {
    let n = simple(t, None)?;
    if !scalar(&n) {
        return Err(Error::new_spanned(
            t,
            "callbacks take and return scalar values",
        ));
    }
    Ok(n)
}

fn input(ty: &Type, owner: Option<&str>, asynchronous: bool) -> Result<Ty> {
    if let Type::Reference(r) = ty {
        if asynchronous || r.lifetime.is_some() {
            return Err(Error::new_spanned(
                ty,
                "FFI borrows are call-scoped. Pass an owned async input",
            ));
        }
        let mutable = r.mutability.is_some();
        return match r.elem.as_ref() {
            Type::Path(p) if p.path.is_ident("str") && !mutable => Ok(Ty::Str),
            Type::Slice(s) => Ok(Ty::Slice(simple(&s.elem, owner)?, mutable)),
            Type::TraitObject(t) => {
                let b = one_trait(&t.bounds)?;
                let PathArguments::Parenthesized(args) = &b.arguments else {
                    return fail(ty);
                };
                if !(b.ident == "Fn" && !mutable || b.ident == "FnMut" && mutable) {
                    return fail(ty);
                }
                let inputs = args.inputs.iter().map(cb_scalar).collect::<Result<_>>()?;
                let ret = match &args.output {
                    ReturnType::Default => "()".into(),
                    ReturnType::Type(_, t) if matches!(&**t, Type::Tuple(a) if a.elems.is_empty()) => {
                        "()".into()
                    }
                    ReturnType::Type(_, t) => cb_scalar(t)?,
                };
                Ok(Ty::Callback(inputs, ret, mutable))
            }
            _ => Ok(Ty::Ref(simple(&r.elem, owner)?, mutable)),
        };
    }
    let t = leaf(ty, owner)?;
    if matches!(t, Ty::Unit | Ty::Dynamic(_)) {
        return fail(ty);
    }
    Ok(t)
}

fn output(ty: &Type, owner: Option<&str>) -> Result<Ty> {
    if let Type::Path(p) = ty
        && let Some(seg) = p.path.segments.last()
        && let PathArguments::AngleBracketed(g) = &seg.arguments
    {
        let args = g.args.iter().collect::<Vec<_>>();
        match (seg.ident.to_string().as_str(), args.as_slice()) {
            ("Result", [GenericArgument::Type(t), GenericArgument::Type(e)]) => {
                return Ok(Ty::Result(
                    Box::new(leaf(t, owner)?),
                    Box::new(leaf(e, owner)?),
                ));
            }
            ("Option", [GenericArgument::Type(t)]) => {
                return Ok(Ty::Option(Box::new(leaf(t, owner)?)));
            }
            _ => (),
        }
    }
    if let Type::ImplTrait(t) = ty {
        let b = one_trait(&t.bounds)?;
        if b.ident == "Stream"
            && let PathArguments::AngleBracketed(args) = &b.arguments
            && args.args.len() == 1
            && let GenericArgument::AssocType(item) = &args.args[0]
            && item.ident == "Item"
        {
            return Ok(Ty::Stream(Box::new(leaf(&item.ty, owner)?)));
        }
        return fail(ty);
    }
    leaf(ty, owner)
}

pub fn signature(sig: &Signature, owner: Option<&str>, interface: bool) -> Result<Function> {
    if !sig.generics.params.is_empty()
        || sig.generics.where_clause.is_some()
        || sig.unsafety.is_some()
        || sig.abi.is_some()
        || sig.variadic.is_some()
    {
        return Err(Error::new_spanned(
            sig,
            "export a safe, concrete Rust signature",
        ));
    }
    let asynchronous = sig.asyncness.is_some();
    let mut inputs = vec![];
    let mut receiver = None;
    for arg in &sig.inputs {
        match arg {
            FnArg::Receiver(r) => {
                if owner.is_none()
                    || r.colon_token.is_some()
                    || !matches!(r.reference, Some((_, None)))
                {
                    return Err(Error::new_spanned(
                        arg,
                        "exported methods take &self or &mut self",
                    ));
                }
                receiver = Some(if r.mutability.is_some() {
                    Receiver::Mutable
                } else {
                    Receiver::Shared
                });
            }
            FnArg::Typed(p) => {
                if !p.attrs.is_empty() {
                    return Err(Error::new_spanned(
                        p,
                        "parameter attributes cannot change the exported signature",
                    ));
                }
                inputs.push(input(&p.ty, owner, asynchronous)?);
            }
        }
    }
    if interface && (receiver.is_none() || asynchronous) {
        return Err(Error::new_spanned(
            sig,
            "exported traits require synchronous object-safe methods",
        ));
    }
    let output = match &sig.output {
        ReturnType::Default => Ty::Unit,
        ReturnType::Type(_, t) => output(t, owner)?,
    };
    if matches!(output, Ty::Stream(_)) && (asynchronous || receiver.is_some()) {
        return Err(Error::new(
            sig.span(),
            "export streams from synchronous constructors",
        ));
    }
    Ok(Function {
        owner: owner.map(str::to_string),
        receiver,
        inputs,
        output,
        asynchronous,
    })
}

pub fn field(ty: &Type) -> Result<String> {
    simple(ty, None)
}
