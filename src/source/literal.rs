use super::{Kind, Problem, Token, name_part, scan};
use std::{borrow::Cow, ops::Range};

/// The decoded contents of a source literal, before runtime type checking.
#[derive(Debug, PartialEq, Eq)]
pub enum TextLiteral {
    Plain(String),
    Rune(char),
    Interpolated(Vec<TextPart>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum TextPart {
    Text(String),
    /// The byte range inside the braces in the original source. An expression
    /// is syntax only; lowering grants no disclosure.
    Expression(Range<usize>),
}

/// The offset of the `}` that ends an interpolation, from just after its `{`.
/// Quotes and braces inside nested literals do not count.
pub(super) fn closing_brace(text: &str) -> Option<usize> {
    brace(text, 0)
}

fn brace(text: &str, nesting: usize) -> Option<usize> {
    // Nested f-strings are rescanned at each level, so bound the levels.
    if nesting > 8 {
        return None;
    }
    let bytes = text.as_bytes();
    let (mut at, mut open) = (0, 0);
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                let word = text[..at].rfind(|c| !name_part(c)).map_or(0, |n| {
                    n + text[n..].chars().next().map_or(0, char::len_utf8)
                });
                at += match &text[word..at] {
                    "r" => text[at + 1..].find('"')? + 2,
                    prefix => string(&text[at..], prefix == "f", nesting)?,
                };
                continue;
            }
            b'\'' => {
                at += string(&text[at..], false, nesting)?;
                continue;
            }
            b'{' => open += 1,
            b'}' if open == 0 => return Some(at),
            b'}' => open -= 1,
            _ => {}
        }
        at += 1;
    }
    None
}

/// The length of the string or rune that `text` starts with, if it is closed.
fn string(text: &str, interpolated: bool, nesting: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut at = 1;
    while at < bytes.len() {
        at += match bytes[at] {
            b if b == bytes[0] => return Some(at + 1),
            b'\\' => 2,
            b'{' if interpolated && bytes.get(at + 1) == Some(&b'{') => 2,
            b'{' if interpolated => brace(&text[at + 1..], nesting + 1)? + 2,
            _ => 1,
        };
    }
    None
}

/// Decode a scanner token. Diagnostics and expressions refer to the original source.
pub fn lower_text(source: &str, token: &Token) -> Result<TextLiteral, String> {
    let raw = source
        .get(token.span.clone())
        .ok_or("invalid source token span")?;
    let scanned = scan(raw);
    if let Some(problem) = scanned.problems.first() {
        let line = token.line + problem.line;
        let column = problem.column + if problem.line == 0 { token.column } else { 0 };
        return Err(format!(
            "line {}:{}: {}",
            line + 1,
            column + 1,
            problem.message
        ));
    }
    if !matches!(scanned.tokens.as_slice(), [t] if t.kind == token.kind && t.span == (0..raw.len()))
    {
        return Err("expected a complete text or rune token".into());
    }
    if token.kind == Kind::Text && raw.starts_with("\"\"\"") {
        return block(raw)
            .map(TextLiteral::Plain)
            .map_err(|(_, msg)| msg.into());
    }
    if matches!(token.kind, Kind::Text | Kind::Rune) {
        return quoted(raw, token.span.start).map_err(|p| p.message);
    }
    Err("expected a text or rune token".into())
}

fn escape(tail: &str) -> Result<(char, usize), &'static str> {
    let simple = match tail.as_bytes().first() {
        Some(b'\\') => '\\',
        Some(b'"') => '"',
        Some(b'\'') => '\'',
        Some(b'n') => '\n',
        Some(b'r') => '\r',
        Some(b't') => '\t',
        Some(b'u') => {
            let Some((digits, _)) = tail.strip_prefix("u{").and_then(|t| t.split_once('}')) else {
                return Err(UNICODE_ESCAPE);
            };
            if digits.is_empty()
                || digits.len() > 6
                || !digits.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(UNICODE_ESCAPE);
            }
            let scalar = u32::from_str_radix(digits, 16)
                .ok()
                .and_then(char::from_u32);
            return scalar
                .map(|ch| (ch, digits.len() + 3))
                .ok_or(UNICODE_ESCAPE);
        }
        _ => return Err("unknown escape; use \\\\, \\\", \\', \\n, \\r, \\t or \\u{…}"),
    };
    Ok((simple, 1))
}

