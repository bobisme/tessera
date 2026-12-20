//! Reading Tessera source: one scanner for the parser, formatter and editor.
//!
//! [`scan`] splits UTF-8 text into tokens with exact byte spans. It knows
//! every lexical form in the language design (notes/language/foundations.md):
//! names, decimal and hexadecimal numbers with underscores between digits,
//! `"…"` strings with escapes, `f"…"` interpolated strings, `"""` blocks,
//! `'λ'` runes, longest-first symbols, `#` comments and `##` documentation.
//! A `#` inside a literal is part of the literal. Lexical problems are
//! collected rather than fatal, so an editor can still show the rest of the
//! file. An unterminated quote reports its opener and stops at the end of its
//! line instead of swallowing the next definition.
//!
//! `##` at column one documents the next top-level declaration: a definition
//! in either the one-line form (`f(xs) ← …`) or the module form (`pub f(xs)`
//! with a hanging signature, `spec` and `←`), an import, a type, a test or a
//! property. Ordinary comment lines, header contract clauses and a separate
//! one-line signature may sit in between; a blank line detaches the
//! documentation and is an error.
//!
//! [`strip`] removes comments and keeps every line in place, so line numbers
//! in diagnostics and editor positions refer to the text the author wrote.

use std::{fmt, ops::Range};
use unicode_normalization::{UnicodeNormalization, is_nfc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Name,
    /// The reserved bare `_`, distinct from identifiers such as `_xs`.
    Wildcard,
    Number,
    /// `"…"`, `f"…"` or a `"""` block.
    Text,
    Rune,
    Symbol,
    /// `# …` to the end of the line.
    Comment,
    /// `## …` starting in column one.
    Doc,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    /// Byte range in the whole source. A `"""` block spans several lines.
    pub span: Range<usize>,
    /// Zero-based line of the first byte.
    pub line: usize,
    /// Byte column of the first byte within its line.
    pub column: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// Byte offset the problem refers to, such as an unterminated opener.
    pub at: usize,
    pub line: usize,
    pub column: usize,
    pub message: String,
    /// Exclusive end byte offset on the problem's first line.
    pub end: usize,
    /// A spelling edit to apply at `at..end`, when available.
    pub replacement: Option<String>,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "line {}:{}: {}",
            self.line + 1,
            self.column + 1,
            self.message
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    pub tokens: Vec<Token>,
    pub problems: Vec<Problem>,
}

/// Symbols made of more than one character, tried before single characters.
const COMPOUND: &[&str] = &[".."];

/// Unicode Bidi_Control scalars must be escaped, even inside literals.
fn bidi(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

pub(crate) fn name_start(c: char) -> bool {
    c == '_' || unicode_ident::is_xid_start(c)
}

fn name_part(c: char) -> bool {
    unicode_ident::is_xid_continue(c)
}

/// Length of the identifier-like prefix, before checking NFC or `_`.
pub(crate) fn name_len(text: &str) -> usize {
    if !text.starts_with(name_start) {
        return 0;
    }
    text.find(|c| !name_part(c)).unwrap_or(text.len())
}

/// An edition 1 name, excluding the wildcard. Keywords are context-specific.
pub fn identifier(text: &str) -> bool {
    !text.is_empty() && text != "_" && name_len(text) == text.len() && is_nfc(text)
}

/// The legacy expression grammar also reads digit-led words (e.g. `1e`
/// before an exponent sign). Keep those boundaries while sharing name rules.
pub(crate) fn expression_token_len(text: &str, first: char) -> usize {
    if first.is_ascii_digit() {
        text.find(|c| !name_part(c)).unwrap_or(text.len())
    } else {
        name_len(text).max(first.len_utf8())
    }
}

/// Byte ranges of brace-delimited expressions inside the token `f"…"`.
pub(crate) fn interpolations(text: &str) -> impl Iterator<Item = Range<usize>> {
    let mut at = 2;
    std::iter::from_fn(move || {
        let bytes = text.as_bytes();
        while at < bytes.len() {
            match bytes[at] {
                b'\\' if bytes.get(at + 1..at + 3) == Some(b"u{") => {
                    at += 3 + text[at + 3..].find('}')? + 1;
                }
                b'\\' => at += 2,
                b'{' | b'}' if bytes.get(at + 1) == Some(&bytes[at]) => at += 2,
                b'{' => {
                    let open = at;
                    let close = open + text[open..].find('}')?;
                    at = close + 1;
                    return Some(open + 1..close);
                }
                _ => at += 1,
            }
        }
        None
    })
}

struct Scanner<'a> {
    text: &'a str,
    at: usize,
    line: usize,
    line_start: usize,
    out: Scan,
}

