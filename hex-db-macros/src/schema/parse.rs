//! The `schema!` grammar. Each error it reports fails compilation at the
//! tokens at fault:
//!
//! Items are components, tables, relations, and sets:
//!
//! ```compile_fail
//! hex_db::schema! { struct Health; }
//! ```
//!
//! A relation's properties are known, valid, and given once:
//!
//! ```compile_fail
//! hex_db::schema! { relation Holds { order: levels } }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { relation Holds { targets: some } }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { relation Holds { targets: one, targets: many } }
//! ```
//!
//! `symmetric` sets both arities and allows cycles:
//!
//! ```compile_fail
//! hex_db::schema! { relation Friends { symmetric: many, targets: many } }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { relation Friends { symmetric: many, cycles: forbidden } }
//! ```
//!
//! A component with its own fields has at least one:
//!
//! ```compile_fail
//! hex_db::schema! { component Color {} }
//! ```
//!
//! `hierarchy` sets one target per source and forbidden cycles, takes no
//! value, and excludes `symmetric`:
//!
//! ```compile_fail
//! hex_db::schema! { relation ChildOf { hierarchy, targets: many } }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { relation ChildOf { hierarchy, cycles: allowed } }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { relation ChildOf { hierarchy, symmetric: one } }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { relation ChildOf { hierarchy: true } }
//! ```
//!
//! `#[rows]` and `#[default]` are given once, and `#[rows]` only on a table
//! with fields:
//!
//! ```compile_fail
//! hex_db::schema! { #[rows] #[rows] table Slot { at: u32 } }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { #[default] #[default] component Health: f32; }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { #[rows] component Health: f32; }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { #[rows] relation Holds {} }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { #[rows] table Audited; }
//! ```
//!
//! `#[default]` applies to components and tables:
//!
//! ```compile_fail
//! hex_db::schema! { #[default] relation Holds { payload: u32 } }
//! ```
//!
//! Items take no `#[alias(...)]`, and fields take only doc comments:
//!
//! ```compile_fail
//! hex_db::schema! { #[alias(doc::Old)] component Health: f32; }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { table Slot { #[inline] at: u32 } }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { component Color { #[alias(red)] r: u8 } }
//! ```
//!
//! A set names two to sixteen components, none twice, after `=`:
//!
//! ```compile_fail
//! hex_db::schema! { component A; set S = (A); }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { set S = (); }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! {
//!     component C0; component C1; component C2; component C3; component C4; component C5;
//!     component C6; component C7; component C8; component C9; component C10; component C11;
//!     component C12; component C13; component C14; component C15; component C16;
//!     set S = (C0, C1, C2, C3, C4, C5, C6, C7, C8, C9, C10, C11, C12, C13, C14, C15, C16);
//! }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { component A; component B; set S = (A, B, A); }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { component A; component B; set S: (A, B); }
//! ```
//!
//! A set takes no `#[default]` or `#[rows]`:
//!
//! ```compile_fail
//! hex_db::schema! { component A; component B; #[default] set S = (A, B); }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { component A; component B; #[rows] set S = (A, B); }
//! ```
//!
//! A column table's fields do not take the names of its view's methods, and
//! no field takes a name starting with `__hex_db_`:
//!
//! ```compile_fail
//! hex_db::schema! { table Slot { len: u32 } }
//! ```
//!
//! ```compile_fail
//! hex_db::schema! { #[rows] table Slot { __hex_db_index: u32 } }
//! ```

use proc_macro2::Span;
use quote::ToTokens;
use syn::{
    Attribute, Error, Ident, Meta, Path, Result, Token, Type, Visibility, braced, parenthesized,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
    spanned::Spanned,
};

use super::{
    Arity, Component, ComponentData, Cycles, Header, Item, Layout, OnDelete, Relation, Schema, Set,
    Table, TableBody, TableField,
};

mod kw {
    syn::custom_keyword!(component);
    syn::custom_keyword!(table);
    syn::custom_keyword!(relation);
    syn::custom_keyword!(set);
}

/// The most components a set names: the largest `ComponentTuple`.
const MAX_SET: usize = 16;

/// The methods of a column table's view, which its fields cannot be named.
const VIEW_METHODS: [&str; 6] = ["len", "is_empty", "ids", "find", "row", "iter"];

