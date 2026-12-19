//! Resolve names to their declarations, for go to definition, references,
//! highlighting and rename.
//!
//! Resolution works on tokens and mirrors the parser's scoping. Top-level
//! definitions are global. Parameters and local bindings belong to one
//! definition, and a local shadows a global of the same name from its
//! binding onward. `∑i,j` index variables live until the end of their line or
//! the field or bracket that contains them.
//!
//! Record field keys (`name:`), field access (`x.name`), `einsum` and
//! `reshape` brackets and keyword arguments such as `keysByCount(desc)` are
//! not references. Renaming fields would change a program's output, so it is
//! not offered.

use std::collections::HashMap;

/// A token's place in the source: zero-based line and byte columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Span {
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

impl Span {
    fn contains(&self, line: usize, col: usize) -> bool {
        self.line == line && self.start <= col && col <= self.end
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Definition,
    Parameter,
    Binding,
    Index,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub kind: Kind,
    pub declaration: Span,
    /// Uses, not including the declaration.
    pub references: Vec<Span>,
}

impl Symbol {
    /// Declaration and uses in source order.
    pub fn occurrences(&self) -> Vec<Span> {
        let mut all = self.references.clone();
        all.push(self.declaration);
        all.sort();
        all
    }
}

/// Names a rename may not introduce: builtins, keywords and type names.
const RESERVED: &[&str] = &[
    "frequencies",
    "product",
    "sum",
    "length",
    "reverse",
    "positive",
    "sort",
    "take",
    "keysByCount",
    "selectRank",
    "lagDiff",
    "windowSum",
    "rowSum",
    "scanSum",
    "abs",
    "sign",
    "exp",
    "sqrt",
    "softmax",
    "layerNorm",
    "transpose",
    "swapAxes",
    "sumAxis",
    "reshape",
    "flatten",
    "einsum",
    "grad",
    "attention",
    "embedding",
    "causalSoftmax",
    "crossEntropy",
    "getOr",
    "pair",
    "some",
    "none",
    "asc",
    "desc",
    "upper",
    "lower",
    "requires",
    "ensures",
    "input",
    "result",
    "Vec",
    "Matrix",
    "Array",
    "Int",
    "Real",
    "F32",
    "F64",
    "UInt8",
    "Option",
];

pub(crate) fn builtin(name: &str) -> bool {
    RESERVED.contains(&name)
}

struct Token<'a> {
    text: &'a str,
    span: Span,
}

fn tokens(line: usize, code: &str) -> Vec<Token<'_>> {
    let mut out = vec![];
    let mut at = 0;
    while at < code.len() {
        let rest = &code[at..];
        let Some(c) = rest.chars().next() else { break };
        if c.is_whitespace() {
            at += c.len_utf8();
            continue;
        }
        let n = rest
            .find(|ch: char| ch == '²' || !(ch.is_alphanumeric() || ch == '_'))
            .unwrap_or(rest.len());
        let len = if n == 0 { c.len_utf8() } else { n };
        out.push(Token {
            text: &rest[..len],
            span: Span {
                line,
                start: at,
                end: at + len,
            },
        });
        at += len;
    }
    out
}

fn name(t: &str) -> bool {
    t.starts_with(|c: char| c.is_alphabetic())
}

fn code(line: &str) -> &str {
    line.find('#').map_or(line, |at| &line[..at])
}

fn contract(code: &str) -> bool {
    matches!(code.split_whitespace().next(), Some("requires" | "ensures")) && !code.contains('←')
}

