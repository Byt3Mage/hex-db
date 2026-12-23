use proc_macro2::{Literal, TokenStream};
use quote::quote;
use syn::{Ident, Type};

use super::{Header, Layout, Table, TableBody, TableField, item_impl, removable_impl};

/// A table's row struct, its views, and its `TableRow` impl.
pub fn expand(table: &Table, path: &TokenStream) -> TokenStream {
    let Header { attrs, vis, name, .. } = &table.header;
    let fields = match &table.body {
        TableBody::Unit => &[][..],
        TableBody::Fields(fields) => &fields[..],
    };

    let row = match &table.body {
        TableBody::Unit => quote! {
            #(#attrs)*
            #[derive(Clone, Copy)]
            #vis struct #name;
        },
        TableBody::Fields(fields) => {
            let fields = fields.iter().map(|field| {
                let TableField { docs, name, ty } = field;
                quote! {
                    #(#docs)*
                    pub #name: #ty,
                }
            });
            quote! {
                #(#attrs)*
                #[derive(Clone, Copy)]
                #vis struct #name {
                    #(#fields)*
                }
            }
        }
    };

    let key = key(table, path, fields);
    let views = match table.layout {
        Layout::Columns => columns(name, fields, &key),
        Layout::Rows => rows(name, &key),
    };
    let bare = match &table.body {
        TableBody::Unit => Some(quote!(#name)),
        TableBody::Fields(_) if table.header.default => {
            Some(quote!(<Self as ::core::default::Default>::default()))
        }
        TableBody::Fields(_) => None,
    };
    let item = item_impl(name, quote!(Self), false, bare);
    let removable = removable_impl(
        name,
        quote! {
            db.evict::<Self>(id);
        },
    );
    quote!(#row #views #item #removable)
}

/// The fields' names and types, in declaration order.
fn parts(fields: &[TableField]) -> (Vec<&Ident>, Vec<&Type>) {
    let names = fields.iter().map(|f| &f.name).collect();
    let types = fields.iter().map(|f| &f.ty).collect();
    (names, types)
}

/// The table's `TableKey`, submitted to the database: a column per field,
/// in order, or one column of whole rows.
fn key(table: &Table, path: &TokenStream, fields: &[TableField]) -> TokenStream {
    let name = &table.header.name;
    let columns = match table.layout {
        Layout::Columns => {
            let types = fields.iter().map(|f| &f.ty);
            quote!(#(::core::alloc::Layout::new::<#types>()),*)
        }
        Layout::Rows => quote!(::core::alloc::Layout::new::<#name>()),
    };
    quote! {{
        static SLOT: ::hex_db::KeySlot = ::hex_db::KeySlot::new();
        static KEY: ::hex_db::TableKey = ::hex_db::TableKey::new(&SLOT, #path, &[#columns]);
        ::hex_db::__inventory::submit! { ::hex_db::Declared::Table(&KEY) }
        &KEY
    }}
}

/// The methods every view has: `len`, `is_empty`, `ids`, and `find`.
fn index_methods() -> TokenStream {
    quote! {
        /// The number of rows.
        #[inline(always)]
        pub fn len(&self) -> u32 {
            self.__hex_db_index.ids().len() as u32
        }

        #[inline(always)]
        pub fn is_empty(&self) -> bool {
            self.__hex_db_index.ids().is_empty()
        }

        /// The id of each row.
        #[inline(always)]
        pub fn ids(&self) -> &[::hex_db::Id] {
            self.__hex_db_index.ids()
        }

        /// The row of `id`, if the table holds one.
        #[inline(always)]
        pub fn find(&self, id: ::hex_db::Id) -> ::core::option::Option<u32> {
            self.__hex_db_index.find(id)
        }
    }
}

/// Views of a table storing each field in its own column: field `i` in
/// column `i`.
fn columns(name: &Ident, fields: &[TableField], key: &TokenStream) -> TokenStream {
    let (names, data) = parts(fields);
    let cols: Vec<Literal> = (0..fields.len()).map(Literal::usize_unsuffixed).collect();
    let index = index_methods();
    let getters = fields.iter().zip(&data).map(|(field, data)| {
        let field = &field.name;
        let doc = format!("`{field}` of `id`'s row, copied out.");
        quote! {
            #[doc = #doc]
            #[inline]
            pub fn #field(&self, id: ::hex_db::Id) -> ::core::option::Option<#data> {
                self.find(id).map(|r| self.#field[r])
            }
        }
    });
    let methods = quote! {
        #index

        /// `id`'s row, copied out.
        #[inline]
        #[allow(unused_variables)]
        pub fn row(&self, id: ::hex_db::Id) -> ::core::option::Option<#name> {
            self.find(id).map(|r| #name { #(#names: self.#names[r],)* })
        }

        /// Every row with its id, copied out.
        #[inline]
        #[allow(unused_variables)]
        pub fn iter(&self) -> impl ::core::iter::Iterator<Item = (::hex_db::Id, #name)> + '_ {
            self.__hex_db_index.ids().iter().enumerate().map(move |(r, &id)| {
                (id, #name { #(#names: self.#names.0[r],)* })
            })
        }

        #(#getters)*
    };

    quote! {
        const _: () = {
            /// The table, read-only: a field per column, indexed by row.
            #[derive(Clone, Copy)]
            pub struct Ref<'a> {
                #(pub #names: ::hex_db::ColRef<'a, #data>,)*
                __hex_db_index: ::hex_db::RowIndex<'a>,
            }

            /// The table: a writable field per column, indexed by row.
            pub struct Mut<'a> {
                #(pub #names: ::hex_db::ColMut<'a, #data>,)*
                __hex_db_index: ::hex_db::RowIndex<'a>,
            }

            /// One row, read-only: a reference per field.
            #[derive(Clone, Copy)]
            pub struct RowRef<'a> {
                #(pub #names: &'a #data,)*
                __hex_db_row: ::core::marker::PhantomData<&'a ()>,
            }

            /// One row: a writable reference per field.
            pub struct RowMut<'a> {
                #(pub #names: &'a mut #data,)*
                __hex_db_row: ::core::marker::PhantomData<&'a mut ()>,
            }

            /// Where a run reaches the table's values: each column's first
            /// value, taken once per run.
            #[doc(hidden)]
            #[derive(Clone, Copy)]
            pub struct Columns {
                #(#names: ::core::ptr::NonNull<#data>,)*
            }

            impl Ref<'_> {
                #methods
            }

            impl Mut<'_> {
                #methods
            }

            // SAFETY: `KEY`'s columns are the layouts of every field in
            // declaration order; every view, `columns`, `read`, and `write`
            // takes column `i` as field `i`, and `row` and `row_mut` read
            // field `i` through `columns`' pointer to column `i`.
            unsafe impl ::hex_db::TableRow for #name {
                type Ref<'a> = Ref<'a>;
                type Mut<'a> = Mut<'a>;
                type RowRef<'a> = RowRef<'a>;
                type RowMut<'a> = RowMut<'a>;
                type Columns = Columns;

                #[doc(hidden)]
                const KEY: &'static ::hex_db::TableKey = #key;

                #[allow(unused_variables)]
                unsafe fn view<'a>(data: &'a ::hex_db::TableData, index: ::hex_db::RowIndex<'a>) -> Ref<'a> {
                    Ref {
                        // SAFETY: column `i` stores field `i`.
                        #(#names: ::hex_db::ColRef(unsafe { data.slice(#cols) }),)*
                        __hex_db_index: index,
                    }
                }

                #[allow(unused_variables)]
                unsafe fn view_mut<'a>(data: &'a ::hex_db::TableData, index: ::hex_db::RowIndex<'a>) -> Mut<'a> {
                    Mut {
                        // SAFETY: column `i` stores field `i`, each column is
                        // viewed once, and the caller guarantees nothing else
                        // accesses them.
                        #(#names: ::hex_db::ColMut(unsafe { data.slice_mut(#cols) }),)*
                        __hex_db_index: index,
                    }
                }

                #[inline(always)]
                #[allow(unused_variables)]
                fn columns(data: &::hex_db::TableData) -> Columns {
                    Columns {
                        #(#names: data.column_ptr(#cols),)*
                    }
                }

                #[inline(always)]
                #[allow(unused_variables)]
                unsafe fn row<'a>(columns: Columns, row: u32) -> RowRef<'a> {
                    RowRef {
                        // SAFETY: `columns` points to this table's columns,
                        // which have had no row added or removed since and
                        // live for `'a`; column `i` stores field `i`, and
                        // `row` is one of its rows.
                        #(#names: unsafe { columns.#names.add(row as usize).as_ref() },)*
                        __hex_db_row: ::core::marker::PhantomData,
                    }
                }

                #[inline(always)]
                #[allow(unused_variables)]
                unsafe fn row_mut<'a>(columns: Columns, row: u32) -> RowMut<'a> {
                    RowMut {
                        // SAFETY: as in `row`, each field is reached once, and
                        // the caller guarantees nothing else accesses the row.
                        #(#names: unsafe { columns.#names.add(row as usize).as_mut() },)*
                        __hex_db_row: ::core::marker::PhantomData,
                    }
                }

                #[allow(unused_variables)]
                unsafe fn read(data: &::hex_db::TableData, row: u32) -> #name {
                    let columns = Self::columns(data);
                    #name {
                        // SAFETY: column `i` stores field `i`, and `row` is a
                        // row of the table.
                        #(#names: unsafe { columns.#names.add(row as usize).read() },)*
                    }
                }

                #[allow(unused_variables)]
                unsafe fn write(data: &mut ::hex_db::TableData, row: u32, value: #name) {
                    let columns = Self::columns(data);
                    // SAFETY: column `i` stores field `i`, `row` is below the
                    // table's length, and `data` is borrowed uniquely.
                    #(unsafe { columns.#names.add(row as usize).write(value.#names) };)*
                }
            }
        };
    }
}