const UNICODE_ESCAPE: &str =
    "invalid \\u{…} escape: expected 1 to 6 hex digits naming a Unicode scalar";

fn problem(span: Range<usize>, message: &str) -> Problem {
    Problem {
        at: span.start,
        end: span.end,
        line: 0,
        column: span.start,
        message: message.into(),
        replacement: None,
    }
}

/// Check what is between the braces of an interpolation, except its grammar.
fn expression(text: &str, base: usize) -> Result<(), Problem> {
    let scanned = scan(text);
    if scanned.tokens.is_empty() && scanned.problems.is_empty() {
        return Err(problem(
            base - 1..base,
            "an interpolation needs an expression; use '{{' for a literal brace",
        ));
    }
    let mut depth = 0;
    for token in &scanned.tokens {
        let message = match &text[token.span.clone()] {
            _ if matches!(token.kind, Kind::Comment | Kind::Doc) => {
                "an interpolation cannot contain a comment"
            }
            ":" if depth == 0 => "an interpolation has no format after ':'; format the value first",
            "(" | "[" | "⟨" | "{" => {
                depth += 1;
                continue;
            }
            ")" | "]" | "⟩" | "}" => {
                depth -= 1;
                continue;
            }
            _ => continue,
        };
        return Err(problem(
            base + token.span.start..base + token.span.end,
            message,
        ));
    }
    match scanned.problems.into_iter().next() {
        Some(mut error) => {
            error.at += base;
            error.end += base;
            Err(error)
        }
        None => Ok(()),
    }
}

/// Decode an already delimited one-line token. Errors use token-relative
/// offsets; successful expressions use absolute source offsets.
pub(super) fn quoted(raw: &str, base: usize) -> Result<TextLiteral, Problem> {
    if let Some(text) = raw.strip_prefix("r\"") {
        return Ok(TextLiteral::Plain(text[..text.len() - 1].into()));
    }
    let interpolated = raw.starts_with("f\"");
    let rune = raw.starts_with('\'');
    let mut at = if interpolated { 2 } else { 1 };
    let end = raw.len() - 1;
    let mut text = String::new();
    let mut parts = Vec::new();
    while at < end {
        let ch = raw[at..].chars().next().unwrap();
        match ch {
            '\\' => {
                let (ch, len) =
                    escape(&raw[at + 1..end]).map_err(|msg| problem(at..at + 1, msg))?;
                text.push(ch);
                at += 1 + len;
            }
            '{' | '}' if interpolated && raw[at + 1..].starts_with(ch) => {
                text.push(ch);
                at += 2;
            }
            '{' if interpolated => {
                let start = at + 1;
                let close = closing_brace(&raw[start..end])
                    .map(|n| start + n)
                    .ok_or_else(|| {
                        problem(
                            at..at + 1,
                            "unclosed interpolation; use '{{' for a literal brace",
                        )
                    })?;
                expression(&raw[start..close], start)?;
                if !text.is_empty() {
                    parts.push(TextPart::Text(std::mem::take(&mut text)));
                }
                parts.push(TextPart::Expression(base + start..base + close));
                at = close + 1;
            }
            '}' if interpolated => {
                return Err(problem(
                    at..at + 1,
                    "unmatched '}'; use '}}' for a literal brace",
                ));
            }
            _ => {
                text.push(ch);
                at += ch.len_utf8();
            }
        }
    }
    if interpolated {
        if !text.is_empty() {
            parts.push(TextPart::Text(text));
        }
        Ok(TextLiteral::Interpolated(parts))
    } else if rune {
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(ch), None) => Ok(TextLiteral::Rune(ch)),
            _ => Err(problem(0..1, "a rune holds exactly one Unicode scalar")),
        }
    } else {
        Ok(TextLiteral::Plain(text))
    }
}