/// The prefix of the names generated views keep to themselves.
const RESERVED: &str = "__hex_db_";

const ROWS: &str = "hex-db: `#[rows]` applies to tables with fields";

const PROPERTIES: &str = "hex-db: a relation's properties are `targets: one | many`, `sources: one | many`, `symmetric: one | many`, `hierarchy`, `cycles: allowed | forbidden`, `on_target_delete: remove | delete`, and `payload: Type`";

impl Parse for Schema {
    fn parse(input: ParseStream) -> Result<Self> {
        let mut items = Vec::new();
        while !input.is_empty() {
            items.push(item(input)?);
        }
        Ok(Self { items })
    }
}

/// `idents` joined with `::`.
fn join<'a>(idents: impl Iterator<Item = &'a Ident>) -> String {
    idents.map(Ident::to_string).collect::<Vec<_>>().join("::")
}

/// The attributes `schema!` reads on an item, and the rest, kept for the
/// item's struct.
struct ItemAttrs {
    attrs: Vec<Attribute>,
    default: Option<Span>,
    rows: Option<Span>,
}

fn item_attrs(input: ParseStream) -> Result<ItemAttrs> {
    let mut out = ItemAttrs { attrs: Vec::new(), default: None, rows: None };
    for attr in Attribute::parse_outer(input)? {
        if attr.path().is_ident("alias") {
            return Err(Error::new(attr.span(), "hex-db: `schema!` items take no `#[alias(...)]`"));
        } else if attr.path().is_ident("default") {
            flag(&attr, &mut out.default, "default")?;
        } else if attr.path().is_ident("rows") {
            flag(&attr, &mut out.rows, "rows")?;
        } else {
            out.attrs.push(attr);
        }
    }
    Ok(out)
}

/// Records the argument-less attribute `#[name]` in `slot`, once.
fn flag(attr: &Attribute, slot: &mut Option<Span>, name: &str) -> Result<()> {
    if !matches!(attr.meta, Meta::Path(_)) {
        return Err(Error::new(attr.span(), format!("hex-db: `#[{name}]` takes no arguments")));
    }
    if slot.is_some() {
        return Err(Error::new(
            attr.span(),
            format!("hex-db: `#[{name}]` is given more than once"),
        ));
    }
    *slot = Some(attr.span());
    Ok(())
}

fn item(input: ParseStream) -> Result<Item> {
    let attrs = item_attrs(input)?;
    let vis: Visibility = input.parse()?;
    if input.peek(kw::component) {
        component(input, attrs, vis).map(Item::Component)
    } else if input.peek(kw::table) {
        table(input, attrs, vis).map(Item::Table)
    } else if input.peek(kw::relation) {
        relation(input, attrs, vis).map(Item::Relation)
    } else if input.peek(kw::set) {
        set_item(input, attrs, vis).map(Item::Set)
    } else {
        Err(input
            .error("hex-db: expected a `component`, `table`, `relation`, or `set` declaration"))
    }
}

fn header(attrs: ItemAttrs, vis: Visibility, name: Ident) -> Header {
    Header { attrs: attrs.attrs, default: attrs.default.is_some(), vis, name }
}

/// Fails at `#[rows]` if given: only a table with fields takes it.
fn no_rows(attrs: &ItemAttrs) -> Result<()> {
    match attrs.rows {
        Some(span) => Err(Error::new(span, ROWS)),
        None => Ok(()),
    }
}

fn component(input: ParseStream, attrs: ItemAttrs, vis: Visibility) -> Result<Component> {
    input.parse::<kw::component>()?;
    no_rows(&attrs)?;
    let name: Ident = input.parse()?;
    let data = if input.peek(Token![:]) {
        input.parse::<Token![:]>()?;
        let ty: Type = input.parse()?;
        input.parse::<Token![;]>()?;
        ComponentData::Type(Box::new(ty))
    } else if input.peek(syn::token::Brace) {
        let content;
        let braces = braced!(content in input);
        let fields = Punctuated::<TableField, Token![,]>::parse_terminated(&content)?;
        if fields.is_empty() {
            return Err(Error::new(
                braces.span.join(),
                "hex-db: a component without fields is a tag: write `component Name;`",
            ));
        }
        ComponentData::Fields(fields.into_iter().collect())
    } else {
        input.parse::<Token![;]>()?;
        ComponentData::Tag
    };
    Ok(Component { header: header(attrs, vis, name), data })
}