impl Scanner<'_> {
    fn peek(&self) -> Option<char> {
        self.text[self.at..].chars().next()
    }

    fn peek2(&self) -> Option<char> {
        self.text[self.at..].chars().nth(1)
    }

    fn rest(&self) -> &str {
        &self.text[self.at..]
    }

    fn column(&self, at: usize) -> usize {
        at - self.line_start
    }

    fn problem(&mut self, at: usize, message: impl Into<String>) {
        let end = at + self.text[at..].chars().next().map_or(0, char::len_utf8);
        self.problem_with_replacement(at..end, message.into(), None);
    }

    fn problem_with_replacement(
        &mut self,
        span: Range<usize>,
        message: String,
        replacement: Option<String>,
    ) {
        // Problems before the current line keep their own coordinates.
        let at = span.start;
        let (line, line_start) = if at >= self.line_start {
            (self.line, self.line_start)
        } else {
            let line_start = self.text[..at].rfind('\n').map_or(0, |n| n + 1);
            (self.text[..line_start].matches('\n').count(), line_start)
        };
        self.out.problems.push(Problem {
            at,
            line,
            column: at - line_start,
            message,
            end: span.end,
            replacement,
        });
    }

    fn push(&mut self, kind: Kind, start: usize, line: usize, column: usize) {
        self.out.tokens.push(Token {
            kind,
            span: start..self.at,
            line,
            column,
        });
    }

    fn bump(&mut self) -> char {
        let c = self.peek().unwrap();
        if bidi(c) {
            self.problem(
                self.at,
                format!(
                    "invisible bidirectional control U+{:04X}; use a Unicode escape in a literal",
                    c as u32
                ),
            );
        }
        self.at += c.len_utf8();
        if c == '\n' {
            self.line += 1;
            self.line_start = self.at;
        }
        c
    }

    fn line_end(&self) -> usize {
        let rest = self.rest();
        let row = rest
            .split_once('\n')
            .map_or(rest, |(row, _)| row.strip_suffix('\r').unwrap_or(row));
        self.at + row.len()
    }

    /// One escape after a backslash inside a quoted literal.
    fn escape(&mut self) {
        let at = self.at - 1;
        match self.peek() {
            Some('\\' | '"' | '\'' | 'n' | 'r' | 't') => {
                self.bump();
            }
            Some('u') => {
                self.bump();
                let body = self.rest();
                let close = body.find('}');
                let ok = body.starts_with('{')
                    && close.is_some_and(|n| {
                        n > 1
                            && n <= 7
                            && u32::from_str_radix(&body[1..n], 16)
                                .ok()
                                .and_then(char::from_u32)
                                .is_some()
                    });
                if ok {
                    self.at += close.unwrap() + 1;
                } else {
                    self.problem(
                        at,
                        "invalid \\u{…} escape: expected 1 to 6 hex digits naming a Unicode scalar",
                    );
                }
            }
            _ => self.problem(
                at,
                "unknown escape; use \\\\, \\\", \\', \\n, \\r, \\t or \\u{…}",
            ),
        }
    }

    /// A quoted string on one line, after its opening quote.
    fn string(&mut self, start: usize, line: usize, column: usize) {
        let end = self.line_end();
        while self.at < end {
            match self.bump() {
                '"' => {
                    let text = &self.text[start..self.at];
                    if text.starts_with("f\"") {
                        for inner in interpolations(text) {
                            let base = start + inner.start;
                            let expr = &text[inner];
                            for problem in scan(expr).problems {
                                // Raw bidi controls were already checked by bump.
                                if !expr[problem.at..].starts_with(bidi) {
                                    self.problem_with_replacement(
                                        base + problem.at..base + problem.end,
                                        problem.message,
                                        problem.replacement,
                                    );
                                }
                            }
                        }
                    }
                    return self.push(Kind::Text, start, line, column);
                }
                '\\' if self.at < end => self.escape(),
                _ => {}
            }
        }
        self.problem(start, "unterminated string");
        self.push(Kind::Text, start, line, column);
    }

    /// A `"""` block: the opener ends its line and the closer stands alone.
    fn block(&mut self, start: usize, line: usize, column: usize) {
        self.at += 3;
        if !self
            .rest()
            .trim_start_matches([' ', '\t'])
            .starts_with(['\n', '\r'])
            && self.line_end() != self.text.len()
        {
            self.problem(
                start,
                "text after an opening \"\"\" must start on the next line",
            );
        }
        let mut lines = self.rest().split_inclusive('\n');
        let mut consumed = 0;
        lines.next().inspect(|first| consumed += first.len());
        for l in lines {
            if l.trim() == "\"\"\"" {
                let close = consumed + l.find("\"\"\"").unwrap() + 3;
                let target = self.at + close;
                while self.at < target {
                    self.bump();
                }
                return self.push(Kind::Text, start, line, column);
            }
            consumed += l.len();
        }
        self.problem(start, "unterminated \"\"\" text block");
        let end = self.line_end();
        while self.at < end {
            self.bump();
        }
        self.push(Kind::Text, start, line, column);
    }

    fn rune(&mut self, start: usize, line: usize, column: usize) {
        let end = self.line_end();
        let mut scalars = 0;
        while self.at < end {
            match self.bump() {
                '\'' => {
                    if scalars != 1 {
                        self.problem(start, "a rune holds exactly one Unicode scalar");
                    }
                    return self.push(Kind::Rune, start, line, column);
                }
                '\\' if self.at < end => {
                    self.escape();
                    scalars += 1;
                }
                _ => scalars += 1,
            }
        }
        self.problem(start, "unterminated rune");
        self.push(Kind::Rune, start, line, column);
    }

    fn number(&mut self, start: usize, line: usize, column: usize) {
        let digits = |s: &mut Self, ok: fn(char) -> bool| {
            let from = s.at;
            while s.peek().is_some_and(|c| ok(c) || c == '_') {
                s.bump();
            }
            let run = &s.text[from..s.at];
            if run.starts_with('_') || run.ends_with('_') || run.contains("__") {
                s.problem(from, "underscores may only separate digits");
            }
        };
        if self.rest().starts_with("0x") || self.rest().starts_with("0X") {
            self.at += 2;
            let from = self.at;
            digits(self, |c| c.is_ascii_hexdigit());
            if self.at == from {
                self.problem(start, "expected hexadecimal digits after 0x");
            }
            return self.push(Kind::Number, start, line, column);
        }
        digits(self, |c| c.is_ascii_digit());
        if self.peek() == Some('.') && self.peek2().is_some_and(|c| c.is_ascii_digit()) {
            self.bump();
            digits(self, |c| c.is_ascii_digit());
        }
        let exponent = {
            let r = self.rest().as_bytes();
            matches!(r.first(), Some(b'e' | b'E'))
                && match r.get(1) {
                    Some(b'+' | b'-') => r.get(2).is_some_and(u8::is_ascii_digit),
                    Some(c) => c.is_ascii_digit(),
                    None => false,
                }
        };
        if exponent {
            self.bump();
            if matches!(self.peek(), Some('+' | '-')) {
                self.bump();
            }
            digits(self, |c| c.is_ascii_digit());
        }
        if self.peek().is_some_and(name_start) {
            self.problem(self.at, "a name cannot start immediately after a number");
        }
        self.push(Kind::Number, start, line, column);
    }

    fn run(mut self) -> Scan {
        while let Some(c) = self.peek() {
            let start = self.at;
            let (line, column) = (self.line, self.column(start));
            match c {
                '\n' | '\r' | ' ' | '\t' => {
                    self.bump();
                }
                '#' => {
                    let doc = column == 0 && self.rest().starts_with("##");
                    let end = self.line_end();
                    while self.at < end {
                        self.bump();
                    }
                    self.push(
                        if doc { Kind::Doc } else { Kind::Comment },
                        start,
                        line,
                        column,
                    );
                }
                '"' if self.rest().starts_with("\"\"\"") => self.block(start, line, column),
                '"' => {
                    self.bump();
                    self.string(start, line, column);
                }
                'f' if self.peek2() == Some('"') => {
                    self.bump();
                    self.bump();
                    self.string(start, line, column);
                }
                '\'' => {
                    self.bump();
                    self.rune(start, line, column);
                }
                c if c.is_ascii_digit() => self.number(start, line, column),
                c if name_start(c) => {
                    self.at += name_len(self.rest());
                    let name = &self.text[start..self.at];
                    if !is_nfc(name) {
                        let replacement: String = name.nfc().collect();
                        self.problem_with_replacement(
                            start..self.at,
                            format!("identifier is not in NFC; replace with '{replacement}'"),
                            Some(replacement),
                        );
                    }
                    let kind = if name == "_" {
                        Kind::Wildcard
                    } else {
                        Kind::Name
                    };
                    self.push(kind, start, line, column);
                }
                c if bidi(c) => {
                    self.bump();
                }
                _ => {
                    if name_part(c) {
                        self.problem(
                            start,
                            format!("U+{:04X} cannot start an identifier", c as u32),
                        );
                    }
                    match COMPOUND.iter().find(|s| self.rest().starts_with(**s)) {
                        Some(s) => self.at += s.len(),
                        None => {
                            self.bump();
                        }
                    }
                    self.push(Kind::Symbol, start, line, column);
                }
            }
        }
        self.out
    }
}

