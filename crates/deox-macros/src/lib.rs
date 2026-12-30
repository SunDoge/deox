//! C adapters and in-object interface descriptions for Deox.
mod function;
mod model;

use deox_abi::{Export, Item, MAGIC, VERSION, identifier};
use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::{format_ident, quote};
use syn::{Error, Ident, Result, Visibility, parse_macro_input, spanned::Spanned};

/// Export a concrete function, #[repr(C)] record, opaque struct and impl,
/// fieldless enum or object-safe trait. Namespace defaults to the crate name.
#[proc_macro_attribute]
pub fn export(args: TokenStream, input: TokenStream) -> TokenStream {
    let mut namespace = std::env::var("CARGO_CRATE_NAME").unwrap_or_else(|_| "sdk".into());
    let parser = syn::meta::parser(|meta| {
        if !meta.path.is_ident("namespace") {
            return Err(meta.error("expected namespace = \"name\""));
        }
        namespace = meta.value()?.parse::<syn::LitStr>()?.value();
        Ok(())
    });
    parse_macro_input!(args with parser);
    let item = parse_macro_input!(input as syn::Item);
    match expand(&namespace, &item) {
        Ok(extra) => quote! {#item #extra}.into(),
        Err(err) => err.into_compile_error().into(),
    }
}

fn exported(vis: &Visibility, id: &Ident, generics: &syn::Generics) -> Result<()> {
    if !matches!(vis, Visibility::Public(_))
        || !generics.params.is_empty()
        || generics.where_clause.is_some()
    {
        return Err(Error::new(
            id.span(),
            "export requires a public, non-generic definition",
        ));
    }
    Ok(())
}

// An exported static keeps metadata in both Cargo staticlib archives and
// stripped cdylibs. Read the actual target binary, never load the SDK.
fn metadata(api: &Export) -> Tokens {
    let symbol = format_ident!("{}_meta", api.symbol());
    let bytes = api.bytes();
    let mut record = MAGIC.to_vec();
    record.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    record.extend_from_slice(&bytes);
    let n = record.len();
    let data = syn::LitByteStr::new(&record, proc_macro2::Span::call_site());
    quote! {
        #[doc(hidden)]
        #[allow(non_upper_case_globals)]
        #[unsafe(no_mangle)]
        #[cfg_attr(target_vendor="apple",unsafe(link_section="__DATA,__deox"))]
        #[cfg_attr(not(target_vendor="apple"),unsafe(link_section=".deox"))]
        pub static #symbol:[u8;#n]=*#data;
    }
}

fn info(namespace: &str, name: &Ident, item: Item) -> Result<Export> {
    Ok(Export {
        version: VERSION,
        namespace: namespace.into(),
        name: model::name(name)?,
        item,
    })
}

fn guard(api: &Export) -> Tokens {
    let symbol = format_ident!("{}_guard", api.symbol());
    quote! {
        #[doc(hidden)]
        #[allow(non_snake_case)]
        #[unsafe(no_mangle)]
        pub extern "C" fn #symbol() -> u32 { #VERSION }
    }
}

fn resource(api: &Export, ty: Tokens) -> Tokens {
    let drop_fn = format_ident!("{}_drop", api.symbol());
    let shared = if matches!(api.item, Item::Resource) {
        let retain = format_ident!("{}_retain", api.symbol());
        let release = format_ident!("{}_release", api.symbol());
        quote! {
            #[doc(hidden)]
            #[allow(non_snake_case)]
            #[unsafe(no_mangle)]
            pub extern "C" fn #retain(id:u64)->u64 {
                ::deox_ffi::__private::guarded(||::deox_ffi::__private::clone_arc::<#ty>(id)
                    .map(::deox_ffi::__private::insert).unwrap_or(0)).unwrap_or(0)
            }
            #[doc(hidden)]
            #[allow(non_snake_case)]
            #[unsafe(no_mangle)]
            pub extern "C" fn #release(id:u64)->u32 {
                ::deox_ffi::__private::boundary(||{
                    ::deox_ffi::__private::release::<::std::sync::Arc<#ty>>(id)?;
                    Ok(0)
                })
            }
        }
    } else {
        quote! {}
    };
    quote! {
        unsafe impl ::deox_ffi::__private::Value for #ty {
            type Wire=u64;
            fn lower(self)->u64 {::deox_ffi::__private::insert(self)}
        }
        unsafe impl ::deox_ffi::__private::View for #ty {
            type Shared=u64;
            type Exclusive=u64;
            unsafe fn shared<R>(id:u64,f:impl FnOnce(&Self)->::deox_ffi::__private::Checked<R>)->::deox_ffi::__private::Checked<R> {
                ::deox_ffi::__private::shared(id,f)
            }
            unsafe fn exclusive<R>(id:u64,f:impl FnOnce(&mut Self)->::deox_ffi::__private::Checked<R>)->::deox_ffi::__private::Checked<R> {
                ::deox_ffi::__private::exclusive(id,f)
            }
        }
        #[doc(hidden)]
        #[allow(non_snake_case)]
        #[unsafe(no_mangle)]
        pub extern "C" fn #drop_fn(id:u64)->u32 {
            ::deox_ffi::__private::boundary(||{
                ::deox_ffi::__private::release::<#ty>(id)?;
                Ok(0)
            })
        }
        #shared
    }
}

