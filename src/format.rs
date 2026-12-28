//! Canonical layout for Tessera source.
//!
//! [`format`] changes whitespace only. It never adds, removes or reorders
//! a token, never moves a token to another line, and never changes whether a
//! line containing `←` starts in column one (that decides whether the line is
//! a definition or a local binding). It checks all of this on its own output
//! and refuses to return text that differs from the input in any other way.
//!
//! [`format_file`] also adds missing imports from the standard library first.
//!
//! Program lines get canonical spacing and indentation. Contract clauses
//! (`requires …`, `ensures …`) are read by several word-oriented parsers, so
//! they are only trimmed and have runs of blanks collapsed. Comment text is
//! kept verbatim.

use crate::language::Language;

const OPENERS: [&str; 4] = ["(", "[", "⟨", "{"];
const CLOSERS: [&str; 4] = [")", "]", "⟩", "}"];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Blank,
    /// A `#` or `##` line with no code.
    Comment,
    Contract,
    Code,
}

struct Line<'a> {
    kind: Kind,
    /// Original line started in column one.
    flush: bool,
    /// Tokens with whether whitespace preceded them in the original.
    tokens: Vec<(&'a str, bool)>,
    /// Trailing or whole-line comment, starting at `#`.
    comment: Option<&'a str>,
    indent: usize,
}

impl PartialEq for Line<'_> {
    fn eq(&self, other: &Self) -> bool {
        let margin_matters =
            has_arrow(&self.tokens) || self.comment.is_some_and(|text| text.starts_with("##"));
        self.kind == other.kind
            && self.comment == other.comment
            && (!margin_matters || self.flush == other.flush)
            && self.tokens.len() == other.tokens.len()
            && self
                .tokens
                .iter()
                .zip(&other.tokens)
                .all(|(&(a, a_gap), &(b, b_gap))| {
                    // Contract readers still use word boundaries.
                    a == b && (self.kind != Kind::Contract || a_gap == b_gap)
                })
    }
}

fn word(t: &str) -> bool {
    t.starts_with(crate::source::name_start) || number(t)
}

/// Words that an expression follows.
fn before_operand(t: &str) -> bool {
    matches!(
        t,
        "if" | "then" | "else" | "match" | "and" | "or" | "not" | "in"
    )
}

fn number(t: &str) -> bool {
    t.starts_with(|c: char| c.is_ascii_digit())
}

fn has_arrow(tokens: &[(&str, bool)]) -> bool {
    tokens.iter().any(|&(t, _)| t == "←")
}

fn contract(tokens: &[(&str, bool)]) -> bool {
    matches!(tokens.first(), Some(("requires" | "ensures", _))) && !has_arrow(tokens)
}

fn signature(tokens: &[(&str, bool)]) -> bool {
    tokens.len() >= 2 && word(tokens[0].0) && tokens[1].0 == ":"
}

fn lines<'a>(source: &'a str, tokens: &[crate::source::Token]) -> Vec<Line<'a>> {
    use crate::source::Kind::{Comment, Doc};
    let mut lines = vec![];
    let mut tokens = tokens.iter().peekable();
    let mut last_literal_row = None;
    for (row, raw) in source.lines().enumerate() {
        if last_literal_row.is_some_and(|last| row <= last) {
            continue;
        }
        let mut comment = None;
        let mut words = vec![];
        let mut prev_end = 0;
        while let Some(t) = tokens.next_if(|t| t.line == row) {
            let text = &source[t.span.clone()];
            if matches!(t.kind, Comment | Doc) {
                comment = Some(text);
            } else {
                let spaced = !words.is_empty() && t.span.start != prev_end;
                prev_end = t.span.end;
                words.push((text, spaced));
                if t.kind == crate::source::Kind::Text && text.starts_with("\"\"\"") {
                    last_literal_row = Some(row + text.matches('\n').count());
                }
            }
        }
        let kind = if words.is_empty() {
            if comment.is_some() {
                Kind::Comment
            } else {
                Kind::Blank
            }
        } else if contract(&words) {
            Kind::Contract
        } else {
            Kind::Code
        };
        let indent = raw.len() - raw.trim_start().len();
        lines.push(Line {
            kind,
            flush: indent == 0,
            tokens: words,
            comment,
            indent,
        });
    }
    lines
}

