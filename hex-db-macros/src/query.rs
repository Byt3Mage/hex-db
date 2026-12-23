//! Expanding `query!`. Each error fails compilation at the tokens at fault:
//!
//! A clause is one of the six, given once, with at least one term:
//!
//! ```compile_fail
//! # use hex_db::{query, schema};
//! # schema! { pub component Pos: f32; }
//! type Q = query! { where Pos };
//! ```
//!
//! ```compile_fail
//! # use hex_db::{query, schema};
//! # schema! { pub component Pos: f32; pub component Vel: f32; }
//! type Q = query! { select Pos select Vel };
//! ```
//!
//! ```compile_fail
//! # use hex_db::{query, schema};
//! # schema! { pub component Pos: f32; }
//! type Q = query! { select filter Pos };
//! ```
//!
//! Terms are separated by commas:
//!
//! ```compile_fail
//! # use hex_db::{query, schema};
//! # schema! { pub component Pos: f32; pub component Vel: f32; }
//! type Q = query! { select Pos Vel };
//! ```
//!
//! `up` only reads:
//!
//! ```compile_fail
//! # use hex_db::{query, schema};
//! # schema! { pub component World: f32; pub relation ChildOf { hierarchy } }
//! type Q = query! { select mut World(up ChildOf) };
//! ```
//!
//! `id` and `commands` are selected, plainly:
//!
//! ```compile_fail
//! # use hex_db::{query, schema};
//! # schema! { pub component Pos: f32; }
//! type Q = query! { select ?id, Pos };
//! ```
//!
//! ```compile_fail
//! # use hex_db::{query, schema};
//! # schema! { pub table Stats { hp: u32 } }
//! type Q = query! { join id };
//! ```
//!
//! ```compile_fail
//! # use hex_db::{query, schema};
//! # schema! { pub component Pos: f32; }
//! type Q = query! { select Pos, mut commands };
//! ```
//!
//! ```compile_fail
//! # use hex_db::{query, schema};
//! # schema! { pub table Stats { hp: u32 } }
//! type Q = query! { join commands };
//! ```
//!
//! `?` and `up` belong to selected and joined terms:
//!
//! ```compile_fail
//! # use hex_db::{query, schema};
//! # schema! { pub table Stats { hp: u32 } }
//! type Q = query! { using ?Table<Stats> };
//! ```
//!
//! ```compile_fail
//! # use hex_db::{query, schema};
//! # schema! { pub component Pos: f32; pub relation ChildOf { hierarchy } }
//! type Q = query! { filter Pos(up ChildOf) };
//! ```
//!
//! ```compile_fail
//! # use hex_db::{query, schema};
//! # schema! { pub component Pos: f32; }
//! type Q = query! { filter ?Pos };
//! ```
//!
//! `using` names its wrapper:
//!
//! ```compile_fail
//! # use hex_db::{query, schema};
//! # schema! { pub table Stats { hp: u32 } }
//! type Q = query! { using Stats };
//! ```
//!
//! A query cascades in one relation, and a table-driven one not at all:
//!
//! ```compile_fail
//! # use hex_db::{query, schema};
//! # schema! { pub component Pos: f32; pub relation A { hierarchy } pub relation B { hierarchy } }
//! type Q = query! { select Pos cascade A, B };
//! ```
//!
//! ```compile_fail
//! # use hex_db::{query, schema};
//! # schema! { pub component Pos: f32; pub table Stats { hp: u32 } pub relation ChildOf { hierarchy } }
//! type Q = query! { from Stats select Pos cascade ChildOf };
//! ```

use proc_macro2::TokenStream;
use quote::{ToTokens, quote};
use syn::{
    Error, GenericArgument, Ident, Path, PathArguments, Result, Token, parenthesized,
    parse::{Parse, ParseStream},
    spanned::Spanned,
};

/// The clauses of a query, in the order they are listed in errors.
const CLAUSES: [&str; 6] = ["select", "join", "using", "filter", "cascade", "from"];

/// A selected or joined term.
struct Term {
    optional: bool,
    mutable: bool,
    path: Path,
    /// The relation read through, for `(up R)`.
    up: Option<Path>,
}

/// A selected term: a keyword, or a component.
enum Selected {
    Keyword(Keyword, Ident),
    Term(Term),
}

/// A term written as a keyword in `select`.
#[derive(Clone, Copy)]
enum Keyword {
    /// `id`, the record's id: `Id`.
    Id,
    /// `commands`, a recorder of the database's commands: `Commands`.
    Commands,
}

