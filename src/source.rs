//! Reading Tessera source: one scanner for the parser, formatter and editor.
//!
//! [`scan`] splits UTF-8 text into tokens with exact byte spans. It knows
//! every lexical form in the language design (notes/language/foundations.md):
//! names, decimal and hexadecimal numbers with underscores between digits,
//! `"…"` strings with escapes, `r"…"` strings without them, `f"…"`
//! interpolated strings, `"""` blocks,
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

use crate::composite::evaluator::Refusal;
use std::{fmt, ops::Range};
use unicode_normalization::{UnicodeNormalization, is_nfc};

mod literal;
pub use literal::{TextLiteral, TextPart, lower_text};
pub(crate) use literal::{int_literal, natural, real, signed_int};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Name,
    /// The reserved bare `_`, distinct from identifiers such as `_xs`.
    Wildcard,
    Number,
    /// `"…"`, `r"…"`, `f"…"` or a `"""` block.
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
const COMPOUND: &[&str] = &["..<", "..=", ".."];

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

/// Names of types that are refused, with the type to write instead. `Real` will
/// mean the exact real numbers of specs (bn-23hbc).
pub(crate) fn replaced(name: &str) -> Option<&'static str> {
    Some(match name {
        "Real" => "F64",
        "Byte" | "UInt8" => "U8",
        _ => return None,
    })
}

/// What to write for a symbol of the older right-to-left form (bn-ym6f9).
fn named(symbol: char) -> Option<&'static str> {
    Some(match symbol {
        '⊕' | '⧻' => "frequencies",
        '⍖' => "keysByCount(desc)",
        '⍏' => "keysByCount(asc)",
        '↑' => "take",
        '∏' => "product",
        _ => return None,
    })
}

/// It meant any type with a name of its own.
pub(crate) const NOMINAL: &str = "Nominal";

/// Fixed-size integers that are planned but not built (bn-3jfeo).
pub(crate) const PLANNED: [&str; 6] = ["I8", "I16", "I32", "U16", "U32", "U64"];

pub(crate) fn planned(name: &str) -> String {
    format!("{name} is not available yet; use Int or I64")
}

/// An edition 1 name, excluding the wildcard. Keywords are context-specific.
pub fn identifier(text: &str) -> bool {
    !text.is_empty() && text != "_" && name_len(text) == text.len() && is_nfc(text)
}

/// Whether a token is a string literal with fixed text. An f-string is not.
pub(crate) fn fixed_text(token: &str) -> bool {
    token.starts_with('"') || token.starts_with("r\"")
}

/// Byte ranges of the expressions inside the token `f"…"`.
pub(crate) fn interpolations(text: &str) -> impl Iterator<Item = Range<usize>> {
    let parts = match text.strip_prefix("f\"").and_then(|s| s.strip_suffix('"')) {
        Some(_) => match literal::quoted(text, 0) {
            Ok(TextLiteral::Interpolated(parts)) => parts,
            _ => vec![],
        },
        None => vec![],
    };
    parts.into_iter().filter_map(|part| match part {
        TextPart::Text(_) => None,
        TextPart::Expression(span) => Some(span),
    })
}

/// Tokens of each expression inside the token `f"…"`, placed in `source`.
/// Tokens of f-strings nested in them are not included.
pub(crate) fn interpolated_tokens(source: &str, token: &Token) -> Vec<Vec<Token>> {
    let text = &source[token.span.clone()];
    interpolations(text)
        .map(|range| {
            let mut tokens = scan(&text[range.clone()]).tokens;
            for inner in &mut tokens {
                inner.span.start += token.span.start + range.start;
                inner.span.end += token.span.start + range.start;
                inner.line = token.line;
                inner.column += token.column + range.start;
            }
            tokens
        })
        .collect()
}

/// Follow each interpolated string with the tokens of its expressions, each
/// between its braces, and then its closing quote: `f"a {x}"`, `{`, `x`, `}`, `"`.
/// So one parser reads them, and an expression still ends where its text does.
pub(crate) fn inline_interpolations(source: &str, tokens: Vec<Token>) -> Vec<Token> {
    if !source.contains("f\"") {
        return tokens;
    }
    let mut out = Vec::with_capacity(tokens.len());
    for token in tokens {
        let groups = match token.kind {
            Kind::Text => interpolated_tokens(source, &token),
            _ => vec![],
        };
        out.push(token.clone());
        if groups.is_empty() {
            continue;
        }
        let symbol = |at: usize| Token {
            kind: Kind::Symbol,
            span: at..at + 1,
            line: token.line,
            column: token.column + at - token.span.start,
        };
        let text = &source[token.span.clone()];
        for (range, group) in interpolations(text).zip(groups) {
            out.push(symbol(token.span.start + range.start - 1));
            out.extend(inline_interpolations(source, group));
            out.push(symbol(token.span.start + range.end));
        }
        out.push(symbol(token.span.end - 1));
    }
    out
}

