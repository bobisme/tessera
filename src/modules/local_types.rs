//! Types inside a body: `x : T ← value`, `(x: T, y: U) ↦ value` and
//! `f(x: T) → U ← value` (bn-zgbo8).
//!
//! [`erase`] takes them out of the text before anything else reads it. Each
//! token that stays keeps its line, and all but the parameters of a local
//! function keep their column. So a program with types is the program without
//! them, for every evaluator, and the types are only checked: see
//! `composite::scalars::local_types` and [`Linked::check_local_types`].
//!
//! A local function `f(x: T) → U ← value` becomes `f←(x)↦ value`.
use super::{Fragment, Linked, Project, Reference, Target};
use crate::{
    composite::evaluator::{Evaluator, Refusal},
    source::{self, Kind, Token},
};
use crate::type_syntax::{self, Length, Shape};
use serde::Serialize;
use std::{borrow::Cow, collections::BTreeMap, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// `x : T ← value`
    Value,
    Parameter,
    /// The result of a local function.
    Result,
}

/// A type that a body states.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LocalType {
    /// What has the type: a name, or the pattern of a parameter.
    pub name: String,
    pub role: Role,
    pub ty: Fragment,
    /// The line, and the column in the erased text, of the name. For a result
    /// it is the bracket that opens the parameters.
    #[serde(skip)]
    pub(crate) line: usize,
    #[serde(skip)]
    pub(crate) column: usize,
}

/// What has the type, for messages.
pub(crate) fn subject(role: Role, name: &str) -> String {
    match role {
        // An argument that a function type is about.
        Role::Parameter if name.starts_with("argument ") => name.to_owned(),
        Role::Value | Role::Parameter => format!("'{name}'"),
        Role::Result => format!("the result of '{name}'"),
    }
}

pub(crate) struct Problem {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

pub(crate) struct Erased<'a> {
    pub text: Cow<'a, str>,
    pub types: Vec<LocalType>,
    pub problems: Vec<Problem>,
    /// Parameters of local functions: the line, their place in `text`, and
    /// where they were.
    moved: Vec<(usize, std::ops::Range<usize>, usize)>,
}

impl Erased<'_> {
    /// The column that a column of `text` had before.
    pub(crate) fn original(&self, line: usize, column: usize) -> usize {
        let moved = self.moved.iter();
        moved
            .filter(|(at, place, _)| *at == line && place.contains(&column))
            .map(|(_, place, start)| start + (column - place.start))
            .next()
            .unwrap_or(column)
    }
}

/// Whether a text can have a type inside a body, from its characters alone.
fn possible(text: &str) -> bool {
    text.lines().any(|line| {
        if line.contains('↦') && line.contains(':') {
            return true;
        }
        let rest = line.trim_start();
        let name = source::name_len(rest).max(usize::from(rest.starts_with('_')));
        if name == 0 || rest.len() == line.len() {
            return false;
        }
        let after = rest[name..].trim_start();
        after.starts_with(':') || after.starts_with('(') && after.contains('←')
    })
}

/// Take the types out of the bodies in `text`.
pub(crate) fn erase(text: &str) -> Erased<'_> {
    let mut found = Finder {
        text,
        tokens: vec![],
        edits: vec![],
        types: vec![],
        problems: vec![],
        moved: vec![],
    };
    if possible(text) {
        let tokens = source::scan(text).tokens;
        let code = |t: &Token| !matches!(t.kind, Kind::Comment | Kind::Doc);
        found.tokens = tokens.into_iter().filter(code).collect();
        found.search();
    }
    let mut erased = Cow::Borrowed(text);
    if !found.edits.is_empty() {
        found.edits.sort_by_key(|(at, _)| at.start);
        let mut out = String::with_capacity(text.len());
        let mut from = 0;
        for (at, new) in &found.edits {
            out.push_str(&text[from..at.start]);
            out.push_str(new);
            out.push_str(&" ".repeat(at.len() - new.len()));
            from = at.end;
        }
        out.push_str(&text[from..]);
        erased = Cow::Owned(out);
    }
    Erased {
        text: erased,
        types: found.types,
        problems: found.problems,
        moved: found.moved,
    }
}

