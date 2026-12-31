use proc_macro2::TokenStream;
use quote::quote;
use syn::{
    Attribute, Error, FnArg, GenericArgument, Ident, ImplItem, ImplItemFn, ItemImpl, Pat, PathArguments, Result,
    ReturnType, Type,
};

pub fn expand(item: ItemImpl) -> Result<TokenStream> {
    let service = &item.self_ty;
    let mut requests = Vec::new();
    let mut methods = Vec::new();
    for entry in item.items {
        let ImplItem::Fn(function) = entry else {
            return Err(Error::new_spanned(entry, "`#[host_service]` blocks hold only tasks"));
        };
        let (request, method) = task(function)?;
        requests.push(request);
        methods.push(method);
    }
    Ok(quote! {
        #(#requests)*

        impl<C: crate::client::Caller> crate::client::#service<C> {
            #(#methods)*
        }
    })
}

/// The request and its handler, then the client method that builds the request.
fn task(function: ImplItemFn) -> Result<(TokenStream, TokenStream)> {
    let mut request = None;
    let mut docs: Vec<Attribute> = Vec::new();
    for attribute in &function.attrs {
        if attribute.path().is_ident("task") {
            request = Some(attribute.parse_args::<Ident>()?);
        } else {
            docs.push(attribute.clone());
        }
    }
    let signature = &function.sig;
    let request = request.ok_or_else(|| Error::new_spanned(signature, "name the request: `#[task(Name)]`"))?;
    let method = &signature.ident;

    let mut fields = Vec::new();
    let mut names = Vec::new();
    let mut params = Vec::new();
    for input in &signature.inputs {
        let FnArg::Typed(input) = input else {
            return Err(Error::new_spanned(input, "a task takes only its request's fields"));
        };
        let Pat::Ident(pattern) = input.pat.as_ref() else {
            return Err(Error::new_spanned(&input.pat, "a task's parameter is a plain name"));
        };
        let (name, kind, attributes) = (&pattern.ident, &input.ty, &input.attrs);
        fields.push(quote!(#(#attributes)* pub #name: #kind));
        names.push(name);
        params.push(quote!(#name: #kind));
    }
    let report = report(&signature.output)?;
    let body = &function.block;
    let many = (names.len() > 6).then(|| quote!(#[allow(clippy::too_many_arguments)]));

    let declared = quote! {
        #(#docs)*
        #[derive(Clone, Debug, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
        pub struct #request {
            #(#fields,)*
        }

        impl crate::Handler for #request {
            type Report = #report;

            async fn handle(self) -> ::std::result::Result<#report, ::std::string::String> {
                let Self { #(#names),* } = self;
                #body
            }
        }
    };
    let called = quote! {
        #(#docs)*
        #many
        pub fn #method(self, #(#params),*) -> C::Call<#request> {
            self.0.call(#request { #(#names),* })
        }
    };
    Ok((declared, called))
}

/// The `R` of `-> Result<R, String>`.
fn report(output: &ReturnType) -> Result<&Type> {
    if let ReturnType::Type(_, kind) = output
        && let Type::Path(path) = kind.as_ref()
        && let Some(last) = path.path.segments.last()
        && let PathArguments::AngleBracketed(arguments) = &last.arguments
        && let Some(GenericArgument::Type(report)) = arguments.args.first()
    {
        return Ok(report);
    }
    Err(Error::new_spanned(output, "a task returns `Result<Report, String>`"))
}
