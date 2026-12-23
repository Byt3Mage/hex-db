//! Expanding `blueprint!`. Each error fails compilation at the tokens at
//! fault:
//!
//! A blueprint starts with its module:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { a { Hostile } }
//! # fn main() {}
//! ```
//!
//! A blueprint names one module:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { mod t; use super::*; mod u; a { Hostile } }
//! # fn main() {}
//! ```
//!
//! A spread names a template in scope:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { mod t; use super::*; a { ..nope } }
//! # fn main() {}
//! ```
//!
//! A template of another blueprint takes its arguments in order, and those without defaults are given:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { pub mod m; use super::*; template g($hp: u32) { Health: $hp } }
//! blueprint! { mod t; use super::*; a { ..m::g(hp: 1) } }
//! # fn main() {}
//! ```
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { pub mod m; use super::*; template g($hp: u32) { Health: $hp } }
//! blueprint! { mod t; use super::*; a { ..m::g } }
//! # fn main() {}
//! ```
//!
//! A template and a `use` do not bring in the same name:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { pub mod m; use super::*; template g { Hostile } }
//! blueprint! { mod t; use super::*; use super::m::g; template g { Hostile } }
//! # fn main() {}
//! ```
//!
//! A name in `Records` is indexed 0 to N - 1, without gaps:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { mod t; use super::*; for i in 1..3 { n[i] { Hostile } } }
//! # fn main() {}
//! ```
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { mod t; use super::*; n { Hostile } n[0] { Hostile } }
//! # fn main() {}
//! ```
//!
//! A value is written for a component or a table, not a relation:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { mod t; use super::*; a { Likes: 1 } }
//! # fn main() {}
//! ```
//!
//! A component named without a value is a tag or has a default:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { mod t; use super::*; a { Health } }
//! # fn main() {}
//! ```
//!
//! Text fits its `Str`:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { mod t; use super::*; a { Name: "toolong" } }
//! # fn main() {}
//! ```
//!
//! A record holds a component once, however its paths are written:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { mod t; use super::*; a { Hostile, super::Hostile } }
//! # fn main() {}
//! ```
//!
//! Removing something that is only known at run time names a component, a table, or a relation:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { pub mod m; use super::*; template g { Hostile } }
//! blueprint! { mod t; use super::*; a { ..m::g, !Plain } }
//! struct Plain;
//! # fn main() {}
//! ```
//!
//! The only attributes are doc comments:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { mod t; use super::*; #[inline] a { Hostile } }
//! # fn main() {}
//! ```
//!
//! A struct inside another value is written with its type's path:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { mod t; use super::*; a { Pos: { x: [{ y: 1 }], y: 2.0 } } }
//! # fn main() {}
//! ```
//!
//! A template beside records is not named `insert` or `Records`:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { mod t; use super::*; template insert { Hostile } a { Hostile } }
//! # fn main() {}
//! ```
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { mod t; use super::*; template Records { Hostile } a { Hostile } }
//! # fn main() {}
//! ```
//!
//! A hole shows a constant, a loop variable, or a parameter, formatted as its type allows:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { mod t; use super::*; a { Name: "{b}" } b { Hostile } }
//! # fn main() {}
//! ```
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { mod t; use super::*; a { Name: "{1.5:x}" } }
//! # fn main() {}
//! ```
//!
//! A value has its component's type:
//!
//! ```compile_fail
//! use hex_db::{Str, blueprint, schema};
//! schema! {
//!     pub component Name: Str<4>;
//!     pub component Health: u32;
//!     pub component Hostile;
//!     pub component Pos { x: f32, y: f32 }
//!     pub relation Likes {}
//! }
//! blueprint! { mod t; use super::*; a { Health: 75.0 } }
//! # fn main() {}
//! ```

mod emit;
mod tokens;

use proc_macro2::TokenStream;
use syn::{Error, Result};

use tokens::Text;

/// Expands `blueprint!`: compiles the input's text and emits its module.
pub fn expand(input: TokenStream) -> Result<TokenStream> {
    let text = Text::new(input)?;
    let source = hex_db_blueprint::Source { name: "blueprint", text: &text.text };
    let program = hex_db_blueprint::compile(source)
        .map_err(|e| Error::new(text.span_at(e.span.start), e.message))?;
    emit::module(&program, &text)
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

    /// Only the blueprint's own tokens carry its spans: every identifier
    /// placed in the text is the identifier written there, apart from the
    /// call building a text and the parameters its holes show, placed at the
    /// text, and the call failing a record that names a component twice,
    /// placed at its brace.
    #[test]
    fn only_written_identifiers_carry_spans() {
        let source = r#"
            /// Docs.
            pub(crate) mod town;
            use super::{Health, Name, Pos, Mode, Likes, ChildOf, Gait};
            use crate::other::{self, guard as g};

            /// A goblin.
            template goblin($n: u32, $hp: u32 = 30, $pos: geo::Vec<f32, 2>, $who: Id) {
                Name: "goblin_{$n}",
                Health: $hp,
                Likes($who): 3,
                !Likes($who),
                club { ChildOf(super), Name: "club", Pos: { x: 1.0, y: 2.0 } }
            }
            template marker { Hostile }

            keep {
                Name: "keep",
                Health: 3 as u32 + 2,
                Mode: Walk { speed: 2.5 },
                ..marker,
                ..g(1, keep),
                ..other::calm,
                Health: 4,
                !Hostile,
                !Likes(keep),
                ChildOf <- { inner { Name: "inner" } }
            }
            other { Mode: crate::Gait::Run(1.0) }
        "#;
        let tokens: TokenStream = source.parse().unwrap();
        let out = super::expand(tokens).unwrap();
        let mut idents = Vec::new();
        placed(out, source, &mut idents);
        assert!(idents.len() > 40, "{idents:?}");
        for (ident, written) in &idents {
            let ident = ident.trim_start_matches("r#");
            let text = written.starts_with('"') || written.starts_with("r\"");
            let text_call = text
                && (matches!(ident, "const" | "hex_db" | "Str" | "lit")
                    || written.contains(&format!("${ident}")));
            let repeated = matches!(ident, "hex_db" | "__repeated") && (written == "{");
            assert!(
                (ident == written) || text_call || repeated,
                "`{ident}` is placed at `{written}`"
            );
        }
        for name in [
            "town", "Health", "goblin", "marker", "guard", "g", "calm", "Gait", "Walk", "speed",
            "x", "u32", "geo", "Vec", "f32", "n", "hp", "who",
        ] {
            assert!(
                idents.iter().any(|(i, w)| (i == name) && (w == name)),
                "`{name}` keeps its span"
            );
        }
    }
}
