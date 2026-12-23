use crate::{
    Error, Span,
    symbols::{Symbol, Symbols},
};

/// A token's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tok {
    Ident,
    Int,
    Float,
    /// A string without holes.
    Str,
    RawStr,
    /// A string's text up to and including its first hole's `{`.
    FmtHead,
    /// A hole's end, `:spec}` or `}`, then text up to and including the
    /// next hole's `{`.
    FmtMid,
    /// A hole's end, then text up to and including the closing `"`.
    FmtTail,
    Use,
    Pub,
    Mod,
    Template,
    For,
    In,
    Super,
    True,
    False,
    As,
    ColonColon,
    Colon,
    Comma,
    Semi,
    DotDot,
    Arrow,
    LArrow,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Bang,
    Dollar,
    Eq,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Lt,
    Gt,
    Eof,
}

impl Tok {
    /// How the token is written, for messages. Tokens with varying text
    /// describe their kind.
    pub(crate) fn describe(self) -> &'static str {
        match self {
            Tok::Ident => "a name",
            Tok::Int => "an integer",
            Tok::Float => "a float",
            Tok::Str | Tok::RawStr | Tok::FmtHead => "a string",
            Tok::FmtMid | Tok::FmtTail => "the end of a hole",
            Tok::Use => "`use`",
            Tok::Pub => "`pub`",
            Tok::Mod => "`mod`",
            Tok::Template => "`template`",
            Tok::For => "`for`",
            Tok::In => "`in`",
            Tok::Super => "`super`",
            Tok::True => "`true`",
            Tok::False => "`false`",
            Tok::As => "`as`",
            Tok::ColonColon => "`::`",
            Tok::Colon => "`:`",
            Tok::Comma => "`,`",
            Tok::Semi => "`;`",
            Tok::DotDot => "`..`",
            Tok::Arrow => "`->`",
            Tok::LArrow => "`<-`",
            Tok::LParen => "`(`",
            Tok::RParen => "`)`",
            Tok::LBracket => "`[`",
            Tok::RBracket => "`]`",
            Tok::LBrace => "`{`",
            Tok::RBrace => "`}`",
            Tok::Bang => "`!`",
            Tok::Dollar => "`$`",
            Tok::Eq => "`=`",
            Tok::Plus => "`+`",
            Tok::Minus => "`-`",
            Tok::Star => "`*`",
            Tok::Slash => "`/`",
            Tok::Percent => "`%`",
            Tok::Lt => "`<`",
            Tok::Gt => "`>`",
            Tok::Eof => "the end of the input",
        }
    }
}

const KEYWORDS: [(&str, Tok); 10] = [
    ("use", Tok::Use),
    ("pub", Tok::Pub),
    ("mod", Tok::Mod),
    ("template", Tok::Template),
    ("for", Tok::For),
    ("in", Tok::In),
    ("super", Tok::Super),
    ("true", Tok::True),
    ("false", Tok::False),
    ("as", Tok::As),
];

/// The suffixes an integer literal may take.
pub(crate) const INT_SUFFIXES: [&str; 12] = [
    "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize",
];

/// The suffixes a float literal may take.
pub(crate) const FLOAT_SUFFIXES: [&str; 2] = ["f32", "f64"];

/// A source's tokens, as parallel arrays. The last token is `Eof`.
pub(crate) struct Tokens {
    pub(crate) kind: Vec<Tok>,
    pub(crate) start: Vec<u32>,
    pub(crate) end: Vec<u32>,
    /// The symbol of each `Ident` token; `Symbol::NONE` for the others.
    pub(crate) symbol: Vec<Symbol>,
}

impl Tokens {
    fn push(&mut self, kind: Tok, start: usize, end: usize, symbol: Symbol) {
        self.kind.push(kind);
        self.start.push(start as u32);
        self.end.push(end as u32);
        self.symbol.push(symbol);
    }
}

