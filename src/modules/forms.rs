//! `a..<b`, `a..=b` and `[..xs, x]` are calls of `std.seq`. This finds them in
//! a syntax tree and says how the linker writes each one as a call, so every
//! evaluator and backend sees only the call. A reference goes straight to the
//! definition, so a user's own `range` or `append` cannot take its place.
use super::{Fragment, Reference, Target, stdlib};
use crate::{
    language::Language,
    source,
    syntax_tree::{self, LONE_SPREAD, NodeId, NodeKind, PLAIN_RANGE, Tree},
};
use std::path::PathBuf;

/// The name of the called definition in the text of an [`Edit`].
pub(super) const CALLEE: char = '\0';

/// Text that the linker writes instead of a part of a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Edit {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub text: String,
}

pub(super) fn module() -> PathBuf {
    stdlib::root().join("seq.tes")
}

/// Whether the text has one of these forms, or a `..` that needs a message.
/// Patterns and types use `..` too.
pub(super) fn used(text: &str, language: Language) -> bool {
    text.contains("..") && {
        let tree = syntax_tree::parse(text, language);
        let spread = |node: &syntax_tree::Node| node.kind == NodeKind::Spread;
        source::scan(text)
            .tokens
            .iter()
            .any(|token| is_range(&text[token.span.clone()]))
            || tree.nodes.iter().any(spread)
            || tree.problems.iter().any(|problem| ours(&problem.message))
    }
}

fn is_range(word: &str) -> bool {
    matches!(word, "..<" | "..=")
}

fn ours(message: &str) -> bool {
    matches!(message, PLAIN_RANGE | LONE_SPREAD)
}

/// The forms in the definitions of a file.
pub(super) fn of_tree(tree: &Tree<'_>) -> Result<Vec<Reference>, (Fragment, String)> {
    if !tree.source.contains("..") {
        return Ok(vec![]);
    }
    find(tree, 0)
}

/// The forms in the statements of a test, the clauses of a contract or, if
/// `arguments`, the arguments or the result of a table row.
pub(super) fn of_parts(
    parts: &[Fragment],
    language: Language,
    arguments: bool,
) -> Result<Vec<Reference>, (Fragment, String)> {
    if !parts.iter().any(|part| part.text.contains("..")) {
        return Ok(vec![]);
    }
    let Some((text, base)) = definition(parts, arguments) else {
        return Ok(vec![]);
    };
    find(&syntax_tree::parse_clauses(&text, language), base)
}

/// Whether the shared tree cannot read these parts. It misses rules that only
/// the evaluators have, and may refuse what one of them accepts.
pub(super) fn malformed(parts: &[Fragment], language: Language, arguments: bool) -> bool {
    definition(parts, arguments).is_some_and(|(text, _)| {
        !syntax_tree::parse_clauses(&text, language)
            .problems
            .is_empty()
    })
}

/// A definition with these parts, and the line of the file where it starts.
fn definition(parts: &[Fragment], arguments: bool) -> Option<(String, usize)> {
    // The generators of a property hold types, which use `..` themselves.
    let generators = |part: &Fragment| {
        let tokens = source::scan(&part.text).tokens;
        let word = |i: usize| tokens.get(i).map(|t| &part.text[t.span.clone()]);
        word(0) == Some("for") && word(2) == Some(":")
    };
    let parts: Vec<_> = parts.iter().filter(|part| !generators(part)).collect();
    // Keep each part in its column, under a definition that gives it a place.
    let base = parts.first()?.line - 1;
    let mut text = String::from(if arguments { "t ← t(" } else { "t ←" });
    let mut line = base;
    for part in parts {
        let rows = part.line - line;
        text.push_str(&"\n".repeat(rows));
        text.push_str(&" ".repeat(part.start));
        text.push_str(&part.text);
        line = part.line + part.text.matches('\n').count();
    }
    if arguments {
        text.push_str("\n )");
    }
    Some((text, base))
}

struct Finder<'a> {
    tree: &'a Tree<'a>,
    starts: Vec<usize>,
    /// The line of the file where the source of the tree starts.
    base: usize,
    found: Vec<Reference>,
}

