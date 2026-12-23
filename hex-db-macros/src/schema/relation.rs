use proc_macro2::TokenStream;
use quote::quote;

use super::{Arity, Cycles, Header, OnDelete, Relation, removable_impl};

/// A relation's struct, its `Component` and `Relation` impls, and its
/// `RowStore` impl when it has many targets per source.
pub fn expand(relation: &Relation, path: &TokenStream) -> TokenStream {
    let Header { attrs, vis, name, .. } = &relation.header;
    let payload = match &relation.payload {
        Some(ty) => quote!(#ty),
        None => quote!(#name),
    };
    let edge = match relation.targets {
        Arity::One => quote!(::hex_db::Edge<#payload>),
        Arity::Many => quote!(#name),
    };
    let targets = arity(relation.targets);
    let sources = arity(relation.sources);
    let cycles = match relation.cycles {
        Cycles::Allowed => quote!(Allowed),
        Cycles::Forbidden => quote!(Forbidden),
    };
    let on_target_delete = match relation.on_target_delete {
        OnDelete::Remove => quote!(Remove),
        OnDelete::Delete => quote!(Delete),
    };
    let symmetric = relation.symmetric;
    let hierarchy = relation.hierarchy;
    let rows = match relation.targets {
        Arity::One => quote!(),
        Arity::Many => row_store(relation),
    };
    let removable = removable_impl(
        name,
        quote! {
            db.unrelate_all::<Self>(id)
                .expect("a blueprint's record is live when it is written");
        },
    );

    quote! {
        #(#attrs)*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        #vis struct #name;

        // SAFETY: `KEY` is the component of `RELATION`, built by
        // `RelationKey::new::<Self::Data, _>`, and `RELATION`'s expansion
        // submits it.
        unsafe impl ::hex_db::Component for #name {
            type Data = #edge;
            #[doc(hidden)]
            const KEY: &'static ::hex_db::ComponentKey =
                <#name as ::hex_db::Relation>::RELATION.component();
        }

        // SAFETY: `RELATION` is built by
        // `RelationKey::new::<Self::Data, Self::Payload>`, and `Self::Data` is
        // the edge with one target per source and `Self` with many. It is
        // submitted, and so is its component, which is `Self::KEY`.
        unsafe impl ::hex_db::Relation for #name {
            type Payload = #payload;

            #[doc(hidden)]
            const RELATION: &'static ::hex_db::RelationKey = {
                static SLOT: ::hex_db::KeySlot = ::hex_db::KeySlot::new();
                static COMPONENT_SLOT: ::hex_db::KeySlot = ::hex_db::KeySlot::new();
                static KEY: ::hex_db::RelationKey = ::hex_db::RelationKey::new::<
                    <#name as ::hex_db::Component>::Data,
                    <#name as ::hex_db::Relation>::Payload,
                >(
                    &SLOT,
                    &COMPONENT_SLOT,
                    #path,
                    ::hex_db::RelationDesc {
                        targets: ::hex_db::Arity::#targets,
                        sources: ::hex_db::Arity::#sources,
                        cycles: ::hex_db::Cycles::#cycles,
                        on_target_delete: ::hex_db::OnDelete::#on_target_delete,
                        symmetric: #symmetric,
                        hierarchy: #hierarchy,
                    },
                );
                ::hex_db::__inventory::submit! { ::hex_db::Declared::Relation(&KEY) }
                ::hex_db::__inventory::submit! { ::hex_db::Declared::Component(KEY.component()) }
                &KEY
            };
        }

        #rows
        #removable
    }
}

fn arity(arity: Arity) -> TokenStream {
    match arity {
        Arity::One => quote!(One),
        Arity::Many => quote!(Many),
    }
}

/// The `RowStore` impl of a relation with many targets per source, whose
/// rows are its forward lists. A symmetric relation's rows are read-only.
fn row_store(relation: &Relation) -> TokenStream {
    let name = &relation.header.name;
    let read_only = relation.symmetric;
    quote! {
        // SAFETY: each row of the relation's forward lists is a source with
        // edges, which holds the relation's tag, and its records are
        // `Edge<Payload>`s. `get` and `get_mut` reach only that source's
        // edges, which the relation's target covers.
        unsafe impl ::hex_db::RowStore for #name {
            type Row<'a> = &'a [::hex_db::Edge<<#name as ::hex_db::Relation>::Payload>];
            type RowMut<'a> = ::hex_db::EdgesMut<'a, <#name as ::hex_db::Relation>::Payload>;
            #[doc(hidden)]
            type Store = ::hex_db::ListStore;
            #[doc(hidden)]
            type Slot = u32;
            #[doc(hidden)]
            type Filter = ::hex_db::With<#name>;

            #[doc(hidden)]
            const TARGET: ::hex_db::Target =
                ::hex_db::Target::RelationRows(<#name as ::hex_db::Relation>::RELATION);

            #[doc(hidden)]
            const READ_ONLY: bool = #read_only;

            #[inline(always)]
            fn store(db: &::hex_db::Database) -> ::hex_db::ListStore {
                ::hex_db::ListStore::of::<#name>(db)
            }

            #[inline(always)]
            fn written(db: &::hex_db::Database) -> u64 {
                ::hex_db::ListStore::written::<#name>(db)
            }

            #[inline(always)]
            fn stamp(db: &::hex_db::Database) {
                ::hex_db::ListStore::stamp::<#name>(db)
            }

            #[inline(always)]
            unsafe fn find(store: ::hex_db::ListStore, id: ::hex_db::Id) -> ::core::option::Option<u32> {
                // SAFETY: forwarded from the caller.
                unsafe { store.find(id) }
            }

            #[inline(always)]
            unsafe fn get<'a>(store: ::hex_db::ListStore, slot: u32) -> Self::Row<'a> {
                // SAFETY: forwarded from the caller; the records are this
                // relation's edges.
                unsafe { store.edges(slot) }
            }

            #[inline(always)]
            unsafe fn get_mut<'a>(store: ::hex_db::ListStore, slot: u32) -> Self::RowMut<'a> {
                // SAFETY: forwarded from the caller; the records are this
                // relation's edges.
                unsafe { store.edges_mut(slot) }
            }

            #[inline(always)]
            unsafe fn len(store: ::hex_db::ListStore) -> usize {
                // SAFETY: forwarded from the caller.
                unsafe { store.row_count() }
            }

            #[inline(always)]
            unsafe fn at(store: ::hex_db::ListStore, index: usize) -> (::hex_db::Id, u32) {
                // SAFETY: forwarded from the caller.
                unsafe { store.row_at(index) }
            }
        }
    }
}
