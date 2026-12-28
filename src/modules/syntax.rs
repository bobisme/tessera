use crate::language::Language;
use serde::Serialize;
use std::path::{Path, PathBuf};

pub fn has_main(text: &str) -> bool {
    text.lines().any(|line| {
        line.strip_prefix("main")
            .is_some_and(|suffix| suffix.trim_start().starts_with(['(', '←']))
    })
}

/// Dispatch on declaration forms that only the module parser reads. It also
/// takes a removed `name : Type` line above `name(x) ← …`, to reject it with
/// the corrected definition. The linker still emits such lines for the typed
/// frontends, so this must only see text a user wrote.
pub fn has_interface(text: &str, language: Language) -> bool {
    let scan = crate::source::scan(text);
    if text.lines().any(|line| separate_signature(line).is_some()) {
        return true;
    }
    // Only the linker turns ranges and `[..xs]` into calls.
    if super::forms::used(text, language) || super::constants::used(text) {
        return true;
    }
    // Only the linker takes types out of a body.
    let local = super::local_types::erase(text);
    if !local.types.is_empty() || !local.problems.is_empty() {
        return true;
    }
    if scan
        .tokens
        .chunk_by(|a, b| a.line == b.line)
        .any(|line| typed_parameters(text, line))
    {
        return true;
    }
    let mut prev = None;
    for t in scan.tokens {
        let value = &text[t.span];
        let first = prev.is_none_or(|(line, _)| line != t.line);
        if first && matches!(value, "pub" | "use" | "effects" | "spec" | "type" | "←")
            || !first
                && matches!(
                    (prev.map(|(_, s)| s), value),
                    (Some(")"), ":") | (Some("←"), "?")
                )
        {
            return true;
        }
        prev = Some((t.line, value));
    }
    false
}

/// Whether a line begins a definition such as `f(x: Int) → Int` or `f() → Int`.
fn typed_parameters(text: &str, line: &[crate::source::Token]) -> bool {
    let word = |i: usize| line.get(i).map_or("", |t| &text[t.span.clone()]);
    if line[0].column != 0 || line[0].kind != crate::source::Kind::Name || word(1) != "(" {
        return false;
    }
    let mut depth = 0;
    for i in 1..line.len() {
        match word(i) {
            "(" | "[" | "⟨" => depth += 1,
            ")" | "]" | "⟩" => depth -= 1,
            ":" if depth == 1 => return true,
            _ => {}
        }
        if depth == 0 {
            return word(i + 1) == "→";
        }
    }
    false
}

/// The type after `←`, which can continue on indented lines inside brackets or
/// next to a `|`. The flag is whether it starts with a `|`, as in a list of
/// cases with one on each line.
fn type_body(head: Line<'_>, rows: &[Line<'_>]) -> Result<(Fragment, bool), String> {
    let mut all = std::iter::once(&head)
        .chain(rows)
        .filter(|line| !line.rest.is_empty());
    let mut first = *all
        .next()
        .ok_or_else(|| head.error("expected a type after '←'"))?;
    let bar = first.token("|").is_some();
    let mut last = first.number;
    let mut body = first.finish();
    let mut open = 0i32;
    let mut scanned = 0;
    for line in all {
        for token in crate::source::scan(&body.text[scanned..]).tokens {
            match &body.text[scanned..][token.span] {
                "(" | "[" | "⟨" => open += 1,
                ")" | "]" | "⟩" => open -= 1,
                _ => {}
            }
        }
        scanned = body.text.len();
        if open <= 0 && !line.rest.starts_with('|') && !body.text.ends_with('|') {
            return Err(
                line.error("expected '|' before another case, or 'codec VERSION' as the last line")
            );
        }
        body.text.push_str(&"\n".repeat(line.number - last));
        body.text.push_str(&" ".repeat(line.column));
        body.text.push_str(line.rest);
        last = line.number;
    }
    if body.text.is_empty() {
        return Err(head.error("expected a type after '|'"));
    }
    Ok((body, bar))
}

/// Split a top-level `name : Type` line that defines nothing.
fn separate_signature(line: &str) -> Option<(&str, &str)> {
    let (name, rest) = line.split_at(crate::source::name_len(line));
    let ty = rest.trim_start().strip_prefix(':')?;
    (identifier(name) && !line.contains('←')).then(|| (name, ty.trim()))
}