impl Keyword {
    /// The keyword `path` is, if it is the bare `id` or `commands`.
    fn of(path: &Path) -> Option<Self> {
        if path.leading_colon.is_some()
            || (path.segments.len() != 1)
            || !path.segments[0].arguments.is_none()
        {
            return None;
        }
        let ident = &path.segments[0].ident;
        if ident == "id" {
            Some(Self::Id)
        } else if ident == "commands" {
            Some(Self::Commands)
        } else {
            None
        }
    }

    /// The keyword as written.
    fn word(self) -> &'static str {
        match self {
            Self::Id => "id",
            Self::Commands => "commands",
        }
    }

    /// The type it stands for, in `hex_db`.
    fn type_name(self) -> &'static str {
        match self {
            Self::Id => "Id",
            Self::Commands => "Commands",
        }
    }

    /// What it is, for errors.
    fn meaning(self) -> &'static str {
        match self {
            Self::Id => "the record's id",
            Self::Commands => "a recorder of the database's commands",
        }
    }
}

/// A whole table or relation: `Table<T>` or `Rel<R>`, and whether it is
/// written.
struct Using {
    mutable: bool,
    path: Path,
}

/// A filter term: whether it is negated, and the component.
struct Filter {
    negated: bool,
    path: Path,
}

/// A parsed query.
#[derive(Default)]
struct Query {
    select: Option<Vec<Selected>>,
    join: Option<Vec<Term>>,
    using: Option<Vec<Using>>,
    filter: Option<Vec<Filter>>,
    cascade: Option<(Ident, Path)>,
    from: Option<(Ident, bool, Path)>,
}

/// Whether the next token starts a clause: one of [`CLAUSES`], not raw.
fn at_clause(input: ParseStream) -> bool {
    let fork = input.fork();
    match fork.parse::<Ident>() {
        Ok(ident) => CLAUSES.contains(&ident.to_string().as_str()),
        Err(_) => false,
    }
}

/// Parses `clause`'s terms with `term`, separated by commas, up to the next
/// clause or the end.
fn terms<T>(
    input: ParseStream,
    clause: &Ident,
    mut term: impl FnMut(ParseStream) -> Result<T>,
) -> Result<Vec<T>> {
    let mut out = Vec::new();
    while !input.is_empty() && !at_clause(input) {
        out.push(term(input)?);
        if input.is_empty() || at_clause(input) {
            break;
        }
        if !input.peek(Token![,]) {
            return Err(input.error("expected `,` between terms, or the next clause"));
        }
        input.parse::<Token![,]>()?;
    }
    if out.is_empty() {
        return Err(Error::new(clause.span(), format!("`{clause}` lists at least one term")));
    }
    Ok(out)
}

/// Fails at `path` when it is a keyword, which only `select` takes.
fn reject_keyword(path: &Path) -> Result<()> {
    if let Some(keyword) = Keyword::of(path) {
        return Err(Error::new(
            path.span(),
            format!("`{}` is {}, given in `select`", keyword.word(), keyword.meaning()),
        ));
    }
    Ok(())
}

/// Fails when the next token is `?`, which `clause` doesn't take.
fn reject_optional(input: ParseStream, clause: &str) -> Result<()> {
    if input.peek(Token![?]) {
        return Err(input.error(format!(
            "`?` makes a selected or joined term optional; `{clause}` takes none"
        )));
    }
    Ok(())
}

/// Fails when the next token opens `(up ..)`, which `clause` doesn't take.
fn reject_up(input: ParseStream, clause: &str) -> Result<()> {
    if input.peek(syn::token::Paren) {
        return Err(input.error(format!(
            "`up` reads a parent's value in `select` or `join`; `{clause}` takes none"
        )));
    }
    Ok(())
}

impl Term {
    fn parse(input: ParseStream) -> Result<Self> {
        let optional = input.parse::<Option<Token![?]>>()?.is_some();
        let mutable = input.parse::<Option<Token![mut]>>()?;
        let path: Path = input.parse()?;
        let mut up = None;
        if input.peek(syn::token::Paren) {
            let content;
            parenthesized!(content in input);
            let keyword: Ident = content.parse()?;
            if keyword != "up" {
                return Err(Error::new(keyword.span(), "expected `up`, as in `World(up ChildOf)`"));
            }
            if let Some(mutable) = mutable {
                return Err(Error::new(
                    mutable.span(),
                    "`up` only reads: a parent's value can't be written through its child",
                ));
            }
            let relation: Path = content.parse()?;
            if !content.is_empty() {
                return Err(content.error("expected `)` after the relation"));
            }
            up = Some(relation);
        }
        Ok(Self { optional, mutable: mutable.is_some(), path, up })
    }
}