/// Every declared name in the file with its uses.
pub fn symbols(source: &str) -> Vec<Symbol> {
    let lines: Vec<(usize, &str)> = source.lines().map(code).enumerate().collect();
    let toks: Vec<Vec<Token>> = lines.iter().map(|&(i, c)| tokens(i, c)).collect();
    // A definition starts on a line beginning with a letter that contains `←`.
    let starts: Vec<usize> = lines
        .iter()
        .filter(|(_, c)| c.starts_with(char::is_alphabetic) && c.contains('←'))
        .map(|&(i, _)| i)
        .collect();

    let mut symbols: Vec<Symbol> = vec![];
    let mut globals: HashMap<&str, usize> = HashMap::new();
    for &i in &starts {
        let t = &toks[i][0];
        if !globals.contains_key(t.text) {
            globals.insert(t.text, symbols.len());
            symbols.push(Symbol {
                name: t.text.into(),
                kind: Kind::Definition,
                declaration: t.span,
                references: vec![],
            });
        }
    }

    // Header lines: a signature names its definition; scoped contract
    // clauses (`ensures helper.result …`) name a helper.
    let first = starts.first().copied().unwrap_or(lines.len());
    for (i, &(_, c)) in lines[..first].iter().enumerate() {
        if toks[i].is_empty() {
            continue;
        }
        let t = &toks[i];
        if contract(c) {
            if let Some(subject) = t.get(1)
                && t.get(2).is_some_and(|d| d.text == ".")
                && let Some(&s) = globals.get(subject.text)
            {
                symbols[s].references.push(subject.span);
            }
        } else if c.starts_with(char::is_alphabetic)
            && t.get(1).is_some_and(|c| c.text == ":")
            && let Some(&s) = globals.get(t[0].text)
        {
            symbols[s].references.push(t[0].span);
        }
    }

    for (n, &start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(lines.len());
        resolve(&toks[start..end], &globals, &mut symbols, |_, _| {});
    }
    symbols
}

/// Resolve one definition: its parameters, bindings, index variables and uses.
fn resolve<'a>(
    lines: &[Vec<Token<'a>>],
    globals: &HashMap<&'a str, usize>,
    symbols: &mut Vec<Symbol>,
    mut free: impl FnMut(usize, usize),
) {
    let mut locals: HashMap<&str, usize> = HashMap::new();
    let declare = |symbols: &mut Vec<Symbol>, t: &Token, kind| {
        symbols.push(Symbol {
            name: t.text.into(),
            kind,
            declaration: t.span,
            references: vec![],
        });
        symbols.len() - 1
    };

    // Header: `name(p, q) ←`.
    let head = &lines[0];
    let arrow = head
        .iter()
        .position(|t| t.text == "←")
        .unwrap_or(head.len());
    let mut body_from = arrow + 1;
    if head.get(1).is_some_and(|t| t.text == "(") {
        for t in &head[2..arrow] {
            if name(t.text) {
                let s = declare(symbols, t, Kind::Parameter);
                locals.insert(t.text, s);
            }
        }
    }
    if arrow == head.len() {
        body_from = head.len();
    }

    for (l, line) in lines.iter().enumerate() {
        let from = if l == 0 { body_from } else { 0 };
        // Index variables: (symbol, bracket depth at `∑`).
        let mut index: Vec<(usize, usize)> = vec![];
        let mut listing = false;
        let mut pending = None;
        // Open brackets: (token, whether names inside are references).
        let mut brackets: Vec<(&str, bool)> = vec![];
        for k in from..line.len() {
            let t = &line[k];
            let prev = k.checked_sub(1).map(|p| line[p].text);
            let next = line.get(k + 1).map(|n| n.text);
            match t.text {
                "(" | "[" | "⟨" => {
                    let opaque = matches!(
                        prev,
                        Some("einsum" | "reshape" | "keysByCount" | "selectRank")
                    );
                    brackets.push((t.text, !opaque));
                    continue;
                }
                ")" | "]" | "⟩" => {
                    brackets.pop();
                    index.retain(|&(_, depth)| depth <= brackets.len());
                    continue;
                }
                "∥" => {
                    index.retain(|&(_, depth)| depth < brackets.len());
                    continue;
                }
                "∑" => {
                    listing = true;
                    continue;
                }
                "," if listing => continue,
                _ => {}
            }
            if !name(t.text) {
                listing = false;
                continue;
            }
            if listing && matches!(prev, Some("∑" | ",")) {
                let s = declare(symbols, t, Kind::Index);
                index.push((s, brackets.len()));
                continue;
            }
            listing = false;
            if brackets.last().is_some_and(|&(_, names)| !names) {
                continue;
            }
            if prev == Some(".") || next == Some(":") {
                continue;
            }
            // `x ← …` at the start of a body line declares a binding.
            if k == from && l > 0 && next == Some("←") {
                let s = declare(symbols, t, Kind::Binding);
                pending = Some((t.text, s));
                continue;
            }
            let inside_index = brackets.last().is_some_and(|&(b, _)| b == "[");
            let found = index
                .iter()
                .rev()
                .find(|&&(s, _)| symbols[s].name == t.text)
                .map(|&(s, _)| s)
                .or_else(|| {
                    (!inside_index)
                        .then(|| locals.get(t.text).or_else(|| globals.get(t.text)).copied())
                        .flatten()
                });
            if let Some(s) = found {
                symbols[s].references.push(t.span);
            } else if !inside_index {
                free(l, k);
            }
        }
        if let Some((name, symbol)) = pending {
            locals.insert(name, symbol);
        }
    }
}