/// Zero-based line and half-open UTF-8 byte columns in the original file.
/// The body of a type and a statement of a test can cover several lines. The
/// text then keeps the
/// line breaks and indentation, and `end` is the end of its first line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Fragment {
    pub text: String,
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

impl Fragment {
    /// The line and column of a byte offset in the text.
    pub(crate) fn position(&self, offset: usize) -> (usize, usize) {
        let before = &self.text[..offset];
        match before.rfind('\n') {
            Some(at) => (self.line + before.matches('\n').count(), offset - at - 1),
            None => (self.line, self.start + offset),
        }
    }

    pub(super) fn part(&self, range: std::ops::Range<usize>) -> Self {
        let (line, start) = self.position(range.start);
        let text = &self.text[range];
        Self {
            line,
            start,
            end: start + text.find('\n').unwrap_or(text.len()),
            text: text.into(),
        }
    }

    /// The names that a parameter declares: itself, or those in its pattern.
    pub(crate) fn pattern_names(&self) -> Vec<Self> {
        if !self.text.starts_with('(') {
            return vec![self.clone()];
        }
        let tokens = crate::source::scan(&self.text).tokens;
        let names = tokens.into_iter();
        names
            .filter(|token| token.kind == crate::source::Kind::Name)
            .map(|token| self.part(token.span))
            .collect()
    }

    /// The byte offset in the text of a position from `position`.
    pub(super) fn offset(&self, line: usize, column: usize) -> usize {
        if line == self.line {
            return column - self.start;
        }
        let mut breaks = self.text.match_indices('\n');
        breaks.nth(line - self.line - 1).expect("inside the part").0 + 1 + column
    }
}

#[derive(Debug, Serialize)]
pub struct Module {
    pub file: PathBuf,
    pub edition: &'static str,
    pub imports: Vec<Import>,
    pub definitions: Vec<Definition>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tests: Vec<super::TestDeclaration>,
}

#[derive(Debug, Serialize)]
pub struct Import {
    pub public: bool,
    pub path: Vec<Fragment>,
    pub selection: Selection,
    pub docs: Vec<Fragment>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Selection {
    Namespace(Option<Fragment>),
    All,
    Names(Vec<ImportedName>),
}

#[derive(Debug, Serialize)]
pub struct ImportedName {
    pub name: Fragment,
    pub alias: Option<Fragment>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Definition {
    pub public: bool,
    pub name: Fragment,
    /// A missing parameter list differs from the explicit nullary `()`.
    /// The text of a parameter that takes a tuple apart is its pattern.
    pub parameters: Option<Vec<Fragment>>,
    /// Whether this is a value such as `limit ← 100`. Without a parameter list
    /// a body can also be a function, as in `total ← sum`; resolution decides.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub constant: bool,
    /// How many arguments the function that the body gives still needs: 1 for
    /// `double ← x ↦ x × 2` and `inc ← add(1)`. Zero for every other body.
    /// Resolution decides this too.
    #[serde(skip)]
    pub(super) gives: usize,
    pub docs: Vec<Fragment>,
    pub signature: Vec<Fragment>,
    /// None infers the bound; an explicit empty suite requires purity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effects: Option<Vec<Fragment>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_suspend: Option<Fragment>,
    pub spec: Option<Fragment>,
    pub clauses: Vec<Fragment>,
    pub arrow: Fragment,
    /// Without the types in `local_types`.
    pub body: Vec<Fragment>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub local_types: Vec<super::LocalType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_alias: Option<Fragment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) codec: Option<super::codec::Request>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<super::variants::Variant>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) constructor_of: Option<String>,
}

impl Module {
    /// The line of a lambda inside brackets that seems to continue to `site`.
    pub(super) fn long_argument(&self, site: &Fragment) -> Option<usize> {
        let body = |d: &&Definition| d.body.iter().any(|line| line.line == site.line);
        let lines = &self.definitions.iter().find(body)?.body;
        let at = lines.iter().position(|line| line.line == site.line)?;
        // The nearest line that encloses this one.
        let head = lines[..at].iter().rfind(|l| l.start < lines[at].start)?;
        let (before, after) = head.text.rsplit_once('↦')?;
        let after = after.split('#').next()?.trim();
        let named = crate::source::scan(before)
            .tokens
            .iter()
            .any(|token| before[token.span.clone()] == site.text);
        (named && (after.is_empty() || after.starts_with("match "))).then_some(head.line + 1)
    }
}