/// Splits `text` into tokens, interning names into `symbols`.
pub(crate) fn lex(text: &str, symbols: &mut Symbols) -> Result<Tokens, Error> {
    let bytes = text.as_bytes();
    let mut tokens = Tokens {
        kind: Vec::with_capacity(text.len() / 3),
        start: Vec::with_capacity(text.len() / 3),
        end: Vec::with_capacity(text.len() / 3),
        symbol: Vec::with_capacity(text.len() / 3),
    };
    let error = |start: usize, end: usize, message: String| {
        Error::new(Span::new(start as u32, end as u32), message)
    };

    // The open parentheses and brackets of each hole being lexed, innermost
    // last.
    let mut holes: Vec<u32> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let start = i;
        if let Some(&depth) = holes.last() {
            let ends = match b {
                b'}' => depth == 0,
                b':' => (depth == 0) && (bytes.get(i + 1) != Some(&b':')),
                b'{' => {
                    return Err(error(start, start + 1, "a hole cannot hold `{`".into()));
                }
                _ => false,
            };
            if ends {
                let (kind, end) =
                    string_rest(bytes, start, false).map_err(|(at, m)| error(at, at + 1, m))?;
                tokens.push(kind, start, end, Symbol::NONE);
                if kind == Tok::FmtTail {
                    holes.pop();
                }
                i = end;
                continue;
            }
            match b {
                b'(' | b'[' => *holes.last_mut().expect("a hole is open") += 1,
                b')' | b']' => {
                    let depth = holes.last_mut().expect("a hole is open");
                    *depth = depth.saturating_sub(1);
                }
                _ => {}
            }
        }
        match b {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let mut depth = 1;
                i += 2;
                while depth > 0 {
                    match (bytes.get(i), bytes.get(i + 1)) {
                        (None, _) => {
                            return Err(error(start, start + 2, "unterminated comment".into()));
                        }
                        (Some(b'/'), Some(b'*')) => {
                            depth += 1;
                            i += 2;
                        }
                        (Some(b'*'), Some(b'/')) => {
                            depth -= 1;
                            i += 2;
                        }
                        _ => i += 1,
                    }
                }
            }
            b'r' if (bytes.get(i + 1) == Some(&b'#'))
                && bytes
                    .get(i + 2)
                    .is_some_and(|&c| c.is_ascii_alphabetic() || (c == b'_')) =>
            {
                let mut j = i + 2;
                while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                    j += 1;
                }
                tokens.push(Tok::Ident, start, j, symbols.intern(&text[start..j]));
                i = j;
            }
            b'r' if matches!(bytes.get(i + 1), Some(b'"' | b'#')) => {
                let mut hashes = 0;
                let mut j = i + 1;
                while bytes.get(j) == Some(&b'#') {
                    hashes += 1;
                    j += 1;
                }
                if bytes.get(j) != Some(&b'"') {
                    return Err(error(start, j, "expected `\"` to open a raw string".into()));
                }
                j += 1;
                loop {
                    match bytes.get(j) {
                        None => {
                            return Err(error(start, j, "unterminated raw string".into()));
                        }
                        Some(b'"')
                            if bytes[(j + 1)..].len() >= hashes
                                && bytes[(j + 1)..(j + 1 + hashes)].iter().all(|&c| c == b'#') =>
                        {
                            j += 1 + hashes;
                            break;
                        }
                        Some(_) => j += 1,
                    }
                }
                tokens.push(Tok::RawStr, start, j, Symbol::NONE);
                i = j;
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let word = &text[start..i];
                match KEYWORDS.iter().find(|(k, _)| *k == word) {
                    Some(&(_, kw)) => {
                        // `super` also leads paths, where it is a segment.
                        let symbol = if kw == Tok::Super {
                            symbols.intern(word)
                        } else {
                            Symbol::NONE
                        };
                        tokens.push(kw, start, i, symbol);
                    }
                    None => tokens.push(Tok::Ident, start, i, symbols.intern(word)),
                }
            }
            b'0'..=b'9' => {
                let (kind, end) = number(bytes, start).map_err(|(at, m)| error(start, at, m))?;
                tokens.push(kind, start, end, Symbol::NONE);
                i = end;
            }
            b'"' => {
                let (kind, end) =
                    string_rest(bytes, start, true).map_err(|(at, m)| error(at, at + 1, m))?;
                tokens.push(kind, start, end, Symbol::NONE);
                if kind == Tok::FmtHead {
                    holes.push(0);
                }
                i = end;
            }
            _ => {
                let next = bytes.get(i + 1).copied();
                let (kind, len) = match (b, next) {
                    (b':', Some(b':')) => (Tok::ColonColon, 2),
                    (b'.', Some(b'.')) => (Tok::DotDot, 2),
                    (b'-', Some(b'>')) => (Tok::Arrow, 2),
                    (b'<', Some(b'-')) => (Tok::LArrow, 2),
                    (b':', _) => (Tok::Colon, 1),
                    (b',', _) => (Tok::Comma, 1),
                    (b';', _) => (Tok::Semi, 1),
                    (b'(', _) => (Tok::LParen, 1),
                    (b')', _) => (Tok::RParen, 1),
                    (b'[', _) => (Tok::LBracket, 1),
                    (b']', _) => (Tok::RBracket, 1),
                    (b'{', _) => (Tok::LBrace, 1),
                    (b'}', _) => (Tok::RBrace, 1),
                    (b'!', _) => (Tok::Bang, 1),
                    (b'$', _) => (Tok::Dollar, 1),
                    (b'=', _) => (Tok::Eq, 1),
                    (b'+', _) => (Tok::Plus, 1),
                    (b'-', _) => (Tok::Minus, 1),
                    (b'*', _) => (Tok::Star, 1),
                    (b'/', _) => (Tok::Slash, 1),
                    (b'%', _) => (Tok::Percent, 1),
                    (b'<', _) => (Tok::Lt, 1),
                    (b'>', _) => (Tok::Gt, 1),
                    _ => {
                        let c = text[start..].chars().next().unwrap_or('?');
                        let message = if c == '\'' {
                            "character literals are not supported; use a string".to_string()
                        } else {
                            format!("unexpected character `{c}`")
                        };
                        return Err(error(start, start + c.len_utf8(), message));
                    }
                };
                tokens.push(kind, start, start + len, Symbol::NONE);
                i += len;
            }
        }
    }
    if !holes.is_empty() {
        return Err(error(text.len(), text.len(), "unterminated string".into()));
    }
    tokens.push(Tok::Eof, text.len(), text.len(), Symbol::NONE);
    Ok(tokens)
}