/// The same text without the types in its bodies. Each token keeps its line.
pub fn without_local_types(text: &str) -> Cow<'_, str> {
    erase(text).text
}

/// What is wrong with the way types are written in bodies.
pub fn local_type_problems(text: &str) -> Vec<source::Problem> {
    let starts: Vec<_> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    let problems = erase(text).problems.into_iter();
    problems
        .map(|problem| {
            let at = starts[problem.line] + problem.column;
            source::Problem {
                replacement: None,
                message: problem.message,
                at,
                end: at + source::name_len(&text[at..]).max(1),
                line: problem.line + 1,
                column: problem.column + 1,
            }
        })
        .collect()
}

/// The types among `types` that stand on these lines.
pub(super) fn within(types: &[LocalType], lines: std::ops::Range<usize>) -> Vec<LocalType> {
    let inside = types.iter().filter(|ty| lines.contains(&ty.line));
    inside.cloned().collect()
}

struct Finder<'a> {
    text: &'a str,
    /// The tokens without comments.
    tokens: Vec<Token>,
    /// What replaces a part of the text. It is not longer than that part.
    edits: Vec<(std::ops::Range<usize>, String)>,
    types: Vec<LocalType>,
    problems: Vec<Problem>,
    moved: Vec<(usize, std::ops::Range<usize>, usize)>,
}

/// One parameter: the tokens of its pattern, and those of its type.
struct Parameter {
    pattern: std::ops::Range<usize>,
    ty: Option<std::ops::Range<usize>>,
}