fn find(tree: &Tree<'_>, base: usize) -> Result<Vec<Reference>, (Fragment, String)> {
    let starts = std::iter::once(0)
        .chain(tree.source.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    let mut finder = Finder {
        tree,
        starts,
        base,
        found: vec![],
    };
    finder.refuse()?;
    finder.visit(tree.root);
    Ok(finder.found)
}

impl Finder<'_> {
    fn position(&self, at: usize) -> (usize, usize) {
        let line = self.starts.partition_point(|&start| start <= at) - 1;
        (self.base + line, at - self.starts[line])
    }

    fn fragment(&self, start: usize, end: usize) -> Fragment {
        let (line, column) = self.position(start);
        Fragment {
            text: self.tree.source[start..end].into(),
            line,
            start: column,
            end: column + (end - start),
        }
    }

    /// The execution parser never sees these forms, so it cannot explain a
    /// statement that has one and that the syntax tree cannot read.
    fn refuse(&self) -> Result<(), (Fragment, String)> {
        let problems = &self.tree.problems;
        let mut wrong = problems.iter().find(|p| ours(&p.message));
        if wrong.is_none() && !problems.is_empty() {
            let errors = self.tree.nodes.iter();
            let mut errors = errors.filter(|node| {
                let text = &self.tree.source[node.span.clone()];
                node.kind == NodeKind::Error
                    && text.contains("..")
                    && source::scan(text)
                        .tokens
                        .iter()
                        .any(|token| is_range(&text[token.span.clone()]))
            });
            wrong = errors.find_map(|node| {
                let inside = node.span.start..=node.span.end;
                problems.iter().find(|p| inside.contains(&p.at))
            });
        }
        match wrong {
            Some(problem) => Err((
                self.fragment(problem.at, problem.end.max(problem.at)),
                problem.message.clone(),
            )),
            None => Ok(()),
        }
    }

    fn edit(&self, start: usize, end: usize, text: impl Into<String>) -> Edit {
        let (line, column) = self.position(start);
        Edit {
            line,
            start: column,
            end: column + (end - start),
            text: text.into(),
        }
    }

    fn call(&mut self, name: &str, operator: NodeId, edits: Vec<Edit>) {
        let span = self.tree.nodes[operator].span.clone();
        self.found.push(Reference {
            site: self.fragment(span.start, span.end),
            target: Target {
                module: module(),
                definition: Some(name.into()),
            },
            constant: false,
            through: vec![],
            edits,
        });
    }

    fn visit(&mut self, id: NodeId) {
        // `of_parts` reads the clauses of a contract and the tests.
        if matches!(
            self.tree.nodes[id].kind,
            NodeKind::Spec | NodeKind::Declaration
        ) {
            return;
        }
        let tree = self.tree;
        let node = &tree.nodes[id];
        match node.kind {
            NodeKind::Range => {
                let [low, operator, high] = node.children[..] else {
                    unreachable!("a range has two ends")
                };
                let span = tree.nodes[operator].span.clone();
                let name = if tree.text(operator) == "..=" {
                    "rangeThrough"
                } else {
                    "range"
                };
                let start = tree.nodes[low].span.start;
                let end = tree.nodes[high].span.end;
                let edits = vec![
                    self.edit(start, start, format!("{CALLEE}(")),
                    self.edit(span.start, span.end, ", "),
                    self.edit(end, end, ")"),
                ];
                self.call(name, operator, edits);
            }
            NodeKind::List => self.list(&node.children),
            _ => {}
        }
        for &child in &node.children {
            self.visit(child);
        }
    }

    /// `[a, ..xs, b]` is `append(append([a], xs), [b])`.
    fn list(&mut self, children: &[NodeId]) {
        let tree = self.tree;
        let spread = |id: NodeId| tree.nodes[id].kind == NodeKind::Spread;
        let Some(&first) = children.iter().find(|&&id| spread(id)) else {
            return;
        };
        let (open, close) = (children[0], children[children.len() - 1]);
        let inner = &children[1..children.len() - 1];
        // Items and the commas after them.
        let items: Vec<_> = inner.chunks(2).collect();
        let starts = |i: usize| i == 0 || spread(items[i][0]) || spread(items[i - 1][0]);
        let parts = (0..items.len()).filter(|&i| starts(i)).count();
        let name = if parts == 1 { "copied" } else { "append" };
        let calls = parts.max(2) - 1;
        let bracket = |i: usize| if spread(items[i][0]) { "" } else { "[" };
        let mut edits = vec![];
        let mut replace = |id: NodeId, text: String| {
            let span = &tree.nodes[id].span;
            edits.push(self.edit(span.start, span.end, text));
        };
        let callee = format!("{CALLEE}(").repeat(calls);
        replace(open, format!("{callee}{}", bracket(0)));
        let mut part = 0;
        for (i, item) in items.iter().enumerate() {
            if spread(item[0]) {
                replace(tree.nodes[item[0]].children[0], String::new());
            }
            let last = i + 1 == items.len();
            if !last && !starts(i + 1) {
                continue;
            }
            // The part ends here, and with it the call that adds it.
            let mut text = String::from(if spread(item[0]) { "" } else { "]" });
            if part > 0 || parts == 1 {
                text.push(')');
            }
            part += 1;
            if last {
                if let Some(&comma) = item.get(1) {
                    replace(comma, String::new());
                }
                replace(close, text);
            } else {
                replace(item[1], format!("{text}, {}", bracket(i + 1)));
            }
        }
        let dots = tree.nodes[first].children[0];
        self.call(name, dots, edits);
    }
}

/// The changes that write these references into a line of the linked source,
/// in order.
pub(super) fn edits<'a>(
    refs: &[Reference],
    part: &Fragment,
    name: impl Fn(&Target) -> &'a str,
) -> Vec<Edit> {
    let inside = |line, start, end| line == part.line && start >= part.start && end <= part.end;
    // The linker writes a constant as a function without parameters.
    let name = |r: &Reference| {
        let call = if r.constant { "()" } else { "" };
        format!("{}{call}", name(&r.target))
    };
    let mut edits = vec![];
    for r in refs {
        let site = &r.site;
        if r.edits.is_empty() && inside(site.line, site.start, site.end) {
            edits.push(Edit {
                line: site.line,
                start: site.start,
                end: site.end,
                text: name(r),
            });
        }
        let form = r.edits.iter();
        edits.extend(
            form.filter(|edit| inside(edit.line, edit.start, edit.end))
                .map(|edit| Edit {
                    text: edit.text.replace(CALLEE, &name(r)),
                    ..edit.clone()
                }),
        );
    }
    // An insertion comes before a change to the text that follows it.
    edits.sort_by_key(|edit| (edit.start, edit.end));
    edits
}
