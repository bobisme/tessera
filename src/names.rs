//! Resolve names to their declarations, for go to definition, references,
//! highlighting and rename.
//!
//! Resolution works on the shared scanner's tokens ([`crate::source::scan`]),
//! so names inside strings, runes and comments are never touched, while names
//! inside `f"{…}"` interpolations are ordinary uses. It mirrors the scoping in
//! notes/language:
//!
//! - Top-level definitions, `type` names and their constructors, and names
//!   bound by `use` are global, whether or not they are `pub`.
//! - A definition's parameters, the shape variables its signature introduces
//!   (`: Vec F64 n`) and its local bindings belong to it. Its `spec` clauses
//!   see the parameters and shape variables. A local shadows a global from the
//!   line after its binding onward.
//! - `∑i,j` index variables are local to their expression. Lambda parameters
//!   are visible only inside their lambda body.
//! - A `match` arm's pattern bindings live in that arm only.
//! - `property` blocks declare their `for xs : T, …` generators.
//!
//! Record field keys (`name:`), field access (`x.name`), `einsum` and
//! `reshape` brackets and keyword arguments such as `keysByCount(desc)` are
//! not references. Renaming fields would change a program's output, so it is
//! not offered. Neither is renaming a `pub` name, which other modules may
//! import.

use crate::modules::local_types;
use crate::{
    language::Language,
    source::{self, Kind as Lex},
    syntax_tree::{self, NodeKind, Tree},
};
use std::collections::{HashMap, HashSet};

/// A token's place in the source: zero-based line and byte columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
    /// A name bound by `use`: an imported name, its alias or a module.
    Import,
    /// A `type` declaration.
    Type,
    /// A variant constructor declared by a `type`.
    Constructor,
    /// A shape variable from a signature or a type parameter.
    Shape,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub kind: Kind,
    pub declaration: Span,
    /// Uses, not including the declaration.
    pub references: Vec<Span>,
    /// Declared with `pub`, so other modules may depend on the name.
    pub public: bool,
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

/// Grammar tokens the scope scanner must not treat as free references.
const GRAMMAR: &[&str] = &[
    "asc",
    "desc",
    "upper",
    "lower",
    "requires",
    "ensures",
    "input",
    "result",
    // Keywords from notes/language.
    "pub",
    "use",
    "as",
    "self",
    "super",
    "package",
    "type",
    "spec",
    "effects",
    "test",
    "property",
    "if",
    "then",
    "else",
    "match",
    "and",
    "or",
    "not",
    "for",
    "in",
    "assert",
    "expectFailure",
    "true",
    "false",
];

pub(crate) fn builtin(name: &str) -> bool {
    GRAMMAR.contains(&name) || crate::modules::PRELUDE.contains(&name)
}

#[derive(Clone, Copy)]
struct Token<'a> {
    text: &'a str,
    kind: Lex,
    span: Span,
}

/// Tokens of `text` grouped by line, without comments. `line` and `column`
/// place the text in its file. `f"…"` interpolations follow their string as
/// a bracketed group, so the names inside resolve like any other use.
fn lex(text: &str, line: usize, column: usize) -> Vec<Vec<Token<'_>>> {
    lex_tokens(text, line, column, &source::scan(text).tokens)
}

fn lex_tokens<'a>(
    text: &'a str,
    line: usize,
    column: usize,
    tokens: &[source::Token],
) -> Vec<Vec<Token<'a>>> {
    let mut out: Vec<Vec<Token>> = vec![vec![]; text.split('\n').count()];
    for t in tokens {
        if matches!(t.kind, Lex::Comment | Lex::Doc) {
            continue;
        }
        let s = &text[t.span.clone()];
        let first = s.split('\n').next().unwrap_or("");
        let start = t.column + if t.line == 0 { column } else { 0 };
        let row = &mut out[t.line];
        row.push(Token {
            text: s,
            kind: t.kind,
            span: Span {
                line: line + t.line,
                start,
                end: start + first.len(),
            },
        });
        if t.kind == Lex::Text && s.starts_with("f\"") {
            interpolations(s, line + t.line, start, row);
        }
    }
    out
}

fn interpolations<'a>(s: &'a str, line: usize, at: usize, row: &mut Vec<Token<'a>>) {
    let group = |text, col| Token {
        text,
        kind: Lex::Symbol,
        span: Span {
            line,
            start: col,
            end: col,
        },
    };
    for range in source::interpolations(s) {
        row.push(group("(", at + range.start - 1));
        row.extend(
            lex(&s[range.clone()], line, at + range.start)
                .into_iter()
                .flatten(),
        );
        row.push(group(")", at + range.end));
    }
}

fn name(t: &Token) -> bool {
    t.kind == Lex::Name
}

fn lower(t: &Token) -> bool {
    name(t) && !t.text.starts_with(char::is_uppercase)
}

/// How a top-level line starts a block.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Block {
    Definition,
    Type,
    Import,
    /// A file-level `requires` or `ensures` clause.
    Header,
    /// A one-line `name : T` above its definition.
    Signature,
    /// A `test` or `property`.
    Test,
    /// A `sim "title"` scenario; see [`resolve_sim`].
    Sim,
    Other,
}

/// Index of the first token after an optional `pub`.
fn after_pub(line: &[Token]) -> usize {
    usize::from(line.first().is_some_and(|t| t.text == "pub"))
}

fn opaque_type(line: &[Token]) -> bool {
    matches!(&line[after_pub(line)..], [modifier, keyword, ..]
        if modifier.text == "opaque" && keyword.text == "type")
}

fn blocks(toks: &[Vec<Token>], tree: &Tree<'_>) -> Vec<(Block, usize, usize)> {
    let top = |l: &Vec<Token>| l.first().is_some_and(|t| t.span.start == 0);
    // A flush line inside a parsed definition belongs to that scope. The
    // parser also ends that scope at a recovered declaration boundary even
    // if the preceding body never closed a delimiter.
    let mut definitions = tree.nodes[tree.root]
        .children
        .iter()
        .map(|&id| &tree.nodes[id])
        .filter(|node| node.kind == NodeKind::Definition)
        .peekable();
    let starts: Vec<_> = std::iter::once(0)
        .chain(tree.source.match_indices('\n').map(|(at, _)| at + 1))
        .enumerate()
        .filter_map(|(i, offset)| {
            while definitions.peek().is_some_and(|n| n.span.end <= offset) {
                definitions.next();
            }
            (top(&toks[i]) && !definitions.peek().is_some_and(|n| n.span.start < offset))
                .then_some(i)
        })
        .collect();
    let mut out = vec![];
    for (n, &i) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(toks.len());
        let line = &toks[i];
        let h = after_pub(line);
        let arrow = line.iter().any(|t| t.text == "←");
        let indented = toks[i + 1..]
            .iter()
            .find(|l| !l.is_empty())
            .is_some_and(|l| !top(l));
        let kind = match line.get(h) {
            Some(t) if t.text == "use" => Block::Import,
            Some(t) if t.text == "type" || opaque_type(line) => Block::Type,
            Some(t) if matches!(t.text, "test" | "property") => Block::Test,
            Some(t)
                if h == 0
                    && t.text == "bench"
                    && line.get(1).is_some_and(|t| t.kind == Lex::Text) =>
            {
                Block::Test
            }
            Some(t)
                if h == 0
                    && t.text == "sim"
                    && line.get(1).is_some_and(|t| t.kind == Lex::Text) =>
            {
                Block::Sim
            }
            Some(t) if h == 0 && matches!(t.text, "requires" | "ensures") && !arrow => {
                Block::Header
            }
            Some(t) if name(t) && (arrow || indented) => Block::Definition,
            Some(t) if name(t) && line.get(h + 1).is_some_and(|c| c.text == ":") => {
                Block::Signature
            }
            _ => Block::Other,
        };
        out.push((kind, i, end));
    }
    out
}

fn declare(symbols: &mut Vec<Symbol>, t: &Token, kind: Kind, public: bool) -> usize {
    symbols.push(Symbol {
        name: t.text.into(),
        kind,
        declaration: t.span,
        references: vec![],
        public,
    });
    symbols.len() - 1
}

/// Names bound by one `use` line: `use m`, `use m as s`, `use m (f, g as h)`.
fn imports<'a>(line: &[Token<'a>]) -> Vec<Token<'a>> {
    let mut k = after_pub(line) + 1;
    let mut last = None;
    while let Some(t) = line.get(k).filter(|t| name(t)) {
        last = Some(*t);
        k += 1;
        if line.get(k).is_none_or(|t| t.text != ".") {
            break;
        }
        k += 1;
    }
    match line.get(k).map(|t| t.text) {
        Some("as") => line
            .get(k + 1)
            .filter(|t| name(t))
            .into_iter()
            .copied()
            .collect(),
        Some("(") => {
            let mut out = vec![];
            let mut entry: Option<Token> = None;
            for t in &line[k + 1..] {
                match t.text {
                    "," | ")" => out.extend(entry.take()),
                    _ if name(t) && t.text != "as" => entry = Some(*t),
                    _ => {}
                }
                if t.text == ")" {
                    break;
                }
            }
            out
        }
        _ => last.into_iter().collect(),
    }
}