impl Parse for Query {
    fn parse(input: ParseStream) -> Result<Self> {
        let mut query = Query::default();
        while !input.is_empty() {
            let clause: Ident = input.parse().map_err(|_| {
                input.error(
                    "expected a clause: `select`, `join`, `using`, `filter`, `cascade`, or `from`",
                )
            })?;
            let name = clause.to_string();
            if !CLAUSES.contains(&name.as_str()) {
                return Err(Error::new(
                    clause.span(),
                    "expected a clause: `select`, `join`, `using`, `filter`, `cascade`, or `from`",
                ));
            }
            let given = match name.as_str() {
                "select" => query.select.is_some(),
                "join" => query.join.is_some(),
                "using" => query.using.is_some(),
                "filter" => query.filter.is_some(),
                "cascade" => query.cascade.is_some(),
                _ => query.from.is_some(),
            };
            if given {
                return Err(Error::new(
                    clause.span(),
                    format!("`{clause}` is given twice; list all its terms in one clause"),
                ));
            }

            match name.as_str() {
                "select" => {
                    let selected = terms(input, &clause, |input| {
                        let fork = input.fork();
                        let optional = fork.parse::<Option<Token![?]>>()?.is_some();
                        let mutable = fork.parse::<Option<Token![mut]>>()?.is_some();
                        if let Ok(path) = fork.parse::<Path>()
                            && let Some(keyword) = Keyword::of(&path)
                        {
                            if optional || mutable || fork.peek(syn::token::Paren) {
                                return Err(Error::new(
                                    path.span(),
                                    format!("`{}` takes no `?`, `mut`, or `up`", keyword.word()),
                                ));
                            }
                            let ident: Ident = input.parse()?;
                            return Ok(Selected::Keyword(keyword, ident));
                        }
                        Term::parse(input).map(Selected::Term)
                    })?;
                    query.select = Some(selected);
                }
                "join" => {
                    let joined = terms(input, &clause, |input| {
                        let term = Term::parse(input)?;
                        reject_keyword(&term.path)?;
                        Ok(term)
                    })?;
                    query.join = Some(joined);
                }
                "using" => {
                    let used = terms(input, &clause, |input| {
                        reject_optional(input, "using")?;
                        let mutable = input.parse::<Option<Token![mut]>>()?.is_some();
                        let path: Path = input.parse()?;
                        reject_keyword(&path)?;
                        reject_up(input, "using")?;
                        Ok(Using { mutable, path })
                    })?;
                    query.using = Some(used);
                }
                "filter" => {
                    let filters = terms(input, &clause, |input| {
                        reject_optional(input, "filter")?;
                        let negated = input.parse::<Option<Token![!]>>()?.is_some();
                        let path: Path = input.parse()?;
                        reject_keyword(&path)?;
                        reject_up(input, "filter")?;
                        Ok(Filter { negated, path })
                    })?;
                    query.filter = Some(filters);
                }
                "cascade" => {
                    let mut relations = terms(input, &clause, |input| {
                        reject_optional(input, "cascade")?;
                        let path: Path = input.parse()?;
                        reject_keyword(&path)?;
                        reject_up(input, "cascade")?;
                        Ok(path)
                    })?;
                    if relations.len() > 1 {
                        return Err(Error::new(
                            relations[1].span(),
                            "a query cascades in one relation",
                        ));
                    }
                    query.cascade = Some((clause, relations.remove(0)));
                }
                _ => {
                    let mut stores = terms(input, &clause, |input| {
                        reject_optional(input, "from")?;
                        let mutable = input.parse::<Option<Token![mut]>>()?.is_some();
                        let path: Path = input.parse()?;
                        reject_keyword(&path)?;
                        reject_up(input, "from")?;
                        Ok((mutable, path))
                    })?;
                    if stores.len() > 1 {
                        return Err(Error::new(
                            stores[1].1.span(),
                            "a query is driven by one table or relation",
                        ));
                    }
                    let (mutable, path) = stores.remove(0);
                    query.from = Some((clause, mutable, path));
                }
            }
        }

        if let (Some(_), Some((cascade, _))) = (&query.from, &query.cascade) {
            return Err(Error::new(
                cascade.span(),
                "a table-driven query visits the table's rows in their order, so it can't cascade",
            ));
        }
        Ok(query)
    }
}

