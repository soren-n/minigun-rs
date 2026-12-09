//! `#[prop]`: a law written as a function of its arguments.
//!
//! ```text
//! #[prop("desc", xs = vecs(ints()), attempts = 20)]
//! fn name(xs: Vec<i64>, y: &str) -> bool { body }
//! ```
//!
//! expands to
//!
//! ```text
//! #[must_use]
//! fn name() -> ::minigun::Spec {
//!     fn name(xs: Vec<i64>, y: &str) -> bool { body }
//!     let generator = ::minigun::generate::tuples((
//!         vecs(ints()),
//!         <String as ::minigun::Generate>::generator(),
//!     ));
//!     let prop = ::minigun::specify::named_prop(
//!         "desc",
//!         generator,
//!         |(a0, a1)| vec![Argument::new("xs", a0), Argument::new("y", a1)],
//!         |(a0, a1)| name(a0, &a1),
//!     );
//!     ::minigun::Spec::from(prop.attempts(20))
//! }
//! ```
//!
//! The second closure renders a counterexample's arguments by parameter
//! name, from a reference to the drawn value; a law without parameters
//! is built with `::minigun::prop` and names nothing.
//!
//! The inner function keeps the signature and body as written, so
//! patterns, `mut` bindings and the return type work as in any function;
//! it shadows the outer one inside the body.

use proc_macro2::{Span, TokenStream};
use quote::{ToTokens, format_ident, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{
    Attribute, Expr, FnArg, Ident, ItemFn, LitStr, Pat, Token, Type, TypePath,
};

/// The most parameters a property takes: the arity of the largest tuple
/// `tuples` combines.
const MAX_PARAMETERS: usize = 12;

/// The attribute's arguments: a description, then named generators,
/// `attempts`, and (for `async fn`) `runner`, in any order.
pub(crate) struct Args {
    desc: LitStr,
    overrides: Vec<(Ident, Expr)>,
    attempts: Option<Expr>,
    runner: Option<(Span, Expr)>,
}

impl Parse for Args {
    fn parse(input: ParseStream) -> syn::Result<Args> {
        if input.is_empty() {
            return Err(input.error(
                "expected the property's description: #[prop(\"...\")]",
            ));
        }
        let desc: LitStr = input.parse().map_err(|error| {
            syn::Error::new(
                error.span(),
                "expected the property's description, a string literal",
            )
        })?;
        let mut overrides: Vec<(Ident, Expr)> = Vec::new();
        let mut attempts = None;
        let mut runner = None;
        while !input.is_empty() {
            input.parse::<Token![,]>()?;
            if input.is_empty() {
                break;
            }
            let name: Ident = input.parse()?;
            input.parse::<Token![=]>()?;
            let value: Expr = input.parse()?;
            if name == "attempts" {
                if attempts.is_some() {
                    return Err(syn::Error::new(
                        name.span(),
                        "`attempts` is given twice",
                    ));
                }
                attempts = Some(value);
            } else if name == "runner" {
                if runner.is_some() {
                    return Err(syn::Error::new(
                        name.span(),
                        "`runner` is given twice",
                    ));
                }
                runner = Some((name.span(), value));
            } else {
                if overrides.iter().any(|(other, _)| *other == name) {
                    return Err(syn::Error::new(
                        name.span(),
                        format!("the generator of `{name}` is given twice"),
                    ));
                }
                overrides.push((name, value));
            }
        }
        Ok(Args {
            desc,
            overrides,
            attempts,
            runner,
        })
    }
}

/// A parameter's name as a report shows it: the identifier (`x` for
/// `&x`), `_` and its position for a wildcard, or the pattern's text.
fn parameter_name(pat: &Pat, index: usize) -> String {
    match pat {
        Pat::Ident(pat) => pat.ident.unraw().to_string(),
        Pat::Reference(reference) => parameter_name(&reference.pat, index),
        Pat::Wild(_) => format!("_{index}"),
        pat => pat.to_token_stream().to_string().replace("& ", "&"),
    }
}

/// The parameters' names made unique, for a report keyed by name: a name
/// given before is followed by its position, as `_` is.
fn unique_names(names: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    names
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            if seen.insert(name.clone()) {
                name
            } else {
                let unique = format!("{name}_{index}");
                seen.insert(unique.clone());
                unique
            }
        })
        .collect()
}