/// Tokenize a whole file.
pub fn scan(text: &str) -> Scan {
    Scanner {
        text,
        at: 0,
        line: 0,
        line_start: 0,
        out: Scan::default(),
    }
    .run()
}

/// Reject the first lexical error on non-recovering frontend entry points.
pub(crate) fn validate(text: &str) -> Result<(), String> {
    let scan = scan(text);
    check(&scan)
}

pub(crate) fn check(scan: &Scan) -> Result<(), String> {
    match scan.problems.first() {
        Some(problem) => Err(problem.to_string()),
        None => Ok(()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doc {
    /// Name of the documented declaration. Imports use their module path;
    /// tests and properties use their title.
    pub name: String,
    /// One-based line of the first `##` line.
    pub line: usize,
    /// One-based line of the declaration.
    pub target: usize,
    /// Documentation text, one entry per `##` line.
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The program with comments removed and every line kept.
    pub code: String,
    pub docs: Vec<Doc>,
}

/// Remove comments and keep line structure. Fails on documentation that does
/// not precede a declaration.
pub fn strip(source: &str) -> Result<String, String> {
    split(source).map(|s| s.code)
}

pub fn split(source: &str) -> Result<Source, String> {
    let scanned = scan(source);
    check(&scanned)?;
    let mut code = String::with_capacity(source.len());
    let mut last = 0;
    for t in scanned
        .tokens
        .iter()
        .filter(|t| matches!(t.kind, Kind::Comment | Kind::Doc))
    {
        code.push_str(source[last..t.span.start].trim_end_matches([' ', '\t']));
        last = t.span.end;
    }
    code.push_str(&source[last..]);

    // Tokens of each line, ignoring comments.
    let lines: Vec<&str> = source.lines().collect();
    let mut by_line: Vec<Vec<&Token>> = vec![vec![]; lines.len()];
    let mut docs_at: Vec<bool> = vec![false; lines.len()];
    let mut comment_only: Vec<bool> = vec![false; lines.len()];
    for t in &scanned.tokens {
        match t.kind {
            Kind::Doc => docs_at[t.line] = true,
            Kind::Comment => comment_only[t.line] = true,
            _ => {
                if t.line < lines.len() {
                    by_line[t.line].push(t);
                }
            }
        }
    }
    for (i, tokens) in by_line.iter().enumerate() {
        if !tokens.is_empty() {
            comment_only[i] = false;
        }
    }
    // Lines inside a `"""` block are literal text, whatever they contain.
    let mut literal: Vec<bool> = vec![false; lines.len()];
    for t in scanned.tokens.iter().filter(|t| t.kind == Kind::Text) {
        let last = t.line + source[t.span.clone()].matches('\n').count();
        for l in literal.iter_mut().take(last + 1).skip(t.line + 1) {
            *l = true;
        }
    }
    for (i, line) in lines.iter().enumerate() {
        if !docs_at[i]
            && !literal[i]
            && line.trim_start().starts_with("##")
            && by_line[i].is_empty()
        {
            return Err(format!(
                "line {}: documentation must start in column one",
                i + 1
            ));
        }
    }
    let text = |t: &Token| &source[t.span.clone()];

    let mut docs = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !docs_at[i] {
            i += 1;
            continue;
        }
        let start = i;
        let mut body = vec![];
        while i < lines.len() && docs_at[i] {
            let rest = &lines[i][2..];
            body.push(rest.strip_prefix(' ').unwrap_or(rest).trim_end());
            i += 1;
        }
        let detached = || {
            format!(
                "line {}: documentation must be followed by a declaration",
                start + 1
            )
        };
        // Skip plain comments, header contracts and a separate signature.
        let mut j = i;
        let target = loop {
            let Some(tokens) = by_line.get(j) else {
                return Err(detached());
            };
            if comment_only[j] {
                j += 1;
                continue;
            }
            if literal[j] || tokens.is_empty() || tokens[0].column != 0 {
                return Err(detached());
            }
            let first = text(tokens[0]);
            if matches!(first, "requires" | "ensures") && !tokens.iter().any(|t| text(t) == "←") {
                j += 1;
                continue;
            }
            // `name : T` above `name(…) ← …` is the old signature form.
            let later = by_line[j + 1..]
                .iter()
                .enumerate()
                .find(|(k, l)| !l.is_empty() && !comment_only[j + 1 + k]);
            if tokens.len() > 1
                && text(tokens[1]) == ":"
                && !tokens.iter().any(|t| text(t) == "←")
                && later.is_some_and(|(_, l)| l[0].column == 0 && text(l[0]) == first)
            {
                j += 1;
                continue;
            }
            break j;
        };
        let tokens = &by_line[target];
        let words: Vec<&str> = tokens.iter().map(|t| text(t)).collect();
        let after_pub = usize::from(words[0] == "pub");
        let name = match words.get(after_pub).copied() {
            Some("use") => words[after_pub + 1..]
                .iter()
                .take_while(|w| **w != "(" && **w != "as")
                .copied()
                .collect::<String>(),
            Some("type") => words.get(after_pub + 1).copied().unwrap_or("").into(),
            Some("test" | "property") => {
                let title = tokens.get(after_pub + 1).ok_or_else(detached)?;
                text(title).trim_matches('"').into()
            }
            Some(w) if tokens[after_pub].kind == Kind::Name => w.into(),
            _ => return Err(detached()),
        };
        if name.is_empty() {
            return Err(detached());
        }
        docs.push(Doc {
            name,
            line: start + 1,
            target: target + 1,
            text: body.join("\n"),
        });
    }
    Ok(Source { code, docs })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<(Kind, &str)> {
        scan(src)
            .tokens
            .iter()
            .map(|t| (t.kind, &src[t.span.clone()]))
            .collect()
    }

    #[test]
    fn comments_keep_lines() {
        let src = "# heading\nf(xs) ← xs → sort   # ascending\n  # inside\n";
        assert_eq!(strip(src).unwrap(), "\nf(xs) ← xs → sort\n\n");
        assert_eq!(strip("f ← sum").unwrap(), "f ← sum");
    }

    #[test]
    fn literals_keep_their_hashes() {
        // The design's example: string at bytes [9,14), comment at byte 15.
        let src = "  μ ← \"a#b\" # c";
        let t = scan(src).tokens;
        let s = t.iter().find(|t| t.kind == Kind::Text).unwrap();
        assert_eq!(s.span, 9..14);
        let c = t.iter().find(|t| t.kind == Kind::Comment).unwrap();
        assert_eq!(c.span.start, 15);
        assert_eq!(strip(src).unwrap(), "  μ ← \"a#b\"");
        assert_eq!(strip("x ← '#' # rune").unwrap(), "x ← '#'");
        assert_eq!(strip("x ← f\"{n}#\"").unwrap(), "x ← f\"{n}#\"");
        let block = "t ←\n  \"\"\"\n  # not a comment\n## nor documentation\n  \"\"\"\n# comment\n";
        assert_eq!(
            strip(block).unwrap(),
            "t ←\n  \"\"\"\n  # not a comment\n## nor documentation\n  \"\"\"\n\n"
        );
    }

    #[test]
    fn lexical_forms() {
        assert_eq!(
            kinds("x ← 0x2a + 1_000 × 1.5e-3 + xs[0..n] → take 3"),
            vec![
                (Kind::Name, "x"),
                (Kind::Symbol, "←"),
                (Kind::Number, "0x2a"),
                (Kind::Symbol, "+"),
                (Kind::Number, "1_000"),
                (Kind::Symbol, "×"),
                (Kind::Number, "1.5e-3"),
                (Kind::Symbol, "+"),
                (Kind::Name, "xs"),
                (Kind::Symbol, "["),
                (Kind::Number, "0"),
                (Kind::Symbol, ".."),
                (Kind::Name, "n"),
                (Kind::Symbol, "]"),
                (Kind::Symbol, "→"),
                (Kind::Name, "take"),
                (Kind::Number, "3"),
            ]
        );
        assert_eq!(
            kinds("y ← xs² + stats.rows"),
            vec![
                (Kind::Name, "y"),
                (Kind::Symbol, "←"),
                (Kind::Name, "xs"),
                (Kind::Symbol, "²"),
                (Kind::Symbol, "+"),
                (Kind::Name, "stats"),
                (Kind::Symbol, "."),
                (Kind::Name, "rows"),
            ]
        );
        assert_eq!(kinds("'λ' '\\u{3bb}'")[1], (Kind::Rune, "'\\u{3bb}'"));
    }

    #[test]
    fn edition_one_unicode_tokens() {
        assert_eq!(unicode_ident::UNICODE_VERSION, (18, 0, 0));
        assert_eq!(unicode_normalization::UNICODE_VERSION, (18, 0, 0));
        assert_eq!(unicode_security::UNICODE_VERSION, (18, 0, 0));
        assert_eq!(
            kinds("℘ _ _xs q\u{301}²"),
            [
                (Kind::Name, "℘"),
                (Kind::Wildcard, "_"),
                (Kind::Name, "_xs"),
                (Kind::Name, "q\u{301}"),
                (Kind::Symbol, "²"),
            ]
        );
        for name in ["_", "\u{301}q", "xs²", "cafe\u{301}"] {
            assert!(!identifier(name), "{name:?}");
        }
        for name in ["℘", "_xs", "q\u{301}", "café"] {
            assert!(identifier(name), "{name:?}");
        }
        assert!(
            scan("\u{301}q").problems[0]
                .message
                .contains("cannot start an identifier")
        );
    }

    #[test]
    fn diagnoses_bidi_controls_and_only_normalizes_identifiers() {
        for ch in ['\u{061C}', '\u{200F}', '\u{202E}', '\u{2069}'] {
            for src in [
                format!("x{ch} ← sum"),
                format!("# {ch}"),
                format!("\"{ch}\""),
                format!("'{ch}'"),
                format!("\"\"\"\n{ch}\n\"\"\""),
            ] {
                let s = scan(&src);
                assert_eq!(s.problems.len(), 1, "{src:?}");
                let p = &s.problems[0];
                assert!(p.message.contains("bidirectional"), "{p:?}");
                assert_eq!(&src[p.at..p.end], ch.to_string());
            }
            assert!(
                scan(&format!("\"\\u{{{:x}}}\"", ch as u32))
                    .problems
                    .is_empty()
            );
        }
        let src = "f\"\\u{61c} cafe\u{301} {{cafe\u{301}}} {cafe\u{301}.x}\"";
        let s = scan(src);
        assert_eq!(s.problems.len(), 1, "{s:?}");
        let p = &s.problems[0];
        assert_eq!(p.at, src.rfind("cafe").unwrap());
        assert_eq!(&src[p.at..p.end], "cafe\u{301}");
        assert_eq!(p.replacement.as_deref(), Some("café"));
    }

    #[test]
    fn frontends_share_unicode_identifier_rules() {
        let src = "_℘(q\u{301}) ← sum q\u{301}";
        assert!(crate::parse(src).is_ok());
        assert!(crate::parse(&crate::format::format(src).unwrap()).is_ok());
        assert!(crate::modules::parse("test.tes", &format!("pub {src}")).is_ok());
        assert!(crate::indexed::Program::parse("_℘(_x) ← ∑i _x[i]²").is_ok());
        assert!(crate::parse("_(xs) ← sum xs").is_err());
        assert!(crate::parse("f(_) ← sum _").is_err());
        let original = "# sum\r\nf(q\u{301}) ←\n  sum q\u{301}\r\n";
        let (_, renamed) = crate::names::rename(original, 1, 2, "_xs").unwrap();
        assert_eq!(renamed, "# sum\r\nf(_xs) ←\n  sum _xs\r\n");

        let decomposed = "f(cafe\u{301}) ← sum café";
        for err in [
            crate::parse(decomposed).err().unwrap(),
            crate::format::format(decomposed).unwrap_err(),
            crate::modules::parse("test.tes", decomposed).unwrap_err(),
            crate::composite::Program::parse(decomposed).err().unwrap(),
            crate::names::rename(src, 0, 0, "cafe\u{301}").unwrap_err(),
            crate::specification("ensures cafe\u{301} sum input").unwrap_err(),
            crate::synthesize("ensures cafe\u{301} sum input")
                .err()
                .unwrap(),
        ] {
            assert!(err.contains("replace with 'café'"), "{err}");
        }
    }

    #[test]
    fn lexical_problems_point_at_the_opener() {
        // Each case names the text its problem must point at.
        for (src, opener, msg) in [
            ("a ← \"open\nb ← 1", "\"open", "unterminated string"),
            ("r ← ''", "''", "exactly one"),
            ("r ← 'ab'", "'ab'", "exactly one"),
            ("s ← \"\\q\"", "\\q", "unknown escape"),
            ("s ← \"\\u{d800}\"", "\\u", "invalid \\u"),
            ("n ← 1__0", "1__0", "underscores"),
            ("n ← 1_", "1_", "underscores"),
            ("n ← 0x", "0x", "hexadecimal"),
            (
                "t ←\n  \"\"\"\n  never closed\n",
                "\"\"\"",
                "unterminated \"\"\"",
            ),
            ("x \u{202E}← 1", "\u{202E}", "bidirectional"),
        ] {
            let s = scan(src);
            let p = s
                .problems
                .first()
                .unwrap_or_else(|| panic!("{src:?} accepted"));
            assert_eq!(p.at, src.find(opener).unwrap(), "{src:?}: {p:?}");
            assert!(p.message.contains(msg), "{src:?}: {p:?}");
        }
        // The next definition survives an unterminated string.
        let s = scan("a ← \"open\nb ← 1");
        assert!(s.tokens.iter().any(|t| t.line == 1 && t.kind == Kind::Name));
        assert!(
            scan("ok ← \"x#y\\n\" + 'λ' + 0x2A + 1_0.5_0e+1_0")
                .problems
                .is_empty()
        );
    }

    #[test]
    fn docs_attach_to_definitions() {
        let src = "## Arithmetic mean.\nmean ← sum ÷ length\n\n## Three smallest.\n##\n## Sorted ascending.\nrequires input length ≥ 3\nsmallest : Vec Int n → Vec Int 3\nsmallest(xs) ← xs → sort → take 3 ## not a doc\n";
        let s = split(src).unwrap();
        assert_eq!(
            s.docs,
            vec![
                Doc {
                    name: "mean".into(),
                    line: 1,
                    target: 2,
                    text: "Arithmetic mean.".into()
                },
                Doc {
                    name: "smallest".into(),
                    line: 4,
                    target: 9,
                    text: "Three smallest.\n\nSorted ascending.".into()
                },
            ]
        );
        assert!(s.code.lines().nth(8).unwrap().ends_with("take 3"));
    }

    #[test]
    fn docs_attach_to_module_declarations() {
        let src = "## Import.\nuse stats.basic (mean as μ)\n\n## Spread.\n# reviewed\npub variance(xs)\n  : Vec Real n\n  → Real\n  spec\n    requires n > 0\n  ←\n    μ ← mean xs\n    mean ((xs - μ)²)\n\n## Point.\ntype Point ← ⟨x: Real ∥ y: Real⟩\n\n## Empty input.\ntest \"empty # average\"\n  expectFailure(Precondition, () ↦ mean([]))\n\n## Ratio.\npub e : Real ← 2.718\n";
        let s = split(src).unwrap();
        let names: Vec<(&str, usize)> =
            s.docs.iter().map(|d| (d.name.as_str(), d.target)).collect();
        assert_eq!(
            names,
            vec![
                ("stats.basic", 2),
                ("variance", 6),
                ("Point", 16),
                ("empty # average", 19),
                ("e", 23)
            ]
        );
    }

    #[test]
    fn programs_accept_comments() {
        let graph =
            crate::parse("## Sum of squares.\n# energy\nf(xs) ← sum (xs²) # done\n").unwrap();
        assert_eq!(graph.run(vec![1, 2, 3], false).unwrap(), "⟨result: 14⟩");
        let err = crate::parse("# one\n# two\nf(xs) ← xs → bogus")
            .err()
            .unwrap();
        assert!(err.contains("line 3"), "{err}");
    }

    #[test]
    fn stray_docs_are_errors() {
        for (src, line) in [
            ("## dangling", 1),
            ("f ← sum\n## dangling\n", 2),
            ("## gap\n\nf ← sum", 1),
            ("f(xs) ←\n  ## binding\n  y ← xs\n  y", 2),
            ("f(xs) ←\n## not a declaration\n  xs", 2),
        ] {
            let err = split(src).unwrap_err();
            assert!(err.starts_with(&format!("line {line}:")), "{src:?}: {err}");
        }
    }
}