/// Constructors of a `type` block: names first after its `←` or after a `|`,
/// outside brackets.
fn constructors<'a>(lines: &[Vec<Token<'a>>]) -> Vec<Token<'a>> {
    let mut out = vec![];
    let mut seen_arrow = false;
    let mut depth = 0usize;
    let mut prev = "";
    for t in lines.iter().flatten() {
        match t.text {
            "(" | "[" | "⟨" => depth += 1,
            ")" | "]" | "⟩" => depth = depth.saturating_sub(1),
            _ => {}
        }
        if seen_arrow && depth == 0 && name(t) && matches!(prev, "←" | "|") {
            out.push(*t);
        }
        if t.text == "←" && depth == 0 {
            seen_arrow = true;
        }
        prev = t.text;
    }
    if let [only] = out.as_slice()
        && !opaque_type(&lines[0])
        && !lines.iter().any(|line| {
            line.windows(2).any(|pair| {
                pair[0].span == only.span
                    && pair[1].text == "("
                    && !(pair[0].span.end < pair[1].span.start
                        && crate::modules::variants::type_application_head(only.text))
            })
        })
    {
        out.clear();
    }
    out
}

/// Every declared name in the file with its uses.
pub fn symbols(source: &str, language: Language) -> Vec<Symbol> {
    analyze_typed(source, language, None).0
}

/// Names a reader could write at a zero-based line and byte column: every
/// global, plus the parameters, shape variables and earlier bindings of the
/// enclosing declaration, parameters of enclosing lambdas, and index and arm
/// names already open on the cursor's line. A later binding replaces an earlier one.
pub fn visible(source: &str, language: Language, line: usize, col: usize) -> Vec<Symbol> {
    let lines: Vec<&str> = source.lines().collect();
    let top = |l: &str| l.starts_with(|c: char| !c.is_whitespace() && c != '#');
    let start = (0..=line.min(lines.len().saturating_sub(1)))
        .rev()
        .find(|&i| lines.get(i).is_some_and(|l| top(l)))
        .unwrap_or(0);
    let end = (line + 1..lines.len())
        .find(|&i| top(lines[i]))
        .unwrap_or(lines.len());
    let before = |s: &Span| s.line < line || (s.line == line && s.end <= col);
    let mut out: Vec<Symbol> = vec![];
    let erased = local_types::erase(source).text;
    let Names {
        symbols, lambdas, ..
    } = analyze(&erased, language, None);
    for s in symbols {
        let d = s.declaration;
        let inside = (start..end).contains(&d.line);
        let open = match s.kind {
            Kind::Definition | Kind::Import | Kind::Type | Kind::Constructor => true,
            Kind::Shape => inside,
            Kind::Index => d.line == line && before(&d),
            Kind::Parameter => {
                if let Some(scope) = lambdas.parameters.get(&d) {
                    let cursor = (line, col);
                    if cursor < scope.start || cursor >= scope.end {
                        continue;
                    }
                }
                let generator = lines
                    .get(d.line)
                    .is_some_and(|l| l.trim_start().starts_with("for "));
                inside
                    && (lambdas.parameters.contains_key(&d)
                        || d.line == start
                        || generator
                        || (d.line == line && before(&d)))
            }
            Kind::Binding => {
                inside
                    && lambdas.bindings.get(&d).map_or(d.line < line, |scope| {
                        let cursor = (line, col);
                        scope.start < cursor && scope.end.is_none_or(|end| cursor <= end)
                    })
            }
        };
        if !open {
            continue;
        }
        match out.iter_mut().find(|o| o.name == s.name) {
            Some(o) if o.declaration < s.declaration => *o = s,
            Some(_) => {}
            None => out.push(s),
        }
    }
    out
}

/// Grammar keywords, for completion.
pub fn keywords() -> impl Iterator<Item = &'static str> {
    GRAMMAR.iter().copied()
}

/// Advisory diagnostics: confusable names keep distinct bindings.
pub fn confusables(source: &str, language: Language) -> Vec<(Span, String)> {
    let mut warnings = vec![];
    analyze_typed(source, language, Some(&mut warnings));
    warnings.sort_by_key(|(span, _)| *span);
    warnings
}

/// The names of a file with its confusable declarations, from one parse. The
/// text has no types in its bodies.
pub(crate) fn with_confusables(
    source: &str,
    language: Language,
) -> (Names<'_>, Vec<(Span, String)>) {
    let mut warnings = vec![];
    let names = analyze(source, language, Some(&mut warnings));
    warnings.sort_by_key(|(span, _)| *span);
    (names, warnings)
}

fn warn_scope(
    symbols: &[Symbol],
    nested: &HashMap<Span, Span>,
    warnings: &mut Vec<(Span, String)>,
) {
    let mut seen: HashMap<_, &str> = HashMap::new();
    // Header shape variables can be recorded after later parameters.
    let mut ordered: Vec<_> = symbols.iter().collect();
    ordered.sort_by_key(|s| s.declaration);
    for s in ordered {
        let key = (
            nested.get(&s.declaration),
            unicode_security::skeleton(&s.name).collect::<String>(),
        );
        let first = *seen.entry(key).or_insert(&s.name);
        if first != s.name {
            warnings.push((
                s.declaration,
                format!(
                    "'{}' is visually confusable with '{first}' in this scope",
                    s.name
                ),
            ));
        }
    }
}

pub(crate) struct Names<'a> {
    pub symbols: Vec<Symbol>,
    /// Names the file uses without declaring them.
    free: HashSet<String>,
    pub lambdas: LambdaScopes,
    pub tree: Tree<'a>,
}

/// The names of a file, and those that it uses without declaring them. Types
/// inside bodies refer to names as signatures do.
fn analyze_typed(
    source: &str,
    language: Language,
    warnings: Option<&mut Vec<(Span, String)>>,
) -> (Vec<Symbol>, HashSet<String>) {
    let erased = local_types::erase(source);
    let mut warned = vec![];
    let Names {
        mut symbols,
        mut free,
        ..
    } = analyze(
        &erased.text,
        language,
        warnings.is_some().then_some(&mut warned),
    );
    let place = |span: &mut Span| {
        let start = erased.original(span.line, span.start);
        span.end = start + (span.end - span.start);
        span.start = start;
    };
    for symbol in &mut symbols {
        place(&mut symbol.declaration);
        symbol.references.iter_mut().for_each(place);
    }
    warned.iter_mut().for_each(|(span, _)| place(span));
    if let Some(warnings) = warnings {
        *warnings = warned;
    }
    let globals: HashMap<_, _> = symbols
        .iter()
        .enumerate()
        .filter(|(_, s)| matches!(s.kind, Kind::Definition | Kind::Import | Kind::Type))
        .map(|(at, s)| (s.name.clone(), at))
        .collect();
    let types = erased.types.iter();
    for path in types.flat_map(|local| crate::modules::type_paths(&local.ty)) {
        let name = &path[0];
        match globals.get(&name.text) {
            Some(&at) => symbols[at].references.push(Span {
                line: name.line,
                start: name.start,
                end: name.end,
            }),
            None => {
                free.insert(name.text.clone());
            }
        }
    }
    (symbols, free)
}