fn expand(ns: &str, item: &syn::Item) -> Result<Tokens> {
    if !identifier(ns) {
        return Err(Error::new(
            item.span(),
            "expected an identifier for the SDK namespace",
        ));
    }
    let mut result = Tokens::new();
    let api = match item {
        syn::Item::Fn(f) => {
            exported(&f.vis, &f.sig.ident, &f.sig.generics)?;
            return function::expand(ns, &f.sig, None, false);
        }
        syn::Item::Struct(s) => {
            let id = &s.ident;
            exported(&s.vis, id, &s.generics)?;
            let mut record = false;
            for a in s.attrs.iter().filter(|a| a.path().is_ident("repr")) {
                let repr = a.parse_args::<Ident>()?;
                if repr != "C" || record {
                    return Err(Error::new_spanned(
                        a,
                        "only plain #[repr(C)] records are supported",
                    ));
                }
                record = true;
            }
            if record {
                let mut fields = vec![];
                for f in &s.fields {
                    let Some(field) = &f.ident else {
                        return Err(Error::new_spanned(f, "expected a named record field"));
                    };
                    if !matches!(f.vis, Visibility::Public(_))
                        || f.attrs
                            .iter()
                            .any(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr"))
                    {
                        return Err(Error::new_spanned(
                            f,
                            "shared records require unconditional public fields",
                        ));
                    }
                    fields.push((model::name(field)?, model::field(&f.ty)?));
                }
                if fields.is_empty() {
                    return Err(Error::new_spanned(s, "shared records require fields"));
                }
                let field_types = s.fields.iter().map(|f| &f.ty);
                result.extend(quote! {
                    const _:fn()=||{
                        fn check<T: ::deox_ffi::__private::Plain>(){}
                        #(check::<#field_types>();)*
                    };
                    unsafe impl ::deox_ffi::__private::Plain for #id {}
                    unsafe impl ::deox_ffi::__private::Value for #id {
                        type Wire=Self;
                        fn lower(self)->Self {self}
                    }
                });
                info(ns, id, Item::Record(fields))?
            } else {
                let api = info(ns, id, Item::Resource)?;
                result.extend(resource(&api, quote!(#id)));
                api
            }
        }
        syn::Item::Enum(e) => {
            let id = &e.ident;
            exported(&e.vis, id, &e.generics)?;
            let mut variants = vec![];
            let mut lower = vec![];
            let mut lift = vec![];
            for (i, v) in e.variants.iter().enumerate() {
                if !matches!(v.fields, syn::Fields::Unit)
                    || v.discriminant.is_some()
                    || v.attrs
                        .iter()
                        .any(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr"))
                {
                    return Err(Error::new_spanned(
                        v,
                        "exported enums require unconditional unit variants with implicit indices",
                    ));
                }
                let variant = &v.ident;
                let index = i as u32;
                variants.push(model::name(variant)?);
                lower.push(quote! {Self::#variant=>#index});
                lift.push(quote! {#index=>Ok(Self::#variant)});
            }
            if variants.is_empty() {
                return Err(Error::new_spanned(e, "exported enum must be nonempty"));
            }
            result.extend(quote! {
                unsafe impl ::deox_ffi::__private::Value for #id {
                    type Wire=u32;
                    fn lower(self)->u32 {match self {#(#lower),*}}
                }
                unsafe impl ::deox_ffi::__private::Argument for #id {
                    type Wire=u32;
                    unsafe fn read(n:u32)->::deox_ffi::__private::Checked<Self>{
                        match n {#(#lift,)* _=>Err(::deox_ffi::__private::Invalid)}
                    }
                }
            });
            info(ns, id, Item::Enum(variants))?
        }
        syn::Item::Impl(i) => {
            if !i.generics.params.is_empty()
                || i.generics.where_clause.is_some()
                || i.trait_.is_some()
            {
                return Err(Error::new_spanned(
                    i,
                    "export only concrete inherent impl blocks",
                ));
            }
            let syn::Type::Path(path) = &*i.self_ty else {
                return Err(Error::new_spanned(i, "expected object name"));
            };
            let owner = path.path.require_ident()?;
            for member in &i.items {
                if let syn::ImplItem::Fn(f) = member
                    && matches!(f.vis, Visibility::Public(_))
                {
                    let generated = function::expand(ns, &f.sig, Some(owner), false)?;
                    let cfg = f.attrs.iter().filter(|a| a.path().is_ident("cfg"));
                    result.extend(quote! {#(#cfg)* const _: ()={#generated};});
                }
            }
            return Ok(result);
        }
        syn::Item::Trait(t) => {
            exported(&t.vis, &t.ident, &t.generics)?;
            let id = &t.ident;
            let api = info(ns, id, Item::Interface)?;
            for member in &t.items {
                let syn::TraitItem::Fn(f) = member else {
                    return Err(Error::new_spanned(
                        member,
                        "export only object-safe trait methods",
                    ));
                };
                result.extend(function::expand(ns, &f.sig, Some(id), true)?);
            }
            result.extend(resource(&api, quote!(::std::boxed::Box<dyn #id>)));
            api
        }
        _ => {
            return Err(Error::new_spanned(
                item,
                "expected fn, struct, enum, impl or trait",
            ));
        }
    };
    result.extend(metadata(&api));
    result.extend(guard(&api));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_nonportable_signatures_and_layouts_at_the_attribute() {
        for (src, expected) in [
            ("fn hidden() {}", "public"),
            ("pub fn generic<T>(v: T) {}", "non-generic"),
            ("pub unsafe fn unsafe_api() {}", "safe, concrete"),
            ("pub async fn borrow(s: &str) {}", "owned async input"),
            ("pub fn dangling() -> &'static str { \"\" }", "unsupported"),
            ("pub fn pointer(x: *mut i32) {}", "unsupported"),
            ("pub fn too_wide(x: u128) {}", "unsupported"),
            ("pub fn callback(f: &dyn Fn(&str)) {}", "unsupported"),
            (
                "pub fn nested() -> Option<Result<u32, E>> { None }",
                "unsupported",
            ),
            ("#[repr(C)] pub struct Hidden { x:u8 }", "public fields"),
            (
                "#[repr(C)] pub struct Changing { #[cfg(unix)] pub x:u8 }",
                "unconditional",
            ),
            ("pub enum Flag { A=1, B=2 }", "unit variants"),
            ("pub enum Event { Click(i32) }", "unit variants"),
            ("impl Item { pub fn take(self) {} }", "&self or &mut self"),
            ("pub trait Handler { async fn run(&self); }", "synchronous"),
        ] {
            let item = syn::parse_str(src).unwrap();
            let err = expand("desk", &item).unwrap_err();
            assert!(err.to_string().contains(expected), "{src}: {err}");
        }
    }

    #[test]
    fn valid_signatures_are_concrete_and_use_stable_self_names() {
        let sig: syn::Signature =
            syn::parse_quote!(fn next(&mut self, n: usize) -> Result<Self, Error>);
        let f = model::signature(&sig, Some("Counter"), false).unwrap();
        assert_eq!(f.receiver, Some(deox_abi::Receiver::Mutable));
        assert_eq!(
            f.output,
            deox_abi::Ty::Result(
                Box::new(deox_abi::Ty::Named("Counter".into())),
                Box::new(deox_abi::Ty::Named("Error".into()))
            )
        );
        let item: syn::Item = syn::parse_quote!(
            pub fn call() {}
        );
        assert!(expand("bad-name", &item).is_err());
    }
}