/// Why the text after a raw string is not part of it.
const RAW_QUOTE: &str = "a raw string ends at its first '\"' and cannot contain one; \
     write text with a quote as \"…\", with \\\" for the quote and \\\\ for a backslash";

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

    /// A string or rune on one line, after its opening quote.
    fn quoted(&mut self, quote: char, start: usize, line: usize, column: usize) {
        let (kind, unclosed) = if quote == '"' {
            (Kind::Text, "unterminated string")
        } else {
            (Kind::Rune, "unterminated rune")
        };
        let end = self.line_end();
        let interpolated = self.text[start..].starts_with('f');
        let previous_problems = self.out.problems.len();
        while self.at < end {
            match self.bump() {
                c if c == quote => {
                    if self.out.problems.len() == previous_problems
                        && let Err(problem) = literal::quoted(&self.text[start..self.at], start)
                    {
                        self.problem_with_replacement(
                            start + problem.at..start + problem.end,
                            problem.message,
                            problem.replacement,
                        );
                    }
                    return self.push(kind, start, line, column);
                }
                '\\' if self.at < end => {
                    self.bump();
                }
                '{' if interpolated && self.peek() == Some('{') => {
                    self.bump();
                }
                // Quotes inside the braces do not end this string.
                '{' if interpolated => {
                    if let Some(close) = literal::closing_brace(&self.text[self.at..end]) {
                        let target = self.at + close;
                        while self.at < target {
                            self.bump();
                        }
                    }
                }
                _ => {}
            }
        }
        let before = self.out.tokens.iter().rev();
        let after_raw = before
            .take_while(|token| token.line == line)
            .any(|token| self.text[token.span.clone()].starts_with("r\""));
        if kind == Kind::Text && after_raw {
            self.problem(start, format!("{unclosed}; {RAW_QUOTE}"));
        } else {
            self.problem(start, unclosed);
        }
        self.push(kind, start, line, column);
    }

    /// `r"…"` after its opening quote: every character up to the next quote.
    fn raw(&mut self, start: usize, line: usize, column: usize) {
        let end = self.line_end();
        let Some(length) = self.text[self.at..end].find('"') else {
            self.problem(start, "unterminated string");
            while self.at < end {
                self.bump();
            }
            return self.push(Kind::Text, start, line, column);
        };
        let close = self.at + length;
        while self.at <= close {
            self.bump();
        }
        // No program has these directly after a string.
        if self
            .peek()
            .is_some_and(|c| name_part(c) || matches!(c, '"' | '\'' | '\\' | '('))
        {
            self.problem(close, RAW_QUOTE);
        }
        self.push(Kind::Text, start, line, column);
    }

    /// A `"""` block: the opener ends its line and the closer stands alone.
    fn block(&mut self, start: usize, line: usize, column: usize) {
        self.at += 3;
        let end = self.line_end();
        if !self.text[self.line_start..start]
            .trim_matches(' ')
            .is_empty()
            || !self.text[self.at..end].trim_matches([' ', '\t']).is_empty()
        {
            self.problem(start, "opening \"\"\" must be on its own line");
            while self.at < end {
                self.bump();
            }
            return self.push(Kind::Text, start, line, column);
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
                if let Err((at, message)) = literal::block(&self.text[start..target]) {
                    self.problem(start + at, message);
                }
                return self.push(Kind::Text, start, line, column);
            }
            consumed += l.len();
        }
        self.problem(start, "unterminated \"\"\" text block");
        while self.at < end {
            self.bump();
        }
        self.push(Kind::Text, start, line, column);
    }

    fn number(&mut self, start: usize, line: usize, column: usize) {
        let digits = |s: &mut Self, ok: fn(char) -> bool| {
            let from = s.at;
            while s.peek().is_some_and(|c| ok(c) || c == '_') {
                s.bump();
            }
            let run = &s.text[from..s.at];
            if let Some(offset) = run.bytes().enumerate().find_map(|(i, b)| {
                (b == b'_' && (i == 0 || i + 1 == run.len() || run.as_bytes()[i + 1] == b'_'))
                    .then_some(i)
            }) {
                s.problem(from + offset, "underscores may only separate digits");
            }
        };
        if self.rest().starts_with("0x") || self.rest().starts_with("0X") {
            self.at += 2;
            let from = self.at;
            digits(self, |c| c.is_ascii_hexdigit());
            if self.at == from {
                self.problem(start, "expected hexadecimal digits after 0x");
            }
        } else {
            digits(self, |c| c.is_ascii_digit());
            // A number after a projection dot is a tuple position. The
            // next dot starts another projection, as in `pair.0.1`.
            let projection = self
                .out
                .tokens
                .last()
                .is_some_and(|t| &self.text[t.span.clone()] == ".");
            if !projection
                && self.peek() == Some('.')
                && self.peek2().is_some_and(|c| c.is_ascii_digit() || c == '_')
            {
                self.bump();
                digits(self, |c| c.is_ascii_digit());
            }
            if !projection && matches!(self.peek(), Some('e' | 'E')) {
                self.bump();
                if matches!(self.peek(), Some('+' | '-')) {
                    self.bump();
                }
                let from = self.at;
                digits(self, |c| c.is_ascii_digit());
                if from == self.at {
                    self.problem(start, "expected decimal exponent digits");
                }
            }
        }
        if self.peek().is_some_and(name_start) {
            self.problem(self.at, "a name cannot start immediately after a number");
        }
        self.push(Kind::Number, start, line, column);
    }

    /// Whether the name just read can be a type: not a label, a field, or a
    /// constructor with arguments.
    fn names_type(&self) -> bool {
        let field = self
            .out
            .tokens
            .last()
            .is_some_and(|token| &self.text[token.span.clone()] == ".");
        !field && !self.rest().starts_with('(') && !self.rest().trim_start().starts_with(':')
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
                    self.quoted('"', start, line, column);
                }
                'f' if self.peek2() == Some('"') => {
                    self.bump();
                    self.bump();
                    self.quoted('"', start, line, column);
                }
                'r' if self.peek2() == Some('"') => {
                    self.bump();
                    self.bump();
                    self.raw(start, line, column);
                }
                '\'' => {
                    self.bump();
                    self.quoted('\'', start, line, column);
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
                    if let Some(new) = replaced(name)
                        && self.names_type()
                    {
                        let mut message = format!("use {new} instead of {name}");
                        if name == "Real" {
                            message +=
                                "; the name Real is reserved for exact real numbers in specs";
                        }
                        self.problem_with_replacement(start..self.at, message, Some(new.into()));
                    }
                    // `Nominal x` stood in signatures (bn-ym6f9). A type of the
                    // program can have that name.
                    if name == NOMINAL
                        && self.rest().trim_start_matches(' ').starts_with(name_start)
                    {
                        self.problem_with_replacement(
                            start..self.at,
                            "Nominal x is not part of Tessera any more; write a plain type parameter, as in Type x, or the name of the type".into(),
                            Some("Type".into()),
                        );
                    }
                    if matches!(name, "I64" | "U8") && self.peek() == Some('[') && self.names_type()
                    {
                        self.problem_with_replacement(
                            start..self.at,
                            format!("{name} takes no bounds; use Int with bounds, as in Int[0..9]"),
                            None,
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
                    if let Some(name) = named(c) {
                        self.problem(
                            start,
                            format!("the symbol {c} is not part of Tessera any more; write a pipeline with {name}, as in f(xs) ← xs → {name}{}",
                                if c == '↑' { "(3)" } else { "" }),
                        );
                    } else if name_part(c) {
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

/// Decide whether `⟨` starts an update rather than a closed record.
pub(crate) fn record_update_starts(first: &str, second: &str) -> bool {
    !matches!(first, "" | "⟩") && second != ":"
}

pub(crate) fn has_record_update(text: &str) -> bool {
    let scan = scan(text);
    let words = scan
        .tokens
        .iter()
        .filter(|token| !matches!(token.kind, Kind::Comment | Kind::Doc))
        .map(|token| &text[token.span.clone()])
        .collect::<Vec<_>>();
    words
        .windows(3)
        .any(|words| words[0] == "⟨" && record_update_starts(words[1], words[2]))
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

/// Tokens for execution frontends without support for text values.
pub(crate) fn runtime_tokens(source: &str) -> Result<Vec<Token>, String> {
    Ok(execution_tokens(source, false)?)
}

pub(crate) fn execution_tokens(source: &str, text_values: bool) -> Result<Vec<Token>, Refusal> {
    let mut scanned = scan(source);
    check(&scanned)?;
    for token in &scanned.tokens {
        let message = match token.kind {
            Kind::Text if !text_values && source[token.span.clone()].starts_with("f\"") => {
                "cannot execute interpolation: disclosure rights are unavailable"
            }
            Kind::Text | Kind::Rune if !text_values => {
                "text and rune expressions are not supported by this evaluator"
            }
            _ => continue,
        };
        // No array program can have these, so the scalar evaluator has the reason.
        return Err(Refusal::missing_type(format!(
            "line {}:{}: {message}",
            token.line + 1,
            token.column + 1
        )));
    }
    scanned
        .tokens
        .retain(|t| !matches!(t.kind, Kind::Comment | Kind::Doc));
    Ok(scanned.tokens)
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

    let title = |quoted: &str| {
        let raw = quoted.strip_prefix('r').filter(|_| fixed_text(quoted));
        raw.unwrap_or(quoted).trim_matches('"').to_owned()
    };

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
            Some("bench") if tokens.get(1).is_some_and(|t| t.kind == Kind::Text) => {
                title(text(tokens[1]))
            }
            Some("test" | "property") => {
                title(text(tokens.get(after_pub + 1).ok_or_else(detached)?))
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
        let block =
            "t ←\n  \"\"\"\n  # not a comment\n  ## nor documentation\n  \"\"\"\n# comment\n";
        assert_eq!(
            strip(block).unwrap(),
            "t ←\n  \"\"\"\n  # not a comment\n  ## nor documentation\n  \"\"\"\n\n"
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
        let src = "_℘(q\u{301}) ← sum(q\u{301})";
        assert!(crate::parse(src).is_ok());
        assert!(
            crate::parse(&crate::format::format(src, crate::language::Language::Today).unwrap())
                .is_ok()
        );
        assert!(crate::modules::parse("test.tes", &format!("pub {src}")).is_ok());
        assert!(crate::indexed::Program::parse("_℘(_x) ← ∑i _x[i]²").is_ok());
        assert!(crate::parse("_(xs) ← sum xs").is_err());
        assert!(crate::parse("f(_) ← sum _").is_err());
        let original = "# sum\r\nf(q\u{301}) ←\n  sum(q\u{301})\r\n";
        let (_, renamed) =
            crate::names::rename(original, crate::language::Language::Today, 1, 2, "_xs").unwrap();
        assert_eq!(renamed, "# sum\r\nf(_xs) ←\n  sum(_xs)\r\n");

        let decomposed = "f(cafe\u{301}) ← sum café";
        for err in [
            crate::parse(decomposed).err().unwrap(),
            crate::format::format(decomposed, crate::language::Language::Today).unwrap_err(),
            crate::modules::parse("test.tes", decomposed).unwrap_err(),
            crate::composite::Program::parse(decomposed).err().unwrap(),
            crate::names::rename(src, crate::language::Language::Today, 0, 0, "cafe\u{301}")
                .unwrap_err(),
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
            ("n ← 1__0", "__0", "underscores"),
            ("n ← 1_", "_", "underscores"),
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
        let src = "## Arithmetic mean.\nmean(xs) ← sum(xs) ÷ length(xs)\n\n## Three smallest.\n##\n## Sorted ascending.\nrequires input length ≥ 3\nsmallest : Vec Int n → Vec Int 3\nsmallest(xs) ← xs → sort → take 3 ## not a doc\n";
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
        let src = "## Import.\nuse stats.basic (mean as μ)\n\n## Spread.\n# reviewed\npub variance(xs: Vec F64 n)\n  → F64\n  spec\n    requires n > 0\n  ←\n    μ ← mean(xs)\n    mean((xs - μ)²)\n\n## Point.\ntype Point ← ⟨x: F64 ∥ y: F64⟩\n\n## Empty input.\ntest \"empty # average\"\n  expectFailure(Precondition, () ↦ mean([]))\n\n## Ratio.\npub e : F64 ← 2.718\n";
        let s = split(src).unwrap();
        let names: Vec<(&str, usize)> =
            s.docs.iter().map(|d| (d.name.as_str(), d.target)).collect();
        assert_eq!(
            names,
            vec![
                ("stats.basic", 2),
                ("variance", 6),
                ("Point", 15),
                ("empty # average", 18),
                ("e", 22)
            ]
        );
    }

    #[test]
    fn programs_accept_comments() {
        let graph =
            crate::parse("## Sum of squares.\n# energy\nf(xs) ← sum(xs²) # done\n").unwrap();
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
