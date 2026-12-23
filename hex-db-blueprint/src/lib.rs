//! The blueprint compiler: record text to a flat, fully resolved
//! [`Program`]. Loops are unrolled, names and `super` resolved, scopes turned
//! into edges, spreads of the blueprint's own templates inlined, and
//! overrides and removals applied, so a consumer only emits what the program
//! holds. A spread of another blueprint's template stays an `Apply` entry,
//! applied when the record is created.

mod ast;
mod format;
mod lex;
mod lower;
mod parse;
mod program;
mod symbols;

use std::fmt;

pub use program::{
    Entry, Module, Name, NumTy, Op, Param, PathId, Piece, Program, Record, Slice, StrId, Template,
    Type, TypeArg, TypeId, Unit, UseItem, UseTree, UseTreeId, Value, ValueId, Vis,
};
pub use symbols::{Symbol, Symbols};

/// A blueprint's text, with the name errors give it.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    pub name: &'a str,
    pub text: &'a str,
}

/// A range of bytes in the source a program was compiled from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    #[inline]
    pub(crate) fn new(start: u32, end: u32) -> Self {
        Self { start, end }
    }

    /// The line and column, both from 1, at which the span starts in `text`.
    pub fn line_col(&self, text: &str) -> (usize, usize) {
        let before = &text[..(self.start as usize).min(text.len())];
        let line = before.matches('\n').count() + 1;
        let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        (line, col)
    }
}

/// Lexing, parsing, or lowering failed at `span`.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub span: Span,
    pub message: String,
}

impl Error {
    pub(crate) fn new(span: Span, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
        }
    }

    /// The message, prefixed with the source's name and the line and column
    /// in it.
    pub fn render(&self, source: &Source<'_>) -> String {
        let (line, col) = self.span.line_col(source.text);
        format!("{}:{line}:{col}: {}", source.name, self.message)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Compiles `source`'s module, `use` declarations, records, and
/// templates.
pub fn compile(source: Source<'_>) -> Result<Program, Error> {
    let mut symbols = Symbols::new();
    let tokens = lex::lex(source.text, &mut symbols)?;
    let ast = parse::parse(&tokens, source.text, &symbols)?;
    lower::lower(&source, &ast, symbols)
}
