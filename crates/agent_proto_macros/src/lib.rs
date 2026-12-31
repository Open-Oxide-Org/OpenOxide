//! `#[agent_rpc]`: one trait declares every call between the panel and a host.
//! `#[host_service]`: one `impl` block declares a domain's host tasks.
//! The expansions name `crate::` paths, so they are only usable inside `agent_proto` and
//! `host_tasks` respectively.

mod host_service;

use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::{format_ident, quote};
use syn::{
    Attribute, Error, Expr, FnArg, GenericArgument, Ident, ItemImpl, ItemTrait, LitStr, Pat, PathArguments, Result,
    ReturnType, TraitItem, TraitItemFn, Type, parse::Nothing, parse_macro_input,
};

/// Each `async fn` of the trait takes `&self` and at most one request and returns
/// `Result<_, Status>`. Its kind of call is its attribute:
///
/// | declared                | handler also takes / returns | client takes / returns      |
/// |-------------------------|------------------------------|-----------------------------|
/// | unary (the default)     | `R`                          | `R`                         |
/// | `#[rpc(stream)]`        | returns `Out<R>`             | returns `Streaming<R>`      |
/// | `#[rpc(upload)]`        | `data: Out<Vec<u8>>`         | `bytes: &[u8]`, `R`         |
/// | `#[rpc(bidi)]`          | `input: Inbound<R>`, `Out<R>`| `Receiver<R>`, `Streaming<R>` |
///
/// Unary calls may set `limit = <reply bytes>`; any call may set `name = "<StreamKind variant>"`.
///
/// The trait becomes the host's handler trait; `StreamKind` (with the protocol's own `Control` and
/// `Unknown`), the `AgentClient` methods, `dispatch` and its `HostCall` are generated beside it.
#[proc_macro_attribute]
pub fn agent_rpc(args: TokenStream, item: TokenStream) -> TokenStream {
    parse_macro_input!(args as Nothing);
    let item = parse_macro_input!(item as ItemTrait);
    expand(item).unwrap_or_else(Error::into_compile_error).into()
}

/// Each `#[task(Name)] async fn` of the block becomes the request struct `Name` (its parameters are
/// the fields), that struct's `Handler` (the body), and the method of the same name on the
/// domain's client.
#[proc_macro_attribute]
pub fn host_service(args: TokenStream, item: TokenStream) -> TokenStream {
    parse_macro_input!(args as Nothing);
    let item = parse_macro_input!(item as ItemImpl);
    host_service::expand(item)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Unary,
    Stream,
    Upload,
    Bidi,
}

struct Rpc {
    shape: Shape,
    docs: Vec<Attribute>,
    method: Ident,
    variant: Ident,
    request: Option<(Ident, Type)>,
    reply: Type,
    limit: Tokens,
}