/// The property's construction: with the arguments rendered by name from
/// a reference to the drawn value, or, for a law without parameters,
/// none.
fn property(
    desc: &LitStr,
    generator: &TokenStream,
    law: &TokenStream,
    pattern: &TokenStream,
    bindings: &[Ident],
    names: &[(String, Span)],
) -> TokenStream {
    if bindings.is_empty() {
        return quote!(::minigun::prop(#desc, #generator, #law));
    }
    // Spanned at the parameter's type, where a missing `Debug` is
    // reported.
    let rendered = bindings.iter().zip(names).map(|(binding, (name, span))| {
        quote_spanned! {*span=>
            ::minigun::search::Argument::new(#name, #binding)
        }
    });
    quote! {
        ::minigun::specify::named_prop(
            #desc,
            #generator,
            |#pattern| ::std::vec![#(#rendered),*],
            #law,
        )
    }
}

/// Peel transparent `Expr::Group` / unattributed `Expr::Paren` wrappers (such
/// as those introduced when forwarding `$r:expr` from `macro_rules!`).
fn unwrap_expr(mut expr: Expr) -> Expr {
    loop {
        match expr {
            Expr::Group(group) => expr = *group.expr,
            Expr::Paren(paren) if paren.attrs.is_empty() => expr = *paren.expr,
            other => return other,
        }
    }
}

/// The law closure (or bare function path for a single owned sync parameter).
fn law_expr(
    name: &Ident,
    pattern: &TokenStream,
    arguments: &[TokenStream],
    any_borrowed: bool,
    is_async: bool,
    runner: Option<(Span, Expr)>,
) -> TokenStream {
    if is_async {
        if let Some((_, runner_expr)) = runner {
            match unwrap_expr(runner_expr) {
                Expr::Path(path) => quote_spanned! {path.span()=>
                    |#pattern| #path(#name(#(#arguments),*))
                },
                Expr::Closure(mut closure) => {
                    let span = closure.span();
                    let capture = closure.capture.take();
                    quote_spanned! {span=>
                        #capture |#pattern| {
                            #[allow(clippy::redundant_closure_call)]
                            (#closure)(#name(#(#arguments),*))
                        }
                    }
                }
                other => quote_spanned! {other.span()=> {
                    let __minigun_runner = #other;
                    move |#pattern| __minigun_runner(#name(#(#arguments),*))
                }},
            }
        } else {
            quote!(|#pattern| ::minigun::block_on(#name(#(#arguments),*)))
        }
    } else if arguments.len() == 1 && !any_borrowed {
        quote!(#name)
    } else {
        quote!(|#pattern| #name(#(#arguments),*))
    }
}

/// Combine parameter generators and bindings into a unit, single, or tuple form.
fn tuple_shape(
    generators: &[TokenStream],
    bindings: &[Ident],
) -> (TokenStream, TokenStream) {
    match generators.len() {
        0 => (quote!(::minigun::generate::constant(())), quote!(())),
        1 => (quote!(#(#generators)*), quote!(#(#bindings)*)),
        _ => (
            quote!(::minigun::generate::tuples((#(#generators,)*))),
            quote!((#(#bindings,)*)),
        ),
    }
}

/// The expansion of `#[prop(args)] item`.
pub(crate) fn expand(args: Args, item: ItemFn) -> syn::Result<TokenStream> {
    let Args {
        desc,
        mut overrides,
        attempts,
        runner,
    } = args;
    let ItemFn {
        attrs,
        vis,
        sig,
        block,
    } = item;
    reject_unsupported(&attrs, &sig, runner.as_ref().map(|(span, _)| *span))?;
    let name = &sig.ident;

    let mut generators = Vec::new();
    let mut bindings = Vec::new();
    let mut arguments = Vec::new();
    // Each parameter's name as a report shows it, and its type's span.
    let mut names = Vec::new();
    let mut spans = Vec::new();
    let mut patterns = false;
    let mut any_borrowed = false;
    for (index, input) in sig.inputs.iter().enumerate() {
        let FnArg::Typed(parameter) = input else {
            unreachable!("receivers are rejected above");
        };
        let (owned, borrowed) = owned_type(&parameter.ty)?;
        names.push(parameter_name(&parameter.pat, index));
        spans.push(parameter.ty.span());
        let overridden = if let Pat::Ident(pat) = &*parameter.pat {
            overrides
                .iter()
                .position(|(other, _)| *other == pat.ident)
                .map(|at| overrides.remove(at).1)
        } else {
            patterns = true;
            None
        };
        generators.push(overridden.map_or_else(
            || {
                quote_spanned! {parameter.ty.span()=>
                    <#owned as ::minigun::Generate>::generator()
                }
            },
            // Typed where it is written, so a generator of the wrong
            // type is reported at the generator.
            |generator| {
                quote_spanned! {generator.span()=> {
                    let generator: ::minigun::Generator<#owned> = #generator;
                    generator
                }}
            },
        ));
        let binding = format_ident!(
            "__minigun_argument_{}",
            index,
            span = Span::mixed_site()
        );
        any_borrowed |= borrowed;
        arguments.push(if borrowed {
            quote!(&#binding)
        } else {
            quote!(#binding)
        });
        bindings.push(binding);
    }
    reject_unknown(&overrides, name, patterns)?;

    let (generator, pattern) = tuple_shape(&generators, &bindings);
    let law = law_expr(
        name,
        &pattern,
        &arguments,
        any_borrowed,
        sig.asyncness.is_some(),
        runner,
    );
    let names: Vec<(String, Span)> =
        unique_names(names).into_iter().zip(spans).collect();
    let property =
        property(&desc, &generator, &law, &pattern, &bindings, &names);
    let attempts = attempts.map(|attempts| quote!(.attempts(#attempts)));
    // Lint levels apply to both functions, so `allow(dead_code)` reaches
    // the outer one; `expect` only to the body, where it is fulfilled.
    let lints: Vec<&Attribute> =
        attrs.iter().filter(|attr| is_lint(attr)).collect();
    let outer: Vec<&Attribute> = attrs
        .iter()
        .filter(|attr| !attr.path().is_ident("expect"))
        .collect();
    let must_use = (!outer.iter().any(|attr| attr.path().is_ident("must_use")))
        .then(|| quote!(#[must_use]));

    // The outer function takes the span of the name: tokens with the
    // attribute's call-site span count as macro-made, and rustc would not
    // report an unused property.
    Ok(quote_spanned! {name.span()=>
        #(#outer)*
        #must_use
        #vis fn #name() -> ::minigun::Spec {
            // Laws take owned arguments by design.
            #[allow(clippy::needless_pass_by_value)]
            #(#lints)*
            #sig #block
            ::minigun::Spec::from(#property #attempts)
        }
    })
}

/// Rejects a named generator left over after every parameter took its
/// own: it names no parameter, or a parameter written as a pattern.
fn reject_unknown(
    overrides: &[(Ident, Expr)],
    name: &Ident,
    patterns: bool,
) -> syn::Result<()> {
    let Some((unknown, _)) = overrides.first() else {
        return Ok(());
    };
    let message = if patterns {
        format!(
            "`{unknown}` names no parameter of `{name}`; a parameter \
             written as a pattern takes no named generator: name it and \
             destructure it in the body"
        )
    } else {
        format!("`{unknown}` names no parameter of `{name}`")
    };
    Err(syn::Error::new(unknown.span(), message))
}

/// Rejects what a law cannot be: a `#[test]`, a method, or a generic,
/// `const`, `unsafe`, `extern` or variadic function.
fn reject_unsupported(
    attrs: &[Attribute],
    sig: &syn::Signature,
    runner_span: Option<Span>,
) -> syn::Result<()> {
    if let Some(span) = runner_span
        && sig.asyncness.is_none()
    {
        return Err(syn::Error::new(
            span,
            "`runner` is only valid on an `async fn`",
        ));
    }
    if let Some(test) = attrs.iter().find(|attr| attr.path().is_ident("test")) {
        return Err(syn::Error::new(
            test.span(),
            "a property is not a `#[test]`: list it in its module's \
             `conj![...]`, or run it in a test with `minigun::check`",
        ));
    }

    let refuse = |span: Span, what: &str| {
        Err(syn::Error::new(
            span,
            format!("a property cannot be {what}"),
        ))
    };
    if sig.inputs.len() > MAX_PARAMETERS {
        return Err(syn::Error::new(
            sig.inputs.span(),
            format!(
                "a property takes at most {MAX_PARAMETERS} parameters; \
                 combine some into a struct or tuple"
            ),
        ));
    }
    if let Some(token) = &sig.constness {
        return refuse(token.span, "`const`");
    }
    if let Some(token) = &sig.unsafety {
        return refuse(token.span, "`unsafe`");
    }
    if let Some(abi) = &sig.abi {
        return refuse(abi.span(), "`extern`");
    }
    if let Some(variadic) = &sig.variadic {
        return refuse(variadic.span(), "variadic");
    }
    if !sig.generics.params.is_empty() || sig.generics.where_clause.is_some() {
        return refuse(
            sig.generics.span(),
            "generic; give its parameters concrete types",
        );
    }
    for input in &sig.inputs {
        match input {
            FnArg::Receiver(receiver) => {
                return refuse(
                    receiver.span(),
                    "a method; take the value as a parameter",
                );
            }
            FnArg::Typed(parameter) => {
                if let Type::ImplTrait(_) = &*parameter.ty {
                    return refuse(
                        parameter.ty.span(),
                        "generic; give its parameters concrete types",
                    );
                }
            }
        }
    }
    Ok(())
}

/// The type drawn for a parameter of type `ty`, and whether the law
/// borrows it: `&str` draws a `String`, `&[T]` a `Vec<T>` and `&T` a
/// `T`, each passed by reference.
fn owned_type(ty: &Type) -> syn::Result<(TokenStream, bool)> {
    match ty {
        Type::Reference(reference) => {
            if let Some(token) = reference.mutability {
                return Err(syn::Error::new(
                    token.span,
                    "a property parameter cannot be `&mut`; take the \
                     value instead (`mut x: T`)",
                ));
            }
            if let Some(lifetime) = &reference.lifetime
                && lifetime.ident != "_"
            {
                return Err(syn::Error::new(
                    lifetime.span(),
                    "a property parameter borrows a value drawn for each \
                     attempt; leave its lifetime out",
                ));
            }
            let owned = match ungroup(&reference.elem) {
                Type::Path(TypePath { qself: None, path })
                    if path.is_ident("str") =>
                {
                    quote!(::std::string::String)
                }
                Type::Slice(slice) => {
                    let elem = &slice.elem;
                    quote!(::std::vec::Vec<#elem>)
                }
                elem => quote!(#elem),
            };
            Ok((owned, true))
        }
        Type::Group(group) => owned_type(&group.elem),
        Type::Paren(paren) => owned_type(&paren.elem),
        _ => Ok((quote!(#ty), false)),
    }
}

/// The type inside any invisible groups (from `macro_rules!` callers) and
/// parentheses.
fn ungroup(ty: &Type) -> &Type {
    match ty {
        Type::Group(group) => ungroup(&group.elem),
        Type::Paren(paren) => ungroup(&paren.elem),
        _ => ty,
    }
}

/// Whether an attribute sets lint levels, and so belongs on the law's
/// body as well as on the function returning the property.
fn is_lint(attr: &Attribute) -> bool {
    ["allow", "expect", "warn", "deny", "forbid"]
        .iter()
        .any(|lint| attr.path().is_ident(lint))
}

#[cfg(test)]
mod tests {
    use super::{Args, expand};

    /// The error message of expanding `#[prop(args)] item`.
    fn error(args: &str, item: &str) -> String {
        let result = syn::parse_str::<Args>(args).and_then(|args| {
            expand(args, syn::parse_str(item).expect("an item"))
        });
        match result {
            Ok(tokens) => panic!("expected an error, got {tokens}"),
            Err(error) => error.to_string(),
        }
    }

    /// The expansion of `#[prop(args)] item`, without spaces.
    fn expansion(args: &str, item: &str) -> String {
        let args = syn::parse_str::<Args>(args).expect("arguments");
        let item = syn::parse_str(item).expect("an item");
        expand(args, item)
            .expect("an expansion")
            .to_string()
            .replace(' ', "")
    }

    #[test]
    fn refuses_bad_arguments() {
        assert!(error("", "fn f() {}").contains("description"));
        assert!(error("x = ints()", "fn f(x: i32) {}").contains("string"));
        assert!(
            error(r#""d", x = a(), x = b()"#, "fn f(x: i32) {}")
                .contains("given twice")
        );
        assert!(
            error(r#""d", attempts = 1, attempts = 2"#, "fn f() {}")
                .contains("given twice")
        );
        assert!(
            error(r#""d", runner = a, runner = b"#, "async fn f() {}")
                .contains("given twice")
        );
        assert!(
            error(r#""d", runner = a"#, "fn f() {}")
                .contains("only valid on an `async fn`")
        );
        assert_eq!(
            error(r#""d", y = ints()"#, "fn f(x: i32) {}"),
            "`y` names no parameter of `f`"
        );
        assert!(
            error(r#""d", a = ints()"#, "fn f((a, b): (i32, i32)) {}")
                .contains("pattern")
        );
    }

    #[test]
    fn refuses_unsupported_functions() {
        for (item, what) in [
            ("const fn f() {}", "`const`"),
            ("unsafe fn f() {}", "`unsafe`"),
            (r#"extern "C" fn f() {}"#, "`extern`"),
            ("fn f<T>(x: T) {}", "generic"),
            ("fn f(x: impl Clone) {}", "generic"),
            ("fn f(&self) {}", "a method"),
            ("fn f(x: &mut i32) {}", "`&mut`"),
            ("fn f(s: &'static str) {}", "lifetime"),
            ("#[test]\nfn f() {}", "`#[test]`"),
        ] {
            assert!(error(r#""d""#, item).contains(what), "{item}");
        }
        let many = (0..13).map(|i| format!("x{i}: u8")).collect::<Vec<_>>();
        let item = format!("fn f({}) {{}}", many.join(", "));
        assert!(error(r#""d""#, &item).contains("at most 12"));
    }

    #[test]
    fn draws_owned_types_for_borrows() {
        let expanded =
            expansion(r#""d""#, "fn f(s: &str, xs: &[u8], x: &i32) {}");
        assert!(
            expanded.contains("<::std::string::Stringas::minigun::Generate>")
        );
        assert!(
            expanded.contains("<::std::vec::Vec<u8>as::minigun::Generate>")
        );
        assert!(expanded.contains("<i32as::minigun::Generate>"));
        assert!(expanded.contains(
            "f(&__minigun_argument_0,&__minigun_argument_1,&__minigun_argument_2)"
        ));
    }

    #[test]
    fn uses_overrides_and_attempts() {
        let expanded =
            expansion(r#""d", attempts = 7, y = g()"#, "fn f(x: u8, y: u8) {}");
        assert!(
            expanded.contains(
                "tuples((<u8as::minigun::Generate>::generator(),{letgenerator:::minigun::Generator<u8>=g();generator},))"
            )
        );
        assert!(expanded.contains(".attempts(7)"));
    }

    #[test]
    fn copies_lint_levels_to_the_body() {
        let expanded = expansion(
            r#""d""#,
            "/// Doc.\n#[allow(unused)]\n#[expect(clippy::x)]\npub fn f() {}",
        );
        let outer = expanded.find("pubfnf()->::minigun::Spec").expect("outer");
        let allows: Vec<usize> = expanded
            .match_indices("#[allow(unused)]")
            .map(|(at, _)| at)
            .collect();
        let expects: Vec<usize> = expanded
            .match_indices("#[expect(clippy::x)]")
            .map(|(at, _)| at)
            .collect();
        assert!(expanded.find("#[must_use]").expect("must_use") < outer);
        assert!(allows.len() == 2 && allows[0] < outer && outer < allows[1]);
        assert!(expects.len() == 1 && outer < expects[0]);
    }

    #[test]
    fn expands_async_fn_with_default_and_custom_runner() {
        let default_runner =
            expansion(r#""d""#, "async fn f(s: &str, x: u8) -> bool { true }");
        assert!(default_runner.contains("asyncfnf(s:&str,x:u8)->bool"));
        assert!(default_runner.contains(
            "::minigun::block_on(f(&__minigun_argument_0,__minigun_argument_1))"
        ));

        let custom_path = expansion(
            r#""d", runner = my_runner"#,
            "async fn f(s: &str) -> bool { true }",
        );
        assert!(custom_path.contains("my_runner(f(&__minigun_argument_0))"));

        let custom_closure = expansion(
            r#""d", runner = (move |fut| my_runner(fut))"#,
            "async fn f(s: &str) -> bool { true }",
        );
        assert!(custom_closure.contains(
            "move|__minigun_argument_0|{#[allow(clippy::redundant_closure_call)](|fut|my_runner(fut))(f(&__minigun_argument_0))}"
        ));

        let custom_expr = expansion(
            r#""d", runner = make_runner()"#,
            "async fn f(x: u8) -> bool { true }",
        );
        assert!(custom_expr.contains("let__minigun_runner=make_runner();"));
        assert!(
            custom_expr.contains("__minigun_runner(f(__minigun_argument_0))")
        );
    }
}
