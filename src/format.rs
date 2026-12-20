//! Canonical layout for Tessera source.
//!
//! The formatter changes whitespace only. It never adds, removes or reorders
//! a token, never moves a token to another line, and never changes whether a
//! line containing `←` starts in column one (that decides whether the line is
//! a definition or a local binding). It checks all of this on its own output
//! and refuses to return text that differs from the input in any other way.
//!
//! Program lines get canonical spacing and indentation. Contract clauses
//! (`requires …`, `ensures …`) are read by several word-oriented parsers, so
//! they are only trimmed and have runs of blanks collapsed. Comment text is
//! kept verbatim.

const OPENERS: [&str; 3] = ["(", "[", "⟨"];
const CLOSERS: [&str; 3] = [")", "]", "⟩"];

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
    code: &'a str,
}

fn tokenize(code: &str) -> Vec<(&str, bool)> {
    let mut tokens = vec![];
    let mut rest = code;
    let mut first = true;
    loop {
        let trimmed = rest.trim_start();
        let spaced = !first && trimmed.len() != rest.len();
        first = false;
        let Some(c) = trimmed.chars().next() else {
            break;
        };
        let (token, tail) = trimmed.split_at(crate::source::expression_token_len(trimmed, c));
        tokens.push((token, spaced));
        rest = tail;
    }
    tokens
}

fn word(t: &str) -> bool {
    t.starts_with(crate::source::name_start) || number(t)
}

fn number(t: &str) -> bool {
    t.starts_with(|c: char| c.is_ascii_digit())
}

fn contract(code: &str) -> bool {
    matches!(code.split_whitespace().next(), Some("requires" | "ensures")) && !code.contains('←')
}

fn signature(tokens: &[(&str, bool)]) -> bool {
    tokens.len() >= 2 && word(tokens[0].0) && tokens[1].0 == ":"
}

fn classify(raw: &str) -> Line<'_> {
    let (code, comment) = match crate::source::scan(raw)
        .tokens
        .into_iter()
        .find(|t| {
            matches!(
                t.kind,
                crate::source::Kind::Comment | crate::source::Kind::Doc
            )
        })
        .map(|t| t.column)
    {
        Some(at) => (&raw[..at], Some(raw[at..].trim_end())),
        None => (raw, None),
    };
    let flush = !raw.starts_with(char::is_whitespace);
    let tokens = tokenize(code);
    let kind = if tokens.is_empty() {
        if comment.is_some() {
            Kind::Comment
        } else {
            Kind::Blank
        }
    } else if contract(code) {
        Kind::Contract
    } else {
        Kind::Code
    };
    Line {
        kind,
        flush,
        tokens,
        comment,
        code,
    }
}

