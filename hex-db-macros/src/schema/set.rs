use proc_macro2::{Delimiter, Group, Span, TokenStream};
use quote::{quote, quote_spanned};

use super::{Header, Set};

/// A set's struct, the check that it names no component twice, and its
/// `SetDef` impl.
pub fn expand(set: &Set) -> TokenStream {
    let Header { attrs, vis, name, .. } = &set.header;
    let components = &set.components;
    let what = format!("the set `{name}`");
    // The tuple's parentheses are the set's, where a non-component lands.
    let mut tuple = Group::new(Delimiter::Parenthesis, quote!(#(#components,)*));
    tuple.set_span(set.paren);
    let keys = quote_spanned!(Span::call_site()=> <#tuple as ::hex_db::ComponentTuple>::KEYS);
    // The check's call sits on the set's name, where a failed check lands.
    let check = quote_spanned!(name.span()=> ::hex_db::__distinct);
    let mut args = Group::new(Delimiter::Parenthesis, quote!(#what, #keys));
    args.set_span(name.span());

    quote! {
        #(#attrs)*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        #vis struct #name;

        // Each component's own check fails at its path.
        const _: () = {
            #(::hex_db::__member::<#components>();)*
            #check #args;
        };

        // SAFETY: the id is that of `KEY`, whose components are
        // `Components::KEYS`.
        unsafe impl ::hex_db::SetDef for #name {
            type Components = #tuple;

            #[inline(always)]
            fn id() -> ::hex_db::SetId {
                static SLOT: ::hex_db::KeySlot = ::hex_db::KeySlot::new();
                static KEY: ::hex_db::SetKey = ::hex_db::SetKey::new(&SLOT, #keys);
                ::hex_db::__inventory::submit! { ::hex_db::Declared::Set(&KEY) }
                KEY.id()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use proc_macro2::{TokenStream, TokenTree};

    /// Each identifier in `tokens` placed in `source`, with the text there.
    fn placed(tokens: TokenStream, source: &str, out: &mut Vec<(String, String)>) {
        for tree in tokens {
            match tree {
                TokenTree::Group(g) => placed(g.stream(), source, out),
                TokenTree::Ident(ident) => {
                    let range = ident.span().byte_range();
                    if !range.is_empty() {
                        out.push((ident.to_string(), source[range].to_string()));
                    }
                }
                _ => {}
            }
        }
    }

    /// Only the set's own tokens carry its spans: every identifier placed in
    /// the text is the identifier written there, apart from a doc comment's
    /// `doc` and the repeated component check's call, placed on the set's
    /// name.
    #[test]
    fn only_written_identifiers_carry_spans() {
        let source = "
            /// Docs.
            pub set Node = (Local, game::World, ::other::Alive);
        ";
        let out = super::super::expand(source.parse().unwrap()).unwrap();
        let mut idents = Vec::new();
        placed(out, source, &mut idents);
        for (ident, written) in &idents {
            assert!(
                (ident == written)
                    || ((ident == "doc") && written.starts_with("///"))
                    || ((written == "Node") && ["hex_db", "__distinct"].contains(&ident.as_str())),
                "`{ident}` is placed at `{written}`"
            );
        }
        for name in ["pub", "Node", "Local", "game", "World", "other", "Alive"] {
            assert!(
                idents.iter().any(|(i, w)| (i == name) && (w == name)),
                "`{name}` keeps its span"
            );
        }
    }
}