fn analyze<'a>(
    source: &'a str,
    language: Language,
    mut warnings: Option<&mut Vec<(Span, String)>>,
) -> Names<'a> {
    let scanned = source::scan(source);
    let toks = lex_tokens(source, 0, 0, &scanned.tokens);
    let tree = syntax_tree::parse_scanned(source, language, scanned);
    let lambdas = LambdaScopes::new(&tree);
    let blocks = blocks(&toks, &tree);
    let mut symbols: Vec<Symbol> = vec![];
    let mut globals: HashMap<&str, usize> = HashMap::new();
    fn global<'a>(
        (symbols, globals): (&mut Vec<Symbol>, &mut HashMap<&'a str, usize>),
        t: &Token<'a>,
        kind: Kind,
        public: bool,
    ) {
        if !globals.contains_key(t.text) {
            let s = declare(symbols, t, kind, public);
            globals.insert(t.text, s);
        }
    }
    for &(block, start, end) in &blocks {
        let line = &toks[start];
        let h = after_pub(line);
        let public = h == 1;
        match block {
            Block::Definition => global(
                (&mut symbols, &mut globals),
                &line[h],
                Kind::Definition,
                public,
            ),
            Block::Import => {
                for t in imports(line) {
                    global((&mut symbols, &mut globals), &t, Kind::Import, public);
                }
            }
            Block::Type => {
                let opaque = opaque_type(line);
                let type_name = line.get(h + 1 + usize::from(opaque)).filter(|t| name(t));
                if let Some(t) = type_name {
                    global((&mut symbols, &mut globals), t, Kind::Type, public);
                }
                for t in constructors(&toks[start..end]) {
                    if type_name.is_some_and(|name| name.text == t.text) {
                        symbols[globals[t.text]].references.push(t.span);
                    } else {
                        global(
                            (&mut symbols, &mut globals),
                            &t,
                            Kind::Constructor,
                            public && !opaque,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    if let Some(warnings) = warnings.as_deref_mut() {
        warn_scope(&symbols, &HashMap::new(), warnings);
    }
    let mut free = HashSet::new();
    for &(block, start, end) in &blocks {
        let line = &toks[start];
        let lines = &toks[start..end];
        match block {
            // Scoped contract clauses (`ensures helper.result …`) name a helper.
            Block::Header => {
                if let Some(subject) = line.get(1)
                    && line.get(2).is_some_and(|d| d.text == ".")
                    && let Some(&s) = globals.get(subject.text)
                {
                    symbols[s].references.push(subject.span);
                }
            }
            // A signature names its definition and the types it uses.
            Block::Signature => {
                for (k, t) in line.iter().enumerate() {
                    if name(t)
                        && (k == 0 || t.text.starts_with(char::is_uppercase))
                        && let Some(&s) = globals.get(t.text)
                    {
                        symbols[s].references.push(t.span);
                    }
                }
            }
            Block::Type => {
                let first_param = symbols.len();
                let declared: HashSet<Span> = constructors(lines).iter().map(|t| t.span).collect();
                let h = after_pub(line) + 1 + usize::from(opaque_type(line));
                let mut params: HashMap<&str, usize> = HashMap::new();
                for t in line.iter().skip(h + 1).take_while(|t| t.text != "←") {
                    if lower(t) {
                        let s = declare(&mut symbols, t, Kind::Shape, false);
                        params.insert(t.text, s);
                    }
                }
                if let Some(warnings) = warnings.as_deref_mut() {
                    warn_scope(&symbols[first_param..], &HashMap::new(), warnings);
                }
                let mut past = false;
                for l in lines {
                    for (k, t) in l.iter().enumerate() {
                        past |= t.text == "←";
                        let field = l.get(k + 1).is_some_and(|n| n.text == ":")
                            || k.checked_sub(1).is_some_and(|p| l[p].text == ".");
                        if !past || !name(t) || field || declared.contains(&t.span) {
                            continue;
                        }
                        if let Some(&s) = params.get(t.text).or_else(|| globals.get(t.text)) {
                            symbols[s].references.push(t.span);
                        }
                    }
                }
            }
            Block::Definition | Block::Test => {
                let mode = if block == Block::Test {
                    Mode::Block
                } else {
                    Mode::Definition
                };
                resolve_in(
                    lines,
                    mode,
                    &globals,
                    &mut symbols,
                    warnings.as_deref_mut(),
                    &lambdas,
                    |l, k| {
                        free.insert(lines[l][k].text.to_owned());
                    },
                );
            }
            Block::Sim => resolve_sim(lines, &globals, &mut symbols, |text| {
                free.insert(text.to_owned());
            }),
            Block::Import | Block::Other => {}
        }
    }
    Names {
        symbols,
        free,
        lambdas,
        tree,
    }
}

/// Resolve a `sim "title"` scenario. Its only references into the module
/// are `main(…)` calls. A line `name ← …` binds a harness local that later
/// lines may use. Every other call names harness vocabulary: `sim.…`
/// helpers, constructors, and the standard operations selected by `next`,
/// `at` and `after`, which keep their names when an import is aliased.
fn resolve_sim<'a>(
    lines: &[Vec<Token<'a>>],
    globals: &HashMap<&'a str, usize>,
    symbols: &mut Vec<Symbol>,
    mut free: impl FnMut(&'a str),
) {
    let mut locals: HashMap<&str, usize> = HashMap::new();
    for line in lines.iter().skip(1) {
        for (k, t) in line.iter().enumerate() {
            if !name(t) || k.checked_sub(1).is_some_and(|p| line[p].text == ".") {
                continue;
            }
            let found = if k == 0 && line.get(1).is_some_and(|n| n.text == "←") {
                locals.insert(t.text, declare(symbols, t, Kind::Binding, false));
                continue;
            } else if line.get(k + 1).is_some_and(|n| n.text == "(") {
                (t.text == "main").then(|| globals.get("main")).flatten()
            } else {
                locals.get(t.text)
            };
            match found {
                Some(&s) => symbols[s].references.push(t.span),
                None => free(t.text),
            }
        }
    }
}

/// Line ranges of `sim` scenarios, whose harness names `main` and its own
/// bindings in text as well as in code.
pub fn scenario_lines(source: &str, language: Language) -> Vec<std::ops::Range<usize>> {
    if !source.contains("sim") {
        return vec![];
    }
    let scanned = source::scan(source);
    let toks = lex_tokens(source, 0, 0, &scanned.tokens);
    let tree = syntax_tree::parse_scanned(source, language, scanned);
    blocks(&toks, &tree)
        .into_iter()
        .filter(|&(block, ..)| block == Block::Sim)
        .map(|(_, start, end)| start..end)
        .collect()
}

#[derive(Default)]
pub(crate) struct LambdaScopes {
    parameters: HashMap<Span, LambdaScope>,
    bindings: HashMap<Span, BindingScope>,
}

/// A name is visible after the statement that binds it, so its own value can
/// use a function of the same name.
#[derive(Clone, Copy)]
struct BindingScope {
    start: (usize, usize),
    /// The end of the lambda whose body has this statement.
    end: Option<(usize, usize)>,
}

#[derive(Clone, Copy)]
struct LambdaScope {
    first_parameter: Span,
    start: (usize, usize),
    end: (usize, usize),
}

impl LambdaScopes {
    pub(crate) fn new(tree: &Tree<'_>) -> Self {
        let mut scopes = Self::default();
        let lines: Vec<_> = std::iter::once(0)
            .chain(tree.source.match_indices('\n').map(|(at, _)| at + 1))
            .collect();
        let position = |offset| {
            let line = lines.partition_point(|&at| at <= offset) - 1;
            (line, offset - lines[line])
        };
        let span = |id: usize| {
            let token = &tree.nodes[id].span;
            let (line, start) = position(token.start);
            Span {
                line,
                start,
                end: start + token.len(),
            }
        };
        // The execution parser explains a layout that the tree cannot read, so
        // the scopes in such a declaration are not known here.
        let unread: Vec<_> = tree.nodes[tree.root]
            .children
            .iter()
            .map(|&id| &tree.nodes[id].span)
            .filter(|at| {
                let lines = position(at.start).0..=position(at.end).0;
                tree.problems
                    .iter()
                    .any(|problem| lines.contains(&problem.line))
            })
            .collect();
        for (statement, names, lambda) in tree.bindings() {
            if unread
                .iter()
                .any(|at| at.contains(&tree.nodes[statement].span.start))
            {
                continue;
            }
            let end = |id: usize| position(tree.nodes[id].span.end);
            let scope = BindingScope {
                start: end(statement),
                end: lambda.map(end),
            };
            scopes
                .bindings
                .extend(names.into_iter().map(|name| (span(name), scope)));
        }
        for (_, parameters, body) in tree.lambdas() {
            let body = &tree.nodes[body].span;
            let (body_start, end) = (position(body.start), position(body.end));
            let mut scope = None;
            for param in parameters.flat_map(|id| tree.parameter_names(id)) {
                let param = span(param);
                let scope = *scope.get_or_insert(param);
                scopes.parameters.insert(
                    param,
                    LambdaScope {
                        first_parameter: scope,
                        start: body_start,
                        end,
                    },
                );
            }
        }
        scopes
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Line zero declares the definition; a hanging header may follow.
    Definition,
    /// Line zero is a `test` or `property` title; the rest is its body.
    Block,
    /// Line zero is empty; every later line is body.
    Body(Option<usize>),
}

/// Where a binding puts its names: the place of a loop or an arm among those
/// that are open, or the body.
#[derive(Clone, Copy)]
enum Scope {
    Loop(usize),
    Arm(usize),
    Body,
}

/// Look up a header name, or declare it as a shape variable when `shapes`.
fn header_name<'a>(
    t: &Token<'a>,
    shapes: bool,
    locals: &mut HashMap<&'a str, usize>,
    globals: &HashMap<&'a str, usize>,
    symbols: &mut Vec<Symbol>,
) {
    if let Some(&s) = locals.get(t.text).or_else(|| globals.get(t.text)) {
        symbols[s].references.push(t.span);
    } else if shapes && lower(t) && !builtin(t.text) {
        let s = declare(symbols, t, Kind::Shape, false);
        locals.insert(t.text, s);
    }
}

/// Resolve one block: its parameters, signature, `spec` clauses, bindings,
/// index variables, lambdas, match arms and uses. Names nothing in scope
/// declares go to `free` as (line, token).
fn resolve_in<'a>(
    lines: &[Vec<Token<'a>>],
    mode: Mode,
    globals: &HashMap<&'a str, usize>,
    symbols: &mut Vec<Symbol>,
    warnings: Option<&mut Vec<(Span, String)>>,
    lambdas: &LambdaScopes,
    mut free: impl FnMut(usize, usize),
) {
    let first_local = symbols.len();
    let mut nested_scopes = HashMap::new();
    let mut locals: HashMap<&str, usize> = HashMap::new();
    let head: &[Token] = lines.first().map_or(&[], Vec::as_slice);
    // Where the body starts: (line, token).
    let mut body = (1, 0);
    match mode {
        Mode::Body(_) => {}
        Mode::Block => {
            // `test mean` names the definition it tests.
            for t in head.iter().skip(1).filter(|t| name(t)) {
                if let Some(&s) = globals.get(t.text) {
                    symbols[s].references.push(t.span);
                }
            }
        }
        Mode::Definition => {
            let mut k = after_pub(head) + 1;
            // Parameters: a name or a tuple pattern first in each
            // `,`-separated slot of `(…)`; the rest is its type annotation.
            if head.get(k).is_some_and(|t| t.text == "(") {
                let mut depth = 0;
                let mut annotated = false;
                let mut annotations = vec![];
                while let Some(t) = head.get(k) {
                    k += 1;
                    match t.text {
                        "(" | "[" | "⟨" => depth += 1,
                        ")" | "]" | "⟩" => depth -= 1,
                        "," if depth == 1 => annotated = false,
                        ":" if depth == 1 => annotated = true,
                        _ if !annotated
                            && name(t)
                            && k.checked_sub(2)
                                .is_some_and(|p| matches!(head[p].text, "(" | ",")) =>
                        {
                            let s = declare(symbols, t, Kind::Parameter, false);
                            locals.insert(t.text, s);
                        }
                        _ if name(t)
                            && head.get(k).is_none_or(|n| n.text != ":")
                            && head[k - 2].text != "." =>
                        {
                            annotations.push(*t);
                        }
                        _ => {}
                    }
                    if depth == 0 {
                        break;
                    }
                }
                for t in &annotations {
                    header_name(t, true, &mut locals, globals, symbols);
                }
            }
            // Inline signature `f(xs) : T ← …`, then a hanging header.
            let mut header = |line: &[Token<'a>], from: usize, shapes: bool| {
                for (j, t) in line.iter().enumerate().skip(from) {
                    if t.text == "←" {
                        return Some(j + 1);
                    }
                    let prev = j.checked_sub(1).map(|p| line[p].text);
                    let field = line.get(j + 1).is_some_and(|n| n.text == ":") || prev == Some(".");
                    if name(t) && !field {
                        header_name(t, shapes, &mut locals, globals, symbols);
                    }
                }
                None
            };
            if let Some(from) = header(head, k, true) {
                body = (0, from);
            } else {
                body = (lines.len(), 0);
                for (l, line) in lines.iter().enumerate().skip(1) {
                    let shapes = line.first().is_some_and(|t| matches!(t.text, ":" | "→"));
                    if let Some(from) = header(line, 0, shapes) {
                        body = (l, from);
                        break;
                    }
                }
            }
        }
    }

    // `match` subjects in scope: (indentation, indentation of its arms).
    let mut matches: Vec<(usize, Option<usize>)> = vec![];
    // Arms in scope: (start, bindings). The arm of a `match` starts at its
    // pattern, and a block after `then`, `else` or `←` at its first token.
    let mut arms: Vec<(Span, HashMap<&str, usize>)> = vec![];
    // The columns that end these arms, which for a block is its keyword's line.
    let mut arm_ends: Vec<usize> = vec![];
    // Brackets open at the start of a line, whose column then means nothing.
    let mut open = 0usize;
    let mut lambda_parameters = Vec::new();
    let mut loops: Vec<(usize, Span, HashMap<&str, usize>)> = vec![];
    // Names whose statement goes on: its end, and the scope of the name.
    let mut unfinished: Vec<((usize, usize), Scope, &str, usize)> = vec![];
    for (l, line) in lines.iter().enumerate().skip(body.0) {
        let from = if l == body.0 { body.1 } else { 0 };
        let Some(first) = line.get(from) else {
            continue;
        };
        let indent = match mode {
            Mode::Body(Some(base)) if l == 1 => base,
            Mode::Definition if l == 0 => head.first().map_or(0, |token| token.span.start),
            _ => first.span.start,
        };
        let line_indent = match mode {
            Mode::Body(Some(base)) if l == 1 => base,
            _ => line[0].span.start,
        };
        let whole = from == 0;
        let dedents = open == 0;
        for t in line.iter().filter(|t| t.kind == Lex::Symbol) {
            match t.text {
                "(" | "[" | "⟨" => open += 1,
                ")" | "]" | "⟩" => open = open.saturating_sub(1),
                _ => {}
            }
        }
        while dedents
            && loops
                .last()
                .is_some_and(|(parent, _, _)| line_indent <= *parent)
        {
            loops.pop();
        }
        let loop_binding = (from..line.len().saturating_sub(2)).find_map(|k| {
            (line[k].text == "for" && line[k + 2].text == "in" && name(&line[k + 1]))
                .then_some(k + 1)
        });
        if whole && dedents {
            while matches.last().is_some_and(|&(m, _)| indent <= m) {
                matches.pop();
            }
            while arm_ends.last().is_some_and(|&end| indent <= end) {
                arm_ends.pop();
                arms.pop();
            }
        }
        unfinished.retain(|&(end, scope, text, s)| {
            if (first.span.line, first.span.start) < end {
                return true;
            }
            let names = match scope {
                Scope::Loop(at) => loops.get_mut(at).map(|(_, _, names)| names),
                Scope::Arm(at) => arms.get_mut(at).map(|(_, names)| names),
                Scope::Body => Some(&mut locals),
            };
            if let Some(names) = names {
                names.insert(text, s);
            }
            false
        });
        // An arm's pattern runs to its first `→` or guard outside brackets.
        let mut pattern = 0;
        if whole
            && let Some((_, arm)) = matches.last_mut()
            && *arm.get_or_insert(indent) == indent
        {
            let mut depth = 0usize;
            for (k, t) in line.iter().enumerate() {
                match t.text {
                    "(" | "[" | "⟨" => depth += 1,
                    ")" | "]" | "⟩" => depth = depth.saturating_sub(1),
                    "→" | "if" if depth == 0 => {
                        pattern = k;
                        break;
                    }
                    _ => {}
                }
            }
            if pattern > 0 {
                arms.push((first.span, HashMap::new()));
                arm_ends.push(first.span.start);
            }
        }
        // A property's generators: `for xs : Vec Int n, k : Int`.
        if mode == Mode::Block && first.text == "for" {
            for (k, t) in line.iter().enumerate().skip(from + 1) {
                if !name(t) {
                    continue;
                }
                let prev = line[k - 1].text;
                if matches!(prev, "for" | ",") && line.get(k + 1).is_some_and(|n| n.text == ":") {
                    let s = declare(symbols, t, Kind::Parameter, false);
                    locals.insert(t.text, s);
                } else {
                    header_name(t, true, &mut locals, globals, symbols);
                }
            }
            continue;
        }

        // Index variables and lambda parameters: (symbol, bracket depth).
        let mut index: Vec<(usize, usize)> = vec![];
        let mut listing = None;
        let mut pending = vec![];
        let binding = if l > 0 && matches!(first.text, "(" | "⟨") {
            line.iter().position(|t| t.text == "←").unwrap_or(0)
        } else {
            0
        };
        // Open brackets: (token, whether names inside are references,
        // whether it indexes the value before it).
        let mut brackets: Vec<(&str, bool, bool)> = vec![];
        // Depth outside a `(a, b) ↦` parameter list and its opening span.
        let mut lambda = None;
        for k in from..line.len() {
            let t = &line[k];
            let at = (t.span.line, t.span.start);
            lambda_parameters.retain(|&(_, _, end)| at < end);
            if let Some(scope) = lambdas.parameters.get(&t.span) {
                let s = declare(symbols, t, Kind::Parameter, false);
                lambda_parameters.push((s, scope.start, scope.end));
                if warnings.is_some() {
                    nested_scopes.insert(t.span, scope.first_parameter);
                }
                continue;
            }
            let prev = k.checked_sub(1).map(|p| &line[p]);
            let next = line.get(k + 1).map(|n| n.text);
            match t.text {
                "(" | "[" | "⟨" if t.kind == Lex::Symbol => {
                    let opaque = matches!(
                        prev.map(|p| p.text),
                        Some("einsum" | "reshape" | "keysByCount" | "selectRank")
                    );
                    let indexes = t.text == "["
                        && prev.is_some_and(|p| name(p) || matches!(p.text, ")" | "]"));
                    if t.text == "(" && lambda.is_none() && closes_before_lambda(line, k) {
                        lambda = Some((brackets.len(), t.span));
                    }
                    brackets.push((t.text, !opaque, indexes));
                    continue;
                }
                ")" | "]" | "⟩" if t.kind == Lex::Symbol => {
                    brackets.pop();
                    if lambda.is_some_and(|(depth, _)| depth == brackets.len()) {
                        lambda = None;
                    }
                    index.retain(|&(_, depth)| depth <= brackets.len());
                    continue;
                }
                "∥" => {
                    index.retain(|&(_, depth)| depth < brackets.len());
                    continue;
                }
                "∑" => {
                    listing = Some(t.span);
                    continue;
                }
                "," if listing.is_some() => continue,
                _ => {}
            }
            if !name(t) {
                listing = None;
                continue;
            }
            if loop_binding == Some(k) {
                continue;
            }
            let prev = prev.map(|p| p.text);
            if let Some(scope) = listing
                && matches!(prev, Some("∑" | ","))
            {
                let s = declare(symbols, t, Kind::Index, false);
                index.push((s, brackets.len()));
                if warnings.is_some() {
                    nested_scopes.insert(t.span, scope);
                }
                continue;
            }
            listing = None;
            if let Some((depth, scope)) = lambda
                // Names in a nested tuple are parameters too.
                && brackets.len() > depth
                && matches!(prev, Some("(" | ","))
            {
                let s = declare(symbols, t, Kind::Parameter, false);
                index.push((s, depth));
                if warnings.is_some() {
                    nested_scopes.insert(t.span, scope);
                }
                continue;
            }
            if next == Some("↦") {
                let s = declare(symbols, t, Kind::Parameter, false);
                index.push((s, brackets.len()));
                if warnings.is_some() {
                    nested_scopes.insert(t.span, t.span);
                }
                continue;
            }
            if brackets.last().is_some_and(|&(_, names, _)| !names) {
                continue;
            }
            if prev == Some(".") || next == Some(":") {
                continue;
            }
            if k < pattern
                && lower(t)
                && !GRAMMAR.contains(&t.text)
                && !matches!(next, Some("." | "("))
            {
                let s = declare(symbols, t, Kind::Binding, false);
                if let Some((start, scope)) = arms.last_mut() {
                    scope.insert(t.text, s);
                    if warnings.is_some() {
                        nested_scopes.insert(t.span, *start);
                    }
                }
                continue;
            }
            // `x ← …` at the start of a body line declares a binding.
            if k < binding
                || ((k == from || k > pattern && prev == Some("→")) && l > 0 && next == Some("←"))
            {
                let s = declare(symbols, t, Kind::Binding, false);
                if warnings.is_some()
                    && let Some(start) = loops
                        .last()
                        .map(|(_, start, _)| start)
                        .into_iter()
                        .chain(arms.last().map(|(start, _)| start))
                        .max()
                {
                    nested_scopes.insert(t.span, *start);
                }
                let scope = lambdas.bindings.get(&t.span);
                if let Some(&BindingScope {
                    start,
                    end: Some(end),
                }) = scope
                {
                    lambda_parameters.push((s, start, end));
                } else {
                    pending.push((t.text, s, scope.map(|scope| scope.start)));
                }
                continue;
            }
            let found = index
                .iter()
                .rev()
                .find(|&&(s, _)| symbols[s].name == t.text)
                .map(|&(s, _)| s)
                .or_else(|| {
                    lambda_parameters.iter().rev().find_map(|&(s, begin, _)| {
                        (begin <= at && symbols[s].name == t.text).then_some(s)
                    })
                })
                .or_else(|| {
                    loops
                        .iter()
                        .map(|(_, start, scope)| (start, scope))
                        .chain(arms.iter().map(|(start, scope)| (start, scope)))
                        .filter_map(|(start, scope)| {
                            scope.get(t.text).map(|symbol| (start, symbol))
                        })
                        .max_by_key(|(start, _)| *start)
                        .map(|(_, symbol)| symbol)
                        .or_else(|| locals.get(t.text))
                        .or_else(|| globals.get(t.text))
                        .copied()
                });
            if let Some(s) = found {
                symbols[s].references.push(t.span);
            } else {
                free(l, k);
            }
        }
        // A loop that is the first statement of a block starts where it does.
        let loop_inside_arm = loops
            .last()
            .is_some_and(|(_, start, _)| arms.last().is_none_or(|(arm, _)| start >= arm));
        let (scope, names) = if loop_inside_arm {
            let at = loops.len() - 1;
            (Scope::Loop(at), &mut loops[at].2)
        } else if let Some(at) = arms.len().checked_sub(1) {
            (Scope::Arm(at), &mut arms[at].1)
        } else {
            (Scope::Body, &mut locals)
        };
        for (text, s, end) in pending {
            match end.filter(|end| end.0 > first.span.line) {
                Some(end) => unfinished.push((end, scope, text, s)),
                None => {
                    names.insert(text, s);
                }
            }
        }
        if let Some(binding) = loop_binding {
            let item = &line[binding];
            let symbol = declare(symbols, item, Kind::Binding, false);
            let header = line[binding - 1].span;
            if warnings.is_some() {
                nested_scopes.insert(item.span, header);
            }
            loops.push((line_indent, header, HashMap::from([(item.text, symbol)])));
        }
        if line.iter().skip(from).any(|t| t.text == "match") {
            matches.push((indent, None));
        }
        if line
            .last()
            .is_some_and(|t| matches!(t.text, "then" | "else" | "←"))
            && let Some(block) = lines[l + 1..].iter().find_map(|line| line.first())
            && block.span.start > line_indent
        {
            arms.push((block.span, HashMap::new()));
            arm_ends.push(line_indent);
        }
    }
    if let Some(warnings) = warnings {
        warn_scope(&symbols[first_local..], &nested_scopes, warnings);
    }
}

/// Whether the `(` at `open` closes just before a `↦`.
fn closes_before_lambda(line: &[Token], open: usize) -> bool {
    let mut depth = 0;
    for (k, t) in line.iter().enumerate().skip(open) {
        match t.text {
            "(" | "[" | "⟨" => depth += 1,
            ")" | "]" | "⟩" => {
                depth -= 1;
                if depth == 0 {
                    return line.get(k + 1).is_some_and(|n| n.text == "↦");
                }
            }
            _ => {}
        }
    }
    false
}

/// Use the editor's scope rules on a module body. Tokens retain their original
/// file positions; only free base names are candidates for module lookup.
pub(crate) fn body_references(
    def: &crate::modules::Definition,
    lambdas: &LambdaScopes,
) -> Vec<Vec<crate::modules::Fragment>> {
    use crate::modules::Fragment;
    let mut locals = vec![];
    let mut params = HashMap::new();
    let span = |p: &Fragment| Span {
        line: p.line,
        start: p.start,
        end: p.end,
    };
    let parameters: Vec<_> = def.parameter_names().collect();
    for p in &parameters {
        params.insert(p.text.as_str(), locals.len());
        locals.push(Symbol {
            name: p.text.clone(),
            kind: Kind::Parameter,
            declaration: span(p),
            references: vec![],
            public: false,
        });
    }
    // Shape variables the signature introduces are in scope in the body.
    let signature: Vec<Vec<Token>> = def
        .signature
        .iter()
        .flat_map(|part| lex(&part.text, part.line, part.start))
        .collect();
    let signature = signature.iter().flatten().collect::<Vec<_>>();
    for (index, t) in signature.iter().enumerate() {
        if lower(t)
            && !builtin(t.text)
            && !params.contains_key(t.text)
            && !signature
                .get(index + 1)
                .is_some_and(|next| matches!(next.text, ":" | "."))
            && !index
                .checked_sub(1)
                .is_some_and(|prev| signature[prev].text == ".")
        {
            params.insert(t.text, locals.len());
            locals.push(Symbol {
                name: t.text.into(),
                kind: Kind::Shape,
                declaration: t.span,
                references: vec![],
                public: false,
            });
        }
    }
    free_references(
        &def.body,
        Mode::Body(def.inline_body_indent()),
        &params,
        &mut locals,
        lambdas,
    )
}

pub(crate) fn test_references(
    body: &[crate::modules::Fragment],
) -> Vec<Vec<crate::modules::Fragment>> {
    free_references(
        body,
        Mode::Block,
        &HashMap::new(),
        &mut vec![],
        &LambdaScopes::default(),
    )
}

fn free_references(
    body: &[crate::modules::Fragment],
    mode: Mode,
    params: &HashMap<&str, usize>,
    locals: &mut Vec<Symbol>,
    lambdas: &LambdaScopes,
) -> Vec<Vec<crate::modules::Fragment>> {
    use crate::modules::Fragment;
    // `resolve_in` treats line zero as the declaration and the rest as bindings.
    let mut lines = vec![vec![]];
    let mut failure_classes = HashSet::new();
    for part in body {
        let tokens = lex(&part.text, part.line, part.start);
        if mode == Mode::Block {
            let mut words = tokens.iter().flatten();
            let head = words
                .by_ref()
                .take_while(|t| t.text != "(")
                .collect::<Vec<_>>();
            if !head.is_empty()
                && head.iter().all(|t| name(t) || t.text == ".")
                && let Some(class) = words.next()
                && (crate::testing::failure_class(class.text).is_some()
                    || head.last().is_some_and(|t| t.text == "expectFailure"))
                && words.next().is_some_and(|t| t.text == ",")
            {
                failure_classes.insert(class.span);
            }
        }
        lines.extend(tokens);
    }
    let mut refs = vec![];
    resolve_in(&lines, mode, params, locals, None, lambdas, |l, mut k| {
        let line = &lines[l];
        if failure_classes.contains(&line[k].span) {
            return;
        }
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
                || line.get(k + 2).is_none_or(|t| !name(t))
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
pub fn at(source: &str, language: Language, line: usize, col: usize) -> Option<Symbol> {
    symbols(source, language)
        .into_iter()
        .find(|s| s.occurrences().iter().any(|sp| sp.contains(line, col)))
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

/// Which declaration each occurrence belongs to, by line, ignoring names.
fn structure(symbols: &[Symbol]) -> Vec<(Kind, usize, Vec<usize>)> {
    symbols
        .iter()
        .map(|s| {
            let lines = s.references.iter().map(|r| r.line).collect();
            (s.kind, s.declaration.line, lines)
        })
        .collect()
}

/// The text edits that rename `symbol` to `new`. Renaming a name imported
/// without an alias adds one (`use m (mean as average)`), so the module it
/// comes from is unchanged.
pub fn edits(source: &str, symbol: &Symbol, new: &str) -> Vec<(Span, String)> {
    edits_with(source, symbol, new, Options::default())
}

/// How far a rename may reach.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// Rename a `pub` name. The caller renames every importer as well.
    pub public: bool,
    /// Rename an import's name itself instead of adding an alias, because
    /// the module it comes from is being renamed too.
    pub follow: bool,
}

pub fn edits_for(
    source: &str,
    symbol: &Symbol,
    new: &str,
    options: Options,
) -> Vec<(Span, String)> {
    edits_with(source, symbol, new, options)
}

fn edits_with(source: &str, symbol: &Symbol, new: &str, options: Options) -> Vec<(Span, String)> {
    let d = symbol.declaration;
    let before = source.lines().nth(d.line).map_or("", |l| &l[..d.start]);
    let aliased = before
        .trim_end()
        .strip_suffix("as")
        .is_some_and(|b| b.ends_with(char::is_whitespace));
    symbol
        .occurrences()
        .into_iter()
        .map(|sp| {
            let text = if sp == d && symbol.kind == Kind::Import && !aliased && !options.follow {
                format!("{} as {new}", symbol.name)
            } else {
                new.to_owned()
            };
            (sp, text)
        })
        .collect()
}

/// Rename the symbol at a position. Returns the symbol and the new source.
/// Refuses names that are reserved, already declared in the file or used in
/// it from elsewhere, public names, and renames that change which
/// declaration any name refers to or the program's inferred types or plan.
pub fn rename(
    source: &str,
    language: Language,
    line: usize,
    col: usize,
    new: &str,
) -> Result<(Symbol, String), String> {
    rename_with(source, language, line, col, new, Options::default())
}

/// [`rename`] with [`Options`]. Returns the symbol and the new source; use
/// [`edits_for`] for the edits themselves.
pub fn rename_with(
    source: &str,
    language: Language,
    line: usize,
    col: usize,
    new: &str,
    options: Options,
) -> Result<(Symbol, String), String> {
    source::validate(new)?;
    let (all, free) = analyze_typed(source, language, None);
    let symbol = all
        .iter()
        .find(|s| s.occurrences().iter().any(|sp| sp.contains(line, col)))
        .cloned()
        .ok_or("no renameable name here")?;
    if !source::identifier(new) {
        return Err(format!("'{new}' is not a name"));
    }
    if builtin(new) || new == "std" {
        return Err(format!("'{new}' is reserved"));
    }
    if new == symbol.name {
        return Ok((symbol, source.to_owned()));
    }
    if symbol.public && !options.public {
        return Err(format!(
            "'{}' is public and other modules may import it; nothing renamed",
            symbol.name
        ));
    }
    let scenarios = scenario_lines(source, language);
    if symbol
        .occurrences()
        .iter()
        .any(|sp| scenarios.iter().any(|lines| lines.contains(&sp.line)))
    {
        return Err(format!(
            "'{}' appears in a sim scenario, whose harness refers to it by name; nothing renamed",
            symbol.name
        ));
    }
    if all.iter().any(|s| s.name == new) {
        return Err(format!("'{new}' is already declared in this file"));
    }
    if free.contains(new) {
        return Err(format!(
            "'{new}' already refers to a name from outside this file"
        ));
    }
    let starts: Vec<_> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(byte, _)| byte + 1))
        .collect();
    let mut out = source.to_owned();
    let mut changes = edits_with(source, &symbol, new, options);
    changes.sort_by_key(|c| std::cmp::Reverse(c.0));
    for (sp, text) in &changes {
        let base = starts[sp.line];
        out.replace_range(base + sp.start..base + sp.end, text);
    }
    let changed = || {
        format!(
            "renaming {} to {new} would change the program; nothing renamed",
            symbol.name
        )
    };
    if structure(&all) != structure(&symbols(&out, language)) {
        return Err(changed());
    }
    if let Some(before) = meaning(source)
        && meaning(&out).as_ref() != Some(&before)
    {
        return Err(changed());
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

    const STATS: &str = "## Mean.\nmean(xs) ← sum(xs) ÷ length(xs)\n\nvariance(xs) ←\n  μ ← mean(xs)  # mean here\n  mean((xs - μ)²)\n\nstats(xs) ← ⟨mean: mean(xs) ∥ variance: variance(xs)⟩\n";

    #[test]
    fn globals_skip_field_keys() {
        let (l, c) = find(STATS, "mean", 1);
        let s = at(STATS, Language::Today, l, c).unwrap();
        assert_eq!(s.kind, Kind::Definition);
        // Declaration, two calls in variance, one in stats; not the field key
        // or the comment.
        assert_eq!(s.occurrences().len(), 4);
        let (out_sym, out) = rename(STATS, Language::Today, l, c, "average").unwrap();
        assert_eq!(out_sym.name, "mean");
        assert!(
            out.contains("stats(xs) ← ⟨mean: average(xs) ∥ variance: variance(xs)⟩"),
            "{out}"
        );
        assert!(out.contains("# mean here"));
        assert!(out.contains("  μ ← average(xs)"));
    }

    #[test]
    fn locals_and_parameters() {
        let (l, c) = find(STATS, "xs", 0);
        let s = at(STATS, Language::Today, l, c).unwrap();
        assert_eq!((s.kind, s.occurrences().len()), (Kind::Parameter, 3));
        let (l, c) = find(STATS, "μ", 1);
        let s = at(STATS, Language::Today, l, c).unwrap();
        assert_eq!((s.kind, s.declaration.line), (Kind::Binding, 4));
        let (_, out) = rename(STATS, Language::Today, l, c, "centre").unwrap();
        assert!(
            out.contains("centre ← mean(xs)") && out.contains("(xs - centre)²"),
            "{out}"
        );
    }

    #[test]
    fn shadowing_and_index_variables() {
        let src = "i ← sum\nf(xs) ←\n  i ← xs → sort\n  ⟨ a: ∑i,j (xs[i] - xs[j])²\n    b: i ⟩\n";
        let s = at(
            src,
            Language::Today,
            3,
            src.lines().nth(3).unwrap().find("[i]").unwrap() + 1,
        )
        .unwrap();
        assert_eq!((s.kind, s.declaration.line), (Kind::Index, 3));
        assert_eq!(s.occurrences().len(), 2);
        let local = at(src, Language::Today, 4, 7).unwrap();
        assert_eq!((local.kind, local.declaration.line), (Kind::Binding, 2));
        let global = at(src, Language::Today, 0, 0).unwrap();
        assert!(global.references.is_empty());
    }

    #[test]
    fn signatures_and_scoped_contracts() {
        let src = "requires input length ≥ 3\nensures pick.result length = 3\npick(xs) ← xs → sort → take 3\nf(xs) ← pick(xs)\n";
        let s = at(src, Language::Today, 2, 0).unwrap();
        assert_eq!(s.occurrences().len(), 3);
        let src = "f : Vec Int n → Vec Int 3\npick(xs) ← xs → sort → take 3\nf(xs) ← pick(xs)\n";
        let f = at(src, Language::Today, 2, 0).unwrap();
        assert_eq!(f.occurrences().len(), 2);
        let (_, out) = rename(src, Language::Today, 2, 0, "smallest").unwrap();
        assert!(out.starts_with("smallest : Vec Int n"), "{out}");
    }

    #[test]
    fn keyword_arguments_and_brackets() {
        let src = "f(desc) ←\n  y ← desc → frequencies → keysByCount(desc) → take(3)\n  einsum_free ← y\n  einsum_free\n";
        let s = at(src, Language::Today, 0, 2).unwrap();
        assert_eq!(s.occurrences().len(), 2);
        let src = "m : Matrix F64 n d × Vec F64 d → Vec F64 n\nm(ij, w) ← einsum[ij,j→i](ij, w)\n";
        let s = at(src, Language::Today, 1, 2).unwrap();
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
            for s in symbols(&src, Language::Today) {
                let d = s.declaration;
                let (_, out) = rename(&src, Language::Today, d.line, d.start, "renamed_name")
                    .unwrap_or_else(|e| panic!("{} {}: {e}", path.display(), s.name));
                assert!(out.contains("renamed_name"));
                assert!(
                    !symbols(&out, Language::Today)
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
            let mut reached = None;
            let types = if crate::modules::has_interface(&code, Language::Today) {
                // Read through the linker, and map back to authored lines.
                let Ok(linked) = crate::modules::Project::load(&path).and_then(|p| p.link()) else {
                    continue;
                };
                if linked.evaluator != crate::composite::evaluator::Evaluator::Array {
                    continue;
                }
                // Tests and definitions the entry does not use are not linked.
                reached = Some(
                    (1..=linked.source.lines().count())
                        .filter_map(|line| Some(linked.origin(line)?.1))
                        .collect::<HashSet<_>>(),
                );
                linked
                    .bindings()
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|(name, line, ty)| Some((name, linked.origin(line)?.1, ty)))
                    .collect()
            } else {
                crate::types::bindings(&code).unwrap_or_default()
            };
            if types.is_empty() {
                continue;
            }
            let lines: Vec<&str> = src.lines().collect();
            for s in symbols(&src, Language::Today) {
                if reached
                    .as_ref()
                    .is_some_and(|lines| !lines.contains(&(s.declaration.line + 1)))
                {
                    continue;
                }
                let line = lines[s.declaration.line];
                // Record and option bindings have no single slot; a function
                // parameter such as apply(g, x)'s g has no value type.
                let structured = s.kind == Kind::Binding
                    && ["⟨", "pair(", "some(", "none("]
                        .iter()
                        .any(|c| line.contains(c));
                let functional = s.kind == Kind::Parameter
                    && symbols(&src, Language::Today).iter().any(|u| {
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
            assert!(rename(STATS, Language::Today, l, c, bad).is_err(), "{bad}");
        }
        assert!(rename(STATS, Language::Today, 2, 0, "x").is_err());
    }

    fn symbol(src: &str, needle: &str, nth: usize) -> Symbol {
        let (l, c) = find(src, needle, nth);
        at(src, Language::Today, l, c).unwrap_or_else(|| panic!("no symbol at {needle} #{nth}"))
    }

    const SPREAD: &str = "use stats (mean as μ)\nuse stats as s\nuse super.basic (median)\n\n## Spread.\npub variance(xs: Vec F64 n)\n  → F64\n  spec\n    requires n > 0\n  ←\n    m ← μ(xs)  # μ \"here\"\n    note ← f\"{m} of {n} #\" + \"m n\"\n    s.total((xs - m)²) ÷ median(xs) + helper(xs)\n";

    #[test]
    fn module_definitions_and_imports() {
        let alias = symbol(SPREAD, "μ", 0);
        assert_eq!((alias.kind, alias.references.len()), (Kind::Import, 1));
        let xs = symbol(SPREAD, "xs", 0);
        assert_eq!((xs.kind, xs.references.len()), (Kind::Parameter, 4));
        // The shape variable from the signature, in `spec` and interpolated.
        let n = at(
            SPREAD,
            Language::Today,
            5,
            "pub variance(xs: Vec F64 ".len(),
        )
        .unwrap();
        assert_eq!(n.kind, Kind::Shape);
        assert_eq!(
            n.references.iter().map(|r| r.line).collect::<Vec<_>>(),
            vec![8, 11]
        );
        let m = symbol(SPREAD, "m ←", 0);
        assert_eq!(m.references.len(), 2);
        assert_eq!(symbol(SPREAD, "s.total", 0).kind, Kind::Import);
        let variance = symbol(SPREAD, "variance", 0);
        assert!(variance.public);
        assert!(
            rename(SPREAD, Language::Today, 5, 4, "spread")
                .unwrap_err()
                .contains("public")
        );
    }

    #[test]
    fn renaming_imports_adds_aliases() {
        let (l, c) = find(SPREAD, "μ", 0);
        let (_, out) = rename(SPREAD, Language::Today, l, c, "avg").unwrap();
        assert!(out.starts_with("use stats (mean as avg)\n"), "{out}");
        assert!(out.contains("m ← avg(xs)  # μ \"here\""), "{out}");
        let (l, c) = find(SPREAD, "median", 0);
        let (sym, out) = rename(SPREAD, Language::Today, l, c, "mid").unwrap();
        assert!(out.contains("use super.basic (median as mid)\n"), "{out}");
        assert!(out.contains("÷ mid(xs)"), "{out}");
        // The LSP applies the same edits.
        let e = edits(SPREAD, &sym, "mid");
        assert_eq!(e[0].1, "median as mid");
        assert_eq!(e[1].1, "mid");
        let (l, c) = find(SPREAD, "s.total", 0);
        let (_, out) = rename(SPREAD, Language::Today, l, c, "st").unwrap();
        assert!(
            out.contains("use stats as st\n") && out.contains("st.total"),
            "{out}"
        );
    }

    #[test]
    fn renames_keep_names_from_elsewhere() {
        let (l, c) = find(SPREAD, "m ←", 0);
        let err = rename(SPREAD, Language::Today, l, c, "helper").unwrap_err();
        assert!(err.contains("outside this file"), "{err}");
        let (_, out) = rename(SPREAD, Language::Today, l, c, "center").unwrap();
        assert!(out.contains("f\"{center} of {n} #\" + \"m n\""), "{out}");
        assert!(out.contains("((xs - center)²)"), "{out}");
    }

    const SCENARIO: &str = "use std.fs (replaceFileAtomic as replace)\n\nmain(path, value) ← replace(path, value)\n\nsim \"retry\"\n  fault\n    next replaceFileAtomic(\"x\") fails Unavailable\n  run\n    first ← main(\"x\", [1])\n    sim.acknowledge(\"first\")\n  expect\n    first is Err\n";

    #[test]
    fn scenarios_call_main_and_bind_harness_names() {
        let main = symbol(SCENARIO, "main", 0);
        assert_eq!((main.kind, main.references.len()), (Kind::Definition, 1));
        let first = symbol(SCENARIO, "first ←", 0);
        assert_eq!((first.kind, first.references.len()), (Kind::Binding, 1));
        // `next` selects the standard operation, not the aliased import.
        assert!(symbol(SCENARIO, "replace)", 0).references.len() == 1);
        let (_, out) = rename(SCENARIO, Language::Today, 0, 37, "swap").unwrap();
        assert!(out.contains("next replaceFileAtomic(") && out.contains("← swap(path"));
        for needle in ["main(path", "first ←"] {
            let (l, c) = find(SCENARIO, needle, 0);
            let err = rename(SCENARIO, Language::Today, l, c, "other").unwrap_err();
            assert!(err.contains("sim scenario"), "{err}");
        }
    }

    const SHAPES: &str = "type Lookup a ← Missing | Found(a)\n\nscaleBy(k) ← x ↦ x × k\n\npick(fallback, xs) ←\n  match find(xs)\n    Found(x) → x\n    Missing → fallback\n\ntest pick\n  (0, [1]) ⇒ 1\n\nproperty \"scaling keeps length\"\n  for xs : Vec Int n, k : Int\n    assert length(map(xs, (v) ↦ v × k)) = n\n";

    #[test]
    fn types_lambdas_arms_and_tests() {
        let kinds = |needle, nth| {
            let s = symbol(SHAPES, needle, nth);
            (s.kind, s.references.len())
        };
        assert_eq!(kinds("Lookup", 0), (Kind::Type, 0));
        assert_eq!(kinds("a ←", 0), (Kind::Shape, 1));
        assert_eq!(kinds("Found", 0), (Kind::Constructor, 1));
        assert_eq!(kinds("Missing", 0), (Kind::Constructor, 1));
        // `x ↦ x × k`: a lambda parameter and the definition's parameter.
        assert_eq!(kinds("x ↦", 0), (Kind::Parameter, 1));
        assert_eq!(kinds("k)", 0), (Kind::Parameter, 1));
        // The arm's binding is separate from the lambda's `x`.
        let arm = symbol(SHAPES, "x)", 0);
        assert_eq!(
            (arm.kind, arm.declaration.line, arm.references.len()),
            (Kind::Binding, 6, 1)
        );
        assert_eq!(arm.references[0].line, 6);
        assert_eq!(kinds("pick", 0), (Kind::Definition, 1));
        assert_eq!(kinds("fallback", 0), (Kind::Parameter, 1));
        // A property's generators and a parenthesized lambda.
        assert_eq!(kinds("xs :", 0), (Kind::Parameter, 1));
        assert_eq!(kinds("n,", 0), (Kind::Shape, 1));
        assert_eq!(kinds("k :", 0), (Kind::Parameter, 1));
        assert_eq!(kinds("v)", 0).0, Kind::Parameter);
        let v = symbol(SHAPES, "v ×", 0);
        assert_eq!(v.references.len(), 1);
    }

    #[test]
    fn a_block_in_an_if_arm_has_its_own_names() {
        let source = "a(n) ← n
f(x) ←
  r ← if x = 0 then
    a ← sum(
 [x])
    a + 1
  else
    a ← 2
    a
  r + a(x)
";
        let first = symbol(source, "a ← sum", 0);
        let second = symbol(source, "a ← 2", 0);
        let global = symbol(source, "a(n)", 0);
        // The first line of a block need not bind anything.
        let checked = "a(n) ← n
f(x) ←
  if x = 0 then 0
  else  # why
    # more
    a(x)?
    a ← 2
    a
";
        let lines =
            |symbol: Symbol| -> Vec<_> { symbol.references.iter().map(|span| span.line).collect() };
        assert_eq!(lines(symbol(checked, "a(n)", 0)), [5]);
        assert_eq!(lines(symbol(checked, "a ← 2", 0)), [7]);
        for (symbol, line) in [(&first, 5), (&second, 8), (&global, 9)] {
            let lines: Vec<_> = symbol.references.iter().map(|s| s.line).collect();
            assert_eq!(lines, [line], "{symbol:?}");
        }
        assert_eq!(global.kind, Kind::Definition);
    }

    #[test]
    fn a_name_is_visible_after_its_statement_and_until_its_lambda_ends() {
        let source = "a(n) ← n
f(x) ←
  h ← y ↦
    a ← sum([y,
      a(1)])
    a + 1
  a ← sum([h(x),
    a(2)])
  a
";
        let lines = |text| -> Vec<_> {
            let symbol: Symbol = symbol(source, text, 0);
            symbol.references.iter().map(|span| span.line).collect()
        };
        assert_eq!(lines("a(n)"), [4, 7]);
        assert_eq!(lines("a ← sum([y"), [5]);
        assert_eq!(lines("a ← sum([h"), [8]);
        let kinds = [(4, 6), (5, 4), (6, 10), (7, 4), (8, 2)].map(|(line, col)| {
            let names = visible(source, Language::Today, line, col);
            let a = names.into_iter().find(|s| s.name == "a").unwrap();
            (a.kind, a.declaration.line)
        });
        let function = (Kind::Definition, 0);
        let expected = [
            function,
            (Kind::Binding, 3),
            function,
            function,
            (Kind::Binding, 6),
        ];
        assert_eq!(kinds, expected);
    }

    #[test]
    fn a_loop_that_starts_an_arm_has_its_own_names() {
        let source = "a(n) ← n
f(x) ←
  if x = 0 then 0
  else
    for y in [x]
      a ← y
      a + 1
    a(x)
";
        let lines = |text| -> Vec<_> {
            let symbol: Symbol = symbol(source, text, 0);
            symbol.references.iter().map(|span| span.line).collect()
        };
        assert_eq!(lines("a ← y"), [6]);
        assert_eq!(lines("a(n)"), [7]);
    }

    #[test]
    fn a_block_that_gives_a_value_has_its_own_names() {
        let source = "a(n) ← n
f(x: Int)
  → Int
  ←
    r ←
      a ← x
      a + 1
    r + a(x)
";
        let lines = |text| -> Vec<_> {
            let symbol: Symbol = symbol(source, text, 0);
            symbol.references.iter().map(|span| span.line).collect()
        };
        assert_eq!(lines("a ← x"), [6]);
        assert_eq!(lines("a(n)"), [7]);
    }

    #[test]
    fn lambda_scopes_close_at_sibling_arguments_and_cross_continuations() {
        let source = "offset(x) ← x + 1
f(x) ←
  (offset ↦ offset + x, offset(x))
  x ↦ x
    → offset
";
        let local = symbol(source, "offset ↦", 0);
        let global = symbol(source, "offset(x)", 1);
        let inner = symbol(source, "x ↦", 0);
        assert_eq!(local.references.len(), 1);
        assert_eq!(global.kind, Kind::Definition);
        assert_eq!(global.references.len(), 2);
        assert_eq!(inner.references.len(), 1);
        let sibling = source.lines().nth(2).unwrap().rfind("offset").unwrap();
        assert_eq!(
            visible(source, Language::Today, 2, sibling)
                .iter()
                .find(|s| s.name == "offset")
                .unwrap()
                .kind,
            Kind::Definition
        );
        assert!(
            visible(source, Language::Today, 4, 6)
                .iter()
                .any(|s| s.declaration == inner.declaration)
        );
    }

    #[test]
    fn lambda_captures_the_loop_binding_without_leaking_it() {
        let source = "item(n) ← n
f(groups) ←
  for item in groups
    step ← state ↦ state + length(item)
    _ ← iterate(step, 1, 0)
    ()
  item(1)
";
        let binder = symbol(source, "item in", 0);
        let global = symbol(source, "item(n)", 0);
        assert_eq!(binder.references.len(), 1);
        assert_eq!(binder.references[0].line, 3);
        assert_eq!(global.references.len(), 1);
        assert_eq!(global.references[0].line, 6);
    }

    #[test]
    fn literals_are_not_names() {
        let src = "g(xs) ← \"xs#\" + 'x' + xs # xs\n";
        assert_eq!(symbol(src, "xs", 0).references.len(), 1);
        let (_, out) = rename(src, Language::Today, 0, 2, "ys").unwrap();
        assert_eq!(out, "g(ys) ← \"xs#\" + 'x' + ys # xs\n");
    }
}

#[cfg(test)]
mod tree_agreement {
    use super::*;

    fn span(tree: &Tree, id: usize) -> Span {
        let at = tree.nodes[id].span.clone();
        let before = &tree.source[..at.start];
        let start = at.start - before.rfind('\n').map_or(0, |n| n + 1);
        Span {
            line: before.matches('\n').count(),
            start,
            end: start + at.len(),
        }
    }

    fn declared(tree: &Tree, id: usize, out: &mut Vec<(Kind, Span)>) {
        let node = &tree.nodes[id];
        match node.kind {
            // The resolver reads a file without its tests.
            NodeKind::Declaration => return,
            NodeKind::Lambda => {
                // Parenthesized lambdas have a Parameters child handled below.
                let head = node.children[0];
                if tree.nodes[head].kind == NodeKind::Name {
                    out.push((Kind::Parameter, span(tree, head)));
                }
            }
            NodeKind::TypedParameter => {
                for c in tree.parameter_names(id) {
                    out.push((Kind::Parameter, span(tree, c)));
                }
            }
            NodeKind::Parameters => {
                // Typed parameters are handled above.
                let children = node.children.iter();
                let plain = children.filter(|&&c| tree.nodes[c].kind != NodeKind::TypedParameter);
                for c in plain.flat_map(|&c| tree.parameter_names(c)) {
                    out.push((Kind::Parameter, span(tree, c)));
                }
            }
            NodeKind::Binding => out.extend(
                node.children
                    .first()
                    // `_ ← action` declares no name, and `(a, b) ← pair` is
                    // not a binding of the form that this test compares.
                    .filter(|&&c| {
                        tree.nodes[c].kind == NodeKind::Name
                            && &tree.source[tree.nodes[c].span.clone()] != "_"
                    })
                    .map(|&c| (Kind::Binding, span(tree, c))),
            ),
            _ => {}
        }
        for &c in &node.children {
            declared(tree, c, out);
        }
    }

    fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "tes") {
                out.push(path);
            }
        }
    }

    fn in_test(lines: &[&str], line: usize) -> bool {
        lines[..=line]
            .iter()
            .rfind(|text| text.starts_with(|c: char| !c.is_whitespace() && c != '#'))
            .is_some_and(|text| {
                ["test ", "property ", "bench "]
                    .iter()
                    .any(|word| text.starts_with(word))
            })
    }

    /// Wherever the shared tree parses a file, the resolver declares the
    /// same parameters and `x ←` bindings at the same spans, including
    /// lambda parameters. Generators and match arm bindings are separate.
    #[test]
    fn resolver_agrees_with_the_syntax_tree() {
        let mut files = vec![];
        for dir in ["examples", "stdlib", "corpus"] {
            sources(std::path::Path::new(dir), &mut files);
        }
        let mut checked = 0;
        for f in &files {
            let src = std::fs::read_to_string(f).unwrap();
            let tree = syntax_tree::parse(&src, Language::Today);
            if !tree.problems.is_empty() {
                continue;
            }
            checked += 1;
            let mut want = vec![];
            declared(&tree, tree.root, &mut want);
            let lines: Vec<&str> = src.lines().collect();
            // The tree keeps a `sim` scenario or a test as one opaque declaration.
            let scenarios = scenario_lines(&src, Language::Today);
            let got: Vec<(Kind, Span)> = symbols(&src, Language::Today)
                .iter()
                .filter(|s| !scenarios.iter().any(|r| r.contains(&s.declaration.line)))
                .filter(|s| !in_test(&lines, s.declaration.line))
                .filter(|s| match s.kind {
                    Kind::Parameter => !lines[s.declaration.line].trim_start().starts_with("for "),
                    Kind::Binding => lines[s.declaration.line][s.declaration.end..]
                        .trim_start()
                        .starts_with('←'),
                    _ => false,
                })
                .map(|s| (s.kind, s.declaration))
                .collect();
            want.sort_by_key(|(k, s)| (*s, *k as u8));
            let mut got = got;
            got.sort_by_key(|(k, s)| (*s, *k as u8));
            assert_eq!(got, want, "{}", f.display());
        }
        assert!(checked >= 40, "only {checked} files parsed");
    }
}
