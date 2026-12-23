//! Formatting constant values at compile time, the way Rust's `format!`
//! formats them.

use crate::program::NumTy;

/// A constant shown in a hole, with its type resolved.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Const {
    Int(i128, NumTy),
    Float(f64, NumTy),
    Str(String),
    Bool(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Display,
    Debug,
    LowerHex,
    UpperHex,
    /// `x?`: hexadecimal for integers, `Debug` for everything else.
    DebugLowerHex,
    /// `X?`, as `DebugLowerHex`.
    DebugUpperHex,
    Octal,
    Binary,
    LowerExp,
    UpperExp,
}

/// A hole's format spec: `[[fill]align][sign]['#']['0'][width]['.'
/// precision][type]`, with width and precision written as numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Spec {
    fill: char,
    align: Option<Align>,
    plus: bool,
    alt: bool,
    zero: bool,
    width: usize,
    precision: Option<usize>,
    kind: Kind,
}

/// Parses the spec `text`, the part of a hole after its `:`.
pub(crate) fn parse_spec(text: &str) -> Result<Spec, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let align_of = |c: char| match c {
        '<' => Some(Align::Left),
        '^' => Some(Align::Center),
        '>' => Some(Align::Right),
        _ => None,
    };

    let mut fill = ' ';
    let mut align = None;
    if let Some(a) = chars.get(1).copied().and_then(align_of) {
        fill = chars[0];
        align = Some(a);
        i = 2;
    } else if let Some(a) = chars.first().copied().and_then(align_of) {
        align = Some(a);
        i = 1;
    }

    let mut plus = false;
    match chars.get(i) {
        Some('+') => {
            plus = true;
            i += 1;
        }
        Some('-') => i += 1,
        _ => {}
    }

    let alt = chars.get(i) == Some(&'#');
    if alt {
        i += 1;
    }

    let zero = (chars.get(i) == Some(&'0')) && (chars.get(i + 1) != Some(&'$'));
    if zero {
        i += 1;
    }

    let number = |i: &mut usize| -> Result<Option<usize>, String> {
        let start = *i;
        while chars.get(*i).is_some_and(char::is_ascii_digit) {
            *i += 1;
        }
        if chars.get(*i) == Some(&'$') {
            return Err("width and precision are written as numbers here".into());
        }
        if *i == start {
            return Ok(None);
        }
        let digits: String = chars[start..*i].iter().collect();
        digits
            .parse()
            .map(Some)
            .map_err(|_| format!("`{digits}` is too large for a width or precision"))
    };
    let width = number(&mut i)?.unwrap_or(0);

    let mut precision = None;
    if chars.get(i) == Some(&'.') {
        i += 1;
        if chars.get(i) == Some(&'*') {
            return Err("width and precision are written as numbers here".into());
        }
        precision = Some(
            number(&mut i)?.ok_or_else(|| "expected a number after `.` in the spec".to_string())?,
        );
    }

    let rest: String = chars[i..].iter().collect();
    let kind = match rest.as_str() {
        "" => Kind::Display,
        "?" => Kind::Debug,
        "x" => Kind::LowerHex,
        "X" => Kind::UpperHex,
        "x?" => Kind::DebugLowerHex,
        "X?" => Kind::DebugUpperHex,
        "o" => Kind::Octal,
        "b" => Kind::Binary,
        "e" => Kind::LowerExp,
        "E" => Kind::UpperExp,
        _ => {
            // A width or precision that is a name ends with `$` further on.
            if rest.contains('$') {
                return Err("width and precision are written as numbers here".into());
            }
            return Err(format!("`{text}` is not a valid format spec"));
        }
    };

    Ok(Spec {
        fill,
        align,
        plus,
        alt,
        zero,
        width,
        precision,
        kind,
    })
}

