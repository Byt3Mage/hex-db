use hex_db_blueprint::{
    Entry, Op, PathId, Piece, Program, Slice, Symbol, Template, Type, TypeArg, TypeId, Unit,
    UseItem, UseTree, UseTreeId, Value, ValueId, Vis,
};
use proc_macro2::{Delimiter, Group, Ident, Literal, Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::{Error, Result};

use super::tokens::Text;

/// The records one name declares: each one's index, if any, and id.
type Named = Vec<(Option<i128>, u32)>;

/// A set entry: the path, its value if written, and where it is written.
type Set = (PathId, Option<ValueId>, hex_db_blueprint::Span);

/// The blueprint's module: its docs, visibility, and name from the header,
/// holding its `use` declarations and items.
pub fn module(p: &Program, text: &Text) -> Result<TokenStream> {
    let m = &p.module;
    let name = ident(p.name(m.name), text.span_at(m.name_span.start))?;
    let vis = vis(p, m.vis)?;
    let docs = match text.docs_at(m.span.start) {
        [] => vec![format!(" The blueprint `{}`.", p.name(m.name))],
        docs => docs.to_vec(),
    };
    let uses = p
        .uses
        .iter()
        .map(|u| use_item(p, text, u))
        .collect::<Result<Vec<_>>>()?;
    let items = items(p, text)?;
    Ok(quote! {
        #(#[doc = #docs])*
        #vis mod #name {
            #(#uses)*
            #items
        }
    })
}