// Normalize suites without letting continuation rows inside delimiters
// introduce or close an indentation level.
fn suite_layout(lines: &[Line<'_>]) -> Vec<usize> {
    let mut levels = vec![0];
    let mut layout = vec![0; lines.len()];
    let mut depth = 0usize;
    let mut base = 0;
    // The columns of the lines that start outside brackets.
    let mut columns = vec![None; lines.len()];
    for (i, line) in lines.iter().enumerate() {
        if !matches!(line.kind, Kind::Blank | Kind::Comment) {
            columns[i] = (depth == 0).then_some(line.indent);
            depth = delimiter_depth(depth, &line.tokens);
        }
    }
    depth = 0;
    for (i, line) in lines.iter().enumerate() {
        if matches!(line.kind, Kind::Blank | Kind::Comment) {
            continue;
        }
        if depth == 0 {
            let column = line.indent;
            while levels.last().is_some_and(|&n| n > column) {
                levels.pop();
            }
            if let Some(&parent) = levels.last()
                && parent != column
            {
                // An `else` can be left of the block before it and still be
                // deeper than its statement, so it needs a level between them.
                let mut between: Vec<_> = columns[i..]
                    .iter()
                    .flatten()
                    .copied()
                    .take_while(|&next| next > parent)
                    .filter(|&next| next <= column)
                    .collect();
                between.sort_unstable();
                between.dedup();
                levels.extend(between);
            }
            base = (levels.len() - 1) * 2;
        }
        let leading = line
            .tokens
            .iter()
            .take_while(|(t, _)| CLOSERS.contains(t))
            .count();
        layout[i] = base + 2 * depth.saturating_sub(leading);
        depth = delimiter_depth(depth, &line.tokens);
    }
    layout
}

fn delimiter_depth(mut depth: usize, tokens: &[(&str, bool)]) -> usize {
    for (t, _) in tokens {
        if OPENERS.contains(t) {
            depth += 1;
        } else if CLOSERS.contains(t) {
            depth = depth.saturating_sub(1);
        }
    }
    depth
}

/// Format a file as `tessera fmt` and an editor do: add the imports it needs
/// from the standard library, then lay it out.
pub fn format_file(source: &str, language: Language) -> Result<String, String> {
    match crate::modules::imports::add_missing(source, language) {
        Some(imported) => format(&imported, language),
        None => format(source, language),
    }
}

/// The tree of a text, which was scanned with the types inside its bodies.
fn tree<'a>(
    erased: &'a std::borrow::Cow<'_, str>,
    language: Language,
    scanned: crate::source::Scan,
) -> crate::syntax_tree::Tree<'a> {
    match erased {
        std::borrow::Cow::Borrowed(_) => {
            crate::syntax_tree::parse_scanned(erased, language, scanned)
        }
        std::borrow::Cow::Owned(_) => crate::syntax_tree::parse(erased, language),
    }
}

/// Lay out a whole file, returning an error if the rewrite cannot be verified.
pub fn format(source: &str, language: Language) -> Result<String, String> {
    let scanned = crate::source::scan(source);
    crate::source::check(&scanned)?;
    crate::source::split(source)?;
    let tokens = crate::syntax_tree::compound_symbols(source, scanned.tokens.clone());
    let lines = lines(source, &tokens);
    // The tree has no types inside bodies. `verify` compares their tokens.
    let erased = crate::modules::local_types::erase(source);
    if let Some(problem) = erased.problems.first() {
        let (line, column) = (problem.line + 1, problem.column + 1);
        return Err(format!("line {line}:{column}: {}", problem.message));
    }
    let original = tree(&erased.text, language, scanned);
    let layout = original.problems.is_empty().then(|| suite_layout(&lines));
    let out = render(source, &lines, layout.as_deref());
    let formatted_scan = crate::source::scan(&out);
    crate::source::check(&formatted_scan)?;
    crate::source::split(&out)?;
    let formatted_tokens =
        crate::syntax_tree::compound_symbols(&out, formatted_scan.tokens.clone());
    let formatted_lines = self::lines(&out, &formatted_tokens);
    let erased = crate::modules::without_local_types(&out);
    let formatted = tree(&erased, language, formatted_scan);
    verify(&original, &formatted, &lines, &formatted_lines)?;
    let formatted_layout = formatted
        .problems
        .is_empty()
        .then(|| suite_layout(&formatted_lines));
    if render(&out, &formatted_lines, formatted_layout.as_deref()) != out {
        return Err("formatter output is not stable; file left unchanged".into());
    }
    Ok(out)
}

