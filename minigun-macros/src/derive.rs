//! `#[derive(Generate)]`: a type's default generator from its fields.
//!
//! A struct draws its fields as a tuple (nested past twelve fields) and
//! builds itself from them; an enum draws a variant with `choice`, or
//! with `weighted_choice` when a variant declares a weight, then draws
//! that variant's fields. The generator is built through
//! `::minigun::generate::derived`, which ties the knot of a type that
//! contains itself.
//!
//! Helper attributes:
//! - `#[generate(with = expr)]` on a field: draw it from `expr`, a
//!   generator of the field's type, instead of from its type's default.
//! - `#[generate(weight = n)]` on a variant: draw it with weight `n`, an
//!   integer literal; variants without one weigh 1.

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::spanned::Spanned;
use syn::{
    Attribute, Data, DeriveInput, Expr, Fields, GenericParam, Ident, LitInt,
};

/// The largest tuple `tuples` combines.
const MAX_TUPLE: usize = 12;

/// What a `#[generate(...)]` attribute says.
#[derive(Default)]
struct Options {
    with: Option<Expr>,
    weight: Option<(u64, Span)>,
}

/// The options the `#[generate(...)]` attributes among `attrs` give.
fn options(attrs: &[Attribute]) -> syn::Result<Options> {
    let mut options = Options::default();
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("generate")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("with") {
                if options.with.is_some() {
                    return Err(meta.error("`with` is given twice"));
                }
                options.with = Some(meta.value()?.parse()?);
            } else if meta.path.is_ident("weight") {
                if options.weight.is_some() {
                    return Err(meta.error("`weight` is given twice"));
                }
                let weight: LitInt = meta.value()?.parse()?;
                options.weight = Some((weight.base10_parse()?, weight.span()));
            } else {
                return Err(meta.error(
                    "expected `with = generator` (on a field) or \
                     `weight = n` (on a variant)",
                ));
            }
            Ok(())
        })?;
    }
    Ok(options)
}

/// Refuses options that do not belong where they are.
fn refuse(
    options: &Options,
    with: Option<&str>,
    weight: Option<&str>,
) -> syn::Result<()> {
    if let (Some(expr), Some(message)) = (&options.with, with) {
        return Err(syn::Error::new(expr.span(), message));
    }
    if let (Some((_, span)), Some(message)) = (options.weight, weight) {
        return Err(syn::Error::new(span, message));
    }
    Ok(())
}