impl Finder<'_> {
    fn word(&self, at: usize) -> &str {
        self.tokens
            .get(at)
            .map_or("", |token| &self.text[token.span.clone()])
    }

    fn problem(&mut self, at: usize, message: impl Into<String>) {
        let token = &self.tokens[at.min(self.tokens.len() - 1)];
        self.problems.push(Problem {
            line: token.line,
            column: token.column,
            message: message.into(),
        });
    }

    fn search(&mut self) {
        let mut depth = 0usize;
        for at in 0..self.tokens.len() {
            let token = &self.tokens[at];
            if token.column == 0 {
                depth = 0;
            }
            let leads = at == 0 || self.tokens[at - 1].line < token.line;
            // Inside brackets a block is refused, but its names are known.
            if leads
                && token.column > 0
                && (token.kind == Kind::Name || self.word(at) == "_")
                && (depth == 0 || self.outside(at..self.row_end(at), "←").is_some())
            {
                self.statement(at);
            }
            match self.word(at) {
                "(" | "[" | "⟨" => depth += 1,
                ")" | "]" | "⟩" => depth = depth.saturating_sub(1),
                "↦" => self.lambda(at),
                _ => {}
            }
        }
    }

    /// The end of the line of a token.
    fn row_end(&self, at: usize) -> usize {
        let line = self.tokens[at].line;
        at + self.tokens[at..].partition_point(|token| token.line == line)
    }

    /// The first token in `range` that is `word` and outside brackets.
    fn outside(&self, range: std::ops::Range<usize>, word: &str) -> Option<usize> {
        let mut depth = 0usize;
        range.into_iter().find(|&at| {
            match self.word(at) {
                found if depth == 0 && found == word => return true,
                "(" | "[" | "⟨" => depth += 1,
                ")" | "]" | "⟩" => depth = depth.saturating_sub(1),
                _ => {}
            }
            false
        })
    }

    /// The bracket that closes the one at `open`, on the same line.
    fn closing(&self, open: usize) -> Option<usize> {
        let mut depth = 0usize;
        (open..self.row_end(open)).find(|&at| {
            match self.word(at) {
                "(" | "[" | "⟨" => depth += 1,
                ")" | "]" | "⟩" => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0
        })
    }

    fn statement(&mut self, at: usize) {
        match self.word(at + 1) {
            ":" => self.value(at),
            "(" if self.word(at) != "for" => self.function(at),
            _ => {}
        }
    }

    /// `x : T ← value`
    fn value(&mut self, at: usize) {
        if self.tokens[at + 1].line != self.tokens[at].line {
            return;
        }
        let name = self.word(at).to_owned();
        let end = self.row_end(at);
        let Some(arrow) = self.outside(at + 2..end, "←") else {
            let open = (at..end).fold(0i32, |open, at| match self.word(at) {
                "(" | "[" | "⟨" => open + 1,
                ")" | "]" | "⟩" => open - 1,
                _ => open,
            });
            let why = if open > 0 {
                format!("write the type of '{name}' on one line; 'type' can give a long one a name")
            } else {
                format!("expected '←' and a value after the type of '{name}'")
            };
            return self.problem(at, why);
        };
        if arrow == at + 2 {
            return self.problem(at + 1, format!("expected a type after '{name} :'"));
        }
        self.state(at, name, Role::Value, at + 2..arrow, None);
        self.blank(at + 1..arrow);
    }

    /// `f(x: T) → U ← value`
    fn function(&mut self, at: usize) {
        let end = self.row_end(at);
        let Some(close) = self.closing(at + 1) else {
            return;
        };
        let result = match self.word(close + 1) {
            "→" => Some(close + 2),
            "←" => None,
            _ => return,
        };
        let Some(arrow) = self.outside(close + 1..end, "←") else {
            return;
        };
        let name = self.word(at).to_owned();
        let Some(parameters) = self.parameters(at + 1, close) else {
            return;
        };
        let typed = parameters.iter().all(|parameter| parameter.ty.is_some());
        let Some(result) = result.filter(|&result| typed && result < arrow) else {
            let patterns: Vec<_> = parameters
                .iter()
                .map(|parameter| self.source(parameter.pattern.clone()).to_owned())
                .collect();
            let lambda = match &patterns[..] {
                [one] if !one.starts_with('(') => one.clone(),
                _ => format!("({})", patterns.join(", ")),
            };
            return self.problem(
                at,
                format!(
                    "a local function needs a type for each parameter and a result type, as in {name}(x: Int) → Int ← …; or bind a lambda: {name} ← {lambda} ↦ …"
                ),
            );
        };
        // `f←(x, y)↦`, padded to the length of what it replaces.
        let start = self.tokens[at].span.end;
        let base = self.tokens[at].column + (start - self.tokens[at].span.start);
        let mut text = "←(".to_owned();
        let open = base + "←".len();
        for (index, parameter) in parameters.iter().enumerate() {
            if index > 0 {
                text.push(',');
            }
            let pattern = self.source(parameter.pattern.clone()).to_owned();
            let ty = parameter.ty.clone().expect("checked above");
            let column = base + text.len();
            let from = &self.tokens[parameter.pattern.start];
            let place = column..column + pattern.len();
            self.moved.push((from.line, place, from.column));
            self.state(
                parameter.pattern.start,
                pattern.clone(),
                Role::Parameter,
                ty,
                Some(column),
            );
            text.push_str(&pattern);
        }
        text.push_str(")↦");
        self.state(at, name, Role::Result, result..arrow, Some(open));
        self.edits.push((start..self.tokens[arrow].span.end, text));
    }

    /// The parameters before the `↦` at `arrow`.
    fn lambda(&mut self, arrow: usize) {
        if arrow == 0 || self.word(arrow - 1) != ")" {
            return;
        }
        let close = arrow - 1;
        let mut depth = 0usize;
        let Some(open) = (0..=close).rev().find(|&at| {
            match self.word(at) {
                ")" | "]" | "⟩" => depth += 1,
                "(" | "[" | "⟨" => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0
        }) else {
            return;
        };
        if !(open..close).any(|at| self.word(at) == ":") {
            return;
        }
        let Some(parameters) = self.parameters(open, close) else {
            return;
        };
        for parameter in &parameters {
            let Some(ty) = parameter.ty.clone() else {
                return self.problem(
                    parameter.pattern.start,
                    "give every parameter of the lambda a type, or none of them",
                );
            };
            let name = self.source(parameter.pattern.clone()).to_owned();
            self.state(
                parameter.pattern.start,
                name,
                Role::Parameter,
                ty.clone(),
                None,
            );
            self.blank(parameter.pattern.end..ty.end);
        }
    }

    /// The parameters between two brackets, or None after a problem.
    fn parameters(&mut self, open: usize, close: usize) -> Option<Vec<Parameter>> {
        let mut parameters = vec![];
        let mut start = open + 1;
        while start < close {
            let end = self.outside(start..close, ",").unwrap_or(close);
            let colon = self.outside(start..end, ":");
            let pattern = start..colon.unwrap_or(end);
            if let Some(at) = pattern.clone().find(|&at| self.word(at) == ":") {
                self.problem(
                    at,
                    "put the type after the whole pattern, as in (a, b): (Int, Int)",
                );
                return None;
            }
            let ty = colon.map(|colon| colon + 1..end);
            if pattern.is_empty() || ty.as_ref().is_some_and(|ty| ty.is_empty()) {
                self.problem(colon.unwrap_or(end), "expected a parameter and its type");
                return None;
            }
            if let Some(ty) = &ty
                && let Some(sign) = ["×", "→"]
                    .into_iter()
                    .find_map(|sign| self.outside(ty.clone(), sign))
            {
                let word = self.word(sign).to_owned();
                self.problem(
                    sign,
                    format!("put parentheses around a parameter type that contains '{word}'"),
                );
                return None;
            }
            parameters.push(Parameter { pattern, ty });
            start = end + 1;
        }
        Some(parameters)
    }

    fn source(&self, tokens: std::ops::Range<usize>) -> &str {
        &self.text[self.tokens[tokens.start].span.start..self.tokens[tokens.end - 1].span.end]
    }

    fn state(
        &mut self,
        at: usize,
        name: String,
        role: Role,
        ty: std::ops::Range<usize>,
        column: Option<usize>,
    ) {
        let first = &self.tokens[ty.start];
        if self.tokens[ty.end - 1].line != first.line {
            let why = format!(
                "write the type of '{name}' on one line; 'type' can give a long one a name"
            );
            return self.problem(at, why);
        }
        let text = self.source(ty.clone()).to_owned();
        let ty = Fragment {
            line: first.line,
            start: first.column,
            end: first.column + text.len(),
            text,
        };
        self.types.push(LocalType {
            name,
            role,
            ty,
            line: self.tokens[at].line,
            column: column.unwrap_or(self.tokens[at].column),
        });
    }

    /// Replace these tokens, which are on one line, and the space before them.
    fn blank(&mut self, tokens: std::ops::Range<usize>) {
        let (first, last) = (tokens.start, tokens.end - 1);
        if self.tokens[first].line == self.tokens[last].line {
            let range = self.tokens[first].span.start..self.tokens[last].span.end;
            self.edits.push((range, String::new()));
        }
    }
}

/// A stated type in a linked program, with its aliases expanded.
#[derive(Clone)]
pub(crate) struct LinkedType {
    pub name: String,
    pub role: Role,
    pub ty: String,
    /// As in the source, where it can be an alias.
    pub written: String,
}

/// A stated type for a message, with what an alias stands for.
pub(crate) fn shown(written: &str, ty: &str) -> String {
    if written.split_whitespace().eq(ty.split_whitespace()) {
        return ty.to_owned();
    }
    format!("{written} ({ty})")
}

/// A line and column of the linked text, and the type stated there.
pub(super) type Placed = ((usize, usize), LinkedType);

/// The references of a definition that its body still has.
pub(super) fn outside<'a>(refs: &'a [Reference], types: &[LocalType]) -> Cow<'a, [Reference]> {
    if types.is_empty() {
        return refs.into();
    }
    let inside = |reference: &&Reference| {
        types.iter().any(|local| {
            let (site, ty) = (&reference.site, &local.ty);
            site.line == ty.line && (ty.start..ty.end).contains(&site.start)
        })
    };
    let kept = refs.iter().filter(|reference| !inside(reference));
    kept.cloned().collect()
}

