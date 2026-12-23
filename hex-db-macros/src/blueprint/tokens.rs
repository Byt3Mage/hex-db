use proc_macro2::{Delimiter, Span, TokenStream, TokenTree};
use syn::{Error, LitStr, Result};

/// A macro's input as blueprint text, with the span of the token at each
/// offset and the doc comments written before tokens.
pub struct Text {
    pub text: String,
    /// The start offset and span of each token written, in order.
    spans: Vec<(u32, Span)>,
    /// The doc comment lines written before the token at each offset, in
    /// order.
    docs: Vec<(u32, Vec<String>)>,
}

impl Text {
    /// Writes `input`'s tokens as text, a space between tokens except after
    /// a punctuation joined to the next. Doc comments are taken out and kept
    /// for the token after them; any other attribute is an error.
    pub fn new(input: TokenStream) -> Result<Self> {
        let mut text = Self { text: String::new(), spans: Vec::new(), docs: Vec::new() };
        let mut pending = Vec::new();
        text.walk(input, &mut pending)?;
        Ok(text)
    }

    /// The span of the token at or before `offset`.
    pub fn span_at(&self, offset: u32) -> Span {
        match self.spans.partition_point(|&(start, _)| start <= offset) {
            0 => Span::call_site(),
            i => self.spans[i - 1].1,
        }
    }

    /// The doc comment lines written before the token at `offset`.
    pub fn docs_at(&self, offset: u32) -> &[String] {
        match self.docs.binary_search_by_key(&offset, |(at, _)| *at) {
            Ok(i) => &self.docs[i].1,
            Err(_) => &[],
        }
    }

    /// The text from `start` to `end`.
    pub fn slice(&self, start: u32, end: u32) -> &str {
        &self.text[(start as usize)..(end as usize)]
    }

    /// The index of the token starting at `offset`, if one does.
    fn index(&self, offset: u32) -> Option<usize> {
        self.spans
            .binary_search_by_key(&offset, |&(start, _)| start)
            .ok()
    }

    /// The text of the token at index `i`, if there is one.
    fn token_text(&self, i: usize) -> Option<&str> {
        let start = self.spans.get(i)?.0 as usize;
        let end = self
            .spans
            .get(i + 1)
            .map_or(self.text.len(), |&(next, _)| next as usize);
        Some(self.text[start..end].trim_end())
    }

    /// The span of the token `skip` tokens after the one starting at
    /// `offset`, if its text is `expect`.
    pub fn token_after(&self, offset: u32, skip: usize, expect: &str) -> Option<Span> {
        let i = self.index(offset)? + skip;
        (self.token_text(i)? == expect).then(|| self.spans[i].1)
    }

    /// The span of the token `back` tokens before the one starting at
    /// `offset`, if its text is `expect`.
    pub fn token_before(&self, offset: u32, back: usize, expect: &str) -> Option<Span> {
        let i = self.index(offset)?.checked_sub(back)?;
        (self.token_text(i)? == expect).then(|| self.spans[i].1)
    }

    /// The span of each segment of the path written `skip` tokens after the
    /// token starting at `offset`, if its segments are `segments`.
    pub fn path_spans(&self, offset: u32, skip: usize, segments: &[&str]) -> Option<Vec<Span>> {
        let mut i = self.index(offset)? + skip;
        let mut spans = Vec::with_capacity(segments.len());
        for (k, &segment) in segments.iter().enumerate() {
            if k > 0 {
                if (self.token_text(i)? != ":") || (self.token_text(i + 1)? != ":") {
                    return None;
                }
                i += 2;
            }
            if self.token_text(i)? != segment {
                return None;
            }
            spans.push(self.spans[i].1);
            i += 1;
        }
        Some(spans)
    }

