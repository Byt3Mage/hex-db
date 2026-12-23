use proc_macro2::TokenStream;
use quote::quote;

use super::{Component, ComponentData, Header, TableField, item_impl, removable_impl};

/// A component's struct, its `Tag` impl when it is a tag, and its
/// `Component` impl.
pub fn expand(component: &Component, path: &TokenStream) -> TokenStream {
    let Header { attrs, vis, name, .. } = &component.header;
    let (item, data) = match &component.data {
        ComponentData::Tag => {
            let item = quote! {
                #(#attrs)*
                #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
                #vis struct #name;

                impl ::hex_db::Tag for #name {
                    const VALUE: Self = #name;
                }
            };
            (item, quote!(#name))
        }
        ComponentData::Type(ty) => {
            let item = quote! {
                #(#attrs)*
                #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
                #vis struct #name;
            };
            (item, quote!(#ty))
        }
        ComponentData::Fields(fields) => {
            let fields = fields.iter().map(|field| {
                let TableField { docs, name, ty } = field;
                quote! {
                    #(#docs)*
                    pub #name: #ty,
                }
            });
            let item = quote! {
                #(#attrs)*
                #[derive(Clone, Copy)]
                #vis struct #name {
                    #(#fields)*
                }
            };
            (item, quote!(#name))
        }
    };

    let bare = match &component.data {
        ComponentData::Tag => Some(quote!(<Self as ::hex_db::Tag>::VALUE)),
        _ if component.header.default => Some(quote!(
            <<Self as ::hex_db::Component>::Data as ::core::default::Default>::default()
        )),
        _ => None,
    };
    let as_item = item_impl(name, quote!(<Self as ::hex_db::Component>::Data), true, bare);
    let removable = removable_impl(
        name,
        quote! {
            db.remove::<Self>(id)
                .expect("a blueprint's record is live when it is written");
        },
    );
    quote! {
        #item

        // SAFETY: `KEY` is submitted, and built by
        // `ComponentKey::new::<Self::Data>`.
        unsafe impl ::hex_db::Component for #name {
            type Data = #data;
            #[doc(hidden)]
            const KEY: &'static ::hex_db::ComponentKey = {
                static SLOT: ::hex_db::KeySlot = ::hex_db::KeySlot::new();
                static KEY: ::hex_db::ComponentKey =
                    ::hex_db::ComponentKey::new::<<#name as ::hex_db::Component>::Data>(&SLOT, #path);
                ::hex_db::__inventory::submit! { ::hex_db::Declared::Component(&KEY) }
                &KEY
            };
        }

        #as_item
        #removable
    }
}