pub(super) fn by_place(types: &[Placed]) -> BTreeMap<(usize, usize), LinkedType> {
    types.iter().cloned().collect()
}

impl Project {
    /// Find the places of these types in a linked program.
    pub(super) fn place_local_types(
        &self,
        file: &Path,
        types: &[LocalType],
        names: &BTreeMap<Target, String>,
        out: &mut Linked,
    ) -> Result<(), String> {
        for local in types {
            let mut placed = None;
            for (line, origin) in out.origins.iter().enumerate() {
                let at = &origin.fragment;
                if at.line == local.line + 1
                    && (at.start..at.end).contains(&local.column)
                    && at.file.as_deref() == Some(file)
                    && let Some(column) = origin.linked_column(local.column)
                {
                    placed = Some((line + 1, column));
                }
            }
            if let Some(place) = placed {
                let linked = LinkedType {
                    name: local.name.clone(),
                    role: local.role,
                    ty: self.expand_part(file, &local.ty, 0, names)?,
                    written: local.ty.text.clone(),
                };
                out.local_types.push((place, linked));
            }
        }
        Ok(())
    }
}

impl Linked {
    /// Compare the types stated in bodies with those that the vector graph or
    /// the array evaluator infers. The scalar evaluator does this itself.
    /// `evaluator` runs the program: arrays run a helper of a scalar one.
    ///
    /// These graphs have no name for a tuple pattern, a result or a body that
    /// nothing calls. `scalar` links the same program for the scalar evaluator,
    /// which checks those. The program stays where it is unless it needs a type.
    pub(super) fn check_local_types(
        &self,
        evaluator: Evaluator,
        scalar: impl FnOnce() -> Result<Linked, Refusal>,
    ) -> Result<(), Refusal> {
        if self.local_types.is_empty() || evaluator == Evaluator::Scalar {
            return Ok(());
        }
        // A program that does not compile says so where it is run.
        let inferred = crate::types::bindings_of(&self.source, evaluator, || {
            crate::composite::Program::parse_routed(&self.source, evaluator)
        });
        let Ok(inferred) = inferred else {
            return Ok(());
        };
        // The types to check elsewhere, and what to say if that fails.
        let mut open = vec![];
        let mut differs = None;
        let mut unknown = None;
        for (index, ((line, _), local)) in self.local_types.iter().enumerate() {
            let subject = subject(local.role, &local.name);
            let say = |why: String| self.diagnostic(format!("line {line}: {why}"));
            // bn-6zd7p: refused if only an array evaluator can run the program.
            if local.role == Role::Result || local.name.starts_with('(') {
                open.push(index);
                unknown.get_or_insert_with(|| {
                    say(format!(
                        "the type of {subject} cannot be checked in an array program; leave it out"
                    ))
                });
                continue;
            }
            let same = |other: &&Placed| other.0.0 == *line && other.1.name == local.name;
            let mut named = inferred
                .iter()
                .filter(|(name, at, _)| *name == local.name && at == line)
                .peekable();
            if named.peek().is_none() {
                open.push(index);
            }
            for (.., found) in named {
                // Two lambdas on one line can use the same name.
                let agreed = found.split(" | ").all(|found| {
                    let mut stated = self.local_types.iter().filter(same);
                    stated.any(|(_, stated)| agrees(&stated.ty, found))
                });
                if !agreed {
                    open.push(index);
                    differs.get_or_insert_with(|| {
                        say(format!(
                            "{subject} is declared {}, but its value is {found}",
                            shown(&local.written, &local.ty)
                        ))
                    });
                    break;
                }
            }
        }
        if open.is_empty() {
            return Ok(());
        }
        let verdict = scalar().map_or(Verdict::Unknown, |mut scalar| {
            if scalar.local_types.len() != self.local_types.len() {
                return Verdict::Unknown;
            }
            let open = open.iter().map(|&index| scalar.local_types[index].clone());
            let mut open: Vec<_> = open.collect();
            match scalar.judge(open.clone()) {
                // Every sequence of an array program is a vector, but the
                // scalar evaluator can call one of unknown length a Seq.
                Verdict::Wrong(why) => {
                    for (_, stated) in &mut open {
                        stated.ty = with_sequences(&stated.ty);
                    }
                    match scalar.judge(open) {
                        Verdict::Holds => Verdict::Holds,
                        _ => Verdict::Wrong(why),
                    }
                }
                verdict => verdict,
            }
        });
        match verdict {
            Verdict::Holds => Ok(()),
            // What these graphs infer decides, if the types cannot be compared.
            Verdict::Lengths => differs.map_or(Ok(()), |why| Err(why.into())),
            Verdict::Needed => Err(Refusal::missing("a type in the body decides a type")),
            Verdict::Wrong(why) => Err(differs.unwrap_or(why).into()),
            Verdict::Unknown => match differs.or(unknown) {
                Some(why) => Err(Refusal::missing(why)),
                None => Ok(()),
            },
        }
    }