impl Definition {
    /// Whether `name` is the result type, in this definition or a local
    /// function, and the body decides with `Continue(` or `Stop(`.
    pub(super) fn returns_loop_step(&self, name: &Fragment) -> bool {
        let before = |part: &Fragment| -> Option<String> {
            let at = name.start.checked_sub(part.start)?;
            (part.line == name.line).then(|| part.text.get(..at).map(str::to_owned))?
        };
        let signature = self.signature.iter().filter_map(before).any(|text| {
            let open = text.matches('(').count() == text.matches(')').count();
            open && text.trim_end().ends_with('→')
        });
        let local = self.local_types.iter().any(|local| {
            local.role == super::LocalRole::Result
                && (local.ty.line, local.ty.start) == (name.line, name.start)
        });
        let decides = |part: &Fragment| {
            let tokens = crate::source::scan(&part.text).tokens;
            tokens.windows(2).any(|pair| {
                let word = |at: usize| &part.text[pair[at].span.clone()];
                matches!(word(0), "Continue" | "Stop") && word(1) == "("
            })
        };
        (signature || local) && self.body.iter().any(decides)
    }

    /// Every name that the parameters declare.
    pub(crate) fn parameter_names(&self) -> impl Iterator<Item = Fragment> + '_ {
        let parameters = self.parameters.iter().flatten();
        parameters.flat_map(Fragment::pattern_names)
    }

    /// The type in `limit : Int ← 100`, where a function has an arrow.
    pub(super) fn value_type(&self) -> Option<String> {
        if self.parameters.is_some() || self.signature.is_empty() || self.is_type_declaration() {
            return None;
        }
        let parts = self.signature.iter().map(|part| part.text.as_str());
        let ty = parts.collect::<Vec<_>>().join(" ");
        let ty = ty.trim_start_matches(':').trim();
        crate::products::arrow(ty).is_none().then(|| ty.to_owned())
    }

    pub fn is_hole(&self) -> bool {
        self.body.len() == 1 && self.body[0].text == "?"
    }

    pub(crate) fn inline_body_indent(&self) -> Option<usize> {
        (self.body.first()?.line == self.arrow.line).then_some(
            if self.arrow.line == self.name.line {
                0
            } else {
                self.arrow.start
            },
        )
    }
}

pub(super) use crate::source::identifier;

/// A cursor into a single comment-free line. Advancing never changes the
/// coordinates of later tokens, including on CRLF and non-ASCII input.
#[derive(Clone, Copy)]
struct Line<'a> {
    file: &'a Path,
    number: usize,
    column: usize,
    rest: &'a str,
}