/// Applies `$body` to `$v` cast to the integer type `$ty` as `$x`.
macro_rules! typed_int {
    ($v:expr, $ty:expr, |$x:ident| $body:expr) => {
        match $ty {
            NumTy::U8 => {
                let $x = $v as u8;
                $body
            }
            NumTy::U16 => {
                let $x = $v as u16;
                $body
            }
            NumTy::U32 => {
                let $x = $v as u32;
                $body
            }
            NumTy::U64 => {
                let $x = $v as u64;
                $body
            }
            NumTy::U128 => {
                let $x = $v as u128;
                $body
            }
            NumTy::Usize => {
                let $x = $v as u64;
                $body
            }
            NumTy::I8 => {
                let $x = $v as i8;
                $body
            }
            NumTy::I16 => {
                let $x = $v as i16;
                $body
            }
            NumTy::I32 => {
                let $x = $v as i32;
                $body
            }
            NumTy::I64 => {
                let $x = $v as i64;
                $body
            }
            NumTy::I128 => {
                let $x = $v;
                $body
            }
            NumTy::Isize => {
                let $x = $v as i64;
                $body
            }
            NumTy::F32 | NumTy::F64 => unreachable!("an integer has an integer type"),
        }
    };
}

/// `value` formatted by `spec`, as `format!` would format it.
pub(crate) fn format(value: &Const, spec: &Spec) -> Result<String, String> {
    match value {
        Const::Int(v, ty) => format_int(*v, *ty, spec),
        Const::Float(v, ty) => format_float(*v, *ty, spec),
        Const::Str(s) => format_text(s, spec, true),
        Const::Bool(b) => format_text(if *b { "true" } else { "false" }, spec, false),
    }
}

fn format_int(v: i128, ty: NumTy, spec: &Spec) -> Result<String, String> {
    let negative = v < 0;
    let (prefix, digits) = match spec.kind {
        Kind::Display | Kind::Debug => {
            let digits = v.unsigned_abs().to_string();
            ("", digits)
        }
        Kind::LowerHex | Kind::DebugLowerHex => ("0x", typed_int!(v, ty, |x| format!("{x:x}"))),
        Kind::UpperHex | Kind::DebugUpperHex => ("0x", typed_int!(v, ty, |x| format!("{x:X}"))),
        Kind::Octal => ("0o", typed_int!(v, ty, |x| format!("{x:o}"))),
        Kind::Binary => ("0b", typed_int!(v, ty, |x| format!("{x:b}"))),
        Kind::LowerExp | Kind::UpperExp => {
            let upper = spec.kind == Kind::UpperExp;
            let text = typed_int!(v, ty, |x| match (spec.precision, upper) {
                (Some(p), false) => format!("{x:.p$e}"),
                (Some(p), true) => format!("{x:.p$E}"),
                (None, false) => format!("{x:e}"),
                (None, true) => format!("{x:E}"),
            });
            let digits = text.trim_start_matches('-').to_string();
            let sign = sign(negative, spec.plus);
            return Ok(pad_numeric(sign, "", &digits, spec));
        }
    };
    // Display shows a sign; the radix forms show the bits, never `-`.
    let shown_negative = negative && matches!(spec.kind, Kind::Display | Kind::Debug);
    let sign = sign(shown_negative, spec.plus);
    let prefix = if spec.alt { prefix } else { "" };
    Ok(pad_numeric(sign, prefix, &digits, spec))
}

