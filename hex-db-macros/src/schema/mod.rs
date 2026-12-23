mod component;
mod parse;
mod relation;
mod set;
mod table;

use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::{Attribute, Ident, Path, Result, Type, Visibility};

/// A `schema!` block: its items, in order. Each item's path is its Rust
/// path: the module the block is in, then the item's name.
pub struct Schema {
    items: Vec<Item>,
}

/// What every item declares before its kind's own syntax.
struct Header {
    /// Attributes passed through to the item's struct.
    attrs: Vec<Attribute>,
    /// Whether `#[default]` is given.
    default: bool,
    vis: Visibility,
    name: Ident,
}

enum Item {
    Component(Component),
    Table(Table),
    Relation(Relation),
    Set(Set),
}

/// `component Name;`, a tag, or `component Name: Data;`.
struct Component {
    header: Header,
    data: ComponentData,
}

enum ComponentData {
    /// `component Name;`: a tag, whose data is itself.
    Tag,
    /// `component Name: Data;`: values of the type `Data`.
    Type(Box<Type>),
    /// `component Name { fields }`: the struct is its own data, with these
    /// fields, at least one.
    Fields(Vec<TableField>),
}

/// `table Name;`, or `table Name { fields }`.
struct Table {
    header: Header,
    layout: Layout,
    body: TableBody,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Columns,
    Rows,
}

enum TableBody {
    /// `table Name;`: a unit struct.
    Unit,
    /// `table Name { ... }`: a braced struct, possibly without fields.
    Fields(Vec<TableField>),
}

/// A field of a table's row or of a component's own data.
struct TableField {
    /// Doc comments, passed through to the row struct's field.
    docs: Vec<Attribute>,
    name: Ident,
    ty: Type,
}

/// `relation Name { properties }`, with the properties resolved.
struct Relation {
    header: Header,
    targets: Arity,
    sources: Arity,
    cycles: Cycles,
    on_target_delete: OnDelete,
    symmetric: bool,
    hierarchy: bool,
    payload: Option<Box<Type>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Arity {
    One,
    Many,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cycles {
    Allowed,
    Forbidden,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OnDelete {
    Remove,
    Delete,
}

/// `set Name = (A, B, ..);`. Its header has no default.
struct Set {
    header: Header,
    /// The components, two to sixteen, none written twice.
    components: Vec<Path>,
    /// The parentheses around the components.
    paren: Span,
}

/// Expands a `schema!` block.
pub fn expand(input: TokenStream) -> Result<TokenStream> {
    let schema: Schema = syn::parse2(input)?;
    let items = schema.items.iter().map(|item| {
        let header = match item {
            Item::Component(c) => &c.header,
            Item::Table(t) => &t.header,
            Item::Relation(r) => &r.header,
            Item::Set(s) => &s.header,
        };
        let name = format!("::{}", header.name);
        let path = quote!(::core::concat!(::core::module_path!(), #name));
        match item {
            Item::Component(c) => component::expand(c, &path),
            Item::Table(t) => table::expand(t, &path),
            Item::Relation(r) => relation::expand(r, &path),
            Item::Set(s) => set::expand(s),
        }
    });
    Ok(quote!(#(#items)*))
}

/// The `Removable` impl for `name`, removing it from `id` with `remove`.
fn removable_impl(name: &Ident, remove: TokenStream) -> TokenStream {
    quote! {
        impl ::hex_db::Removable for #name {
            #[inline]
            fn remove(db: &mut ::hex_db::Database, id: ::hex_db::Id) {
                #remove
            }
        }
    }
}

/// The `Item` impl through which `blueprint!` writes the component or table
/// `name`, whose records hold values of `value`, and its `Bare` impl when
/// `bare`, the value a record naming it without a value holds, is given.
fn item_impl(
    name: &Ident,
    value: TokenStream,
    component: bool,
    bare: Option<TokenStream>,
) -> TokenStream {
    let (key, write, put) = if component {
        (
            quote!(::core::option::Option::Some(<Self as ::hex_db::Component>::KEY)),
            // SAFETY: forwarded from the caller, for this component.
            quote!(unsafe { w.component::<Self>(*value) }),
            quote!(let _ = (db, id, value);),
        )
    } else {
        (
            quote!(::core::option::Option::None),
            quote!(let _ = (value, w);),
            quote! {
                db.put::<Self>(id, *value)
                    .expect("a blueprint's record is live when its rows are put");
            },
        )
    };
    let bare = bare.map(|bare| {
        quote! {
            impl ::hex_db::Bare for #name {
                #[inline(always)]
                fn bare() -> Self::Value {
                    #bare
                }
            }
        }
    });
    quote! {
        // SAFETY: `COMPONENT` is the component's key and `write` writes its
        // data with `RowWriter::component` for a component; `COMPONENT` is
        // `None` and `write` does nothing for a table.
        unsafe impl ::hex_db::Item for #name {
            type Value = #value;
            const COMPONENT: ::core::option::Option<&'static ::hex_db::ComponentKey> = #key;

            #[inline(always)]
            unsafe fn write(value: &Self::Value, w: &mut ::hex_db::RowWriter<'_>) {
                #write
            }

            #[inline(always)]
            fn put(db: &mut ::hex_db::Database, id: ::hex_db::Id, value: &Self::Value) {
                #put
            }
        }

        #bare
    }
}
