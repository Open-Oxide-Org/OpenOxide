use proc_macro2::TokenStream as Tokens;
use quote::{format_ident, quote};
use syn::{Error, FnArg, ItemFn, Pat, Result, ReturnType};

use crate::{ok_type, pascal_case};

pub(crate) fn expand(mut function: ItemFn) -> Result<Tokens> {
    let signature = &function.sig;
    let invalid = |message: &str| Error::new_spanned(signature, message);
    if signature.asyncness.is_none() || !signature.generics.params.is_empty() {
        return Err(invalid("expected a plain `async fn`"));
    }
    let ReturnType::Type(_, output) = &signature.output else {
        return Err(invalid("expected `-> Result<_, String>`"));
    };
    let report = ok_type(output).ok_or_else(|| invalid("expected `-> Result<_, String>`"))?;

    let mut fields = Vec::new();
    let mut names = Vec::new();
    for argument in &mut function.sig.inputs {
        let FnArg::Typed(argument) = argument else {
            return Err(Error::new_spanned(argument, "a task takes no receiver"));
        };
        let Pat::Ident(pattern) = &*argument.pat else {
            return Err(Error::new_spanned(&argument.pat, "a task argument needs a plain name"));
        };
        let name = pattern.ident.clone();
        let kind = &argument.ty;
        // Docs and `serde` attributes belong to the field: rustc refuses them on a parameter.
        let attributes = std::mem::take(&mut argument.attrs);
        fields.push(quote!(#(#attributes)* pub #name: #kind));
        names.push(name);
    }

    let method = &function.sig.ident;
    let vis = &function.vis;
    let request = format_ident!("{}", pascal_case(&method.to_string()));
    let docs = format!("The request of [`{method}`].");

    Ok(quote! {
        #function

        #[doc = #docs]
        #[derive(Clone, Debug, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
        #vis struct #request {
            #(#fields,)*
        }

        impl #request {
            pub(crate) async fn run(self) -> Result<#report, String> {
                #method(#(self.#names),*).await
            }
        }

        impl crate::Task for #request {
            type Report = #report;
        }
    })
}