    /// What the scalar evaluator says about these types of its program.
    pub(super) fn judge(&mut self, stated: Vec<Placed>) -> Verdict {
        let (Ok(source), Some(types)) = (
            crate::source::strip(&self.source),
            self.linked_types.as_mut(),
        ) else {
            return Verdict::Unknown;
        };
        let stated = by_place(&stated);
        let all = std::mem::replace(&mut types.local_types, stated);
        let with = self.typed_slots(&source);
        self.linked_types.as_mut().unwrap().local_types = BTreeMap::new();
        let without = self.typed_slots(&source);
        self.linked_types.as_mut().unwrap().local_types = all;
        match (with, without) {
            (Ok(with), Ok(without)) if with == without => Verdict::Holds,
            (Ok(_), _) => Verdict::Needed,
            (Err(refused), _) if refused.lengths => Verdict::Lengths,
            (Err(_), Err(plain)) if !plain.lengths => Verdict::Unknown,
            (Err(refused), _) => Verdict::Wrong(self.diagnostic(refused.message)),
        }
    }
}

/// What the scalar evaluator says about types stated in bodies.
pub(super) enum Verdict {
    Holds,
    /// They hold, but without them a value has another type.
    Needed,
    Wrong(String),
    /// They hold, but the lengths of a call can differ, which it checks last.
    Lengths,
    /// It cannot run this program at all.
    Unknown,
}