/// Decode an already delimited block. Keep the exact content line endings.
pub(super) fn block(raw: &str) -> Result<String, (usize, &'static str)> {
    let (opener, body) = raw.split_once('\n').unwrap();
    if !opener[3..].trim_matches([' ', '\t', '\r']).is_empty() {
        return Err((
            0,
            "text after an opening \"\"\" must start on the next line",
        ));
    }
    let body_end = body.rfind('\n').map_or(0, |n| n + 1);
    let indent = &body[body_end..body.len() - 3];
    if !indent.bytes().all(|b| b == b' ') {
        return Err((
            opener.len() + 1 + body_end,
            "text block closing indentation must use spaces",
        ));
    }
    let mut text = String::new();
    let mut at = opener.len() + 1;
    for line in body[..body_end].split_inclusive('\n') {
        let (content, newline) = line
            .strip_suffix("\r\n")
            .map_or((&line[..line.len() - 1], "\n"), |s| (s, "\r\n"));
        let dedented = content
            .strip_prefix(indent)
            .or_else(|| content.trim_matches([' ', '\t']).is_empty().then_some(""))
            .ok_or((at, "text block line is underindented"))?;
        text.push_str(dedented);
        text.push_str(newline);
        at += line.len();
    }
    Ok(text)
}

fn numeric(raw: &str) -> Result<Cow<'_, str>, &'static str> {
    let scanned = scan(raw);
    if !scanned.problems.is_empty()
        || !matches!(scanned.tokens.as_slice(), [t] if t.kind == Kind::Number && t.span == (0..raw.len()))
    {
        return Err("invalid numeric literal");
    }
    Ok(if raw.contains('_') {
        Cow::Owned(raw.replace('_', ""))
    } else {
        Cow::Borrowed(raw)
    })
}

fn radix(raw: &str) -> (&str, u32) {
    raw.strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .map_or((raw, 10), |digits| (digits, 16))
}

fn int(raw: &str, negative: bool) -> Result<i64, &'static str> {
    let (digits, radix) = radix(raw);
    let magnitude =
        u64::from_str_radix(digits, radix).map_err(|_| "integer literal out of range")?;
    let signed = i128::from(magnitude);
    i64::try_from(if negative { -signed } else { signed })
        .map_err(|_| "integer literal out of range")
}

/// Whether a numeric literal is an Int, and not an F64.
pub(crate) fn int_literal(word: &str) -> bool {
    word.starts_with("0x") || word.starts_with("0X") || !word.contains(['.', 'e', 'E'])
}

pub(crate) fn signed_int(raw: &str) -> Result<i64, &'static str> {
    let (digits, negative) = raw
        .strip_prefix(['-', '−'])
        .map_or((raw.strip_prefix('+').unwrap_or(raw), false), |digits| {
            (digits, true)
        });
    int(&numeric(digits)?, negative)
}

pub(crate) fn natural(raw: &str) -> Result<usize, &'static str> {
    let digits = numeric(raw.strip_prefix('+').unwrap_or(raw))?;
    let (digits, radix) = radix(&digits);
    usize::from_str_radix(digits, radix).map_err(|_| "expected a nonnegative integer")
}

pub(crate) fn real(raw: &str, negative: bool) -> Result<f64, &'static str> {
    let digits = numeric(raw)?;
    if radix(&digits).1 == 16 || !digits.contains(['.', 'e', 'E']) {
        let value = int(&digits, negative)?;
        return Ok(if negative && value == 0 {
            -0.0
        } else {
            value as f64
        });
    }
    let value = digits
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or("F64 literal out of range")?;
    Ok(if negative { -value } else { value })
}