impl Line<'_> {
    fn error(&self, message: &str) -> String {
        format!(
            "{}:{}:{}: {message}",
            self.file.display(),
            self.number + 1,
            self.column + 1
        )
    }

    fn take(&mut self, n: usize) -> Fragment {
        let (text, tail) = self.rest.split_at(n);
        let start = self.column;
        self.rest = tail.trim_start();
        self.column += n + tail.len() - self.rest.len();
        Fragment {
            text: text.trim_end().into(),
            line: self.number,
            start,
            end: start + text.trim_end().len(),
        }
    }

    fn token(&mut self, s: &str) -> Option<Fragment> {
        self.rest.starts_with(s).then(|| self.take(s.len()))
    }

    fn keyword(&mut self, word: &str) -> bool {
        if self.rest.split_whitespace().next() == Some(word) {
            self.take(word.len());
            true
        } else {
            false
        }
    }

    fn name(&mut self) -> Result<Fragment, String> {
        let n = crate::source::name_len(self.rest);
        let text = &self.rest[..n];
        if !identifier(text)
            || matches!(text, "pub" | "use" | "as" | "spec" | "requires" | "ensures")
        {
            return Err(self.error("expected an identifier"));
        }
        Ok(self.take(n))
    }

    fn finish(mut self) -> Fragment {
        self.take(self.rest.len())
    }

    fn alias(&mut self) -> Result<Option<Fragment>, String> {
        self.keyword("as").then(|| self.name()).transpose()
    }

    fn import(mut self, public: bool, docs: Vec<Fragment>) -> Result<Import, String> {
        let mut path = vec![self.name()?];
        while self.token(".").is_some() {
            path.push(self.name()?);
        }
        let selection = if self.token("(").is_some() {
            let selection = if self.token("*").is_some() {
                Selection::All
            } else {
                let mut names = vec![];
                loop {
                    names.push(ImportedName {
                        name: self.name()?,
                        alias: self.alias()?,
                    });
                    if self.token(",").is_none() {
                        break;
                    }
                }
                Selection::Names(names)
            };
            self.token(")")
                .ok_or_else(|| self.error("expected ')' after import list"))?;
            selection
        } else {
            Selection::Namespace(self.alias()?)
        };
        if !self.rest.is_empty() {
            return Err(self.error("unexpected text after import"));
        }
        Ok(Import {
            public,
            path,
            selection,
            docs,
        })
    }

    /// A parameter that takes a tuple apart, such as `(a, (b, _))`.
    fn tuple(&mut self) -> Result<Fragment, String> {
        fn part(at: &mut Line<'_>, depth: usize) -> Result<(), String> {
            let length = crate::source::name_len(at.rest);
            if &at.rest[..length] == "_" {
                at.take(length);
                return Ok(());
            }
            if at.token("(").is_none() {
                return at.name().map(|_| ());
            }
            if depth > 32 {
                return Err(at.error("the pattern is nested too deeply"));
            }
            let mut parts = 0;
            while !at.rest.starts_with(')') {
                part(at, depth + 1)?;
                parts += 1;
                if at.token(",").is_none() {
                    break;
                }
            }
            if !at.rest.starts_with(')') {
                return Err(at.error("expected ',' or ')' in a tuple pattern"));
            }
            if parts < 2 {
                return Err(at.error("a tuple pattern needs two or more parts, as in f((a, b))"));
            }
            at.token(")");
            Ok(())
        }
        let mut end = *self;
        part(&mut end, 0)?;
        let whole = self.rest.len() - end.rest.len();
        Ok(self.take(whole))
    }

    /// Parameter names, and the input half of the signature when the types are
    /// written beside them: `f(a: Int, b: F64)` gives `: Int × F64`.
    fn parameters(&mut self) -> Result<(Option<Vec<Fragment>>, Vec<Fragment>), String> {
        let Some(open) = self.token("(") else {
            return Ok((None, vec![]));
        };
        let mut params = Vec::<Fragment>::new();
        let mut signature = vec![];
        if self.token(")").is_some() {
            if self.rest.starts_with('→') {
                signature.push(Fragment {
                    text: ": ()".into(),
                    ..open
                });
            }
        } else {
            let mut typed = None;
            let mut names = std::collections::BTreeSet::new();
            loop {
                let at = *self;
                let name = if self.rest.starts_with('(') {
                    self.tuple()?
                } else {
                    self.name()?
                };
                for name in name.pattern_names() {
                    if !names.insert(name.text) {
                        return Err(at.error("duplicate parameter"));
                    }
                }
                params.push(name);
                let colon = self.token(":");
                if *typed.get_or_insert(colon.is_some()) != colon.is_some() {
                    return Err(at.error("give every parameter a type, or none of them"));
                }
                if let Some(colon) = colon {
                    signature.push(Fragment {
                        text: if signature.is_empty() { ":" } else { "×" }.into(),
                        ..colon
                    });
                    signature.push(self.parameter_type()?);
                }
                if self.token(")").is_some() {
                    break;
                }
                self.token(",")
                    .ok_or_else(|| self.error("expected ',' or ')' after parameter"))?;
            }
        }
        Ok((Some(params), signature))
    }

    /// A type up to the `,` or `)` that ends its parameter.
    fn parameter_type(&mut self) -> Result<Fragment, String> {
        let mut depth = 0usize;
        let mut end = self.rest.len();
        for (at, c) in self.rest.char_indices() {
            match c {
                ',' | ')' if depth == 0 => {
                    end = at;
                    break;
                }
                '(' | '[' | '⟨' => depth += 1,
                ')' | ']' | '⟩' => depth = depth.saturating_sub(1),
                '×' | '→' if depth == 0 => {
                    let mut at_type = *self;
                    at_type.take(at);
                    return Err(at_type.error(&format!(
                        "put parentheses around a parameter type that contains '{c}'"
                    )));
                }
                '=' if depth == 0 => {
                    let mut at_value = *self;
                    at_value.take(at);
                    return Err(at_value.error(
                        "a parameter cannot have a default value; pass it in every call, or add a function that does",
                    ));
                }
                '←' => break,
                _ => {}
            }
        }
        if self.rest[..end].trim().is_empty() {
            return Err(self.error("expected a type after ':'"));
        }
        Ok(self.take(end))
    }
}