fn expand(mut item: ItemTrait) -> Result<Tokens> {
    let rpcs = item
        .items
        .iter()
        .map(|entry| match entry {
            TraitItem::Fn(function) => Rpc::parse(function),
            other => Err(Error::new_spanned(other, "`#[agent_rpc]` traits hold only methods")),
        })
        .collect::<Result<Vec<_>>>()?;

    item.items = rpcs.iter().map(Rpc::handler).collect::<Result<_>>()?;

    let variants = rpcs.iter().map(|rpc| &rpc.variant);
    let client = rpcs.iter().map(Rpc::client);
    let arms = rpcs.iter().map(Rpc::arm);
    let name = &item.ident;
    let vis = &item.vis;

    Ok(quote! {
        /// What a stream says it is in its `Open` frame.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, ::serde::Serialize, ::serde::Deserialize)]
        #[serde(rename_all = "snake_case")]
        #vis enum StreamKind {
            /// The connection's own stream, not a call.
            Control,
            #(#variants,)*
            /// One a newer panel has and this build does not know.
            #[serde(other)]
            Unknown,
        }

        #item

        /// How a host reads each shape of call and answers it.
        #vis trait HostCall: Send + Sized {
            fn unary<Q, R, F>(self, work: impl FnOnce(Q) -> F + Send) -> impl ::std::future::Future<Output = ()> + Send
            where
                Q: ::serde::de::DeserializeOwned + crate::wire::Body + Send,
                R: ::serde::Serialize + crate::wire::Body + Send + Sync,
                F: ::std::future::Future<Output = Result<R, Status>> + Send;

            fn stream<Q, R, F>(self, work: impl FnOnce(Q) -> F + Send) -> impl ::std::future::Future<Output = ()> + Send
            where
                Q: ::serde::de::DeserializeOwned + crate::wire::Body + Send,
                R: ::serde::Serialize + crate::wire::Body + Send + Sync,
                F: ::std::future::Future<Output = Result<crate::wire::Out<R>, Status>> + Send;

            fn upload<Q, R, F>(
                self,
                work: impl FnOnce(Q, crate::wire::Out<Vec<u8>>) -> F + Send,
            ) -> impl ::std::future::Future<Output = ()> + Send
            where
                Q: ::serde::de::DeserializeOwned + Send,
                R: ::serde::Serialize + crate::wire::Body + Send + Sync,
                F: ::std::future::Future<Output = Result<R, Status>> + Send;

            fn bidi<Q, T, F>(
                self,
                work: impl FnOnce(Q, crate::wire::Inbound<T>) -> F + Send,
            ) -> impl ::std::future::Future<Output = ()> + Send
            where
                Q: ::serde::de::DeserializeOwned + Send,
                T: ::serde::Serialize + ::serde::de::DeserializeOwned + crate::wire::Body + Send + Sync + 'static,
                F: ::std::future::Future<Output = Result<crate::wire::Out<T>, Status>> + Send;
        }

        /// Runs the call `kind` names on `host`; a kind that names none gives `call` back.
        // Not an `async fn`: `Send` has to be proven here, where the handler futures are known.
        #vis fn dispatch<'a, H: #name, C: HostCall + 'a>(
            kind: StreamKind,
            host: &'a H,
            call: C,
        ) -> impl ::std::future::Future<Output = Result<(), C>> + Send + 'a {
            async move {
                match kind {
                    #(#arms)*
                    StreamKind::Control | StreamKind::Unknown => return Err(call),
                }
                Ok(())
            }
        }

        impl crate::client::AgentClient {
            #(#client)*
        }
    })
}

