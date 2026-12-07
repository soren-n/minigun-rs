//! Procedural macros for [minigun](https://github.com/soren-n/minigun-rs).
//!
//! Use them through the `minigun` crate, which re-exports them and
//! documents them with examples: its expansions name `::minigun` paths.

use proc_macro::TokenStream;
use syn::{ItemFn, parse_macro_input};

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