    /// The span of the first token at or after `offset` whose text is
    /// `expect`.
    pub fn first_from(&self, offset: u32, expect: &str) -> Option<Span> {
        let from = self.spans.partition_point(|&(at, _)| at < offset);
        (from..self.spans.len())
            .find(|&i| self.token_text(i) == Some(expect))
            .map(|i| self.spans[i].1)
    }

    /// The text and span of each token starting from `start` up to `end`.
    pub fn tokens_in(&self, start: u32, end: u32) -> Vec<(&str, Span)> {
        let from = self.spans.partition_point(|&(at, _)| at < start);
        let to = self.spans.partition_point(|&(at, _)| at < end);
        (from..to)
            .filter_map(|i| Some((self.token_text(i)?, self.spans[i].1)))
            .collect()
    }

    fn walk(&mut self, input: TokenStream, pending: &mut Vec<String>) -> Result<()> {
        let tokens: Vec<TokenTree> = input.into_iter().collect();
        let mut i = 0;
        while i < tokens.len() {
            match &tokens[i] {
                TokenTree::Punct(p) if p.as_char() == '#' => {
                    let inner = matches!(&tokens.get(i + 1), Some(TokenTree::Punct(q)) if q.as_char() == '!');
                    let at = if inner { i + 2 } else { i + 1 };
                    match tokens.get(at) {
                        Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Bracket => {
                            let line = doc_line(g.stream()).ok_or_else(|| {
                                Error::new(
                                    p.span(),
                                    "a blueprint takes no attributes other than doc comments",
                                )
                            })?;
                            // An inner doc comment documents nothing a blueprint emits.
                            if !inner {
                                pending.push(line);
                            }
                            i = at + 1;
                            continue;
                        }
                        _ => {
                            self.token(p.as_char().to_string(), p.span(), pending);
                            self.text.push(' ');
                        }
                    }
                }
                TokenTree::Group(g) => {
                    let (open, close) = match g.delimiter() {
                        Delimiter::Parenthesis => ("(", ")"),
                        Delimiter::Bracket => ("[", "]"),
                        Delimiter::Brace => ("{", "}"),
                        Delimiter::None => ("", ""),
                    };
                    if !open.is_empty() {
                        self.token(open.to_string(), g.span_open(), pending);
                        self.text.push(' ');
                    }
                    self.walk(g.stream(), pending)?;
                    if !close.is_empty() {
                        self.token(close.to_string(), g.span_close(), pending);
                        self.text.push(' ');
                    }
                }
                TokenTree::Ident(ident) => {
                    self.token(ident.to_string(), ident.span(), pending);
                    self.text.push(' ');
                }
                TokenTree::Punct(p) => {
                    self.token(p.as_char().to_string(), p.span(), pending);
                    if p.spacing() == proc_macro2::Spacing::Alone {
                        self.text.push(' ');
                    }
                }
                TokenTree::Literal(lit) => {
                    self.token(lit.to_string(), lit.span(), pending);
                    self.text.push(' ');
                }
            }
            i += 1;
        }
        Ok(())
    }

    /// Writes one token's text, recording its span, and the pending doc
    /// lines as its docs.
    fn token(&mut self, text: String, span: Span, pending: &mut Vec<String>) {
        let at = self.text.len() as u32;
        if !pending.is_empty() {
            self.docs.push((at, std::mem::take(pending)));
        }
        self.spans.push((at, span));
        self.text.push_str(&text);
    }
}

/// The line of the attribute body `doc = "line"`, if it is one.
fn doc_line(body: TokenStream) -> Option<String> {
    let tokens: Vec<TokenTree> = body.into_iter().collect();
    match tokens.as_slice() {
        [TokenTree::Ident(name), TokenTree::Punct(eq), TokenTree::Literal(lit)]
            if (name == "doc") && (eq.as_char() == '=') =>
        {
            syn::parse2::<LitStr>(TokenTree::Literal(lit.clone()).into())
                .ok()
                .map(|s| s.value())
        }
        _ => None,
    }
}