fn format_float(v: f64, ty: NumTy, spec: &Spec) -> Result<String, String> {
    let text = match spec.kind {
        Kind::Display => match (ty, spec.precision) {
            (NumTy::F32, Some(p)) => format!("{:.p$}", v as f32),
            (NumTy::F32, None) => format!("{}", v as f32),
            (_, Some(p)) => format!("{v:.p$}"),
            (_, None) => format!("{v}"),
        },
        Kind::Debug | Kind::DebugLowerHex | Kind::DebugUpperHex => match (ty, spec.precision) {
            (NumTy::F32, Some(p)) => format!("{:.p$?}", v as f32),
            (NumTy::F32, None) => format!("{:?}", v as f32),
            (_, Some(p)) => format!("{v:.p$?}"),
            (_, None) => format!("{v:?}"),
        },
        Kind::LowerExp | Kind::UpperExp => {
            let upper = spec.kind == Kind::UpperExp;
            match (ty, spec.precision, upper) {
                (NumTy::F32, Some(p), false) => format!("{:.p$e}", v as f32),
                (NumTy::F32, Some(p), true) => format!("{:.p$E}", v as f32),
                (NumTy::F32, None, false) => format!("{:e}", v as f32),
                (NumTy::F32, None, true) => format!("{:E}", v as f32),
                (_, Some(p), false) => format!("{v:.p$e}"),
                (_, Some(p), true) => format!("{v:.p$E}"),
                (_, None, false) => format!("{v:e}"),
                (_, None, true) => format!("{v:E}"),
            }
        }
        Kind::LowerHex | Kind::UpperHex | Kind::Octal | Kind::Binary => {
            return Err("a float cannot be shown in hexadecimal, octal, or binary".into());
        }
    };
    let negative = text.starts_with('-');
    let digits = text.trim_start_matches('-');
    let sign = sign(negative, spec.plus && !v.is_nan());
    Ok(pad_numeric(sign, "", digits, spec))
}

/// Formats text or a boolean. `Debug` of text quotes and escapes it and
/// ignores width, as `str`'s `Debug` does; a boolean's `Debug` is its
/// `Display`.
fn format_text(text: &str, spec: &Spec, is_str: bool) -> Result<String, String> {
    match spec.kind {
        Kind::Display => {}
        Kind::Debug | Kind::DebugLowerHex | Kind::DebugUpperHex => {
            if is_str {
                return Ok(format!("{text:?}"));
            }
        }
        _ => {
            let what = if is_str { "text" } else { "a boolean" };
            return Err(format!(
                "{what} cannot be shown in hexadecimal, octal, binary, or exponent form"
            ));
        }
    }
    let shown: String = match spec.precision {
        Some(p) => text.chars().take(p).collect(),
        None => text.to_string(),
    };
    Ok(pad(
        &shown,
        spec.fill,
        spec.align.unwrap_or(Align::Left),
        spec.width,
    ))
}

fn sign(negative: bool, plus: bool) -> &'static str {
    if negative {
        "-"
    } else if plus {
        "+"
    } else {
        ""
    }
}

/// A number's sign, prefix, and digits, padded to the spec's width: with
/// zeros after the sign and prefix under `0`, otherwise with the fill,
/// aligned right by default.
fn pad_numeric(sign: &str, prefix: &str, digits: &str, spec: &Spec) -> String {
    let len = sign.chars().count() + prefix.chars().count() + digits.chars().count();
    if spec.zero {
        let zeros = spec.width.saturating_sub(len);
        let mut out = String::with_capacity(len + zeros);
        out.push_str(sign);
        out.push_str(prefix);
        out.extend(std::iter::repeat_n('0', zeros));
        out.push_str(digits);
        return out;
    }
    let body = format!("{sign}{prefix}{digits}");
    pad(
        &body,
        spec.fill,
        spec.align.unwrap_or(Align::Right),
        spec.width,
    )
}

/// `body` padded with `fill` to `width` characters, aligned by `align`.
fn pad(body: &str, fill: char, align: Align, width: usize) -> String {
    let len = body.chars().count();
    let padding = width.saturating_sub(len);
    let (before, after) = match align {
        Align::Left => (0, padding),
        Align::Right => (padding, 0),
        Align::Center => ((padding / 2), padding.div_ceil(2)),
    };
    let mut out = String::with_capacity(body.len() + (padding * fill.len_utf8()));
    out.extend(std::iter::repeat_n(fill, before));
    out.push_str(body);
    out.extend(std::iter::repeat_n(fill, after));
    out
}
