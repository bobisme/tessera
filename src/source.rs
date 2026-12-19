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

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Name,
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
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    pub tokens: Vec<Token>,
    pub problems: Vec<Problem>,
}

/// Symbols made of more than one character, tried before single characters.
const COMPOUND: &[&str] = &[".."];

/// Invisible bidirectional controls are rejected outside literal content.
fn bidi(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}')
}

fn name_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn name_part(c: char) -> bool {
    c != '²' && (c.is_alphanumeric() || c == '_')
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
        // Problems before the current line keep their own coordinates.
        let line_start = self.text[..at].rfind('\n').map_or(0, |n| n + 1);
        let line = self.text[..line_start].matches('\n').count();
        self.out.problems.push(Problem {
            at,
            line,
            column: at - line_start,
            message: message.into(),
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
        self.at += c.len_utf8();
        if c == '\n' {
            self.line += 1;
            self.line_start = self.at;
        }
        c
    }

    fn line_end(&self) -> usize {
        self.text[self.at..]
            .find(['\n', '\r'])
            .map_or(self.text.len(), |n| self.at + n)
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
                    for _ in 0..=close.unwrap() {
                        self.bump();
                    }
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
                '"' => return self.push(Kind::Text, start, line, column),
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
        self.at = self.line_end();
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
                    self.at = self.line_end();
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
                    while self.peek().is_some_and(name_part) {
                        self.bump();
                    }
                    self.push(Kind::Name, start, line, column);
                }
                c if bidi(c) => {
                    self.problem(start, "invisible bidirectional control outside a literal");
                    self.bump();
                }
                _ => {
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