/// Lexes the rest of a string from `start`: its opening `"` when `open`,
/// otherwise the `:` or `}` ending a hole, with the hole's spec up to its
/// `}`. Then text runs to the next hole's `{` or the closing `"`, `{{` and
/// `}}` standing for braces. Returns the token's kind and end, or the offset
/// and message of what is wrong.
fn string_rest(bytes: &[u8], start: usize, open: bool) -> Result<(Tok, usize), (usize, String)> {
    let mut j = start + 1;
    if !open && (bytes[start] == b':') {
        loop {
            match bytes.get(j) {
                None | Some(b'"') => return Err((start, "unterminated hole".into())),
                Some(b'{') => return Err((j, "a spec cannot hold `{`".into())),
                Some(b'}') => break,
                Some(_) => j += 1,
            }
        }
        j += 1;
    }
    loop {
        match (bytes.get(j), bytes.get(j + 1)) {
            (None, _) => return Err((start, "unterminated string".into())),
            (Some(b'\\'), Some(b'u')) if bytes.get(j + 2) == Some(&b'{') => {
                // `\u{..}` names a character; its braces are not a hole.
                j += 3;
                while bytes.get(j).is_some_and(|&c| (c != b'}') && (c != b'"')) {
                    j += 1;
                }
                if bytes.get(j) == Some(&b'}') {
                    j += 1;
                }
            }
            (Some(b'\\'), _) => j += 2,
            (Some(b'{'), Some(b'{')) | (Some(b'}'), Some(b'}')) => j += 2,
            (Some(b'{'), _) => {
                let kind = if open { Tok::FmtHead } else { Tok::FmtMid };
                return Ok((kind, j + 1));
            }
            (Some(b'}'), _) => {
                return Err((j, "a `}` in a string is written `}}`".into()));
            }
            (Some(b'"'), _) => {
                let kind = if open { Tok::Str } else { Tok::FmtTail };
                return Ok((kind, j + 1));
            }
            (Some(_), _) => j += 1,
        }
    }
}

/// Lexes the number starting at `start`, returning its kind and end, or the
/// offset and message of what is wrong with it.
fn number(bytes: &[u8], start: usize) -> Result<(Tok, usize), (usize, String)> {
    let mut i = start;
    let radix = match (bytes[i], bytes.get(i + 1)) {
        (b'0', Some(b'x')) => 16,
        (b'0', Some(b'o')) => 8,
        (b'0', Some(b'b')) => 2,
        _ => 10,
    };

    let mut float = false;
    if radix != 10 {
        i += 2;
        let digits = i;
        while i < bytes.len() && (bytes[i] == b'_' || (bytes[i] as char).is_digit(radix)) {
            i += 1;
        }
        if !bytes[digits..i].iter().any(|&c| c != b'_') {
            return Err((i, "expected digits after the radix prefix".into()));
        }
    } else {
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
        if bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
            float = true;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                i += 1;
            }
        }
        if matches!(bytes.get(i), Some(b'e' | b'E')) {
            let mut j = i + 1;
            if matches!(bytes.get(j), Some(b'+' | b'-')) {
                j += 1;
            }
            let digits = j;
            while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b'_') {
                j += 1;
            }
            if !bytes[digits..j].iter().any(|&c| c != b'_') {
                return Err((j, "expected digits in the exponent".into()));
            }
            float = true;
            i = j;
        }
    }

    let suffix_start = i;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    let suffix = std::str::from_utf8(&bytes[suffix_start..i]).unwrap_or("");
    if suffix.is_empty() {
        return Ok((if float { Tok::Float } else { Tok::Int }, i));
    }
    if FLOAT_SUFFIXES.contains(&suffix) && (radix == 10) {
        return Ok((Tok::Float, i));
    }
    if INT_SUFFIXES.contains(&suffix) && !float {
        return Ok((Tok::Int, i));
    }
    Err((i, format!("invalid suffix `{suffix}` for a number")))
}