fn table(input: ParseStream, attrs: ItemAttrs, vis: Visibility) -> Result<Table> {
    input.parse::<kw::table>()?;
    let name: Ident = input.parse()?;
    let body = if input.peek(Token![;]) {
        input.parse::<Token![;]>()?;
        TableBody::Unit
    } else {
        let content;
        braced!(content in input);
        let fields = Punctuated::<TableField, Token![,]>::parse_terminated(&content)?;
        TableBody::Fields(fields.into_iter().collect())
    };

    let fields = match &body {
        TableBody::Unit => &[][..],
        TableBody::Fields(fields) => &fields[..],
    };
    let layout = match attrs.rows {
        Some(span) if fields.is_empty() => return Err(Error::new(span, ROWS)),
        Some(_) => Layout::Rows,
        None => Layout::Columns,
    };
    for field in fields {
        let field_name = field.name.to_string();
        if field_name.starts_with(RESERVED) {
            return Err(Error::new(
                field.name.span(),
                format!("hex-db: names starting with `{RESERVED}` are reserved"),
            ));
        }
        if (layout == Layout::Columns) && VIEW_METHODS.contains(&field_name.as_str()) {
            return Err(Error::new(
                field.name.span(),
                format!(
                    "hex-db: a column table's field cannot be named `{field_name}`, a method of its view"
                ),
            ));
        }
    }

    Ok(Table { header: header(attrs, vis, name), layout, body })
}

impl Parse for TableField {
    fn parse(input: ParseStream) -> Result<Self> {
        let mut docs = Vec::new();
        for attr in Attribute::parse_outer(input)? {
            if !attr.path().is_ident("doc") {
                return Err(Error::new(attr.span(), "hex-db: a field takes only doc comments"));
            }
            docs.push(attr);
        }
        let name: Ident = input.parse()?;
        input.parse::<Token![:]>()?;
        let ty: Type = input.parse()?;
        Ok(Self { docs, name, ty })
    }
}

/// A relation property's value, with the span of its key.
type Prop<T> = Option<(T, Span)>;

/// Records `value` for the property `key`, once.
fn set<T>(slot: &mut Prop<T>, value: T, key: &Ident) -> Result<()> {
    if slot.is_some() {
        return Err(Error::new(key.span(), format!("hex-db: `{key}` is given more than once")));
    }
    *slot = Some((value, key.span()));
    Ok(())
}

/// Parses one of the words in `words`, returning its value.
fn word<T: Copy>(input: ParseStream, words: [(&str, T); 2]) -> Result<T> {
    let value: Ident = input.parse()?;
    words
        .iter()
        .find(|(w, _)| value == w)
        .map(|&(_, v)| v)
        .ok_or_else(|| {
            Error::new(
                value.span(),
                format!("hex-db: expected `{}` or `{}`", words[0].0, words[1].0),
            )
        })
}