/// Use the editor's scope rules on a module body. Tokens retain their original
/// file positions; only free base names are candidates for module lookup.
pub(crate) fn body_references(
    def: &crate::modules::Definition,
) -> Vec<Vec<crate::modules::Fragment>> {
    use crate::modules::Fragment;
    let mut locals = vec![];
    let mut params = HashMap::new();
    for p in def.parameters.iter().flatten() {
        params.insert(p.text.as_str(), locals.len());
        locals.push(Symbol {
            name: p.text.clone(),
            kind: Kind::Parameter,
            declaration: Span {
                line: p.line,
                start: p.start,
                end: p.end,
            },
            references: vec![],
        });
    }
    // `resolve` treats line zero as the declaration and the rest as bindings.
    let mut lines = vec![vec![]];
    for part in &def.body {
        let mut line = tokens(part.line, &part.text);
        for token in &mut line {
            token.span.start += part.start;
            token.span.end += part.start;
        }
        lines.push(line);
    }
    let mut refs = vec![];
    resolve(&lines, &params, &mut locals, |l, mut k| {
        let line = &lines[l];
        let mut path = vec![];
        loop {
            let t = &line[k];
            path.push(Fragment {
                text: t.text.into(),
                line: t.span.line,
                start: t.span.start,
                end: t.span.end,
            });
            if line.get(k + 1).is_none_or(|t| t.text != ".")
                || line.get(k + 2).is_none_or(|t| !name(t.text))
            {
                break;
            }
            k += 2;
        }
        refs.push(path);
    });
    refs
}

/// The symbol declared or used at a zero-based line and byte column.
pub fn at(source: &str, line: usize, col: usize) -> Option<Symbol> {
    symbols(source)
        .into_iter()
        .find(|s| s.occurrences().iter().any(|sp| sp.contains(line, col)))
}

fn identifier(s: &str) -> bool {
    s.starts_with(char::is_alphabetic)
        && s.chars()
            .all(|c| c == '_' || (c.is_alphanumeric() && c != '²'))
}

/// What a program means, independent of the names it uses.
fn meaning(source: &str) -> Option<String> {
    let code = crate::source::strip(source).ok()?;
    let mut m = crate::types::describe(&code).ok()?;
    if let Ok(g) = crate::parse(&code) {
        m.push_str(&g.plan(false));
    }
    Some(m)
}