/// How many more brackets a line opens than it closes.
fn opened(line: &str) -> i32 {
    crate::source::scan(line)
        .tokens
        .into_iter()
        .map(|token| match &line[token.span] {
            "(" | "[" | "⟨" => 1,
            ")" | "]" | "⟩" => -1,
            _ => 0,
        })
        .sum()
}

/// Whether a line starts with a bracket that closes one from the lines before.
/// At the margin, only such a line belongs to the declaration above it.
fn closes(line: &Line<'_>, before: &[Line<'_>]) -> bool {
    if !line.rest.starts_with(['⟩', ')', ']']) {
        return false;
    }
    before.iter().map(|line| opened(line.rest)).sum::<i32>() > 0
}

fn definition(
    mut head: Line<'_>,
    public: bool,
    docs: Vec<Fragment>,
    suite: &[Line<'_>],
) -> Result<Definition, String> {
    let site = head;
    let name = head.name()?;
    if name.text == "match" {
        return Err(site.error("'match' starts a match expression, so it cannot name a function"));
    }
    let (parameters, mut signature) = head.parameters()?;
    let typed = !signature.is_empty();
    let mut effects = None;
    let mut no_suspend = None;
    let mut spec = None;
    let mut clauses = vec![];
    let mut lines = suite.iter().copied().peekable();
    let mut arrow_line = head;
    let mut base = 0;
    if typed && head.rest.starts_with([':', '←']) {
        return Err(head.error("expected '→' and a result type after typed parameters"));
    }
    if head.rest.starts_with(if typed { '→' } else { ':' }) {
        let n = head.rest.find('←').unwrap_or(head.rest.len());
        let part = head.take(n);
        if matches!(part.text.as_str(), ":" | "→") {
            return Err(arrow_line.error(&format!("missing type after '{}'", part.text)));
        }
        signature.push(part);
    }
    if head.rest.is_empty() {
        let mut line = lines
            .next()
            .ok_or_else(|| head.error("expected '←' and a body"))?;
        base = line.column;
        loop {
            if line.column != base {
                return Err(line.error("signature, spec and '←' must align"));
            }
            if line.rest.starts_with('←') {
                break;
            }
            if line.rest == "effects" {
                if effects.is_some() {
                    return Err(line.error("duplicate effects bound"));
                }
                let mut names = Vec::new();
                let mut seen = std::collections::BTreeSet::new();
                let mut indent = None;
                while let Some(effect) = lines.next_if(|l| l.column > base) {
                    if effect.rest == "noSuspend" {
                        return Err(effect.error("align 'noSuspend' with 'effects' and '←'"));
                    }
                    if *indent.get_or_insert(effect.column) != effect.column {
                        return Err(effect.error("effect names must align"));
                    }
                    if !effect.rest.split('.').all(identifier) {
                        return Err(effect.error("expected a dotted effect name"));
                    }
                    if !seen.insert(effect.rest) {
                        return Err(effect.error("duplicate effect name"));
                    }
                    names.push(effect.finish());
                }
                effects = Some(names);
                line = lines
                    .next()
                    .ok_or_else(|| line.error("expected '←' after effects"))?;
                continue;
            }
            if line.rest == "noSuspend" {
                if no_suspend.is_some() {
                    return Err(line.error("duplicate noSuspend constraint"));
                }
                no_suspend = Some(line.finish());
                line = lines
                    .next()
                    .ok_or_else(|| line.error("expected '←' after noSuspend"))?;
                continue;
            }
            if line.rest == "spec" {
                spec = Some(line.finish());
                let mut indent = None;
                while let Some(clause) = lines.next_if(|l| l.column > base) {
                    if *indent.get_or_insert(clause.column) != clause.column {
                        return Err(clause.error("contract clauses must align"));
                    }
                    let mut tail = clause;
                    if !(tail.keyword("requires") || tail.keyword("ensures"))
                        || tail.rest.is_empty()
                        || tail.rest.contains('←')
                    {
                        return Err(clause
                            .error("expected 'requires' or 'ensures' followed by a predicate"));
                    }
                    clauses.push(clause.finish());
                }
                if clauses.is_empty() {
                    return Err(line.error("expected indented contract clauses"));
                }
                line = lines
                    .next()
                    .ok_or_else(|| line.error("expected '←' after spec"))?;
                if line.column != base {
                    return Err(line.error("'←' must align with spec"));
                }
                break;
            }
            if effects.is_some() || no_suspend.is_some() {
                return Err(line.error("expected effects, noSuspend, spec or '←'"));
            }
            let leading = if signature.is_empty() {
                line.rest.starts_with(':')
            } else {
                line.rest.starts_with(['×', '→'])
            };
            if !leading || line.rest.chars().count() == 1 || line.rest.contains('←') {
                return Err(line.error("expected signature, spec or '←'"));
            }
            signature.push(line.finish());
            line = lines
                .next()
                .ok_or_else(|| line.error("expected '←' after signature"))?;
        }
        arrow_line = line;
    } else {
        arrow_line = head;
    }
    if typed && !signature.iter().any(|part| part.text.starts_with('→')) {
        return Err(arrow_line.error("expected '→' and a result type after typed parameters"));
    }
    if let Some(result) = signature.last()
        && let Some(result) = result.text.strip_prefix('→')
        && crate::products::split(result, '→').count() == 1
        && let Some(inner) = result
            .trim()
            .strip_prefix('(')
            .and_then(|inner| inner.strip_suffix(')'))
        && crate::products::split(inner, '→').count() > 1
    {
        return Err(site.error(&format!(
            "a function with a signature cannot return a function yet; give '{}' the inner parameter too and pass it some of its arguments, or leave out the signature",
            name.text
        )));
    }
    let arrow = arrow_line
        .token("←")
        .ok_or_else(|| arrow_line.error("expected '←' before body"))?;
    let mut body = vec![];
    let mut open = opened(arrow_line.rest);
    if !arrow_line.rest.is_empty() {
        body.push(arrow_line.finish());
    }
    let mut body_indent = None;
    for line in lines {
        // A line inside brackets can start in any column of the declaration.
        if open <= 0
            && !line.rest.starts_with(['⟩', ')', ']'])
            && (line.column <= base || line.column < *body_indent.get_or_insert(line.column))
        {
            return Err(line.error("expected an indented body below '←'"));
        }
        if matches!(
            line.rest.split_whitespace().next(),
            Some("pub" | "use" | "spec" | "requires" | "ensures")
        ) || line.rest.starts_with('←')
        {
            return Err(line.error("unexpected declaration in function body"));
        }
        open += opened(line.rest);
        body.push(line.finish());
    }
    if body.is_empty() {
        return Err(arrow_line.error("missing body; use '← ?' for a hole"));
    }
    let mut locals = std::collections::BTreeSet::new();
    for part in &body {
        if let Some((lhs, _)) = part.text.split_once('←')
            && identifier(lhs.trim())
            && part.start == body_indent.unwrap_or(part.start)
            && !locals.insert(lhs.trim())
        {
            return Err(format!(
                "{}:{}:{}: duplicate local '{}'",
                head.file.display(),
                part.line + 1,
                part.start + 1,
                lhs.trim()
            ));
        }
    }
    if body.iter().any(|b| b.text.starts_with('?')) && !(body.len() == 1 && body[0].text == "?") {
        return Err(arrow_line.error("a hole must be the entire body"));
    }
    Ok(Definition {
        public,
        name,
        parameters,
        constant: false,
        gives: 0,
        docs,
        signature,
        effects,
        no_suspend,
        spec,
        clauses,
        arrow,
        body,
        local_types: vec![],
        type_alias: None,
        codec: None,
        variant: None,
        constructor_of: None,
    })
}

/// Parse declaration boundaries without claiming that a predicate or body
/// is executable. The caller supplies the filename even for editor buffers.
pub fn parse(file: impl AsRef<Path>, text: &str) -> Result<Module, String> {
    parse_edition(file, text, super::EDITION)
}

pub fn parse_edition(file: impl AsRef<Path>, text: &str, edition: &str) -> Result<Module, String> {
    let file = file.as_ref();
    let (production, tests) = super::native::declarations(file, text)?;
    let mut module = parse_code(file, &production, edition)?;
    module.tests = tests;
    Ok(module)
}

pub(super) fn parse_production(file: &Path, text: &str) -> Result<Module, String> {
    parse_code(file, &super::production_source(text), super::EDITION)
}

pub(super) fn parse_code(file: &Path, text: &str, edition: &str) -> Result<Module, String> {
    let mut module = Module {
        edition: super::supported_edition(edition)
            .map_err(|e| format!("{}: {e}", file.display()))?,
        file: file.to_owned(),
        imports: vec![],
        definitions: vec![],
        tests: vec![],
    };
    let erased = super::local_types::erase(text);
    let text = &*erased.text;
    let scan = crate::source::scan(text);
    if let Some(problem) = scan.problems.first() {
        return Err(format!(
            "{}:{}:{}: {}",
            file.display(),
            problem.line + 1,
            problem.column + 1,
            problem.message
        ));
    }
    if let Some(problem) = erased.problems.first() {
        return Err(format!(
            "{}:{}:{}: {}",
            file.display(),
            problem.line + 1,
            problem.column + 1,
            problem.message
        ));
    }
    let mut comments = std::collections::BTreeMap::new();
    for token in scan.tokens {
        use crate::source::Kind;
        match token.kind {
            Kind::Comment => {
                comments.insert(token.line, token.column);
            }
            Kind::Text if text[token.span.clone()].contains('\n') => {
                return Err(format!(
                    "{}:{}:{}: multiline strings are not supported by module linking yet",
                    file.display(),
                    token.line + 1,
                    token.column + 1
                ));
            }
            _ => {}
        }
    }
    let mut lines = vec![];
    let mut documenting = false;
    for (number, raw) in text.lines().enumerate() {
        let rest = raw.trim_start();
        let column = raw.len() - rest.len();
        let mut line = Line {
            file,
            number,
            column,
            rest,
        };
        if rest.starts_with("##") {
            if column != 0 {
                return Err(line.error("documentation must start in column one"));
            }
            documenting = true;
        } else {
            if documenting && rest.is_empty() {
                return Err(line.error("blank line after documentation"));
            }
            line.rest = comments
                .get(&number)
                .map_or(rest, |&end| &raw[column..end])
                .trim_end();
            if !line.rest.is_empty() {
                documenting = false;
            }
        }
        if line.rest.is_empty() {
            continue;
        }
        if raw[..column].contains('\t') {
            return Err(line.error("tabs in indentation"));
        }
        lines.push(line);
    }
    let mut docs = vec![];
    let mut i = 0;
    while i < lines.len() {
        let mut head = lines[i];
        i += 1;
        if head.column != 0 {
            return Err(head.error("unexpected indentation at top level"));
        }
        if head.rest.starts_with("##") {
            docs.push(head.finish());
            continue;
        }
        let public = head.keyword("pub");
        if head.keyword("pub") {
            return Err(head.error("duplicate 'pub'"));
        }
        if head.keyword("use") {
            module
                .imports
                .push(head.import(public, std::mem::take(&mut docs))?);
            continue;
        }
        if matches!(
            head.rest.split_whitespace().next(),
            Some("spec" | "requires" | "ensures")
        ) {
            return Err(head.error("orphan contract; indent spec beneath a definition"));
        }
        let start = i;
        // A bracket that closes a long type or value can stand at the margin.
        while i < lines.len() && (lines[i].column > 0 || closes(&lines[i], &lines[start - 1..i])) {
            i += 1;
        }
        let original_head = head;
        let opaque = head.keyword("opaque") && head.rest.split_whitespace().next() == Some("type");
        if !opaque {
            head = original_head;
        }
        let type_declaration = head.keyword("type");
        if opaque && !public {
            return Err(head.error("expected 'pub opaque type'"));
        }
        if type_declaration {
            let name = head.name()?;
            let mut parameters = Vec::new();
            if head.token("[").is_some() {
                if !opaque {
                    return Err(head.error("type parameters require a public opaque variant"));
                }
                loop {
                    let parameter = head.name()?;
                    if parameter.text == "_"
                        || parameters
                            .iter()
                            .any(|name: &String| name == &parameter.text)
                    {
                        return Err(head.error("invalid or duplicate type parameter"));
                    }
                    parameters.push(parameter.text);
                    if head.token("]").is_some() {
                        break;
                    }
                    if head.token(",").is_none() {
                        return Err(head.error("expected ',' or ']' after the type parameter"));
                    }
                }
            }
            let arrow = head
                .token("←")
                .ok_or_else(|| head.error("expected '←' after the structural alias name"))?;
            let mut rows = &lines[start..i];
            let mut codec_line = &rows[..0];
            if let Some((last, _)) = rows.split_last()
                && last.rest.split_whitespace().next() == Some("codec")
            {
                (rows, codec_line) = rows.split_at(rows.len() - 1);
            }
            let (alias, bar) = type_body(head, rows)?;
            let codec = match codec_line {
                [] => None,
                [line] => {
                    let mut line = *line;
                    let site = line.take("codec".len());
                    let version = line
                        .rest
                        .parse::<u32>()
                        .ok()
                        .filter(|&v| v > 0 && line.rest.bytes().all(|b| b.is_ascii_digit()))
                        .ok_or_else(|| line.error("expected a positive 32-bit codec version"))?;
                    Some(super::codec::Request { site, version })
                }
                _ => unreachable!("split one line off"),
            };
            let variant = super::variants::parse(&alias, opaque || bar, opaque, parameters)
                .map_err(|e| head.error(&e))?;
            if variant.is_none() {
                crate::products::parse_type(&alias.text).map_err(|e| head.error(&e))?;
            }
            let constructors = variant
                .iter()
                .flat_map(|v| &v.cases)
                .filter(|case| case.name.text != name.text)
                .map(|case| Definition {
                    public: public && !opaque,
                    name: case.name.clone(),
                    parameters: None,
                    constant: false,
                    gives: 0,
                    docs: vec![],
                    signature: vec![],
                    effects: None,
                    no_suspend: None,
                    spec: None,
                    clauses: vec![],
                    arrow: arrow.clone(),
                    body: vec![],
                    local_types: vec![],
                    type_alias: None,
                    codec: None,
                    variant: None,
                    constructor_of: Some(name.text.clone()),
                })
                .collect::<Vec<_>>();
            module.definitions.push(Definition {
                public,
                name,
                parameters: None,
                constant: false,
                gives: 0,
                docs: std::mem::take(&mut docs),
                signature: vec![],
                effects: None,
                no_suspend: None,
                spec: None,
                clauses: vec![],
                arrow,
                body: vec![],
                local_types: vec![],
                type_alias: Some(alias),
                codec,
                variant,
                constructor_of: None,
            });
            module.definitions.extend(constructors);
            continue;
        }
        if start == i
            && let Some((name, ty)) = separate_signature(head.rest)
        {
            let header = lines[i..]
                .iter()
                .filter(|line| line.column == 0)
                .filter_map(|line| line.rest.split_once('←'))
                .map(|(header, _)| header.trim_end())
                .find(|header| {
                    header
                        .strip_prefix(name)
                        .is_some_and(|rest| rest.trim_start().starts_with('('))
                });
            if let Some(header) = header {
                return Err(head.error(&format!(
                    "write the signature on the definition: `{header} : {ty} ← …`"
                )));
            }
        }
        let mut definition = definition(
            head,
            public,
            std::mem::take(&mut docs),
            &lines[start..i],
        )?;
        let end = lines.get(i).map_or(usize::MAX, |line| line.number);
        let own = head.number..end;
        definition.local_types = super::local_types::within(&erased.types, own);
        module.definitions.push(definition);
    }
    if !docs.is_empty() {
        return Err(lines
            .last()
            .unwrap()
            .error("documentation without a declaration"));
    }
    Ok(module)
}