fn relation(input: ParseStream, attrs: ItemAttrs, vis: Visibility) -> Result<Relation> {
    input.parse::<kw::relation>()?;
    no_rows(&attrs)?;
    if let Some(span) = attrs.default {
        return Err(Error::new(span, "hex-db: `#[default]` applies to components and tables"));
    }
    let name: Ident = input.parse()?;
    let content;
    braced!(content in input);

    const ARITY: [(&str, Arity); 2] = [("one", Arity::One), ("many", Arity::Many)];
    let mut targets: Prop<Arity> = None;
    let mut sources: Prop<Arity> = None;
    let mut symmetric: Prop<Arity> = None;
    let mut cycles: Prop<Cycles> = None;
    let mut on_target_delete: Prop<OnDelete> = None;
    let mut payload: Prop<Type> = None;
    let mut hierarchy: Prop<()> = None;

    while !content.is_empty() {
        let key: Ident = content.parse()?;
        if key == "hierarchy" {
            if content.peek(Token![:]) {
                return Err(Error::new(key.span(), "hex-db: `hierarchy` takes no value"));
            }
            set(&mut hierarchy, (), &key)?;
            if content.is_empty() {
                break;
            }
            content.parse::<Token![,]>()?;
            continue;
        }
        content.parse::<Token![:]>()?;
        match key.to_string().as_str() {
            "targets" => set(&mut targets, word(&content, ARITY)?, &key)?,
            "sources" => set(&mut sources, word(&content, ARITY)?, &key)?,
            "symmetric" => set(&mut symmetric, word(&content, ARITY)?, &key)?,
            "cycles" => set(
                &mut cycles,
                word(&content, [("allowed", Cycles::Allowed), ("forbidden", Cycles::Forbidden)])?,
                &key,
            )?,
            "on_target_delete" => set(
                &mut on_target_delete,
                word(&content, [("remove", OnDelete::Remove), ("delete", OnDelete::Delete)])?,
                &key,
            )?,
            "payload" => set(&mut payload, content.parse::<Type>()?, &key)?,
            _ => return Err(Error::new(key.span(), PROPERTIES)),
        }
        if content.is_empty() {
            break;
        }
        content.parse::<Token![,]>()?;
    }

    if symmetric.is_some() {
        if let Some((_, span)) = targets.or(sources) {
            return Err(Error::new(span, "hex-db: `symmetric` sets both `targets` and `sources`"));
        }
        if let Some((Cycles::Forbidden, span)) = cycles {
            return Err(Error::new(span, "hex-db: a symmetric relation allows cycles"));
        }
    }

    if let Some((_, span)) = hierarchy {
        if let Some(span) = targets.map(|(_, s)| s).or(cycles.map(|(_, s)| s)) {
            return Err(Error::new(
                span,
                "hex-db: `hierarchy` sets `targets: one` and `cycles: forbidden`",
            ));
        }
        if symmetric.is_some() {
            return Err(Error::new(span, "hex-db: a hierarchy is not symmetric"));
        }
    }

    let arity = |prop: Prop<Arity>| prop.map_or(Arity::Many, |(a, _)| a);
    let hierarchical = hierarchy.is_some();
    Ok(Relation {
        header: header(attrs, vis, name),
        targets: if hierarchical { Arity::One } else { arity(symmetric.or(targets)) },
        sources: arity(symmetric.or(sources)),
        cycles: if hierarchical {
            Cycles::Forbidden
        } else {
            cycles.map_or(Cycles::Allowed, |(c, _)| c)
        },
        on_target_delete: on_target_delete.map_or(OnDelete::Remove, |(d, _)| d),
        symmetric: symmetric.is_some(),
        hierarchy: hierarchical,
        payload: payload.map(|(p, _)| Box::new(p)),
    })
}

/// Fails at `#[default]` or `#[rows]` if given: only components and tables
/// take the first, and only tables with fields the second.
fn no_item_attrs(attrs: &ItemAttrs) -> Result<()> {
    if let Some(span) = attrs.default {
        return Err(Error::new(span, "hex-db: `#[default]` applies to components and tables"));
    }
    no_rows(attrs)
}

fn set_item(input: ParseStream, attrs: ItemAttrs, vis: Visibility) -> Result<Set> {
    input.parse::<kw::set>()?;
    no_item_attrs(&attrs)?;
    let name: Ident = input.parse()?;
    if !input.peek(Token![=]) {
        return Err(Error::new(
            input.span(),
            format!("hex-db: a set is written `set {name} = (A, B);`"),
        ));
    }
    input.parse::<Token![=]>()?;

    let content;
    let paren = parenthesized!(content in input);
    let components: Vec<Path> = Punctuated::<Path, Token![,]>::parse_terminated(&content)?
        .into_iter()
        .collect();
    if components.len() < 2 {
        return Err(Error::new(
            paren.span.join(),
            "hex-db: a set names two or more components; a component is a set of itself",
        ));
    }
    if let Some(extra) = components.get(MAX_SET) {
        return Err(Error::new(
            extra.span(),
            format!("hex-db: a set names at most {MAX_SET} components"),
        ));
    }
    let written = |path: &Path| {
        let lead = if path.leading_colon.is_some() { "::" } else { "" };
        format!("{lead}{}", join(path.segments.iter().map(|s| &s.ident)))
    };
    let tokens: Vec<String> = components
        .iter()
        .map(|p| p.to_token_stream().to_string())
        .collect();
    for (i, path) in components.iter().enumerate() {
        if tokens[..i].contains(&tokens[i]) {
            return Err(Error::new(
                path.span(),
                format!("hex-db: the set `{name}` names `{}` twice", written(path)),
            ));
        }
    }
    input.parse::<Token![;]>()?;

    Ok(Set { header: header(attrs, vis, name), components, paren: paren.span.join() })
}