/// Rename the symbol at a position. Returns the spans to replace and the
/// new source. Refuses names that are reserved, already declared in the
/// file, or that change the program's inferred types or plan.
pub fn rename(
    source: &str,
    line: usize,
    col: usize,
    new: &str,
) -> Result<(Symbol, String), String> {
    let symbol = at(source, line, col).ok_or("no renameable name here")?;
    if !identifier(new) {
        return Err(format!("'{new}' is not a name"));
    }
    if RESERVED.contains(&new) {
        return Err(format!("'{new}' is reserved"));
    }
    if new == symbol.name {
        return Ok((symbol, source.to_owned()));
    }
    if symbols(source).iter().any(|s| s.name == new) {
        return Err(format!("'{new}' is already declared in this file"));
    }
    let mut lines: Vec<String> = source.lines().map(str::to_owned).collect();
    let mut spans = symbol.occurrences();
    spans.sort_by(|a, b| b.cmp(a));
    for sp in &spans {
        lines[sp.line].replace_range(sp.start..sp.end, new);
    }
    let mut out = lines.join(if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    });
    if source.ends_with('\n') {
        out.push_str(if source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        });
    }
    if let Some(before) = meaning(source)
        && meaning(&out).as_ref() != Some(&before)
    {
        return Err(format!(
            "renaming {} to {new} would change the program; nothing renamed",
            symbol.name
        ));
    }
    Ok((symbol, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(src: &str, needle: &str, nth: usize) -> (usize, usize) {
        let mut seen = 0;
        for (i, l) in src.lines().enumerate() {
            for (c, _) in l.match_indices(needle) {
                if seen == nth {
                    return (i, c);
                }
                seen += 1;
            }
        }
        panic!("{needle} #{nth} not found")
    }

    const STATS: &str = "## Mean.\nmean ← sum ÷ length\n\nvariance(xs) ←\n  μ ← mean xs  # mean here\n  mean ((xs - μ)²)\n\nstats ← ⟨mean: mean ∥ variance: variance⟩\n";

    #[test]
    fn globals_skip_field_keys() {
        let (l, c) = find(STATS, "mean", 1);
        let s = at(STATS, l, c).unwrap();
        assert_eq!(s.kind, Kind::Definition);
        // Declaration, two calls in variance, one in stats; not the field key
        // or the comment.
        assert_eq!(s.occurrences().len(), 4);
        let (out_sym, out) = rename(STATS, l, c, "average").unwrap();
        assert_eq!(out_sym.name, "mean");
        assert!(
            out.contains("stats ← ⟨mean: average ∥ variance: variance⟩"),
            "{out}"
        );
        assert!(out.contains("# mean here"));
        assert!(out.contains("  μ ← average xs"));
    }

    #[test]
    fn locals_and_parameters() {
        let (l, c) = find(STATS, "xs", 0);
        let s = at(STATS, l, c).unwrap();
        assert_eq!((s.kind, s.occurrences().len()), (Kind::Parameter, 3));
        let (l, c) = find(STATS, "μ", 1);
        let s = at(STATS, l, c).unwrap();
        assert_eq!((s.kind, s.declaration.line), (Kind::Binding, 4));
        let (_, out) = rename(STATS, l, c, "centre").unwrap();
        assert!(
            out.contains("centre ← mean xs") && out.contains("(xs - centre)²"),
            "{out}"
        );
    }

    #[test]
    fn shadowing_and_index_variables() {
        let src = "i ← sum\nf(xs) ←\n  i ← xs → sort\n  ⟨ a: ∑i,j (xs[i] - xs[j])²\n    b: i ⟩\n";
        let s = at(src, 3, src.lines().nth(3).unwrap().find("[i]").unwrap() + 1).unwrap();
        assert_eq!((s.kind, s.declaration.line), (Kind::Index, 3));
        assert_eq!(s.occurrences().len(), 2);
        let local = at(src, 4, 7).unwrap();
        assert_eq!((local.kind, local.declaration.line), (Kind::Binding, 2));
        let global = at(src, 0, 0).unwrap();
        assert!(global.references.is_empty());
    }

    #[test]
    fn signatures_and_scoped_contracts() {
        let src = "requires input length ≥ 3\nensures pick.result length = 3\npick(xs) ← xs → sort → take 3\nf(xs) ← pick(xs)\n";
        let s = at(src, 2, 0).unwrap();
        assert_eq!(s.occurrences().len(), 3);
        let src = "f : Vec Int n → Vec Int 3\npick(xs) ← xs → sort → take 3\nf(xs) ← pick(xs)\n";
        let f = at(src, 2, 0).unwrap();
        assert_eq!(f.occurrences().len(), 2);
        let (_, out) = rename(src, 2, 0, "smallest").unwrap();
        assert!(out.starts_with("smallest : Vec Int n"), "{out}");
    }

    #[test]
    fn keyword_arguments_and_brackets() {
        let src = "f(desc) ←\n  y ← desc → frequencies → keysByCount(desc) → take 3\n  einsum_free ← y\n  einsum_free\n";
        let s = at(src, 0, 2).unwrap();
        assert_eq!(s.occurrences().len(), 2);
        let src =
            "m : Matrix Real n d × Vec Real d → Vec Real n\nm(ij, w) ← einsum[ij,j→i](ij, w)\n";
        let s = at(src, 1, 2).unwrap();
        assert_eq!(s.occurrences().len(), 2, "{s:?}");
    }

    #[test]
    fn every_example_symbol_renames_without_changing_meaning() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/examples");
        let mut checked = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("tes") {
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            if meaning(&src).is_none() {
                continue;
            }
            for s in symbols(&src) {
                let d = s.declaration;
                let (_, out) = rename(&src, d.line, d.start, "renamed_name")
                    .unwrap_or_else(|e| panic!("{} {}: {e}", path.display(), s.name));
                assert!(out.contains("renamed_name"));
                assert!(
                    !symbols(&out)
                        .iter()
                        .any(|t| t.name == s.name && t.kind == s.kind && t.declaration == d)
                );
                checked += 1;
            }
        }
        assert!(checked > 50, "{checked}");
    }

    #[test]
    fn every_example_binding_and_parameter_has_a_type() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/examples");
        let mut typed = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("tes") {
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            let code = crate::source::strip(&src).unwrap();
            if crate::types::describe(&code).is_err() {
                continue;
            }
            let types = crate::types::bindings(&code).unwrap();
            let lines: Vec<&str> = src.lines().collect();
            for s in symbols(&src) {
                let line = lines[s.declaration.line];
                // Record and option bindings have no single slot; a function
                // parameter such as apply(g, x)'s g has no value type.
                let structured = s.kind == Kind::Binding
                    && ["⟨", "pair(", "some(", "none("]
                        .iter()
                        .any(|c| line.contains(c));
                let functional = s.kind == Kind::Parameter
                    && symbols(&src).iter().any(|u| {
                        u.declaration.line == s.declaration.line
                            && u.declaration.start > s.declaration.start
                            && u.kind == Kind::Parameter
                    })
                    && line.contains(&format!("{}(", s.name));
                if !matches!(s.kind, Kind::Binding | Kind::Parameter) || structured || functional {
                    continue;
                }
                assert!(
                    types
                        .iter()
                        .any(|(n, l, _)| *n == s.name && *l == s.declaration.line + 1),
                    "{}: no type for {} on line {}",
                    path.display(),
                    s.name,
                    s.declaration.line + 1
                );
                typed += 1;
            }
        }
        assert!(typed > 40, "{typed}");
    }

    #[test]
    fn refusals() {
        let (l, c) = find(STATS, "μ", 0);
        for bad in ["sum", "xs", "variance", "2x", "a b"] {
            assert!(rename(STATS, l, c, bad).is_err(), "{bad}");
        }
        assert!(rename(STATS, 2, 0, "x").is_err());
    }
}