fn render(source: &str, lines: &[Line<'_>], layout: Option<&[usize]>) -> String {
    // A code line starts a top-level item when it is flush with the margin
    // and defines something or declares a type. Everything else continues
    // the current item and is indented by its bracket depth.
    // A signature is `name : …` directly above the definition of `name`.
    let tops: Vec<bool> = (0..lines.len())
        .map(|i| {
            let l = &lines[i];
            if l.kind != Kind::Code || !l.flush {
                return false;
            }
            if let Some(layout) = layout {
                return layout[i] == 0;
            }
            if has_arrow(&l.tokens) {
                return true;
            }
            signature(&l.tokens)
                && lines[i + 1..]
                    .iter()
                    .find(|n| n.kind == Kind::Code)
                    .is_some_and(|n| {
                        n.flush && has_arrow(&n.tokens) && n.tokens[0].0 == l.tokens[0].0
                    })
        })
        .collect();
    let top = |i: usize| tops[i];

    // Records that close on a later line are laid out loosely: `⟨ a: x` … `y ⟩`.
    let mut loose = std::collections::HashSet::new();
    let mut stack: Vec<(usize, usize)> = vec![];
    for (i, l) in lines.iter().enumerate() {
        if l.kind != Kind::Code {
            continue;
        }
        if top(i) {
            stack.clear();
        }
        for (j, (t, _)) in l.tokens.iter().enumerate() {
            match *t {
                "⟨" => stack.push((i, j)),
                "⟩" => {
                    if let Some((oi, oj)) = stack.pop()
                        && oi != i
                    {
                        loose.insert((oi, oj));
                        loose.insert((i, j));
                    }
                }
                _ => {}
            }
        }
    }

    let mut rendered: Vec<(String, Option<&str>, Kind)> = vec![];
    let mut depth: usize = 0;
    for (i, l) in lines.iter().enumerate() {
        match l.kind {
            Kind::Blank => rendered.push((String::new(), None, Kind::Blank)),
            Kind::Comment => rendered.push((String::new(), l.comment, Kind::Comment)),
            Kind::Contract => rendered.push((
                " ".repeat(layout.map_or(0, |v| v[i]))
                    + &l.tokens
                        .iter()
                        .fold(String::new(), |mut text, &(token, spaced)| {
                            if spaced {
                                text.push(' ');
                            }
                            text.push_str(token);
                            text
                        }),
                l.comment,
                Kind::Contract,
            )),
            Kind::Code => {
                let indent = if let Some(layout) = &layout {
                    layout[i]
                } else if top(i) {
                    depth = 0;
                    0
                } else {
                    let leading = l
                        .tokens
                        .iter()
                        .take_while(|(t, _)| CLOSERS.contains(t))
                        .count();
                    2 * (1 + depth.saturating_sub(leading))
                };
                depth = delimiter_depth(depth, &l.tokens);
                let text = " ".repeat(indent) + &space(i, &l.tokens, &loose, top(i));
                rendered.push((text, l.comment, Kind::Code));
            }
        }
    }

    // Comment-only lines take the indentation of the code they introduce
    // unless that would turn a comment into documentation.
    let mut next_indent = 0;
    for (i, (text, comment, kind)) in rendered.iter_mut().enumerate().rev() {
        match kind {
            Kind::Code | Kind::Contract => {
                next_indent = text.len() - text.trim_start().len();
            }
            Kind::Comment => {
                let c = comment.unwrap();
                let indent = if c.starts_with("##") {
                    lines[i].indent
                } else {
                    next_indent
                };
                *text = " ".repeat(indent) + c;
                *comment = None;
            }
            Kind::Blank => {}
        }
    }

    // Align trailing comments on consecutive lines into one column.
    let width = |s: &str| s.chars().count();
    let mut i = 0;
    while i < rendered.len() {
        if rendered[i].1.is_none() {
            i += 1;
            continue;
        }
        let start = i;
        while i < rendered.len() && rendered[i].1.is_some() {
            i += 1;
        }
        let column = rendered[start..i]
            .iter()
            .map(|(t, _, _)| width(t))
            .max()
            .unwrap()
            + 2;
        for (text, comment, _) in &mut rendered[start..i] {
            let pad = column - width(text);
            text.push_str(&" ".repeat(pad));
            text.push_str(comment.take().unwrap());
        }
    }

    // One blank line at most between items, none at either end.
    let mut out = String::with_capacity(source.len());
    let mut blank = false;
    for (text, _, kind) in &rendered {
        if *kind == Kind::Blank {
            blank = !out.is_empty();
            continue;
        }
        if blank {
            out.push('\n');
            blank = false;
        }
        out.push_str(text);
        out.push('\n');
    }

    out
}

/// Lay out one line's tokens with canonical spacing.
// The spacing rules are an ordered table: the first matching rule wins, so
// several branches give the same answer on purpose.
#[allow(clippy::if_same_then_else)]
fn space(
    line: usize,
    tokens: &[(&str, bool)],
    loose: &std::collections::HashSet<(usize, usize)>,
    top: bool,
) -> String {
    let mut out = String::new();
    let mut brackets = 0usize; // inside `[...]`: no spaces at all
    let mut index_list = false; // the `i,j` after `∑`
    let mut colon_seen = false;
    let mut arrow_seen = false;
    // The colon after a parameter list, not one in it: `f((a, b): T)`.
    let mut depth = 0usize;
    let listed_signature = tokens.windows(2).any(|pair| {
        match pair[0].0 {
            "(" | "[" | "⟨" => depth += 1,
            ")" | "]" | "⟩" => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0 && pair[0].0 == ")" && pair[1].0 == ":"
    });
    let sig = if top {
        signature(tokens) || listed_signature || tokens[0].0 == "pub" && signature(&tokens[1..])
    } else {
        // `x : T ← value` inside a body, unlike the field `x: value`.
        signature(tokens) && tokens.iter().any(|(token, _)| *token == "←")
    };
    // `f(x: Vec F32 a*b) → T`, with the types beside the names.
    let typed = top
        && match &tokens[usize::from(tokens[0].0 == "pub")..] {
            [(name, _), ("(", _), (first, _), (":", _), ..] => word(name) && word(first),
            // `f((a, b): (T, U)) → V`
            [(name, _), ("(", _), ("(", _), rest @ ..] if word(name) => {
                let part = |t: &str| word(t) || matches!(t, "(" | ")" | ",");
                let end = rest.iter().position(|t| !part(t.0));
                !listed_signature && end.is_some_and(|k| rest[k].0 == ":")
            }
            _ => false,
        };
    let import = top
        && (tokens[0].0 == "use"
            || tokens[0].0 == "pub" && tokens.get(1).is_some_and(|t| t.0 == "use"));
    let mut prev: Option<&str> = None;
    let mut unary_prev = false;
    for (k, &(t, spaced)) in tokens.iter().enumerate() {
        let Some(a) = prev else {
            out.push_str(t);
            prev = Some(t);
            if t == "[" {
                brackets = 1;
            }
            unary_prev = matches!(t, "-" | "−");
            if t == "∑" {
                index_list = true;
            }
            continue;
        };
        // `∑i,j body`: the index list is names separated by commas.
        let listed = index_list && ((word(t) && matches!(a, "∑" | ",")) || (t == "," && word(a)));
        let list_end = index_list && !listed;
        index_list = listed;
        let gap = if word(a) && word(t) {
            true
        } else if list_end {
            true
        } else if index_list {
            false
        } else if brackets > 0 && t != "]" || a == "[" {
            false
        } else if (sig || typed || matches!(tokens[0].0, ":" | "→"))
            && !arrow_seen
            && (t == "*" || a == "*")
        {
            // A dimension product in a type: `Vec F32 batch*context`.
            false
        } else if t == ":" {
            let first = sig && !colon_seen;
            colon_seen = true;
            first
        } else if t == "⟩" {
            loose.contains(&(line, k))
        } else if a == "⟨" {
            loose.contains(&(line, k - 1))
        } else if matches!(t, "," | ")" | "]" | "²" | ".")
            || (t == "?" && a != "←")
            || matches!(a, "(" | ".")
        {
            false
        } else if unary_prev {
            false
        } else if matches!(t, "..<" | "..=") || matches!(a, "..<" | "..=") {
            false
        } else if a == ".." && (k == 1 || matches!(tokens[k - 2].0, "[" | "," | "(")) {
            // `..xs` in a list. A rune range has an operand before its dots.
            false
        } else if import && t == "(" {
            true
        } else if matches!(t, "(" | "[") && (word(a) || matches!(a, ")" | "]" | "?" | "²")) {
            // `f(x)` and `f (x)` lower identically, so keep the author's
            // choice. In a type, `Map (Type k) (Type v)` needs its space.
            spaced
        } else {
            true
        };
        if gap {
            out.push(' ');
        }
        out.push_str(t);
        match t {
            "[" => brackets += 1,
            "]" => brackets = brackets.saturating_sub(1),
            "∑" => index_list = true,
            "←" => arrow_seen = true,
            _ => {}
        }
        // A minus is unary where no operand precedes it.
        let operand = word(a) && !before_operand(a) || matches!(a, ")" | "]" | "²" | "⟩");
        unary_prev = matches!(t, "-" | "−") && !operand;
        prev = Some(t);
    }
    out
}

/// The formatted text must tokenize identically line for line, keep every
/// comment, and keep the margin status of every `←` line.
fn verify(
    original: &crate::syntax_tree::Tree<'_>,
    formatted: &crate::syntax_tree::Tree<'_>,
    before: &[Line<'_>],
    after: &[Line<'_>],
) -> Result<(), String> {
    let mismatch = "formatter output is not equivalent; file left unchanged";
    crate::modules::verify_test_layout(original.source, formatted.source)?;
    if !before
        .iter()
        .filter(|l| l.kind != Kind::Blank)
        .eq(after.iter().filter(|l| l.kind != Kind::Blank))
    {
        return Err(mismatch.into());
    }
    let equivalent = if original.problems.is_empty() {
        original.equivalent(formatted) && original.documentation == formatted.documentation
    } else {
        // Legacy flat contracts, separate signatures and indexed forms have
        // executable frontends with grammar outside the shared tree.
        let before = original.source;
        let after = formatted.source;
        if let Ok(graph) = crate::parse(before) {
            crate::parse(after).is_ok_and(|other| graph.plan(false) == other.plan(false))
        } else if let Ok(program) = crate::composite::Program::parse(before) {
            crate::composite::Program::parse(after)
                .is_ok_and(|other| program.explain() == other.explain())
        } else if let Ok(types) = crate::types::describe(before) {
            crate::types::describe(after).is_ok_and(|other| types == other)
        } else {
            return Err(original.problems[0].to_string());
        }
    };
    if !equivalent {
        return Err(mismatch.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Language, format};

    fn verify(before: &str, after: &str) -> Result<(), String> {
        let lines = |text| crate::source::scan(text).tokens;
        super::verify(
            &crate::syntax_tree::parse(before, Language::Today),
            &crate::syntax_tree::parse(after, Language::Today),
            &super::lines(before, &lines(before)),
            &super::lines(after, &lines(after)),
        )
    }

    #[test]
    fn spacing() {
        for (src, want) in [
            ("f(xs)←xs→sort→take(3)", "f(xs) ← xs → sort → take(3)\n"),
            ("f ← sum÷length", "f ← sum ÷ length\n"),
            (
                "d(v) ← ∑i , j (v[ i ]-v[j])²",
                "d(v) ← ∑i,j (v[i] - v[j])²\n",
            ),
            (
                "m : Matrix Int m k×Matrix Int k n→Matrix Int m n\nm(a,b) ← a@b",
                "m : Matrix Int m k × Matrix Int k n → Matrix Int m n\nm(a, b) ← a @ b\n",
            ),
            (
                "t(x) ← einsum[ ij , j → i ](x,w) - 0.05 × 1e-3",
                "t(x) ← einsum[ij,j→i](x, w) - 0.05 × 1e-3\n",
            ),
            ("f(x) ← x - -1 × (-x)", "f(x) ← x - -1 × (-x)\n"),
            (
                "f(x) ← if x-1 < 0 then - x else -1",
                "f(x) ← if x - 1 < 0 then -x else -1\n",
            ),
            (
                "f(x) ← mean((x-1)²) + abs(x)",
                "f(x) ← mean((x - 1)²) + abs(x)\n",
            ),
            (
                "f(m: Map (Type k)  (Type v))→Int←length(m)",
                "f(m: Map (Type k) (Type v)) → Int ← length(m)\n",
            ),
            (
                "f(x) ← x → reshape([_ , 3]) → keysByCount( desc )",
                "f(x) ← x → reshape([_,3]) → keysByCount(desc)\n",
            ),
        ] {
            assert_eq!(format(src, Language::Today).unwrap(), want, "{src}");
        }
    }

    #[test]
    fn layout() {
        let src = "\n\n## Doc.\nrequires   input  nonempty  # why\nf(xs) ←\n      y ← xs → positive   # keep\n\n\n # about the record\n ⟨ a: y\n b: sum y # total\n            ⟩\n\n\n";
        let want = "## Doc.\nrequires input nonempty  # why\nf(xs) ←\n  y ← xs → positive  # keep\n\n  # about the record\n  ⟨ a: y\n    b: sum y  # total\n  ⟩\n";
        assert_eq!(format(src, Language::Today).unwrap(), want);
        assert_eq!(format(want, Language::Today).unwrap(), want);
    }

    // rewrite:keep, this is about the text itself.
    #[test]
    fn older_forms_are_aligned() {
        for (src, want) in [
            (
                "f(xs) ←\n      y ← sum xs\n ⟨a: y⟩\n",
                "f(xs) ←\n  y ← sum xs\n  ⟨a: y⟩\n",
            ),
            (
                "f(xs) ←\n  y ← sum xs\n    ⟨a: y⟩\n",
                "f(xs) ←\n  y ← sum xs\n  ⟨a: y⟩\n",
            ),
            (
                "f : Int → Int\nf(x) ←\n  a ← x + 1\n     b ← a\n  b\n",
                "f : Int → Int\nf(x) ←\n  a ← x + 1\n  b ← a\n  b\n",
            ),
        ] {
            assert_eq!(format(src, Language::Today).unwrap(), want, "{src}");
        }
        // A module says which line is wrong.
        assert!(format("f(x) : Int → Int ←\n  a ← x\n    a\n", Language::Today).is_err());
    }

    #[test]
    fn verify_keeps_pipeline_continuations_deeper_than_their_expression() {
        let input = "## Example.\npub f(xs)\n   ←\n        xs\n           → sum\n";
        let once = format(input, Language::Today).unwrap();
        assert_eq!(once, "## Example.\npub f(xs)\n  ←\n    xs\n      → sum\n");
        assert_eq!(format(&once, Language::Today).unwrap(), once);
        assert!(verify(input, &once.replace("      →", "    →")).is_err());
    }

    #[test]
    fn delimiter_continuations_do_not_reset_suite_indentation() {
        let input = concat!(
            "pub process(xs)\n",
            "   : Vec Int n → Int\n",
            "   effects\n",
            "      read\n",
            "   spec\n",
            "      requires n>0\n",
            "   ←\n",
            "      count←\n",
            "         length(\n",
            "xs)\n",
            "            → abs\n",
            "      count\n",
        );
        let output = format(input, Language::Today).unwrap();
        assert_eq!(
            output,
            concat!(
                "pub process(xs)\n",
                "  : Vec Int n → Int\n",
                "  effects\n",
                "    read\n",
                "  spec\n",
                "    requires n>0\n",
                "  ←\n",
                "    count ←\n",
                "      length(\n",
                "        xs)\n",
                "        → abs\n",
                "    count\n",
            )
        );
        assert_eq!(format(&output, Language::Today).unwrap(), output);
    }

    #[test]
    fn preserves_comment_and_literal_bytes() {
        let input = concat!(
            "## Documented. \t\r\n",
            "# Between docs and declaration.  \r\n",
            "pub text\r\n",
            "   ←\r\n",
            "      \"\"\"  \r\n",
            "    # literal text  \r\n",
            "\r\n",
            "    ## still literal\r\n",
            "    \"\"\"\r\n",
            "single←\"a#b\\n\\u{3bb}\" # a comment \t\r\n",
            "rune←'\\u{3bb}'\r\n",
            "interpolate(x)←f\"{{cost}} {x.amount} #\"\r\n",
        );
        let output = format(input, Language::Today).unwrap();
        assert!(
            output.contains("pub text\n  ←\n    \"\"\"  \r\n"),
            "{output}"
        );
        assert!(output.contains("single ← \"a#b\\n\\u{3bb}\"  # a comment \t\n"));
        let before = crate::syntax_tree::parse(input, Language::Today);
        let after = crate::syntax_tree::parse(&output, Language::Today);
        assert!(before.equivalent(&after), "{:?}", after.problems);
        assert_eq!(before.documentation, after.documentation);
        let bytes = |tree: &crate::syntax_tree::Tree<'_>| {
            tree.trivia
                .iter()
                .map(|t| tree.source[t.span.clone()].to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(bytes(&before), bytes(&after));
        assert_eq!(format(&output, Language::Today).unwrap(), output);
    }

    #[test]
    fn ordered_expressions_are_kept_as_written() {
        let src = concat!(
            "pipe←input()→stage(argument())\n",
            "call←stage(argument(),input())\n",
            "check(x)←1<=x<0x1_0&&checkText(x)?\n",
        );
        let output = format(src, Language::Today).unwrap();
        assert_eq!(
            output,
            concat!(
                "pipe ← input() → stage(argument())\n",
                "call ← stage(argument(), input())\n",
                "check(x) ← 1 <= x < 0x1_0 && checkText(x)?\n",
            )
        );
        assert!(
            crate::syntax_tree::parse(src, Language::Today)
                .equivalent(&crate::syntax_tree::parse(&output, Language::Today))
        );
        assert!(
            verify(
                src,
                &output.replace("input() → stage(argument())", "stage(argument(), input())")
            )
            .is_err()
        );
        assert_eq!(format(&output, Language::Today).unwrap(), output);
    }

    #[test]
    fn native_test_rows_must_remain_discoverable() {
        let src = "total(xs)←sum(xs)\ntest total\n    \"a#b\": [1, 2] ⇒ 3\n";
        let once = format(src, Language::Today).unwrap();
        assert_eq!(format(&once, Language::Today).unwrap(), once);
        assert!(once.contains("\"a#b\": [1,2] ⇒ 3"));
        assert!(
            format(
                "total(xs) ← sum(xs)\ntest total\n    [1,2] ⇒\n",
                Language::Today
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_ambiguous_or_incomplete_source() {
        for source in [
            "broken←apply(\nnext←1\n",
            "broken ←\r\n  \"\"\"\r\nnext←1\r\n",
            "## Detached.\n\nnext←1\n",
            "pub broken(x)\n  : Int → Int\n   ← x\n",
        ] {
            assert!(format(source, Language::Today).is_err(), "{source}");
        }
    }

    #[test]
    fn examples_are_stable_and_equivalent() {
        fn files(dir: &std::path::Path, paths: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    files(&path, paths);
                } else if path.extension().is_some_and(|ext| ext == "tes") {
                    paths.push(path);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut paths = vec![];
        for dir in ["examples", "corpus", "stdlib"] {
            files(&root.join(dir), &mut paths);
        }
        for path in paths {
            let src = std::fs::read_to_string(&path).unwrap();
            let once =
                format(&src, Language::Today).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            if crate::modules::has_interface(&src, Language::Today) {
                let module = crate::modules::parse(&path, &src).unwrap();
                if module.definitions.iter().any(|def| def.spec.is_some()) {
                    let formatted = crate::modules::parse(&path, &once).unwrap();
                    // Typed contracts need signature checking and may not have
                    // a vector header. Compare each clause on its own as well.
                    let contracts = |module: &crate::modules::Module| {
                        module
                            .definitions
                            .iter()
                            .filter(|d| d.spec.is_some())
                            .map(|d| {
                                let clauses = d
                                    .clauses
                                    .iter()
                                    .map(|clause| {
                                        crate::source::scan(&clause.text)
                                            .tokens
                                            .into_iter()
                                            .map(|token| clause.text[token.span].to_owned())
                                            .collect::<Vec<_>>()
                                    })
                                    .collect::<Vec<_>>();
                                (d.name.text.clone(), clauses, d.header())
                            })
                            .collect::<Vec<_>>()
                    };
                    assert_eq!(
                        contracts(&module),
                        contracts(&formatted),
                        "{}",
                        path.display()
                    );
                }
            }
            assert_eq!(
                format(&once, Language::Today).unwrap(),
                once,
                "{} not idempotent",
                path.display()
            );
            if let Ok(g) = crate::parse(&src) {
                let h = crate::parse(&once).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                assert_eq!(g.plan(false), h.plan(false), "{}", path.display());
            }
            assert_eq!(
                crate::composite::Program::parse(&src).is_ok(),
                crate::composite::Program::parse(&once).is_ok(),
                "{}",
                path.display()
            );
        }
    }
}