/// `&'static path` or `&'static mut path`. Query terms borrow nothing
/// themselves; the lifetime lets the type stand anywhere, struct fields
/// included.
fn reference(mutable: bool, path: &Path) -> TokenStream {
    if mutable { quote!(&'static mut #path) } else { quote!(&'static #path) }
}

/// `term`, reading or writing through `wrap`, made optional and read
/// through a parent as written.
fn term_type(term: &Term, wrap: impl Fn(TokenStream) -> TokenStream) -> TokenStream {
    let mut ty = wrap(reference(term.mutable, &term.path));
    if let Some(relation) = &term.up {
        ty = quote!(::hex_db::Up<#relation, #ty>);
    }
    if term.optional {
        ty = quote!(::core::option::Option<#ty>);
    }
    ty
}

/// `Table<T>` or `Rel<R>` with its argument borrowed as written: `Table<&T>`,
/// `Rel<&mut R>`.
fn using_type(used: &Using) -> Result<TokenStream> {
    let mut path = used.path.clone();
    let last = path.segments.last_mut().expect("a path has a segment");
    let PathArguments::AngleBracketed(args) = &mut last.arguments else {
        return Err(Error::new(
            used.path.span(),
            "`using` names a whole table or relation with its wrapper, as in `Table<Stats>` or `Rel<Likes>`",
        ));
    };
    if args.args.len() != 1 {
        return Err(Error::new(
            args.span(),
            "`using` takes one table or relation in its wrapper, as in `Table<Stats>`",
        ));
    }
    let GenericArgument::Type(inner) = &args.args[0] else {
        return Err(Error::new(
            args.args[0].span(),
            "`using` takes a table or relation in its wrapper, as in `Table<Stats>`",
        ));
    };
    let inner = inner.to_token_stream();
    let borrowed: syn::Type = if used.mutable {
        syn::parse_quote!(&'static mut #inner)
    } else {
        syn::parse_quote!(&'static #inner)
    };
    args.args[0] = GenericArgument::Type(borrowed);
    Ok(path.into_token_stream())
}

/// `items` as one type: `()` for none, the item for one, a tuple for more.
fn tuple(items: Vec<TokenStream>) -> TokenStream {
    match items.len() {
        0 => quote!(()),
        1 => items.into_iter().next().expect("one item"),
        _ => quote!((#(#items,)*)),
    }
}

/// Expands `query!` into the query type its clauses describe.
pub fn expand(input: TokenStream) -> Result<TokenStream> {
    let query: Query = syn::parse2(input)?;

    let mut data = Vec::new();
    for selected in query.select.iter().flatten() {
        data.push(match selected {
            Selected::Keyword(keyword, ident) => {
                let name = Ident::new(keyword.type_name(), ident.span());
                quote!(::hex_db::#name)
            }
            Selected::Term(term) => term_type(term, |ty| ty),
        });
    }
    for term in query.join.iter().flatten() {
        data.push(term_type(term, |ty| quote!(::hex_db::Row<#ty>)));
    }
    for used in query.using.iter().flatten() {
        data.push(using_type(used)?);
    }

    let mut filters = Vec::new();
    for filter in query.filter.iter().flatten() {
        let path = &filter.path;
        filters.push(if filter.negated {
            quote!(::hex_db::Without<#path>)
        } else {
            quote!(::hex_db::With<#path>)
        });
    }
    if let Some((_, relation)) = &query.cascade {
        filters.push(quote!(::hex_db::Cascade<#relation>));
    }

    let data = tuple(data);
    let filters = tuple(filters);
    Ok(match &query.from {
        Some((_, mutable, path)) => {
            let store = reference(*mutable, path);
            quote!(::hex_db::TableQuery<#store, #data, #filters>)
        }
        None => quote!(::hex_db::Query<#data, #filters>),
    })
}

#[cfg(test)]
mod tests {
    use proc_macro2::{TokenStream, TokenTree};

    /// Every identifier in `tokens` placed at a range of `source`, with its
    /// text and that text of the source.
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

    /// Only the query's own tokens carry its spans: every identifier placed
    /// in the text is the identifier written there, apart from `Id` and
    /// `Commands`, placed at the `id` and `commands` they stand for.
    #[test]
    fn only_written_identifiers_carry_spans() {
        let source = "
            select  id, Local, mut World, ?game::World(up ChildOf), commands
            join    Stats, ?mut Loot
            using   Table<Score>, mut Rel<Likes>
            filter  Alive, !Static
            cascade ChildOf
        ";
        let out = super::expand(source.parse().unwrap()).unwrap();
        let mut idents = Vec::new();
        placed(out, source, &mut idents);
        for (ident, written) in &idents {
            assert!(
                (ident == written)
                    || ((ident == "Id") && (written == "id"))
                    || ((ident == "Commands") && (written == "commands")),
                "`{ident}` is placed at `{written}`"
            );
        }
        for name in [
            "Local", "World", "game", "ChildOf", "Stats", "Loot", "Table", "Score", "Rel", "Likes",
            "Alive", "Static",
        ] {
            assert!(
                idents.iter().any(|(i, w)| (i == name) && (w == name)),
                "`{name}` keeps its span"
            );
        }
    }
}