// Block structure in module syntax is significant even outside brackets.
// Validate first, then normalize each indentation level without moving lines.
fn module_layout(source: &str, lines: &[Line<'_>]) -> Result<Option<Vec<usize>>, String> {
    if !crate::modules::has_interface(source) {
        return Ok(None);
    }
    crate::modules::parse("<source>", source)?;
    let mut levels = vec![0];
    let mut layout = vec![0; lines.len()];
    for (i, line) in lines.iter().enumerate() {
        if matches!(line.kind, Kind::Blank | Kind::Comment) {
            continue;
        }
        let column = line.code.len() - line.code.trim_start().len();
        while levels.last().is_some_and(|&n| n > column) {
            levels.pop();
        }
        if levels.last() != Some(&column) {
            levels.push(column);
        }
        layout[i] = (levels.len() - 1) * 2;
    }
    Ok(Some(layout))
}

/// Format a whole file. Invalid module layouts are rejected before rewriting.
pub fn format(source: &str) -> Result<String, String> {
    let scanned = crate::source::scan(source);
    crate::source::check(&scanned)?;
    // Until the layout engine handles literal tokens atomically, avoid
    // rewriting whitespace or comment markers inside literal contents.
    if source.contains(['"', '\''])
        && scanned.tokens.iter().any(|t| {
            matches!(
                t.kind,
                crate::source::Kind::Text | crate::source::Kind::Rune
            )
        })
    {
        return Err("formatting text and rune literals is not supported yet".into());
    }
    let lines: Vec<Line> = source.lines().map(classify).collect();
    let layout = module_layout(source, &lines)?;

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
            if layout.is_some() || l.code.contains('←') {
                return true;
            }
            signature(&l.tokens)
                && lines[i + 1..]
                    .iter()
                    .find(|n| n.kind == Kind::Code)
                    .is_some_and(|n| {
                        n.flush && n.code.contains('←') && n.tokens[0].0 == l.tokens[0].0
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
                " ".repeat(layout.as_ref().map_or(0, |v| v[i]))
                    + &l.code.split_whitespace().collect::<Vec<_>>().join(" "),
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
                for (t, _) in &l.tokens {
                    if OPENERS.contains(t) {
                        depth += 1;
                    } else if CLOSERS.contains(t) {
                        depth = depth.saturating_sub(1);
                    }
                }
                let text = " ".repeat(indent) + &space(i, &l.tokens, &loose, top(i));
                rendered.push((text, l.comment, Kind::Code));
            }
        }
    }

    // Comment-only lines take the indentation of the code they introduce.
    // Documentation always sits at the margin.
    let mut next_indent = 0;
    for (text, comment, kind) in rendered.iter_mut().rev() {
        match kind {
            Kind::Code | Kind::Contract => {
                next_indent = text.len() - text.trim_start().len();
            }
            Kind::Comment => {
                let c = comment.unwrap();
                let indent = if c.starts_with("##") { 0 } else { next_indent };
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

    verify(source, &out)?;
    if layout.is_some() {
        crate::modules::parse("<formatted>", &out)?;
    }
    Ok(out)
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
    let sig = top
        && (signature(tokens)
            || tokens
                .windows(2)
                .any(|pair| pair[0].0 == ")" && pair[1].0 == ":")
            || tokens[0].0 == "pub" && signature(&tokens[1..]));
    let import = top
        && (tokens[0].0 == "use"
            || tokens[0].0 == "pub" && tokens.get(1).is_some_and(|t| t.0 == "use"));
    let mut prev: Option<&str> = None;
    let mut unary_prev = false;
    for (k, &(t, spaced)) in tokens.iter().enumerate() {
        let Some(a) = prev else {
            out.push_str(t);
            prev = Some(t);
            unary_prev = t == "-";
            if t == "∑" {
                index_list = true;
            }
            continue;
        };
        // `∑i,j body`: the index list is names separated by commas.
        let listed = index_list && ((word(t) && matches!(a, "∑" | ",")) || (t == "," && word(a)));
        let list_end = index_list && !listed;
        index_list = listed;
        let exponent = (number(a) && a.ends_with(['e', 'E']) && matches!(t, "+" | "-"))
            || (matches!(a, "+" | "-")
                && number(t)
                && k >= 2
                && number(tokens[k - 2].0)
                && tokens[k - 2].0.ends_with(['e', 'E']));
        let gap = if word(a) && word(t) && !exponent {
            true
        } else if list_end {
            true
        } else if exponent || index_list {
            false
        } else if brackets > 0 && t != "]" || a == "[" {
            false
        } else if t == ":" {
            let first = sig && !colon_seen;
            colon_seen = true;
            first
        } else if t == "⟩" {
            loose.contains(&(line, k))
        } else if a == "⟨" {
            loose.contains(&(line, k - 1))
        } else if matches!(t, "," | ")" | "]" | "²" | ".") || matches!(a, "(" | "." | "↑") {
            false
        } else if unary_prev {
            false
        } else if a == "⊕" && t == "⧻" {
            false
        } else if import && t == "(" {
            true
        } else if matches!(t, "(" | "[") && (word(a) || matches!(a, ")" | "]")) {
            // `f(x)` and `f (x)` lower identically; keep the author's choice
            // after a name, glue after a closing bracket.
            word(a) && spaced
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
            _ => {}
        }
        // A minus is unary where no operand precedes it.
        unary_prev = t == "-" && !exponent && !(word(a) || matches!(a, ")" | "]" | "²" | "⟩"));
        prev = Some(t);
    }
    out
}

/// The formatted text must tokenize identically line for line, keep every
/// comment, and keep the margin status of every `←` line.
fn verify(before: &str, after: &str) -> Result<(), String> {
    let shape = |s: &str| -> Vec<(Vec<String>, Option<String>, Option<bool>)> {
        s.lines()
            .map(classify)
            .filter(|l| l.kind != Kind::Blank)
            .map(|l| {
                let tokens = if l.kind == Kind::Contract {
                    l.code.split_whitespace().map(str::to_owned).collect()
                } else {
                    l.tokens.iter().map(|(t, _)| (*t).to_owned()).collect()
                };
                let margin = l.code.contains('←').then_some(l.flush);
                (tokens, l.comment.map(str::to_owned), margin)
            })
            .collect()
    };
    let original = crate::syntax_tree::parse(before);
    // Some executable legacy forms are outside the shared tree's grammar.
    // Keep the line-level check for those forms as well.
    let tree_changed = original.problems.is_empty() && {
        let formatted = crate::syntax_tree::parse(after);
        !original.equivalent(&formatted) || original.documentation != formatted.documentation
    };
    if shape(before) != shape(after) || tree_changed {
        return Err(
            "internal formatter error: output is not equivalent; file left unchanged".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::format;

    #[test]
    fn spacing() {
        for (src, want) in [
            ("f(xs)←xs→sort→take 3", "f(xs) ← xs → sort → take 3\n"),
            ("f ← sum÷length", "f ← sum ÷ length\n"),
            (
                "d(v) ← ∑i , j (v[ i ]-v[j])²",
                "d(v) ← ∑i,j (v[i] - v[j])²\n",
            ),
            (
                "solve ← ⟨ most:∏↑3⍖∥least: ∏ ↑ 3 ⍏ ⟩ ⊕ ⧻",
                "solve ← ⟨most: ∏ ↑3 ⍖ ∥ least: ∏ ↑3 ⍏⟩ ⊕⧻\n",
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
                "f(x) ← mean ((x-1)²) + abs(x)",
                "f(x) ← mean ((x - 1)²) + abs(x)\n",
            ),
            (
                "f(x) ← x → reshape [_ , 3] → keysByCount( desc )",
                "f(x) ← x → reshape [_,3] → keysByCount(desc)\n",
            ),
        ] {
            assert_eq!(format(src).unwrap(), want, "{src}");
        }
    }

    #[test]
    fn layout() {
        let src = "\n\n## Doc.\n   requires   input  nonempty  # why\nf(xs) ←\n      y ← xs → positive   # keep\n # about the record\n ⟨ a: y\n b: sum y # total\n            ⟩\n\n\n\ng ← f\n\n";
        let want = "## Doc.\nrequires input nonempty  # why\nf(xs) ←\n  y ← xs → positive  # keep\n  # about the record\n  ⟨ a: y\n    b: sum y  # total\n  ⟩\n\ng ← f\n";
        assert_eq!(format(src).unwrap(), want);
        assert_eq!(format(want).unwrap(), want);
    }

    #[test]
    fn verify_keeps_pipeline_continuations_deeper_than_their_expression() {
        let input = "## Example.\npub f(xs)\n   ←\n        xs\n           → sum\n";
        let once = format(input).unwrap();
        assert_eq!(once, "## Example.\npub f(xs)\n  ←\n    xs\n      → sum\n");
        assert_eq!(format(&once).unwrap(), once);
        assert!(super::verify(input, &once.replace("      →", "    →")).is_err());
    }

    #[test]
    fn examples_are_stable_and_equivalent() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/examples");
        for entry in std::fs::read_dir(dir)
            .unwrap()
            .chain(std::fs::read_dir(format!("{dir}/specs")).unwrap())
        {
            let path = entry.unwrap().path();
            if !matches!(path.extension().and_then(|e| e.to_str()), Some("tes")) {
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            let once = format(&src).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            if crate::modules::has_interface(&src) {
                let module = crate::modules::parse(&path, &src).unwrap();
                if module.definitions.iter().any(|def| def.spec.is_some()) {
                    let formatted = crate::modules::parse(&path, &once).unwrap();
                    let header = |module: &crate::modules::Module| {
                        module.select_spec(None, false).unwrap().header().unwrap()
                    };
                    assert_eq!(header(&module), header(&formatted), "{}", path.display());
                }
            }
            assert_eq!(
                format(&once).unwrap(),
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