impl Rpc {
    fn parse(function: &TraitItemFn) -> Result<Self> {
        let signature = &function.sig;
        let invalid = |message: &str| Error::new_spanned(signature, message);
        if signature.asyncness.is_none() || function.default.is_some() || !signature.generics.params.is_empty() {
            return Err(invalid("expected a plain `async fn` without a body"));
        }

        let mut inputs = signature.inputs.iter();
        match inputs.next() {
            Some(FnArg::Receiver(receiver)) if receiver.reference.is_some() && receiver.mutability.is_none() => {}
            _ => return Err(invalid("expected `&self`")),
        }
        let request = match inputs.next() {
            None => None,
            Some(FnArg::Typed(argument)) => match &*argument.pat {
                Pat::Ident(pattern) => Some((pattern.ident.clone(), (*argument.ty).clone())),
                _ => return Err(invalid("the request needs a plain name")),
            },
            Some(FnArg::Receiver(_)) => return Err(invalid("unexpected receiver")),
        };
        if inputs.next().is_some() {
            return Err(invalid("a unary call takes at most one request"));
        }

        let ReturnType::Type(_, output) = &signature.output else {
            return Err(invalid("expected `-> Result<_, Status>`"));
        };
        let reply = ok_type(output).ok_or_else(|| invalid("expected `-> Result<_, Status>`"))?;

        let mut docs = Vec::new();
        let mut variant = format_ident!("{}", pascal_case(&signature.ident.to_string()));
        let mut shape = Shape::Unary;
        let mut limit = None;
        for attribute in &function.attrs {
            if attribute.path().is_ident("doc") {
                docs.push(attribute.clone());
            } else if attribute.path().is_ident("rpc") {
                attribute.parse_nested_meta(|meta| {
                    let declared = [
                        ("stream", Shape::Stream),
                        ("upload", Shape::Upload),
                        ("bidi", Shape::Bidi),
                    ]
                    .into_iter()
                    .find(|(word, _)| meta.path.is_ident(word));
                    if let Some((_, declared)) = declared {
                        if shape != Shape::Unary {
                            return Err(meta.error("a call has one shape"));
                        }
                        shape = declared;
                    } else if meta.path.is_ident("limit") {
                        let value: Expr = meta.value()?.parse()?;
                        limit = Some(value);
                    } else if meta.path.is_ident("name") {
                        variant = meta.value()?.parse::<LitStr>()?.parse()?;
                    } else {
                        return Err(meta.error("expected `stream`, `upload`, `bidi`, `limit` or `name`"));
                    }
                    Ok(())
                })?;
            } else {
                return Err(Error::new_spanned(attribute, "unsupported attribute"));
            }
        }

        if limit.is_some() && shape != Shape::Unary {
            return Err(invalid("only a unary call sets `limit`"));
        }
        if request.is_none() && matches!(shape, Shape::Upload | Shape::Bidi) {
            return Err(invalid("this call needs a header to open with"));
        }
        let limit = limit.map_or_else(|| quote!(crate::codec::MAX_MESSAGE_LEN), |value| quote!(#value));

        Ok(Self {
            shape,
            docs,
            method: signature.ident.clone(),
            variant,
            request,
            reply,
            limit,
        })
    }

    /// The trait method, with the `Send` bound a spawned call needs.
    fn handler(&self) -> Result<TraitItem> {
        let Self {
            docs, method, reply, ..
        } = self;
        let argument = self.argument();
        let (extra, output) = match self.shape {
            Shape::Unary => (None, quote!(#reply)),
            Shape::Stream => (None, quote!(crate::wire::Out<#reply>)),
            Shape::Upload => (Some(quote!(, data: crate::wire::Out<Vec<u8>>)), quote!(#reply)),
            Shape::Bidi => (
                Some(quote!(, input: crate::wire::Inbound<#reply>)),
                quote!(crate::wire::Out<#reply>),
            ),
        };
        syn::parse2(quote! {
            #(#docs)*
            fn #method(&self #argument #extra) -> impl ::std::future::Future<Output = Result<#output, Status>> + Send;
        })
    }

    fn client(&self) -> Tokens {
        let Self {
            docs,
            method,
            variant,
            reply,
            limit,
            ..
        } = self;
        let argument = self.argument();
        let request = match &self.request {
            Some((name, _)) => quote!(&#name),
            None => quote!(&()),
        };
        let streaming = quote!(crate::client::Streaming<#reply>);
        let (extra, output, body) = match self.shape {
            Shape::Unary => (
                None,
                quote!(#reply),
                quote!(self.unary(StreamKind::#variant, #request, #limit)),
            ),
            Shape::Stream => (None, streaming, quote!(self.streaming(StreamKind::#variant, #request))),
            Shape::Upload => (
                Some(quote!(, bytes: &[u8])),
                quote!(#reply),
                quote!(self.upload(StreamKind::#variant, #request, bytes)),
            ),
            Shape::Bidi => (
                Some(quote!(, input: ::tokio::sync::mpsc::Receiver<#reply>)),
                streaming,
                quote!(self.bidi(StreamKind::#variant, #request, input)),
            ),
        };
        quote! {
            #(#docs)*
            pub async fn #method(&self #argument #extra) -> Result<#output, Status> {
                #body.await
            }
        }
    }

    fn arm(&self) -> Tokens {
        let Self {
            method, variant, reply, ..
        } = self;
        let kind = match &self.request {
            Some((_, kind)) => quote!(#kind),
            None => quote!(()),
        };
        let work = match (self.shape, &self.request) {
            (Shape::Upload, _) => quote!(|header: #kind, data| host.#method(header, data)),
            (Shape::Bidi, _) => quote!(|open: #kind, input| host.#method(open, input)),
            (_, Some(_)) => quote!(|request: #kind| host.#method(request)),
            (_, None) => quote!(|(): ()| host.#method()),
        };
        let shape = format_ident!(
            "{}",
            match self.shape {
                Shape::Unary => "unary",
                Shape::Stream => "stream",
                Shape::Upload => "upload",
                Shape::Bidi => "bidi",
            }
        );
        quote!(StreamKind::#variant => call.#shape::<#kind, #reply, _>(#work).await,)
    }

    fn argument(&self) -> Option<Tokens> {
        self.request.as_ref().map(|(name, kind)| quote!(, #name: #kind))
    }
}

fn ok_type(output: &Type) -> Option<Type> {
    let Type::Path(path) = output else { return None };
    let last = path.path.segments.last().filter(|segment| segment.ident == "Result")?;
    let PathArguments::AngleBracketed(arguments) = &last.arguments else {
        return None;
    };
    match arguments.args.first()? {
        GenericArgument::Type(reply) => Some(reply.clone()),
        _ => None,
    }
}

fn pascal_case(name: &str) -> String {
    name.split('_')
        .flat_map(|word| {
            let mut letters = word.chars();
            letters
                .next()
                .map(|first| first.to_ascii_uppercase())
                .into_iter()
                .chain(letters)
        })
        .collect()
}