/// The type with `Seq T` for each `Vec T _`.
fn with_sequences(text: &str) -> String {
    let mut out = String::new();
    let mut from = 0;
    type_syntax::read(text).each(&mut |ty| {
        if let Some(Length::Any) = ty.length_of_named_items()
            && let Shape::Array(array) = &ty.shape
        {
            let start = ty.text.as_ptr() as usize - text.as_ptr() as usize;
            out += &text[from..start];
            out += "Seq ";
            out += array.item.written;
            from = start + ty.text.len();
        }
    });
    out + &text[from..]
}

/// Whether the inferred label of an array program has the type `expected`.
fn agrees(expected: &str, inferred: &str) -> bool {
    let words = |text: &str| -> Vec<String> {
        let words = crate::products::split_where(text.trim(), char::is_whitespace);
        words.map(str::to_owned).collect()
    };
    let (expected, inferred) = (words(expected), words(inferred));
    expected.len() == inferred.len()
        && expected
            .iter()
            .zip(&inferred)
            .enumerate()
            .all(|(index, (expected, inferred))| {
                expected == inferred
                    || expected == "_" && index > 0
                    || expected == "Int" && inferred.starts_with("Int[")
            })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn erased(text: &str) -> (String, Vec<(String, Role, String)>) {
        let erased = erase(text);
        let problems: Vec<_> = erased.problems.iter().map(|p| &p.message).collect();
        assert!(problems.is_empty(), "{text}: {problems:?}");
        let types = erased.types.iter();
        let types = types.map(|ty| (ty.name.clone(), ty.role, ty.ty.text.clone()));
        (erased.text.clone().into_owned(), types.collect())
    }

    #[test]
    fn types_leave_the_other_tokens_in_place() {
        for (text, expected) in [
            (
                "f() ←\n  x : Seq Int ← []\n  x",
                "f() ←\n  x           ← []\n  x",
            ),
            (
                "f() ←\n  x: Int ←\n    1\n  x",
                "f() ←\n  x      ←\n    1\n  x",
            ),
            (
                "g ← map((x: Int, (a, b): (Int, Int)) ↦ x, y)",
                "g ← map((x     , (a, b)            ) ↦ x, y)",
            ),
            (
                "f() ←\n  g(x: Int, y: Int) → Bool ← x < y",
                "f() ←\n  g←(x,y)↦                   x < y",
            ),
            ("f() ←\n  g(x:A)→A←x", "f() ←\n  g←(x)↦   x"),
            ("f() ←\n  g()→A←x", "f() ←\n  g←()↦ x"),
        ] {
            let (found, types) = erased(text);
            assert!(!types.is_empty(), "{text}");
            assert_eq!(found, expected);
            assert_eq!(found.len(), text.len());
        }
    }

    #[test]
    fn other_colons_stay() {
        for text in [
            "f(x: Int) → Int ← x\nlimit : Int ← 3",
            "f(x: Int)\n  → Int\n  ← x",
            "f(x) ←\n  ⟨a: x\n   b : x ⟩",
            "f(x) ← ⟨a: 1 ∥ g: y ↦ y⟩",
            "f(x) ← ⟨a: (1, 2)⟩ → (y ↦ y.a)",
            "f(x) ←\n  match x\n    Some(y) → y\n    None() → 0",
            "f(x) ←\n  # y : Int ← 3\n  \"y : Int ← 3\"",
            "type T ← ⟨\n  a : Int ⟩",
        ] {
            let (found, types) = erased(text);
            assert_eq!(found, text);
            assert_eq!(types, []);
        }
    }

    #[test]
    fn a_type_that_is_not_read_has_a_message() {
        for (body, expected) in [
            ("x : ← 3", "expected a type after 'x :'"),
            ("x : Int", "expected '←' and a value after the type of 'x'"),
            (
                "x : (Int,\n    Int) ← y",
                "write the type of 'x' on one line",
            ),
            (
                "(x: Int, y) ↦ x",
                "give every parameter of the lambda a type",
            ),
            ("((x: Int, y)) ↦ x", "put the type after the whole pattern"),
            (
                "(x: Int → Int) ↦ x",
                "put parentheses around a parameter type",
            ),
            ("g(x) ← x", "or bind a lambda: g ← x ↦ …"),
            ("g(x, y) ← x", "or bind a lambda: g ← (x, y) ↦ …"),
            (
                "g(x: Int) ← x",
                "a local function needs a type for each parameter and a result",
            ),
        ] {
            let text = format!("f(x) ←\n  {body}");
            let erased = erase(&text);
            let message = &erased.problems.first().expect(body).message;
            assert!(message.contains(expected), "{body}: {message}");
        }
    }

    #[test]
    fn vectors_of_any_length_are_sequences() {
        for (ty, expected) in [
            ("Vec Int _", "Seq Int"),
            ("(Vec F64 _, Vec Int 3)", "(Seq F64, Vec Int 3)"),
            ("Matrix Int _ _", "Matrix Int _ _"),
            ("Seq (Vec Int _)", "Seq (Seq Int)"),
            ("⟨a: Vec Int _ ∥ b: Vec Int n⟩", "⟨a: Seq Int ∥ b: Vec Int n⟩"),
            ("(Vec Int[0..9] _, Vec Int _)", "(Vec Int[0..9] _, Seq Int)"),
            ("Int", "Int"),
        ] {
            assert_eq!(with_sequences(ty), expected);
        }
    }

    #[test]
    fn labels_of_array_programs() {
        for (expected, inferred, same) in [
            ("Int", "Int", true),
            ("Int", "Int[1..]", true),
            ("F64", "Int", false),
            ("Vec F64 _", "Vec F64 n", true),
            ("Vec F64 n", "Vec F64 n", true),
            ("Vec F64 m", "Vec F64 n", false),
            ("Vec Int _", "Vec Int[1..] positive(xs)", true),
            ("Int", "Vec Int n", false),
        ] {
            assert_eq!(agrees(expected, inferred), same, "{expected}: {inferred}");
        }
    }
}
