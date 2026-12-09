//! Expansion of `minigun::conj!`, invoked via `$crate::__conj!($crate; ...)`.
//!
//! Parsing in a proc macro gives O(1) macro recursion depth regardless of how
//! many specifications appear in a single `conj![...]`, while forwarding
//! outer attributes (such as `#[cfg(...)]`) onto each entry and preserving
//! `$crate` hygiene.

use proc_macro2::{Span, TokenStream, TokenTree};
use quote::{quote, quote_spanned};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned as _;
use syn::{Attribute, Expr, Ident, Token};

struct Entry {
    attrs: Vec<Attribute>,
    expr: Expr,
}

impl Parse for Entry {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let attrs = input.call(Attribute::parse_outer)?;
        let expr: Expr = input.parse()?;
        Ok(Entry { attrs, expr })
    }
}

struct Input {
    crate_path: TokenStream,
    entries: Punctuated<Entry, Token![,]>,
}

impl Parse for Input {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut crate_path = TokenStream::new();
        while !input.peek(Token![;]) {
            if input.is_empty() {
                return Err(input.error("expected `;` after crate path"));
            }
            let tt: TokenTree = input.parse()?;
            crate_path.extend(std::iter::once(tt));
        }
        let _: Token![;] = input.parse()?;
        let entries = Punctuated::parse_terminated(input)?;
        Ok(Input {
            crate_path,
            entries,
        })
    }
}

pub(crate) fn expand(input: TokenStream) -> syn::Result<TokenStream> {
    let Input {
        crate_path,
        entries,
    } = syn::parse2(input)?;
    if entries.is_empty() {
        return Ok(quote! {
            #crate_path::specify::conj(
                ::core::iter::empty::<#crate_path::specify::Spec>()
            )
        });
    }
    let specs = Ident::new("__minigun_specs", Span::mixed_site());
    let pushes = entries.into_iter().map(|Entry { attrs, expr }| {
        let converted = quote_spanned! {expr.span()=>
            #crate_path::specify::Spec::from(#expr)
        };
        quote! {
            #(#attrs)*
            #specs.push(#converted);
        }
    });
    Ok(quote! {{
        #[allow(unused_mut)]
        let mut #specs =
            ::std::vec::Vec::<#crate_path::specify::Spec>::new();
        #(#pushes)*
        #crate_path::specify::conj(#specs)
    }})
}

#[cfg(test)]
mod tests {
    use quote::quote;

    use super::expand;

    #[test]
    fn expands_empty_plain_and_multi_attribute_entries() {
        let empty = expand(quote!(::minigun;)).unwrap().to_string();
        assert!(empty.contains("empty"));

        let out = expand(quote!(
            ::minigun;
            a(),
            #[cfg(feature = "jiff")]
            #[allow(unused)]
            b(),
        ))
        .unwrap()
        .to_string();
        assert!(out.contains("Spec :: from (a ())"));
        assert!(out.contains("# [cfg (feature = \"jiff\")]"));
        assert!(out.contains("# [allow (unused)]"));
        assert!(out.contains("Spec :: from (b ())"));
    }

    #[test]
    fn handles_hundreds_of_entries_without_recursion() {
        let mut items = Vec::new();
        for i in 0..200usize {
            let ident = quote::format_ident!("p{i}");
            items.push(quote!(#ident()));
        }
        let out = expand(quote!(::minigun; #(#items),*)).unwrap().to_string();
        assert!(out.contains("p0 ()"));
        assert!(out.contains("p199 ()"));
    }
}