/// The expansion of `#[derive(Generate)]` on `input`.
pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    refuse(
        &options(&input.attrs)?,
        Some("`with` belongs on a field"),
        Some("`weight` belongs on a variant of an enum"),
    )?;
    let name = &input.ident;
    let mut generics = input.generics.clone();
    for param in &generics.params {
        if let GenericParam::Lifetime(lifetime) = param {
            return Err(syn::Error::new(
                lifetime.span(),
                "a generated type owns its values: `Generate` is for \
                 types without lifetime parameters",
            ));
        }
    }
    let types: Vec<Ident> = generics
        .type_params()
        .map(|param| param.ident.clone())
        .collect();
    let clauses = generics.make_where_clause();
    for ty in &types {
        clauses
            .predicates
            .push(syn::parse_quote!(#ty: ::minigun::Generate));
    }
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();

    let body = match &input.data {
        Data::Struct(data) => construct(quote!(Self), &data.fields)?,
        Data::Enum(data) => {
            if data.variants.is_empty() {
                return Err(syn::Error::new(
                    name.span(),
                    "an enum without variants has no values to generate",
                ));
            }
            let mut weighted = Vec::new();
            let mut any_weight = false;
            for variant in &data.variants {
                let options = options(&variant.attrs)?;
                refuse(&options, Some("`with` belongs on a field"), None)?;
                any_weight |= options.weight.is_some();
                let ident = &variant.ident;
                weighted.push((
                    options.weight.map_or(1, |(weight, _)| weight),
                    construct(quote!(Self::#ident), &variant.fields)?,
                ));
            }
            if weighted
                .iter()
                .try_fold(0u64, |total, (weight, _)| total.checked_add(*weight))
                .is_none()
            {
                return Err(syn::Error::new(
                    name.span(),
                    "the variants' weights add up to more than u64::MAX",
                ));
            }
            if weighted.iter().all(|(weight, _)| *weight == 0) {
                return Err(syn::Error::new(
                    name.span(),
                    "every variant has weight 0; give one a positive weight",
                ));
            }
            if let [(_, only)] = &weighted[..] {
                only.clone()
            } else if any_weight {
                let pairs = weighted
                    .iter()
                    .map(|(weight, generator)| quote!((#weight, #generator)));
                quote! {
                    ::minigun::generate::weighted_choice(
                        ::std::vec![#(#pairs),*]
                    )
                }
            } else {
                let generators = weighted.iter().map(|(_, g)| g);
                quote! {
                    ::minigun::generate::choice(::std::vec![#(#generators),*])
                }
            }
        }
        Data::Union(data) => {
            return Err(syn::Error::new(
                data.union_token.span(),
                "`Generate` cannot be derived for a union",
            ));
        }
    };

    Ok(quote! {
        impl #impl_generics ::minigun::Generate for #name #ty_generics
        #where_clause
        {
            fn generator() -> ::minigun::Generator<Self> {
                ::minigun::generate::derived::<Self>(|| #body)
            }
        }
    })
}

/// A generator of `path` built from `fields`: unit, tuple or named.
fn construct(path: TokenStream, fields: &Fields) -> syn::Result<TokenStream> {
    let mut generators = Vec::new();
    let mut bindings = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        let options = options(&field.attrs)?;
        refuse(&options, None, Some("`weight` belongs on a variant"))?;
        let ty = &field.ty;
        generators.push(options.with.map_or_else(
            || {
                quote_spanned! {ty.span()=>
                    <#ty as ::minigun::Generate>::generator()
                }
            },
            // Typed where it is written, so a generator of the wrong
            // type is reported at the generator.
            |with| {
                quote_spanned! {with.span()=> {
                    let generator: ::minigun::Generator<#ty> = #with;
                    generator
                }}
            },
        ));
        bindings.push(format_ident!(
            "__minigun_field_{}",
            index,
            span = Span::mixed_site()
        ));
    }
    let value = match fields {
        Fields::Unit => path,
        Fields::Unnamed(_) => quote!(#path(#(#bindings),*)),
        Fields::Named(named) => {
            let idents = named.named.iter().map(|field| &field.ident);
            quote!(#path { #(#idents: #bindings),* })
        }
    };
    Ok(match generators.len() {
        0 => quote!(::minigun::generate::constant(#value)),
        1 => {
            let (generator, binding) = (&generators[0], &bindings[0]);
            quote!(#generator.map(|#binding| #value))
        }
        _ => {
            let (generator, pattern) = nest(&generators, &bindings);
            quote!(#generator.map(|#pattern| #value))
        }
    })
}

/// A tuple generator of several generators and the pattern of its
/// values: flat up to twelve, the last of twelve nesting the rest.
fn nest(
    generators: &[TokenStream],
    bindings: &[Ident],
) -> (TokenStream, TokenStream) {
    if generators.len() <= MAX_TUPLE {
        return (
            quote!(::minigun::generate::tuples((#(#generators,)*))),
            quote!((#(#bindings,)*)),
        );
    }
    let split = MAX_TUPLE - 1;
    let (generator, pattern) = nest(&generators[split..], &bindings[split..]);
    let (generators, bindings) = (&generators[..split], &bindings[..split]);
    (
        quote!(::minigun::generate::tuples((#(#generators,)* #generator,))),
        quote!((#(#bindings,)* #pattern,)),
    )
}

#[cfg(test)]
mod tests {
    use super::expand;

    /// The error message of deriving for `item`.
    fn error(item: &str) -> String {
        match expand(&syn::parse_str(item).expect("an item")) {
            Ok(tokens) => panic!("expected an error, got {tokens}"),
            Err(error) => error.to_string(),
        }
    }

    /// The expansion for `item`, without spaces.
    fn expansion(item: &str) -> String {
        expand(&syn::parse_str(item).expect("an item"))
            .expect("an expansion")
            .to_string()
            .replace(' ', "")
    }

    #[test]
    fn refuses_what_cannot_be_generated() {
        assert!(error("enum E {}").contains("without variants"));
        assert!(error("union U { a: u8 }").contains("union"));
        assert!(error("struct S<'a>(&'a u8);").contains("lifetime"));
        assert!(
            error("enum E { #[generate(weight = 0)] A }").contains("weight 0")
        );
        assert!(
            error("struct S(#[generate(weight = 2)] u8);")
                .contains("on a variant")
        );
        assert!(
            error("enum E { #[generate(with = g())] A }")
                .contains("on a field")
        );
        assert!(error("#[generate(weight = 1)] struct S;").contains("variant"));
        assert!(
            error("struct S(#[generate(with = a(), with = b())] u8);")
                .contains("twice")
        );
        assert!(
            error("struct S(#[generate(depth = 3)] u8);").contains("expected")
        );
        assert!(
            error("enum E { #[generate(weight = 18446744073709551615)] A, B }")
                .contains("u64::MAX")
        );
    }

    #[test]
    fn builds_structs_from_their_fields() {
        assert!(expansion("struct S;").contains("constant(Self)"));
        let named =
            expansion("struct S { a: u8, #[generate(with = g())] b: bool }");
        assert!(named.contains(
            "tuples((<u8as::minigun::Generate>::generator(),{letgenerator:::minigun::Generator<bool>=g();generator},))"
        ));
        assert!(
            named.contains("Self{a:__minigun_field_0,b:__minigun_field_1}")
        );
        let single = expansion("struct S(u8);");
        assert!(
            single.contains(".map(|__minigun_field_0|Self(__minigun_field_0))")
        );
    }

    #[test]
    fn nests_tuples_past_twelve_fields() {
        let fields = vec!["u8"; 14].join(", ");
        let expanded = expansion(&format!("struct S({fields});"));
        assert_eq!(expanded.matches("tuples(").count(), 2);
        assert!(expanded.contains("__minigun_field_10,(__minigun_field_11"));
    }

    #[test]
    fn chooses_variants_by_weight() {
        let even = expansion("enum E { A, B(u8) }");
        assert!(even.contains(
            "choice(::std::vec![::minigun::generate::constant(Self::A)"
        ));
        let weighted = expansion("enum E { #[generate(weight = 3)] A, B }");
        assert!(weighted.contains("weighted_choice"));
        assert!(weighted.contains("(3u64,"));
        assert!(weighted.contains("(1u64,"));
        let generic = expansion("enum L<T> { Nil, Cons(T, Box<L<T>>) }");
        assert!(generic.contains("whereT:::minigun::Generate"));
    }
}