/// A visibility, as written.
fn vis(p: &Program, v: Vis) -> Result<TokenStream> {
    Ok(match v {
        Vis::Private => quote!(),
        Vis::Pub => quote!(pub),
        Vis::Crate => quote!(pub(crate)),
        Vis::SelfMod => quote!(pub(self)),
        Vis::Super => quote!(pub(super)),
        Vis::In(path) => {
            let path = path_tokens(p, path, Span::call_site())?;
            quote!(pub(in #path))
        }
    })
}

/// A `use` declaration, each name at the token it was written as.
fn use_item(p: &Program, text: &Text, u: &UseItem) -> Result<TokenStream> {
    let vis = vis(p, u.vis)?;
    let colon = if u.leading_colon { quote!(::) } else { quote!() };
    let tree = use_tree(p, text, u.tree)?;
    Ok(quote!(#vis use #colon #tree;))
}

fn use_tree(p: &Program, text: &Text, t: UseTreeId) -> Result<TokenStream> {
    Ok(match p.use_tree(t) {
        UseTree::Path { segment, span, rest } => {
            let segment = ident(p.name(segment), text.span_at(span.start))?;
            let rest = use_tree(p, text, rest)?;
            quote!(#segment::#rest)
        }
        UseTree::Name { name, span, rename } => {
            let name = ident(p.name(name), text.span_at(span.start))?;
            match rename {
                Some((rename, span)) => {
                    let span = text.span_at(span.start);
                    let rename = match p.name(rename) {
                        "_" => Ident::new("_", span),
                        rename => ident(rename, span)?,
                    };
                    quote!(#name as #rename)
                }
                None => quote!(#name),
            }
        }
        UseTree::Glob { .. } => quote!(*),
        UseTree::Group { items } => {
            let items = p
                .use_list(items)
                .iter()
                .map(|&item| use_tree(p, text, item))
                .collect::<Result<Vec<_>>>()?;
            quote!({ #(#items),* })
        }
    })
}

/// Emits the items of a compiled blueprint: `Records` and `insert` for its
/// top-level records, if it has any, and a function and its applying
/// counterpart per template.
fn items(p: &Program, text: &Text) -> Result<TokenStream> {
    let mut out = TokenStream::new();
    if !p.main.records.is_empty() {
        for t in &p.templates {
            if matches!(p.name(t.name), "insert" | "Records") {
                return Err(Error::new(
                    template_name_span(p, text, t),
                    "a template is not named `insert` or `Records` in a blueprint with records, \
                     which emits both",
                ));
            }
        }
        out.extend(main(p, text)?);
    }
    for t in &p.templates {
        out.extend(template(p, text, t)?);
    }
    Ok(out)
}

/// An identifier the generated code declares for itself, apart from the
/// blueprint's own names.
fn internal(name: &str) -> Ident {
    Ident::new(name, Span::mixed_site())
}

/// `name` as an identifier, raw when it is a keyword.
fn ident(name: &str, span: Span) -> Result<Ident> {
    if let Some(raw) = name.strip_prefix("r#") {
        return Ok(Ident::new_raw(raw, span));
    }
    if name == "_" {
        return Err(Error::new(span, "`_` cannot be used as a name here"));
    }
    if syn::parse_str::<Ident>(name).is_ok() || matches!(name, "self" | "Self" | "super" | "crate")
    {
        return Ok(Ident::new(name, span));
    }
    Ok(Ident::new_raw(name, span))
}

/// `path` as a Rust path, every segment at `span`.
fn path_tokens(p: &Program, path: PathId, span: Span) -> Result<TokenStream> {
    let segments = p
        .path(path)
        .iter()
        .map(|&s| ident(p.name(s), span))
        .collect::<Result<Vec<_>>>()?;
    Ok(quote!(#(#segments)::*))
}

/// `path` as a Rust path, written `skip` tokens after the token at `offset`:
/// each segment at the token it was written as, or every segment at that
/// token when the text there is not the path.
fn user_path(
    p: &Program,
    text: &Text,
    path: PathId,
    offset: u32,
    skip: usize,
) -> Result<TokenStream> {
    let names: Vec<&str> = p.path(path).iter().map(|&s| p.name(s)).collect();
    let Some(spans) = text.path_spans(offset, skip, &names) else {
        return path_tokens(p, path, text.span_at(offset));
    };
    let segments = names
        .iter()
        .zip(spans)
        .map(|(name, span)| ident(name, span))
        .collect::<Result<Vec<_>>>()?;
    Ok(quote!(#(#segments)::*))
}

/// The span of a template's name, the token after `template`.
fn template_name_span(p: &Program, text: &Text, t: &Template) -> Span {
    text.token_after(t.span.start, 1, p.name(t.name))
        .unwrap_or_else(|| text.span_at(t.span.start))
}

/// `Records` and `insert` for the top-level records.
fn main(p: &Program, text: &Text) -> Result<TokenStream> {
    let unit = &p.main;
    let mut e = Emitter::new(p, text, Vec::new());
    let body = e.body(unit, None)?;
    let ids = internal("__ids");

    // One field per name: an id, or an array of the ids indexed 0..N.
    let mut names: Vec<(Symbol, Named)> = Vec::new();
    for &(name, id) in &unit.names {
        match names.iter_mut().find(|(s, _)| *s == name.symbol) {
            Some((_, list)) => list.push((name.index, id)),
            None => names.push((name.symbol, vec![(name.index, id)])),
        }
    }
    let mut fields = Vec::new();
    let mut values = Vec::new();
    for (symbol, mut list) in names {
        let first = unit.records[list[0].1 as usize].span;
        let span = text.span_at(first.start);
        let name = p.name(symbol);
        let field = ident(name, span)?;
        let docs = match text.docs_at(first.start) {
            [] => vec![format!(" The record named `{name}`.")],
            docs => docs.to_vec(),
        };
        let plain = list.iter().filter(|(index, _)| index.is_none()).count();
        if (plain > 0) && (plain < list.len()) {
            return Err(Error::new(
                span,
                format!("`{name}` names records both with and without an index"),
            ));
        }
        if plain == 1 {
            let id = list[0].1 as usize;
            fields.push(quote!(#(#[doc = #docs])* pub #field: ::hex_db::Id));
            values.push(quote!(#field: #ids[#id]));
            continue;
        }
        list.sort_by_key(|(index, _)| *index);
        let contiguous = list
            .iter()
            .enumerate()
            .all(|(i, (index, _))| *index == Some(i as i128));
        if !contiguous {
            let indices: Vec<String> = list
                .iter()
                .map(|(index, _)| index.expect("checked above").to_string())
                .collect();
            return Err(Error::new(
                span,
                format!(
                    "`{name}` is indexed by {}; a name in `Records` is indexed 0, 1, 2, and on, \
                     without gaps",
                    indices.join(", ")
                ),
            ));
        }
        let len = list.len();
        let elems = list.iter().map(|&(_, id)| {
            let id = id as usize;
            quote!(#ids[#id])
        });
        fields.push(quote!(#(#[doc = #docs])* pub #field: [::hex_db::Id; #len]));
        values.push(quote!(#field: [#(#elems),*]));
    }

    let db = internal("db");
    Ok(quote! {
        /// The named records [`insert`] creates, by their names in the
        /// blueprint.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub struct Records {
            #(#fields,)*
        }

        /// Creates the blueprint's top-level records and returns the named
        /// ones.
        #[allow(unused_parens, clippy::all)]
        pub fn insert(
            #db: &mut ::hex_db::Database,
        ) -> ::core::result::Result<Records, ::hex_db::BlueprintError> {
            #body
            ::core::result::Result::Ok(Records { #(#values,)* })
        }
    })
}

/// The function creating a record from the template `t`, and the hidden
/// type of the same name whose `__applyK` functions apply `t` to an existing
/// record with its first `K` arguments: what a spread of `t` from another
/// blueprint calls.
fn template(p: &Program, text: &Text, t: &Template) -> Result<TokenStream> {
    let name_span = template_name_span(p, text, t);
    let name = ident(p.name(t.name), name_span)?;
    let mut params = Vec::new();
    let mut args = Vec::new();
    for param in &t.params {
        let span = text
            .token_after(param.span.start, 1, p.name(param.name))
            .unwrap_or_else(|| text.span_at(param.span.start));
        let id = ident(p.name(param.name), span)?;
        let mut cursor = Cursor {
            tokens: text.tokens_in(param.span.start, param.span.end),
            pos: 2,
            fallback: span,
        };
        let ty = ty(p, param.ty, &mut cursor)?;
        args.push(quote!(#id: #ty));
        params.push(id);
    }
    // `__applyN` applies the template with all `N` arguments. Applying with
    // the first `k`, when every later parameter has a default, fills those
    // in: a spread from another blueprint gives its arguments in order and
    // may leave defaulted ones out.
    let full = format_ident!("__apply{}", t.params.len());
    let mut shorter = Vec::new();
    let mut e = Emitter::new(p, text, params.clone());
    for k in (0..t.params.len()).rev() {
        if t.params[k].default.is_none() {
            break;
        }
        let given = &params[..k];
        let given_args = &args[..k];
        let mut fills = Vec::new();
        for param in &t.params[k..] {
            let default = param.default.expect("checked above");
            let mut cursor = Cursor { tokens: Vec::new(), pos: 0, fallback: Span::call_site() };
            let ty = ty(p, param.ty, &mut cursor)?;
            let value = e.value(default, true)?;
            let alias = internal("__T");
            let bound = internal("__value");
            fills.push(quote! {
                {
                    type #alias = #ty;
                    let #bound: #alias = #value;
                    #bound
                }
            });
        }
        let name = format_ident!("__apply{}", k);
        let db = internal("db");
        let root = internal("__root");
        shorter.push(quote! {
            #[doc(hidden)]
            #[allow(unused_parens, clippy::all)]
            pub fn #name(
                #db: &mut ::hex_db::Database,
                #root: ::hex_db::Id,
                #(#given_args),*
            ) -> ::core::result::Result<(), ::hex_db::BlueprintError> {
                Self::#full(#db, #root, #(#given,)* #(#fills),*)
            }
        });
    }
    let created = Emitter::new(p, text, params.clone()).body(&t.unit, None)?;
    let root = internal("__root");
    let applied = Emitter::new(p, text, params).body(&t.unit, Some(&root))?;
    let ids = internal("__ids");
    let db = internal("db");

    let docs = text.docs_at(t.span.start);
    let docs = if docs.is_empty() {
        let line =
            format!(" Creates a record from the template `{}` and returns its id.", p.name(t.name));
        quote!(#[doc = #line])
    } else {
        quote!(#(#[doc = #docs])*)
    };
    let hidden = ident(p.name(t.name), Span::call_site())?;
    Ok(quote! {
        #docs
        #[allow(unused_parens, clippy::all)]
        pub fn #name(
            #db: &mut ::hex_db::Database,
            #(#args),*
        ) -> ::core::result::Result<::hex_db::Id, ::hex_db::BlueprintError> {
            #created
            ::core::result::Result::Ok(#ids[0])
        }

        #[doc(hidden)]
        #[allow(non_camel_case_types)]
        pub enum #hidden {}

        impl #hidden {
            #[doc(hidden)]
            #[allow(unused_parens, clippy::all)]
            pub fn #full(
                #db: &mut ::hex_db::Database,
                #root: ::hex_db::Id,
                #(#args),*
            ) -> ::core::result::Result<(), ::hex_db::BlueprintError> {
                #applied
                ::core::result::Result::Ok(())
            }

            #(#shorter)*
        }
    })
}

/// The tokens of a parameter's type as written, matched to its segments in
/// order.
struct Cursor<'a> {
    tokens: Vec<(&'a str, Span)>,
    pos: usize,
    fallback: Span,
}

impl Cursor<'_> {
    /// The span of the next token written `text`, moving past it; the
    /// fallback, without moving, when no token after is.
    fn find(&mut self, text: &str) -> Span {
        match self.tokens[self.pos.min(self.tokens.len())..]
            .iter()
            .position(|&(t, _)| t == text)
        {
            Some(i) => {
                let span = self.tokens[self.pos + i].1;
                self.pos += i + 1;
                span
            }
            None => self.fallback,
        }
    }
}

/// A template parameter's type, as written.
fn ty(p: &Program, t: TypeId, cursor: &mut Cursor<'_>) -> Result<TokenStream> {
    Ok(match p.ty(t) {
        Type::Path(path, args) => {
            let segments = p
                .path(path)
                .iter()
                .map(|&s| {
                    let name = p.name(s);
                    ident(name, cursor.find(name))
                })
                .collect::<Result<Vec<_>>>()?;
            let args = p.type_args(args);
            if args.is_empty() {
                quote!(#(#segments)::*)
            } else {
                let args = args
                    .iter()
                    .map(|a| match *a {
                        TypeArg::Type(t) => ty(p, t, cursor),
                        TypeArg::Int(n) => {
                            let mut lit = Literal::u64_unsuffixed(n);
                            lit.set_span(cursor.find(&n.to_string()));
                            Ok(quote!(#lit))
                        }
                    })
                    .collect::<Result<Vec<_>>>()?;
                quote!(#(#segments)::*<#(#args),*>)
            }
        }
        Type::Array(elem, len) => {
            let elem = ty(p, elem, cursor)?;
            let mut lit = Literal::u64_unsuffixed(len);
            lit.set_span(cursor.find(&len.to_string()));
            quote!([#elem; #lit])
        }
        Type::Tuple(list) => {
            let list = p
                .type_list(list)
                .iter()
                .map(|&t| ty(p, t, cursor))
                .collect::<Result<Vec<_>>>()?;
            quote!((#(#list,)*))
        }
    })
}

/// One record's entries from one spread of another blueprint's template to
/// the next; the base comes first, with no spread.
#[derive(Default)]
struct Segment<'e> {
    /// The spread starting the segment: the template, its arguments, and
    /// where it is written.
    apply: Option<(PathId, Slice, hex_db_blueprint::Span)>,
    removes: Vec<&'e Entry>,
    sets: Vec<Set>,
    edges: Vec<&'e Entry>,
}

/// `entries`, a record's, split into segments.
fn segments(entries: &[Entry]) -> Vec<Segment<'_>> {
    let mut segments = vec![Segment::default()];
    for entry in entries {
        match *entry {
            Entry::Apply { template, args, span } => {
                segments.push(Segment { apply: Some((template, args, span)), ..Segment::default() })
            }
            Entry::Set { path, value, span } => segments
                .last_mut()
                .expect("there is a base")
                .sets
                .push((path, value, span)),
            Entry::Edge { .. } => segments
                .last_mut()
                .expect("there is a base")
                .edges
                .push(entry),
            Entry::Remove { .. } | Entry::RemoveEdge { .. } => segments
                .last_mut()
                .expect("there is a base")
                .removes
                .push(entry),
        }
    }
    segments
}

/// Builds the body creating one unit's records.
struct Emitter<'a> {
    p: &'a Program,
    text: &'a Text,
    /// The function's parameters, by position.
    params: Vec<Ident>,
    /// Statements run before any id is reserved: texts formatted from
    /// parameters.
    hoisted: Vec<TokenStream>,
}

impl<'a> Emitter<'a> {
    fn new(p: &'a Program, text: &'a Text, params: Vec<Ident>) -> Self {
        Self { p, text, params, hoisted: Vec::new() }
    }

    fn span(&self, offset: u32) -> Span {
        self.text.span_at(offset)
    }

    /// The path an entry starting at `offset` names, `skip` tokens in.
    fn path(&self, path: PathId, offset: u32, skip: usize) -> Result<TokenStream> {
        user_path(self.p, self.text, path, offset, skip)
    }

    /// The statements creating `unit`'s records, or, with `root`, applying
    /// the unit to the existing record `root` as its record 0 and creating
    /// the rest.
    ///
    /// The parameters that edges target and `root` are checked to be alive,
    /// and texts are formatted from parameters, before any id is reserved.
    /// Then every id is reserved, the records' bases are placed with their
    /// components a group at a time, `root`'s base removals and values are
    /// written, table rows are put, and the bases' edges are related in
    /// record order. Last, each record's segments after its base run in
    /// record order: the spread of another blueprint's template, then the
    /// removals, values, and edges written after it.
    fn body(&mut self, unit: &Unit, root: Option<&Ident>) -> Result<TokenStream> {
        let db = internal("db");
        let reserved = internal("__r");
        let ids = internal("__ids");
        let n = unit.records.len();
        let first = usize::from(root.is_some());

        // Each spread of one of the blueprint's own templates, inlined,
        // refers to its function, so the spread leads to the template.
        let mut navigation = Vec::new();
        for &(name, span) in &unit.spreads {
            let name = self.p.name(name);
            let Some(s) = self.text.token_after(span.start, 2, name) else {
                continue;
            };
            let name = ident(name, s)?;
            navigation.push(quote!(let _ = #name;));
        }

        // Parameters an edge targets are checked to be alive first.
        let mut checked: Vec<u32> = Vec::new();
        for entry in &unit.entries {
            if let Entry::Edge { target, .. } = *entry
                && let Value::Param(i) = self.p.value(target)
                && !checked.contains(&i)
            {
                checked.push(i);
            }
        }
        let mut checks: Vec<TokenStream> = checked
            .iter()
            .map(|&i| {
                let param = self.param(i, Span::call_site());
                quote! {
                    if !#db.is_alive(#param) {
                        return ::core::result::Result::Err(
                            ::hex_db::BlueprintError::NotAlive(::hex_db::NotAlive(#param)),
                        );
                    }
                }
            })
            .collect();
        if let Some(root) = root {
            checks.insert(
                0,
                quote! {
                    if !#db.is_alive(#root) {
                        return ::core::result::Result::Err(
                            ::hex_db::BlueprintError::NotAlive(::hex_db::NotAlive(#root)),
                        );
                    }
                },
            );
        }

        let records: Vec<Vec<Segment<'_>>> = (0..(n as u32))
            .map(|record| segments(unit.entries(record)))
            .collect();

        // Records placed with the same component and table paths in their
        // bases form a group.
        let mut groups: Vec<(Vec<PathId>, Vec<u32>)> = Vec::new();
        for (record, segments) in records.iter().enumerate().skip(first) {
            let mut key: Vec<PathId> = segments[0].sets.iter().map(|s| s.0).collect();
            if key.is_empty() {
                continue;
            }
            key.sort_by_key(|path| self.p.path_text(*path));
            match groups.iter_mut().find(|(k, _)| *k == key) {
                Some((_, members)) => members.push(record as u32),
                None => groups.push((key, vec![record as u32])),
            }
        }

        let mut arrays = Vec::new();
        let mut places = Vec::new();
        let mut puts = Vec::new();
        for (g, (key, members)) in groups.iter().enumerate() {
            let values = format_ident!("__g{}", g, span = Span::mixed_site());
            let base = &records[members[0] as usize][0];
            let paths = key
                .iter()
                .map(|&path| {
                    let span = base
                        .sets
                        .iter()
                        .find(|s| s.0 == path)
                        .expect("every record of a group sets every path of its key")
                        .2;
                    self.path(path, span.start, 0)
                })
                .collect::<Result<Vec<_>>>()?;

            let mut rows = Vec::new();
            for &record in members {
                let mut row = Vec::new();
                for &path in key {
                    let &(path, value, span) = records[record as usize][0]
                        .sets
                        .iter()
                        .find(|s| s.0 == path)
                        .expect("every record of a group sets every path of its key");
                    let path_tokens = self.path(path, span.start, 0)?;
                    row.push(self.entry(&path_tokens, value)?);
                }
                rows.push(quote!((#(#row,)*)));
            }
            arrays.push(quote! {
                let #values = [#(#rows),*];
            });

            let slots: Vec<usize> = members.iter().map(|&r| (r as usize) - first).collect();
            let indices: Vec<usize> = members.iter().map(|&r| r as usize).collect();
            let fields: Vec<Literal> = (0..key.len()).map(Literal::usize_unsuffixed).collect();
            let set = set_key(&paths, self.brace(unit, members[0] as usize));
            let v = internal("__v");
            let w = internal("__w");
            places.push(quote! {
                {
                    #set
                    if __N != 0 {
                        // SAFETY: `__SET` holds the components among the
                        // paths, in order, and the writer writes each of them
                        // in that order with `RowWriter::component`.
                        unsafe {
                            #reserved.__place(__SET.id(), [#(#slots),*], &#values, |#v, #w| {
                                #(<#paths as ::hex_db::Item>::write(&#v.#fields, #w);)*
                            });
                        }
                    }
                }
            });
            puts.push(quote! {
                for (__index, #v) in [#(#indices),*].into_iter().zip(&#values) {
                    #(<#paths as ::hex_db::Item>::put(#db, #ids[__index], &#v.#fields);)*
                }
            });
        }

        // The root's base: its removals, then its values. A new root has
        // nothing to remove, so only the targets the removals name are
        // evaluated.
        let mut root_steps = Vec::new();
        if n > 0 {
            let base = &records[0][0];
            for entry in &base.removes {
                match (root, entry) {
                    (Some(_), _) => root_steps.push(self.remove(entry, 0)?),
                    (None, Entry::RemoveEdge { target, .. }) => {
                        let target = self.value(*target, false)?;
                        root_steps.push(quote!(let _ = #target;));
                    }
                    (None, _) => {}
                }
            }
            if root.is_some() && !base.sets.is_empty() {
                root_steps.push(self.write(unit, &base.sets, 0)?);
            }
        }

        let mut edges = Vec::new();
        for (record, segments) in records.iter().enumerate() {
            for entry in &segments[0].edges {
                edges.push(self.edge(unit, record, entry)?);
            }
        }

        let mut late = Vec::new();
        for (record, segments) in records.iter().enumerate() {
            for segment in &segments[1..] {
                let (template, args, span) = segment
                    .apply
                    .expect("a segment after the base starts with a spread");
                late.push(self.apply(template, args, span, record)?);
                for entry in &segment.removes {
                    late.push(self.remove(entry, record)?);
                }
                if !segment.sets.is_empty() {
                    late.push(self.write(unit, &segment.sets, record)?);
                }
                for entry in &segment.edges {
                    late.push(self.edge(unit, record, entry)?);
                }
            }
        }

        let hoisted = &self.hoisted;
        let reserve = match root {
            None => {
                let mutable = if places.is_empty() { quote!() } else { quote!(mut) };
                quote! {
                    let #mutable #reserved = #db.reserve::<#n>()?;
                    #[allow(unused_variables)]
                    let #ids: [::hex_db::Id; #n] = *#reserved.ids();
                    #(#arrays)*
                    #(#places)*
                    #reserved.finish();
                }
            }
            Some(root) if n == 1 => quote! {
                #[allow(unused_variables)]
                let #ids: [::hex_db::Id; 1] = [#root];
            },
            Some(root) => {
                let rest = n - 1;
                let mutable = if places.is_empty() { quote!() } else { quote!(mut) };
                quote! {
                    let #mutable #reserved = #db.reserve::<#rest>()?;
                    #[allow(unused_variables)]
                    let #ids: [::hex_db::Id; #n] = {
                        let mut __all = [#root; #n];
                        __all[1..].copy_from_slice(#reserved.ids());
                        __all
                    };
                    #(#arrays)*
                    #(#places)*
                    #reserved.finish();
                }
            }
        };
        Ok(quote! {
            #(#navigation)*
            #(#checks)*
            #(#hoisted)*
            #reserve
            #(#root_steps)*
            #(#puts)*
            #(#edges)*
            #(#late)*
        })
    }

    /// The span of the brace opening `record`'s body, or of its first token
    /// for a template's root, which has none.
    fn brace(&self, unit: &Unit, record: usize) -> Span {
        let start = unit.records[record].span.start;
        self.text
            .first_from(start, "{")
            .unwrap_or_else(|| self.span(start))
    }

    /// The parameter at position `i`, as written at `span`.
    fn param(&self, i: u32, span: Span) -> Ident {
        let mut param = self.params[i as usize].clone();
        param.set_span(span);
        param
    }

    /// Writes `sets`, values written for `record` after it is placed, to
    /// its components and puts its table rows.
    fn write(&mut self, unit: &Unit, sets: &[Set], record: usize) -> Result<TokenStream> {
        let db = internal("db");
        let ids = internal("__ids");
        let v = internal("__v");
        let w = internal("__w");
        let mut paths = Vec::new();
        let mut values = Vec::new();
        for &(path, value, span) in sets {
            let path = self.path(path, span.start, 0)?;
            values.push(self.entry(&path, value)?);
            paths.push(path);
        }
        let fields: Vec<Literal> = (0..sets.len()).map(Literal::usize_unsuffixed).collect();
        let set = set_key(&paths, self.brace(unit, record));
        Ok(quote! {
            {
                let #v = (#(#values,)*);
                #set
                if __N != 0 {
                    // SAFETY: `__SET` holds the components among the paths,
                    // in order, and the writer writes each of them in that
                    // order with `RowWriter::component`.
                    unsafe {
                        #db.__write(#ids[#record], __SET.id(), &#v, |#v, #w| {
                            #(<#paths as ::hex_db::Item>::write(&#v.#fields, #w);)*
                        })
                        .expect("a blueprint's record is live when it is written");
                    }
                }
                #(<#paths as ::hex_db::Item>::put(#db, #ids[#record], &#v.#fields);)*
            }
        })
    }

    /// Removes what `entry`, a removal, names from `record`.
    fn remove(&mut self, entry: &Entry, record: usize) -> Result<TokenStream> {
        let db = internal("db");
        let ids = internal("__ids");
        Ok(match *entry {
            Entry::Remove { path, span } => {
                let path = self.path(path, span.start, 1)?;
                quote! {
                    <#path as ::hex_db::Removable>::remove(#db, #ids[#record]);
                }
            }
            Entry::RemoveEdge { rel, target, span } => {
                let rel = self.path(rel, span.start, 1)?;
                let target = self.value(target, false)?;
                quote! {
                    let _ = #db.unrelate::<#rel>(#ids[#record], #target);
                }
            }
            _ => unreachable!("a removal is `Remove` or `RemoveEdge`"),
        })
    }

    /// Applies the template of another blueprint at `template`, with
    /// `args`, to `record`.
    fn apply(
        &mut self,
        template: PathId,
        args: Slice,
        span: hex_db_blueprint::Span,
        record: usize,
    ) -> Result<TokenStream> {
        let db = internal("db");
        let ids = internal("__ids");
        let named = self.path(template, span.start, 2)?;
        let callee = path_tokens(self.p, template, Span::call_site())?;
        let args: Vec<ValueId> = self.p.items(args).to_vec();
        // `__applyK` takes the first `K` arguments; the template defines it
        // for its number of parameters and for each shorter run whose later
        // parameters all have defaults.
        let apply = Ident::new(&format!("__apply{}", args.len()), Span::call_site());
        let args = args
            .into_iter()
            .map(|arg| {
                if let Value::Struct(_) = self.p.value(arg) {
                    return Err(Error::new(
                        self.span(self.p.value_span(arg).start),
                        "an argument to a template of another blueprint is written with its \
                         type's path",
                    ));
                }
                self.value(arg, false)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(quote! {
            let _ = #named;
            #callee::#apply(#db, #ids[#record], #(#args),*)?;
        })
    }

    /// Relates `entry`, an edge from `record`.
    fn edge(&mut self, unit: &Unit, record: usize, entry: &Entry) -> Result<TokenStream> {
        let db = internal("db");
        let ids = internal("__ids");
        let Entry::Edge { rel, target, payload, span } = *entry else {
            unreachable!("an edge is `Edge`");
        };
        let rel_tokens = self.path(rel, span.start, 0)?;
        let target_tokens = self.value(target, false)?;
        let described = format!("{}({})", self.p.path_text(rel), self.describe(unit, target));
        let call = match payload {
            None => quote! {
                #db.relate::<#rel_tokens>(#ids[#record], #target_tokens)
            },
            Some(payload) => {
                let value = self.value(payload, true)?;
                let alias = internal("__T");
                let bound = internal("__value");
                quote! {
                    #db.relate_with::<#rel_tokens>(#ids[#record], #target_tokens, {
                        type #alias = <#rel_tokens as ::hex_db::Relation>::Payload;
                        let #bound: #alias = #value;
                        #bound
                    })
                }
            }
        };
        Ok(quote! {
            #call.map_err(|e| ::hex_db::BlueprintError::__relate(e, #described))?;
        })
    }

    /// How an error names `target`, an edge's target.
    fn describe(&self, unit: &Unit, target: ValueId) -> String {
        match self.p.value(target) {
            Value::Record(r) => match unit.records[r as usize].name {
                Some(name) => match name.index {
                    Some(i) => format!("{}[{i}]", self.p.name(name.symbol)),
                    None => self.p.name(name.symbol).to_string(),
                },
                None => "an unnamed record".to_string(),
            },
            Value::Param(i) => format!("${}", self.params[i as usize]),
            _ => unreachable!("an edge targets a record or a parameter"),
        }
    }

    /// The value of an entry setting the item at `path_tokens`: `value`,
    /// typed as the item's value, or the item's bare value.
    fn entry(&mut self, path_tokens: &TokenStream, value: Option<ValueId>) -> Result<TokenStream> {
        Ok(match value {
            Some(value) => {
                let value = self.value(value, true)?;
                let alias = internal("__T");
                let bound = internal("__value");
                quote! {
                    {
                        type #alias = <#path_tokens as ::hex_db::Item>::Value;
                        let #bound: #alias = #value;
                        #bound
                    }
                }
            }
            None => quote! {
                <#path_tokens as ::hex_db::Bare>::bare()
            },
        })
    }

    /// `v` as an expression. At the top of a value (`top`), its type is
    /// `__T`: a struct without a path is a `__T`, and a single-segment
    /// path, call, or struct names a variant of `__T`.
    fn value(&mut self, v: ValueId, top: bool) -> Result<TokenStream> {
        let span = self.p.value_span(v);
        let s = self.span(span.start);
        let alias = internal("__T");
        Ok(match self.p.value(v) {
            Value::Int(t) | Value::Float(t) => {
                let mut lit: Literal = self
                    .p
                    .str(t)
                    .parse()
                    .map_err(|_| Error::new(s, "a number Rust does not accept"))?;
                lit.set_span(s);
                quote!(#lit)
            }
            Value::Bool(b) => {
                let b = Ident::new(if b { "true" } else { "false" }, s);
                quote!(#b)
            }
            Value::Str(t) => {
                let mut lit = Literal::string(self.p.str(t));
                lit.set_span(s);
                // The call takes the text's place, so a text too long for its
                // `Str` fails at the text.
                quote_spanned!(s=> const { ::hex_db::Str::lit(#lit) })
            }
            Value::Format(pieces) => self.format(v, pieces)?,
            Value::Struct(fields) => {
                if !top {
                    return Err(Error::new(
                        s,
                        "a struct value inside another value is written with its type's path",
                    ));
                }
                let fields = self.fields(fields)?;
                quote!(#alias { #(#fields),* })
            }
            Value::Array(items) => {
                let items = self.items(items)?;
                quote!([#(#items),*])
            }
            Value::Path(path) => self.named(path, top, span.start, &alias)?,
            Value::Tuple(path, items) => {
                let path = self.named(path, top, span.start, &alias)?;
                let items = self.items(items)?;
                quote!(#path(#(#items),*))
            }
            Value::Named(path, fields) => {
                let path = self.named(path, top, span.start, &alias)?;
                let fields = self.fields(fields)?;
                quote!(#path { #(#fields),* })
            }
            Value::Record(r) => {
                let ids = internal("__ids");
                let r = r as usize;
                quote!(#ids[#r])
            }
            Value::Param(i) => {
                let name = self.params[i as usize].to_string();
                let name = name.trim_start_matches("r#");
                let at = self.text.token_after(span.start, 1, name).unwrap_or(s);
                let param = self.param(i, at);
                quote!(#param)
            }
            Value::Neg(a) => {
                let a = self.value(a, false)?;
                quote!((-#a))
            }
            Value::Bin(op, a, b) => {
                let a = self.value(a, false)?;
                let b = self.value(b, false)?;
                let op = match op {
                    Op::Add => quote_spanned!(s=> +),
                    Op::Sub => quote_spanned!(s=> -),
                    Op::Mul => quote_spanned!(s=> *),
                    Op::Div => quote_spanned!(s=> /),
                    Op::Rem => quote_spanned!(s=> %),
                };
                quote!((#a #op #b))
            }
            Value::Cast(a, ty) => {
                let a = self.value(a, false)?;
                // The type is the cast's last token.
                let at = self
                    .text
                    .tokens_in(span.start, span.end)
                    .last()
                    .filter(|&&(t, _)| t == ty.name())
                    .map_or(s, |&(_, at)| at);
                let ty = Ident::new(ty.name(), at);
                quote!((#a as #ty))
            }
        })
    }

    /// The path of a variant, struct, or constant written at `offset`: a
    /// variant of `__T` when it is a single segment at the top of a value.
    fn named(&self, path: PathId, top: bool, offset: u32, alias: &Ident) -> Result<TokenStream> {
        let path_tokens = self.path(path, offset, 0)?;
        if top && (self.p.path(path).len() == 1) {
            return Ok(quote!(#alias::#path_tokens));
        }
        Ok(path_tokens)
    }

    fn fields(&mut self, fields: Slice) -> Result<Vec<TokenStream>> {
        let fields: Vec<(Symbol, ValueId)> = self.p.fields(fields).to_vec();
        fields
            .into_iter()
            .map(|(name, value)| {
                let start = self.p.value_span(value).start;
                let text = self.p.name(name);
                // The field's name is written two tokens before its value,
                // with a colon between.
                let span = self
                    .text
                    .token_before(start, 2, text)
                    .unwrap_or_else(|| self.span(start));
                let name = ident(text, span)?;
                let value = self.value(value, false)?;
                Ok(quote!(#name: #value))
            })
            .collect()
    }

    fn items(&mut self, items: Slice) -> Result<Vec<TokenStream>> {
        let items: Vec<ValueId> = self.p.items(items).to_vec();
        items.into_iter().map(|v| self.value(v, false)).collect()
    }

    /// A text with holes showing parameters: formatted with `format_str!`
    /// before any id is reserved, into a variable the value names.
    fn format(&mut self, v: ValueId, pieces: Slice) -> Result<TokenStream> {
        let span = self.p.value_span(v);
        let s = self.span(span.start);
        let mut fmt = String::new();
        let mut args = Vec::new();
        for piece in self.p.pieces(pieces) {
            match *piece {
                Piece::Text(t) => {
                    let t = self.p.str(t);
                    if t.contains('\0') {
                        return Err(Error::new(s, "a blueprint's text cannot hold a NUL"));
                    }
                    fmt.push_str(&t.replace('{', "{{").replace('}', "}}"));
                }
                Piece::Hole { value, spec } => {
                    let spec = self.p.str(spec);
                    if spec.is_empty() {
                        fmt.push_str("{}");
                    } else {
                        fmt.push_str(&format!("{{:{spec}}}"));
                    }
                    // A hole shows a parameter whole; it is named at the
                    // text holding it, so a type error lands there.
                    let Value::Param(i) = self.p.value(value) else {
                        unreachable!("a hole left for run time shows a parameter");
                    };
                    let param = self.param(i, s);
                    args.push(quote!(#param));
                }
            }
        }
        let var = format_ident!("__s{}", self.hoisted.len(), span = Span::mixed_site());
        let written = self.text.slice(span.start, span.end).to_string();
        let fmt = Literal::string(&fmt);
        self.hoisted.push(quote! {
            let #var = ::hex_db::format_str!(#fmt, #(#args),*)
                .map_err(|e| ::hex_db::BlueprintError::__text(e, #written))?;
        });
        Ok(quote!(#var))
    }
}

/// The constants and statics naming the set of the components among
/// `paths`: `__N`, how many there are, and `__SET`, registered with the
/// database, after checking that no component is named twice in the record
/// whose body opens at `brace`, where a failed check lands.
fn set_key(paths: &[TokenStream], brace: Span) -> TokenStream {
    let m = paths.len();
    let mut args = Group::new(Delimiter::Parenthesis, quote!(path));
    args.set_span(brace);
    let callee = quote_spanned!(brace=> ::hex_db::__repeated);
    let fail = quote!(#callee #args);
    quote! {
        const __N: usize = 0 #(+ (<#paths as ::hex_db::Item>::COMPONENT.is_some() as usize))*;
        const __KEYS: [&'static ::hex_db::ComponentKey; __N] =
            ::hex_db::__select_keys::<#m, __N>([#(<#paths as ::hex_db::Item>::COMPONENT),*]);
        const _: () = {
            if let ::core::option::Option::Some(path) =
                ::hex_db::ComponentKey::find_repeated(&__KEYS)
            {
                #fail;
            }
        };
        static __SLOT: ::hex_db::KeySlot = ::hex_db::KeySlot::new();
        static __SET: ::hex_db::SetKey = ::hex_db::SetKey::new(&__SLOT, &__KEYS);
        ::hex_db::__inventory::submit! { ::hex_db::Declared::Set(&__SET) }
    }
}