/// Views of a table storing whole rows in column 0.
fn rows(name: &Ident, key: &TokenStream) -> TokenStream {
    let index = index_methods();
    let methods = quote! {
        #index

        /// `id`'s row.
        #[inline]
        pub fn row(&self, id: ::hex_db::Id) -> ::core::option::Option<&#name> {
            self.find(id).map(|r| &self.rows[r])
        }

        /// Every row with its id.
        #[inline]
        pub fn iter(&self) -> impl ::core::iter::Iterator<Item = (::hex_db::Id, &#name)> + '_ {
            self.__hex_db_index.ids().iter().copied().zip(self.rows.iter())
        }
    };

    quote! {
        const _: () = {
            /// The table, read-only: a slice of rows.
            #[derive(Clone, Copy)]
            pub struct Ref<'a> {
                pub rows: ::hex_db::ColRef<'a, #name>,
                __hex_db_index: ::hex_db::RowIndex<'a>,
            }

            /// The table: a writable slice of rows.
            pub struct Mut<'a> {
                pub rows: ::hex_db::ColMut<'a, #name>,
                __hex_db_index: ::hex_db::RowIndex<'a>,
            }

            impl Ref<'_> {
                #methods
            }

            impl Mut<'_> {
                #methods

                /// `id`'s row, writable.
                #[inline]
                pub fn row_mut(&mut self, id: ::hex_db::Id) -> ::core::option::Option<&mut #name> {
                    self.find(id).map(|r| &mut self.rows[r])
                }

                /// Every row with its id, writable.
                #[inline]
                pub fn iter_mut(&mut self) -> impl ::core::iter::Iterator<Item = (::hex_db::Id, &mut #name)> + '_ {
                    self.__hex_db_index.ids().iter().copied().zip(self.rows.iter_mut())
                }
            }

            // SAFETY: `KEY`'s one column is the layout of the row; every view,
            // `columns`, `read`, and `write` takes column 0 as whole rows,
            // and `row` and `row_mut` read rows through `columns`' pointer to
            // it.
            unsafe impl ::hex_db::TableRow for #name {
                type Ref<'a> = Ref<'a>;
                type Mut<'a> = Mut<'a>;
                type RowRef<'a> = &'a #name;
                type RowMut<'a> = &'a mut #name;
                type Columns = ::core::ptr::NonNull<#name>;

                #[doc(hidden)]
                const KEY: &'static ::hex_db::TableKey = #key;

                #[inline(always)]
                fn columns(data: &::hex_db::TableData) -> ::core::ptr::NonNull<#name> {
                    data.column_ptr(0)
                }

                #[inline(always)]
                unsafe fn row<'a>(columns: ::core::ptr::NonNull<#name>, row: u32) -> &'a #name {
                    // SAFETY: `columns` points to this table's column of whole
                    // rows, which has had no row added or removed since and
                    // lives for `'a`, and `row` is one of its rows.
                    unsafe { columns.add(row as usize).as_ref() }
                }

                #[inline(always)]
                unsafe fn row_mut<'a>(columns: ::core::ptr::NonNull<#name>, row: u32) -> &'a mut #name {
                    // SAFETY: as in `row`, and the caller guarantees nothing
                    // else accesses the row.
                    unsafe { columns.add(row as usize).as_mut() }
                }

                unsafe fn read(data: &::hex_db::TableData, row: u32) -> #name {
                    // SAFETY: column 0 stores whole rows, and `row` is a row
                    // of the table.
                    unsafe { Self::columns(data).add(row as usize).read() }
                }

                unsafe fn write(data: &mut ::hex_db::TableData, row: u32, value: #name) {
                    // SAFETY: column 0 stores whole rows, `row` is below the
                    // table's length, and `data` is borrowed uniquely.
                    unsafe { Self::columns(data).add(row as usize).write(value) }
                }

                unsafe fn view<'a>(data: &'a ::hex_db::TableData, index: ::hex_db::RowIndex<'a>) -> Ref<'a> {
                    Ref {
                        // SAFETY: column 0 stores whole rows.
                        rows: ::hex_db::ColRef(unsafe { data.slice(0) }),
                        __hex_db_index: index,
                    }
                }

                unsafe fn view_mut<'a>(data: &'a ::hex_db::TableData, index: ::hex_db::RowIndex<'a>) -> Mut<'a> {
                    Mut {
                        // SAFETY: column 0 stores whole rows, and the caller
                        // guarantees nothing else accesses it.
                        rows: ::hex_db::ColMut(unsafe { data.slice_mut(0) }),
                        __hex_db_index: index,
                    }
                }
            }
        };
    }
}
