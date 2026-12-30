use super::*;
use deox_abi::{Receiver, Ty};
use quote::ToTokens;

fn id(name: &str) -> Ident {
    format_ident!("{name}")
}

fn rust(ty: &Ty) -> Tokens {
    match ty {
        Ty::Unit => quote!(()),
        Ty::Named(name) | Ty::Scalar(name) => id(name).into_token_stream(),
        Ty::Vec(n) => {
            let e = id(n);
            quote!(::std::vec::Vec<#e>)
        }
        Ty::String => quote!(::std::string::String),
        Ty::Option(t) => {
            let ty = rust(t);
            quote!(::core::option::Option<#ty>)
        }
        Ty::Result(t, e) => {
            let t = rust(t);
            let e = rust(e);
            quote!(::core::result::Result<#t,#e>)
        }
        Ty::Dynamic(n) => {
            let name = id(n);
            quote!(::std::boxed::Box<dyn #name>)
        }
        Ty::Arc(n) => {
            let name = id(n);
            quote!(::std::sync::Arc<#name>)
        }
        _ => unreachable!("not an owned result"),
    }
}

#[derive(Default)]
struct Inputs {
    params: Vec<Tokens>,
    setup: Tokens,
    args: Vec<Tokens>,
    views: Vec<(Tokens, Ident, Ident, bool)>,
}

impl Inputs {
    fn push(&mut self, ty: &Ty, i: usize) {
        let raw = format_ident!("raw{i}");
        let n = format_ident!("len{i}");
        let arg = format_ident!("input{i}");
        let mut pass = quote!(#arg);
        let param = match ty {
            Ty::Scalar(s) => {
                let t = id(s);
                pass = quote!(#raw);
                quote!(#raw:#t)
            }
            Ty::Named(s) => {
                let t = id(s);
                self.setup
                    .extend(quote! {let #arg=unsafe {<#t as __dx::Argument>::read(#raw)?};});
                quote!(#raw:<#t as ::deox_ffi::__private::Argument>::Wire)
            }
            Ty::Ref(s, m) => {
                let t = id(s);
                let kind = if *m {
                    quote!(Exclusive)
                } else {
                    quote!(Shared)
                };
                self.views.push((quote!(#t), raw.clone(), arg.clone(), *m));
                quote!(#raw:<#t as ::deox_ffi::__private::View>::#kind)
            }
            Ty::Slice(..) | Ty::Str | Ty::String | Ty::Vec(_) => {
                let elem = match ty {
                    Ty::Slice(s, _) | Ty::Vec(s) => id(s),
                    _ => id("u8"),
                };
                let (ptr, read) = if matches!(ty, Ty::Slice(_, true)) {
                    (quote!(*mut #elem), quote!(__dx::slice_mut))
                } else {
                    (quote!(*const #elem), quote!(__dx::slice))
                };
                let mut data = quote!(unsafe { #read(#raw,#n)? });
                if matches!(ty, Ty::Str | Ty::String) {
                    data = quote!(::core::str::from_utf8(#data).map_err(|_|__dx::Invalid)?);
                }
                if matches!(ty, Ty::String | Ty::Vec(_)) {
                    data = quote!((#data).to_owned());
                }
                self.setup.extend(quote! {let #arg=#data;});
                quote!(#raw:#ptr,#n:usize)
            }
            Ty::Arc(s) => {
                let t = id(s);
                self.setup
                    .extend(quote! {let #arg=__dx::clone_arc::<#t>(#raw)?;});
                quote!(#raw:u64)
            }
            Ty::Callback(inputs, result, mutable) => {
                let call = format_ident!("callback{i}");
                let types = inputs.iter().map(|s| id(s)).collect::<Vec<_>>();
                let names = (0..types.len())
                    .map(|i| format_ident!("v{i}"))
                    .collect::<Vec<_>>();
                let ret = if result == "()" {
                    quote!(())
                } else {
                    id(result).into_token_stream()
                };
                self.setup.extend(quote! {
                    let #call=#call.ok_or(__dx::Invalid)?;
                    let mut #arg=|#(#names:#types),*|unsafe {#call(#raw,#(#names),*)};
                });
                pass = if *mutable {
                    quote!(&mut #arg)
                } else {
                    quote!(&#arg)
                };
                quote!(#raw:*mut ::core::ffi::c_void,#call:Option<unsafe extern "C" fn(*mut ::core::ffi::c_void,#(#types),*) -> #ret>)
            }
            _ => unreachable!("invalid input"),
        };
        self.params.push(param);
        self.args.push(pass);
    }
}

#[derive(Default)]
struct Outputs {
    params: Vec<Tokens>,
    setup: Tokens,
    helpers: Tokens,
}
impl Outputs {
    fn slot(&mut self, ty: &Ty, sym: &str, slot: &str) -> Tokens {
        if *ty == Ty::Unit {
            return quote! {let ()=item;};
        }
        let out = id(slot);
        let t = rust(ty);
        self.params
            .push(quote!(#out:*mut <#t as ::deox_ffi::__private::Value>::Wire));
        self.setup.extend(quote! {__dx::check(#out,1)?;});
        if matches!(ty, Ty::String | Ty::Vec(_)) {
            let elem = match ty {
                Ty::Vec(name) => id(name),
                _ => id("u8"),
            };
            let len = id(&format!("{sym}_{slot}_len"));
            let read = id(&format!("{sym}_{slot}_read"));
            self.helpers.extend(quote! {
                #[doc(hidden)]
                #[allow(non_snake_case)]
                #[unsafe(no_mangle)]
                pub extern "C" fn #len(id:u64)->usize {
                    ::deox_ffi::__private::guarded(||{
                        ::deox_ffi::__private::shared::<::std::vec::Vec<#elem>,_>(id,|v|Ok(v.len()))
                            .unwrap_or(usize::MAX)
                    }).unwrap_or(usize::MAX)
                }
                #[doc(hidden)]
                #[allow(non_snake_case,clippy::missing_safety_doc)]
                #[unsafe(no_mangle)]
                pub unsafe extern "C" fn #read(id:u64,data:*mut #elem,n:usize)->u32 {
                    ::deox_ffi::__private::boundary(|| {
                        unsafe{::deox_ffi::__private::copy_buffer(id,data,n)?};
                        Ok(0)
                    })
                }
            });
        }
        quote! {unsafe{#out.write(<#t as __dx::Value>::lower(item))};}
    }

    fn emit(&mut self, ty: &Ty, sym: &str) -> Tokens {
        match ty {
            Ty::Result(t, e) => {
                let ok = self.slot(t, sym, "out");
                let err = self.slot(e, sym, "error");
                quote!(match result{
                    Ok(item)=>{#ok Ok(__dx::OK)}
                    Err(item)=>{#err Ok(__dx::ALTERNATE)}
                })
            }
            Ty::Option(t) => {
                let ok = self.slot(t, sym, "out");
                quote!(match result{
                    Some(item)=>{#ok Ok(__dx::OK)}
                    None=>Ok(__dx::ALTERNATE)
                })
            }
            _ => {
                let ok = self.slot(ty, sym, "out");
                quote! {let item=result; #ok Ok(__dx::OK)}
            }
        }
    }
}

fn finish(ty: &Ty, symbol: &str) -> Tokens {
    let mut outputs = Outputs::default();
    let emit = outputs.emit(ty, symbol);
    let Outputs {
        params,
        setup,
        helpers,
    } = outputs;
    let name = id(&format!("{symbol}_finish"));
    let result = rust(ty);
    quote! {
        #helpers
        #[doc(hidden)]
        #[allow(non_snake_case,clippy::missing_safety_doc)]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn #name(token:i64,#(#params),*)->u32 {
            use ::deox_ffi::__private as __dx;
            __dx::boundary(|| {
                #setup
                let result=__dx::finish::<#result>(token)?;
                #emit
            })
        }
    }
}

fn stream_helpers(ty: &Ty, sym: &str) -> Tokens {
    let elem = rust(ty);
    let next = id(&format!("{sym}_next"));
    let release = id(&format!("{sym}_drop"));
    let finish = finish(&Ty::Option(Box::new(ty.clone())), sym);
    quote! {
        #finish
        #[doc(hidden)]
        #[allow(non_snake_case)]
        #[unsafe(no_mangle)]
        pub extern "C" fn #next(id:u64)->u64{
            ::deox_ffi::__private::guarded(||::deox_ffi::__private::next::<#elem>(id).unwrap_or(0)).unwrap_or(0)
        }
        #[doc(hidden)]
        #[allow(non_snake_case)]
        #[unsafe(no_mangle)]
        pub extern "C" fn #release(id:u64)->u32{
            use ::deox_ffi::__private as __dx;
            __dx::boundary(||{__dx::release::<__dx::Items<#elem>>(id)?;Ok(0)})
        }
    }
}

pub fn expand(
    ns: &str,
    sig: &syn::Signature,
    owner: Option<&Ident>,
    interface: bool,
) -> Result<Tokens> {
    let function = model::signature(sig, owner.map(ToString::to_string).as_deref(), interface)?;
    let api = info(ns, &sig.ident, Item::Function(function.clone()))?;
    let symbol = api.symbol();
    let raw = id(&symbol);
    let data = metadata(&api);
    let mut inputs = Inputs::default();
    let name = &sig.ident;
    let mut async_borrow = Tokens::new();
    let callee = match (owner, function.receiver) {
        (Some(t), Some(receiver)) => {
            let ty = if interface {
                quote!(::std::boxed::Box<dyn #t>)
            } else {
                quote!(#t)
            };
            let mutable = receiver == Receiver::Mutable;
            if function.asynchronous {
                inputs.params.push(quote!(receiver:u64));
                let (method, m) = if mutable {
                    (quote!(try_borrow_mut), quote!(mut))
                } else {
                    (quote!(try_borrow), quote!())
                };
                async_borrow = quote! {
                    let cell=__dx::get::<#t>(receiver)?;
                    let #m this=cell.#method().map_err(|_|__dx::Invalid)?;
                };
            } else {
                let kind = if mutable {
                    quote!(Exclusive)
                } else {
                    quote!(Shared)
                };
                inputs
                    .params
                    .push(quote!(receiver:<#ty as ::deox_ffi::__private::View>::#kind));
                inputs.views.push((ty, id("receiver"), id("this"), mutable));
            }
            quote!(this.#name)
        }
        (Some(t), None) => quote!(#t::#name),
        _ => quote!(#name),
    };
    for (i, ty) in function.inputs.iter().enumerate() {
        inputs.push(ty, i)
    }
    let Inputs {
        mut params,
        setup,
        args,
        views,
    } = inputs;
    let mut invoke = quote!(#callee(#(#args),*));
    if function.asynchronous {
        invoke = quote!(#invoke.await);
    }
    invoke = quote!(::core::result::Result::<_,__dx::Invalid>::Ok(#invoke));
    for (ty, raw, arg, mutable) in views.into_iter().rev() {
        let method = if mutable {
            quote!(exclusive)
        } else {
            quote!(shared)
        };
        invoke = quote!(unsafe{<#ty as __dx::View>::#method(#raw,|#arg|#invoke)});
    }

    let (helpers, body, ret) = if function.asynchronous {
        let extra = finish(&function.output, &symbol);
        (
            extra,
            quote! {
                __dx::guarded(||-> __dx::Checked<u64>{
                    #setup
                    Ok(__dx::start(async move{#async_borrow #invoke}))
                }).and_then(|r|r).unwrap_or(0)
            },
            quote!(u64),
        )
    } else if let Ty::Stream(item) = &function.output {
        let extra = stream_helpers(item, &symbol);
        (
            extra,
            quote! {
                __dx::guarded(||-> __dx::Checked<u64>{
                    #setup
                    Ok(__dx::items((#invoke)?))
                }).and_then(|r|r).unwrap_or(0)
            },
            quote!(u64),
        )
    } else {
        let mut outputs = Outputs::default();
        let emit = outputs.emit(&function.output, &symbol);
        params.extend(outputs.params);
        let check = outputs.setup;
        (
            outputs.helpers,
            quote! {
                __dx::boundary(||{
                    #check
                    #setup
                    let result=(#invoke)?;
                    #emit
                })
            },
            quote!(u32),
        )
    };
    // An async method borrows its receiver until completion or cancellation.
    // All other entries use try_borrow[_mut], including reentrant calls.
    let borrow_lint =
        (!async_borrow.is_empty()).then(|| quote!(#[allow(clippy::await_holding_refcell_ref)]));
    Ok(quote! {
        #data
        #helpers
        #[doc(hidden)]
        #borrow_lint
        #[allow(non_snake_case, unused_mut, unused_unsafe, clippy::missing_safety_doc, clippy::too_many_arguments)]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn #raw(#(#params),*)->#ret{
            use ::deox_ffi::__private as __dx;
            #body
        }
    })
}
