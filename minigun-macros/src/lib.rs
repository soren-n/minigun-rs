//! Procedural macros for [minigun](https://github.com/soren-n/minigun-rs).
//!
//! Use them through the `minigun` crate, which re-exports them and
//! documents them with examples: its expansions name `::minigun` paths.

use proc_macro::TokenStream;
use syn::{DeriveInput, ItemFn, parse_macro_input};

mod derive;
mod prop;

/// Turns a law, written as a function of its arguments, into a function
/// returning a `minigun::Spec`. Documented, with examples, as
/// `minigun::prop`.
#[proc_macro_attribute]
pub fn prop(args: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(args as prop::Args);
    let item = parse_macro_input!(item as ItemFn);
    prop::expand(args, item)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derives `minigun::Generate`: a struct's or enum's default generator,
/// drawn from its fields' generators. Documented, with examples, as
/// `minigun::Generate`.
#[proc_macro_derive(Generate, attributes(generate))]
pub fn derive_generate(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    derive::expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
