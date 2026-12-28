//! Recoverable source syntax for tools. Parsing records syntax and byte spans;
//! it does not resolve names, interpret contracts or lower executable graphs.

use crate::{
    language::Language,
    modules::variants::type_application_head,
    source::{self, Kind, Problem, Token},
};
use std::ops::Range;

pub type NodeId = usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    File,
    Definition,
    Parameters,
    /// A name or a pattern with its type: a parameter, as in `f(x: Int) → Int`,
    /// or what a binding binds.
    TypedParameter,
    Signature,
    /// An import, type, test, property, bench or sim. A `sim`, an import and what
    /// the tree cannot read are the tokens after the keyword.
    Declaration,
    /// The cases of a type, with a `|` before each of them or between them.
    TypeCases,
    /// `Circle(Int)` or `Empty`.
    TypeCase,
    /// `"label": arguments ⇒ result` in a table of tests.
    TestRow,
    /// `for x: Int, y: Bool` above a property.
    Generators,
    Effects,
    NoSuspend,
    Spec,
    Clause,
    Suite,
    Binding,
    Hole,
    Name,
    Number,
    Text,
    Rune,
    Wildcard,
    Group,
    Tuple,
    List,
    /// `..xs` in a list, which inserts the items of `xs`.
    Spread,
    Record,
    RecordUpdate,
    Field,
    Access,
    Index,
    Call,
    Square,
    Propagate,
    Apply,
    Negate,
    Multiply,
    Add,
    /// `a..<b` or `a..=b`.
    Range,
    /// `∑i,j xs[i] × xs[j]`.
    IndexedSum,
    Compare,
    And,
    Or,
    If,
    Match,
    MatchArm,
    MatchPattern,
    For,
    Pipeline,
    Lambda,
    TypeApply,
    TypeProduct,
    TypeFunction,
    TypeRange,
    TypeIndex,
    Token,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub kind: NodeKind,
    /// Half-open UTF-8 byte range in the original source.
    pub span: Range<usize>,
    /// Child IDs in source order, including punctuation and operators.
    pub children: Vec<NodeId>,
}

#[derive(Debug)]
pub struct Tree<'a> {
    pub source: &'a str,
    pub language: Language,
    pub root: NodeId,
    pub nodes: Vec<Node>,
    /// Comments and documentation, in source order and with original spans.
    pub trivia: Vec<Token>,
    /// Pairs of documented declaration IDs and indexes into `trivia`.
    pub documentation: Vec<(NodeId, usize)>,
    /// Scanner and parser diagnostics, sorted by byte offset.
    pub problems: Vec<Problem>,
}

impl<'a> Tree<'a> {
    pub fn text(&self, id: NodeId) -> &str {
        &self.source[self.nodes[id].span.clone()]
    }

    pub(crate) fn lambdas(
        &self,
    ) -> impl Iterator<Item = (usize, impl Iterator<Item = NodeId> + '_, NodeId)> + '_ {
        self.nodes.iter().filter_map(move |node| {
            if node.kind != NodeKind::Lambda {
                return None;
            }
            let head = node.children[0];
            let parameters = &self.nodes[head];
            let parameter = |kind| {
                matches!(
                    kind,
                    NodeKind::Name
                        | NodeKind::Wildcard
                        | NodeKind::Tuple
                        | NodeKind::TypedParameter
                )
            };
            let children = if parameter(parameters.kind) {
                &node.children[..1]
            } else {
                &parameters.children
            };
            let parameters = children
                .iter()
                .copied()
                .filter(move |&id| parameter(self.nodes[id].kind));
            Some((node.span.start, parameters, node.children[2]))
        })
    }

    /// Each statement that binds names, with those names and, if it is in the
    /// body of a lambda, that body.
    pub(crate) fn bindings(&self) -> impl Iterator<Item = (NodeId, Vec<NodeId>, Option<NodeId>)> {
        let bodies: std::collections::HashMap<NodeId, NodeId> = self
            .lambdas()
            .map(|(_, _, body)| body)
            .filter(|&body| self.nodes[body].kind == NodeKind::Suite)
            .flat_map(|body| self.nodes[body].children.iter().map(move |&id| (id, body)))
            .collect();
        let statements = 0..self.nodes.len();
        statements
            .filter(|&id| self.nodes[id].kind == NodeKind::Binding)
            .map(move |id| {
                let names = self.pattern_names(self.nodes[id].children[0]);
                (id, names, bodies.get(&id).copied())
            })
    }

    fn pattern_names(&self, id: NodeId) -> Vec<NodeId> {
        let node = &self.nodes[id];
        match node.kind {
            NodeKind::Name => vec![id],
            NodeKind::TypedParameter => self.pattern_names(node.children[0]),
            NodeKind::Group | NodeKind::Tuple | NodeKind::Record => {
                let parts = node.children.iter();
                parts.flat_map(|&id| self.pattern_names(id)).collect()
            }
            // The label of a field declares nothing.
            NodeKind::Field => node
                .children
                .last()
                .map_or(vec![], |&id| self.pattern_names(id)),
            _ => vec![],
        }
    }

    /// The names that the parameters of a lambda or a function declare,
    /// including those in tuples.
    pub(crate) fn parameter_names(&self, id: NodeId) -> Vec<NodeId> {
        let node = &self.nodes[id];
        match node.kind {
            NodeKind::Name => vec![id],
            NodeKind::Parameters | NodeKind::Tuple => {
                let children = node.children.iter();
                children.flat_map(|&id| self.parameter_names(id)).collect()
            }
            NodeKind::TypedParameter => self.parameter_names(node.children[0]),
            _ => vec![],
        }
    }

    /// Name uses with no parameter declaration inside this expression. The
    /// execution scope resolves these to actual bindings, primitives or globals.
    pub(crate) fn free_names(&self, id: NodeId, mut bound: Vec<&'a str>) -> Vec<&'a str> {
        fn collect<'a>(
            tree: &Tree<'a>,
            id: NodeId,
            bound: &mut Vec<&'a str>,
            uses: &mut Vec<&'a str>,
        ) {
            let node = &tree.nodes[id];
            let text = |id: NodeId| &tree.source[tree.nodes[id].span.clone()];
            match node.kind {
                NodeKind::Name => {
                    let name = text(id);
                    if !bound.contains(&name) {
                        uses.push(name);
                    }
                }
                NodeKind::Lambda => {
                    let before = bound.len();
                    let head = node.children[0];
                    bound.extend(tree.parameter_names(head).into_iter().map(text));
                    collect(tree, node.children[2], bound, uses);
                    bound.truncate(before);
                }
                NodeKind::Access => collect(tree, node.children[0], bound, uses),
                NodeKind::Field => collect(tree, node.children[2], bound, uses),
                _ => {
                    for &child in &node.children {
                        collect(tree, child, bound, uses);
                    }
                }
            }
        }

        let mut uses = vec![];
        collect(self, id, &mut bound, &mut uses);
        uses.sort_unstable();
        uses.dedup();
        uses
    }

    /// Compare the structure and exact leaf text of two error-free trees.
    pub fn equivalent(&self, other: &Tree<'_>) -> bool {
        self.problems.is_empty()
            && other.problems.is_empty()
            && self.nodes.len() == other.nodes.len()
            && self
                .nodes
                .iter()
                .zip(&other.nodes)
                .enumerate()
                .all(|(id, (a, b))| {
                    a.kind == b.kind
                        && a.children == b.children
                        && (a.kind == NodeKind::File
                            || (!a.children.is_empty() && a.kind != NodeKind::Text)
                            || self.text(id) == other.text(id))
                })
    }
}

/// Parse a snapshot, keeping any declarations that follow malformed ones.
pub fn parse(text: &str, language: Language) -> Tree<'_> {
    parse_scanned(text, language, source::scan(text))
}

/// Parse a definition whose body can have the statements of a test, such as
/// `assert x`, and the clauses of a contract.
pub(crate) fn parse_clauses(text: &str, language: Language) -> Tree<'_> {
    parse_with(text, language, source::scan(text), true)
}

pub(crate) fn parse_scanned(text: &str, language: Language, scan: source::Scan) -> Tree<'_> {
    parse_with(text, language, scan, false)
}

fn parse_with(text: &str, language: Language, scan: source::Scan, clauses: bool) -> Tree<'_> {
    let (trivia, tokens): (Vec<_>, Vec<_>) = scan
        .tokens
        .into_iter()
        .partition(|t| matches!(t.kind, Kind::Doc | Kind::Comment));
    let mut parser = Parser {
        tree: Tree {
            source: text,
            language,
            root: 0,
            nodes: vec![],
            trivia,
            documentation: vec![],
            problems: scan.problems,
        },
        heights: vec![],
        line_starts: std::iter::once(0)
            .chain(text.match_indices('\n').map(|(at, _)| at + 1))
            .collect(),
        tokens: compound_symbols(text, tokens),
        pos: 0,
        end: 0,
        clauses,
    };
    parser.file();
    parser.attach_docs();
    parser.tree.problems.sort_by_key(|p| p.at);
    parser.tree
}

// Some scanner versions split ASCII operators. Combine only contiguous symbol
// tokens so this also works with a scanner that already emits whole operators.
pub(crate) fn compound_symbols(text: &str, tokens: Vec<Token>) -> Vec<Token> {
    let mut tokens = tokens.into_iter().peekable();
    let mut out = Vec::new();
    while let Some(mut token) = tokens.next() {
        if let Some(next) = tokens.peek()
            && token.kind == Kind::Symbol
            && next.kind == Kind::Symbol
            && token.span.end == next.span.start
            && matches!(
                &text[token.span.start..next.span.end],
                "<=" | ">=" | "==" | "!=" | "&&" | "||"
            )
        {
            token.span.end = tokens.next().unwrap().span.end;
        }
        out.push(token);
    }
    out
}

#[derive(Clone, Copy)]
struct Line {
    start: usize,
    end: usize,
    indent: usize,
}

struct Parser<'a> {
    tree: Tree<'a>,
    /// How high the tree is below each node.
    heights: Vec<u32>,
    line_starts: Vec<usize>,
    tokens: Vec<Token>,
    pos: usize,
    end: usize,
    /// Allow `assert`, `requires` and `ensures` before a statement.
    clauses: bool,
}

/// Why `a..b` is not an expression. Languages disagree on whether it has `b`.
pub(crate) const PLAIN_RANGE: &str = "'..' does not say whether the end is included; write a..<b to leave it out or a..=b to include it";
/// Why `..xs` is not an expression of its own.
pub(crate) const LONE_SPREAD: &str =
    "'..' inserts the items of a sequence only inside a list, as in [..xs, x]";

/// A chain such as `a + b + c` or `x[0][1]` is as high as it is long, and later
/// passes visit it from the top down.
const MAX_HEIGHT: u32 = if cfg!(target_family = "wasm") {
    1000
} else {
    5000
};
/// Why a tree would be higher than that. No pass can go on without the chain.
pub(crate) const TOO_LONG: &str =
    "this expression has too many operations in a row; name a part of it, or use a sequence";

type Parsed = Result<NodeId, Problem>;

fn closer(open: &str) -> Option<&'static str> {
    match open {
        "(" => Some(")"),
        "[" => Some("]"),
        "⟨" => Some("⟩"),
        "{" => Some("}"),
        _ => None,
    }
}

fn is_closer(text: &str) -> bool {
    matches!(text, ")" | "]" | "⟩" | "}")
}

impl Parser<'_> {
    fn word(&self, index: usize) -> &str {
        &self.tree.source[self.tokens[index].span.clone()]
    }

    fn first(&self, line: Line) -> &str {
        self.word(line.start)
    }

    fn peek(&self) -> &str {
        self.peek_at(0)
    }

    fn peek_at(&self, ahead: usize) -> &str {
        let index = self.pos + ahead;
        if index < self.end {
            self.word(index)
        } else {
            ""
        }
    }

    fn range(&mut self, start: usize, end: usize) {
        self.pos = start;
        self.end = end;
    }

    fn span(&self, start: usize, end: usize) -> Range<usize> {
        self.tokens[start].span.start..self.tokens[end - 1].span.end
    }

    fn push(&mut self, kind: NodeKind, span: Range<usize>, children: Vec<NodeId>) -> NodeId {
        let id = self.tree.nodes.len();
        // Recovery drops nodes from the end.
        self.heights.truncate(id);
        let below = children.iter().map(|&child| self.heights[child]).max();
        self.heights.push(below.map_or(0, |below| below + 1));
        self.tree.nodes.push(Node {
            kind,
            span,
            children,
        });
        id
    }

    fn branch(&mut self, kind: NodeKind, children: Vec<NodeId>) -> NodeId {
        let first = &self.tree.nodes[children[0]].span;
        let last = &self.tree.nodes[*children.last().unwrap()].span;
        self.push(kind, first.start..last.end, children)
    }

    fn take(&mut self, kind: NodeKind) -> NodeId {
        let span = self.tokens[self.pos].span.clone();
        self.pos += 1;
        self.push(kind, span, vec![])
    }

    /// One more operation on `children[0]`.
    fn chain(&mut self, kind: NodeKind, children: Vec<NodeId>) -> Parsed {
        let id = self.branch(kind, children);
        if self.heights[id] > MAX_HEIGHT {
            return Err(self.at(self.tree.nodes[id].span.end, TOO_LONG));
        }
        Ok(id)
    }

    fn leaf(&mut self) -> NodeId {
        self.take(NodeKind::Token)
    }

    fn rest(&mut self) -> Vec<NodeId> {
        (self.pos..self.end).map(|_| self.leaf()).collect()
    }

    fn at(&self, at: usize, message: impl Into<String>) -> Problem {
        let line = self.line_starts.partition_point(|&start| start <= at) - 1;
        Problem {
            at,
            end: at,
            replacement: None,
            line,
            column: at - self.line_starts[line],
            message: message.into(),
        }
    }

    fn error(&self, message: impl Into<String>) -> Problem {
        if self.pos < self.end {
            self.token_problem(self.pos, message)
        } else if self.pos > 0 {
            self.at(self.tokens[self.pos - 1].span.end, message)
        } else {
            self.at(0, message)
        }
    }

    fn report(&mut self, index: usize, message: impl Into<String>) {
        let problem = self.token_problem(index, message);
        self.tree.problems.push(problem);
    }

    fn token_problem(&self, index: usize, message: impl Into<String>) -> Problem {
        let span = &self.tokens[index].span;
        let mut problem = self.at(span.start, message);
        if let Some((first, _)) = self.tree.source[span.clone()].split_once('\n') {
            problem.end = span.start + first.strip_suffix('\r').unwrap_or(first).len();
        } else {
            problem.end = span.end;
        }
        problem
    }

    fn expect(&mut self, word: &str) -> Parsed {
        if self.peek() == word {
            Ok(self.leaf())
        } else {
            Err(self.error(format!("expected '{word}'")))
        }
    }

    fn name(&mut self) -> Parsed {
        if self.pos < self.end && self.tokens[self.pos].kind == Kind::Name && self.peek() != "_" {
            Ok(self.take(NodeKind::Name))
        } else {
            Err(self.error("expected a name"))
        }
    }

    fn recover(&mut self, problem: Problem, start: usize, end: usize) -> NodeId {
        self.tree.problems.push(problem);
        self.push(NodeKind::Error, self.span(start, end), vec![])
    }

    fn token_end_line(&self, index: usize) -> usize {
        self.line_starts
            .partition_point(|&at| at < self.tokens[index].span.end)
            - 1
    }

    // A new declaration at the margin is a synchronization point even if the
    // preceding declaration left a delimiter open.
    fn starts_declaration(&self, index: usize) -> bool {
        match self.word(index) {
            "pub" | "use" | "type" | "test" | "property" => return true,
            "sim" | "bench"
                if self.tokens.get(index + 1).is_some_and(|next| {
                    next.kind == Kind::Text && next.line == self.tokens[index].line
                }) =>
            {
                return true;
            }
            _ if self.tokens[index].kind != Kind::Name => return false,
            _ => {}
        }
        let line = self.tokens[index].line;
        let mut depth = 0usize;
        let mut header_only = true;
        for i in index + 1..self.tokens.len() {
            if self.tokens[i].line != line {
                return header_only
                    && depth == 0
                    && self.tokens[i].column > 0
                    && matches!(self.word(i), ":" | "effects" | "spec" | "←");
            }
            let word = self.word(i);
            if closer(word).is_some() {
                depth += 1;
            } else if is_closer(word) {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            } else if depth == 0 {
                if word == "←" {
                    return true;
                }
                header_only = false;
            }
        }
        false
    }

    fn lines(&mut self) -> Vec<Line> {
        let mut lines = Vec::new();
        let mut open = Vec::new();
        let mut start = 0;
        for i in 0..self.tokens.len() {
            let token = &self.tokens[i];
            if i == 0 || token.line > self.token_end_line(i - 1) {
                let prefix = self.line_starts[token.line]..token.span.start;
                if let Some(tab) = self.tree.source[prefix.clone()]
                    .bytes()
                    .take_while(|b| matches!(b, b' ' | b'\t'))
                    .position(|b| b == b'\t')
                {
                    self.tree
                        .problems
                        .push(self.at(prefix.start + tab, "tabs are not allowed in indentation"));
                }
                if i > 0 && (open.is_empty() || token.column == 0 && self.starts_declaration(i)) {
                    lines.push(Line {
                        start,
                        end: i,
                        indent: self.tokens[start].column,
                    });
                    start = i;
                    open.clear();
                }
            }
            let word = self.word(i);
            if let Some(close) = closer(word) {
                open.push(close);
            } else if is_closer(word) {
                if let Some(index) = open.iter().rposition(|&close| close == word) {
                    open.truncate(index);
                } else {
                    open.pop();
                }
            }
        }
        if start < self.tokens.len() {
            lines.push(Line {
                start,
                end: self.tokens.len(),
                indent: self.tokens[start].column,
            });
        }
        lines
    }

    fn file(&mut self) {
        let lines = self.lines();
        let mut items = Vec::new();
        let mut index = 0;
        while index < lines.len() {
            let first = lines[index];
            let end = index
                + 1
                + lines[index + 1..]
                    .iter()
                    .take_while(|line| line.indent > 0 || self.first(**line) == "←")
                    .count();
            let item = &lines[index..end];
            if first.indent != 0 {
                self.report(first.start, "top-level declarations must start in column 1");
            }
            self.range(first.start, first.end);
            let checkpoint = self.tree.nodes.len();
            let result = self.definition(item);
            items.push(result.unwrap_or_else(|problem| {
                self.tree.nodes.truncate(checkpoint);
                self.recover(problem, first.start, item.last().unwrap().end)
            }));
            index = end;
        }
        self.tree.root = self.push(NodeKind::File, 0..self.tree.source.len(), items);
    }

    fn attach_docs(&mut self) {
        let items = &self.tree.nodes[self.tree.root].children;
        let mut index = 0;
        while let Some(first) = self.tree.trivia.get(index) {
            let start = index;
            index += 1;
            if first.kind != Kind::Doc {
                continue;
            }
            let code_index = self
                .tokens
                .partition_point(|t| t.span.start < first.span.start);
            let next_code = self.tokens.get(code_index);
            let mut last_line = first.line;
            while let Some(next) = self.tree.trivia.get(index).filter(|next| {
                next.line == last_line + 1
                    && next_code.is_none_or(|code| next.span.start < code.span.start)
            }) {
                last_line = next.line;
                index += 1;
            }
            let target = next_code
                .filter(|t| t.line == last_line + 1 && t.column == 0)
                .and_then(|t| {
                    items
                        .binary_search_by_key(&t.span.start, |&id| self.tree.nodes[id].span.start)
                        .ok()
                });
            if let Some(target) = target {
                self.tree.documentation.extend(
                    (start..index)
                        .filter(|&i| self.tree.trivia[i].kind == Kind::Doc)
                        .map(|i| (items[target], i)),
                );
            } else {
                self.tree.problems.push(self.at(
                    first.span.start,
                    "documentation must be followed by a declaration",
                ));
            }
        }
    }

    fn definition(&mut self, lines: &[Line]) -> Parsed {
        let mut children = Vec::new();
        if self.peek() == "pub" {
            children.push(self.leaf());
        }
        if matches!(self.peek(), "use" | "type" | "test" | "property")
            || matches!(self.peek(), "sim" | "bench")
                && self.pos + 1 < self.end
                && self.tokens[self.pos + 1].kind == Kind::Text
            || self.peek() == "opaque" && self.peek_at(1) == "type"
        {
            return Ok(self.declaration(lines, children));
        }
        if matches!(self.peek(), "requires" | "ensures") {
            return Err(self.error("contract clauses must be inside a 'spec' block"));
        }
        children.push(self.name()?);
        if self.peek() == "(" {
            let params = self.delimited(NodeKind::Parameters, Self::parameter)?;
            children.push(params);
        }
        let mut row = 0;
        if matches!(self.peek(), ":" | "→")
            || self.peek().is_empty()
                && lines
                    .get(1)
                    .is_some_and(|l| matches!(self.first(*l), ":" | "→"))
        {
            children.push(self.signature(lines, &mut row)?);
        }
        let mut base = (row > 0).then(|| lines[row].indent);
        if self.peek().is_empty() {
            row += 1;
            while let Some(&line) = lines.get(row) {
                let word = self.first(line);
                let expected = *base.get_or_insert(if line.indent == 0 { 2 } else { line.indent });
                let kind = match word {
                    "effects" => Some(NodeKind::Effects),
                    "noSuspend" => Some(NodeKind::NoSuspend),
                    "spec" => Some(NodeKind::Spec),
                    _ => None,
                };
                if line.indent != expected {
                    let message = format!("expected '{word}' in column {}", expected + 1);
                    self.report(line.start, message);
                }
                self.range(line.start, line.end);
                if matches!(self.peek(), "requires" | "ensures") {
                    return Err(self.error("contract clauses must be inside a 'spec' block"));
                }
                let Some(kind) = kind else { break };
                if children.iter().any(|&id| {
                    let previous = self.tree.nodes[id].kind;
                    previous == kind || previous == NodeKind::Spec
                }) {
                    self.report(
                        line.start,
                        "expected optional 'effects' and 'noSuspend' before optional 'spec', then '←'",
                    );
                }
                if kind == NodeKind::NoSuspend {
                    children.push(self.take(kind));
                    if self.pos != self.end {
                        return Err(self.error("expected 'noSuspend' on its own line"));
                    }
                    row += 1;
                } else {
                    children.push(self.header_block(lines, &mut row, kind));
                }
            }
        }
        let arrow = self.expect("←")?;
        children.push(arrow);
        let body = self.body(lines, row, true, self.tree.nodes[arrow].span.start)?;
        children.push(body);
        Ok(self.branch(NodeKind::Definition, children))
    }

    /// A declaration that has a keyword. Its own parser reports what is wrong in
    /// it, so what cannot be read here stays a row of tokens.
    fn declaration(&mut self, lines: &[Line], mut children: Vec<NodeId>) -> NodeId {
        let start = self.pos;
        let (nodes, problems) = (self.tree.nodes.len(), self.tree.problems.len());
        let clauses = std::mem::replace(&mut self.clauses, true);
        let inside = match self.peek() {
            "use" | "sim" => None,
            "test" | "property" | "bench" => self.test(lines).ok(),
            _ => self.type_declaration(lines).ok(),
        };
        self.clauses = clauses;
        let read = inside.filter(|_| self.tree.problems.len() == problems);
        children.extend(read.unwrap_or_else(|| {
            self.tree.nodes.truncate(nodes);
            self.tree.problems.truncate(problems);
            self.range(start, lines.last().unwrap().end);
            self.rest()
        }));
        self.branch(NodeKind::Declaration, children)
    }

    /// `opaque type Tree[a] ← Leaf(Type a) | Node(Seq Tree)`, and `codec 2` below.
    fn type_declaration(&mut self, lines: &[Line]) -> Result<Vec<NodeId>, Problem> {
        let mut children = vec![];
        let (mut end, mut codec) = (lines.last().unwrap().end, None);
        if let [_, .., last] = lines
            && self.first(*last) == "codec"
        {
            (end, codec) = (last.start, Some(*last));
        }
        self.end = end;
        if self.peek() == "opaque" {
            children.push(self.leaf());
        }
        children.push(self.expect("type")?);
        children.push(self.name()?);
        if self.peek() == "[" {
            children.push(self.delimited(NodeKind::List, Self::name)?);
        }
        children.push(self.expect("←")?);
        // `Circle(Int)` is a case and `Seq (Int, Int)` is not.
        let mut depth = 0usize;
        let several = (self.pos..end).any(|i| {
            match self.word(i) {
                "(" | "[" | "⟨" => depth += 1,
                ")" | "]" | "⟩" => depth = depth.saturating_sub(1),
                "|" => return depth == 0,
                _ => {}
            }
            false
        });
        let touching = |at: usize| self.tokens[at].span.end == self.tokens[at + 1].span.start;
        let one = self.peek().starts_with(char::is_uppercase)
            && self.peek_at(1) == "("
            && (touching(self.pos) || !type_application_head(self.peek()));
        if !several && !one {
            children.push(self.ty(0, 0)?);
        } else {
            let mut cases = vec![];
            if self.peek() == "|" {
                cases.push(self.leaf());
            }
            loop {
                let mut case = vec![self.name()?];
                if self.peek() == "(" {
                    case.push(self.delimited(NodeKind::Tuple, |p| p.ty(0, 0))?);
                }
                cases.push(self.branch(NodeKind::TypeCase, case));
                if self.peek() != "|" {
                    break;
                }
                cases.push(self.leaf());
            }
            children.push(self.branch(NodeKind::TypeCases, cases));
        }
        if self.pos < self.end {
            return Err(self.error("unexpected token after a type"));
        }
        if let Some(codec) = codec {
            self.range(codec.start, codec.end);
            children.extend(self.rest());
        }
        Ok(children)
    }

    /// The rows of a table, or the statements of a test, a property or a bench.
    fn test(&mut self, lines: &[Line]) -> Result<Vec<NodeId>, Problem> {
        let keyword = self.peek().to_owned();
        let mut children = self.rest();
        let table = keyword == "test" && self.tokens[lines[0].start + 1].kind == Kind::Name;
        let mut rest = &lines[1..];
        if table {
            for line in rest {
                self.range(line.start, line.end);
                children.push(self.test_row()?);
            }
            return Ok(children);
        }
        if keyword == "property" {
            let Some((line, below)) = rest.split_first() else {
                return Err(self.error("expected 'for' generators"));
            };
            self.range(line.start, line.end);
            let mut generators = vec![self.expect("for")?];
            loop {
                generators.push(self.parameter()?);
                if self.peek() != "," {
                    break;
                }
                generators.push(self.leaf());
            }
            if self.pos < self.end {
                return Err(self.error("unexpected token after generators"));
            }
            children.push(self.branch(NodeKind::Generators, generators));
            rest = below;
        }
        let Some(first) = rest.first() else {
            return Err(self.error("expected an indented native test body"));
        };
        let mut index = 0;
        children.push(self.suite(rest, &mut index, first.indent, 0));
        if index < rest.len() {
            return Err(self.error("invalid native test indentation"));
        }
        Ok(children)
    }

    fn test_row(&mut self) -> Parsed {
        let mut row = vec![];
        if self.peek_kind() == Some(Kind::Text) && self.peek_at(1) == ":" {
            row.extend([self.leaf(), self.leaf()]);
        }
        loop {
            row.push(self.expr(0, 0)?);
            if self.peek() != "," {
                break;
            }
            row.push(self.leaf());
        }
        row.push(self.expect("⇒")?);
        row.push(self.expr(0, 0)?);
        if self.pos < self.end {
            return Err(self.error("unexpected token after a test row"));
        }
        Ok(self.branch(NodeKind::TestRow, row))
    }

    fn signature(&mut self, lines: &[Line], row: &mut usize) -> Parsed {
        if self.peek().is_empty() {
            *row += 1;
            let line = lines[*row];
            self.range(line.start, line.end);
        }
        let start = self.pos;
        let indent = lines[*row].indent;
        let mut end = self.end;
        while let Some(&line) = lines.get(*row + 1) {
            if !matches!(self.first(line), "×" | "→") {
                break;
            }
            if line.indent != indent && indent != 0 {
                self.report(
                    line.start,
                    format!("expected signature continuation in column {}", indent + 1),
                );
            }
            *row += 1;
            end = line.end;
        }
        self.range(start, end);
        let start = if self.peek() == "→" {
            self.leaf()
        } else {
            self.expect(":")?
        };
        let ty = self.ty(0, 0)?;
        if !matches!(self.peek(), "" | "←") {
            return Err(self.error("unexpected token in signature"));
        }
        Ok(self.branch(NodeKind::Signature, vec![start, ty]))
    }

    /// A name or, to take a tuple apart, `(a, (b, _))`.
    fn parameter(&mut self) -> Parsed {
        let name = match self.peek() {
            "(" => self.lambda_parameter()?,
            _ => self.name()?,
        };
        if self.peek() != ":" {
            return Ok(name);
        }
        let colon = self.leaf();
        // Products and functions need parentheses here.
        let ty = self.ty(3, 0)?;
        Ok(self.branch(NodeKind::TypedParameter, vec![name, colon, ty]))
    }

    fn header_block(&mut self, lines: &[Line], row: &mut usize, kind: NodeKind) -> NodeId {
        let header = lines[*row];
        let keyword = self.leaf();
        let mut children = vec![keyword];
        if self.pos < self.end {
            self.report(
                self.pos,
                if kind == NodeKind::Spec {
                    "'spec' takes an indented clause suite"
                } else {
                    "put each effect name on an indented line"
                },
            );
            children.extend(self.rest());
        }
        *row += 1;
        let mut indent = None;
        while let Some(&line) = lines.get(*row) {
            if line.indent <= header.indent || matches!(self.first(line), "←" | "spec" | "effects")
            {
                break;
            }
            if kind == NodeKind::Effects && self.first(line) == "noSuspend" {
                self.report(line.start, "align 'noSuspend' with 'effects' and '←'");
            }
            let expected = *indent.get_or_insert(line.indent);
            if line.indent != expected {
                self.report(
                    line.start,
                    format!("expected clause in column {}", expected + 1),
                );
            }
            if kind == NodeKind::Spec
                && (!matches!(self.first(line), "requires" | "ensures")
                    || line.end - line.start == 1)
            {
                self.report(
                    line.start,
                    "expected 'requires' or 'ensures' followed by a predicate",
                );
            }
            self.range(line.start, line.end);
            let clause = self.clause(kind);
            children.push(clause);
            *row += 1;
        }
        if children.len() == 1 && kind != NodeKind::Effects {
            self.report(header.start, "expected an indented clause suite");
        }
        self.branch(kind, children)
    }

    /// The words of an effect, or `requires` or `ensures` with an expression. A
    /// predicate in words, such as `result smallest-of input`, stays tokens.
    fn clause(&mut self, kind: NodeKind) -> NodeId {
        let start = self.pos;
        let (nodes, problems) = (self.tree.nodes.len(), self.tree.problems.len());
        if kind == NodeKind::Spec && !self.predicate_in_words() {
            let keyword = self.leaf();
            if let Ok(predicate) = self.expr(0, 0)
                && self.pos == self.end
            {
                return self.branch(NodeKind::Clause, vec![keyword, predicate]);
            }
            self.tree.nodes.truncate(nodes);
            self.tree.problems.truncate(problems);
            self.pos = start;
        }
        let tokens = self.rest();
        self.branch(NodeKind::Clause, tokens)
    }

    /// Whether a clause has a word such as `nonempty` or `sum-of` behind its subject,
    /// as in `ensures result.total sum-of input`.
    fn predicate_in_words(&self) -> bool {
        let mut at = self.pos + 2;
        while at < self.end && self.word(at) == "." {
            at += 2;
        }
        if at >= self.end || self.tokens[at].kind != Kind::Name {
            return false;
        }
        let next = |ahead: usize| (at + ahead < self.end).then(|| &self.tokens[at + ahead]);
        let hyphen = next(1).filter(|token| {
            self.word(at + 1) == "-" && token.span.start == self.tokens[at].span.end
        });
        if let Some(hyphen) = hyphen {
            return next(2).is_some_and(|token| token.span.start == hyphen.span.end);
        }
        matches!(
            self.word(at),
            "length"
                | "nonempty"
                | "positive"
                | "nonnegative"
                | "distinct"
                | "nondecreasing"
                | "nonincreasing"
        ) && next(1).is_none_or(|_| self.word(at + 1) != "(")
    }

    fn body(&mut self, lines: &[Line], row: usize, allow_hole: bool, arrow_at: usize) -> Parsed {
        let base = lines[row].indent;
        let rest = &lines[row + 1..];
        if allow_hole && self.peek() == "?" && self.pos + 1 == self.end && rest.is_empty() {
            let hole = self.take(NodeKind::Hole);
            return Ok(self.branch(NodeKind::Suite, vec![hole]));
        }
        let mut statements = Vec::new();
        if self.pos < self.end {
            let mut index = 0;
            statements.push(self.statement_expr(rest, &mut index, base, base + 1, 0));
            for line in &rest[index..] {
                self.report(
                    line.start,
                    "expected an indented continuation after an inline body",
                );
                statements.push(self.push(
                    NodeKind::Error,
                    self.span(line.start, line.end),
                    vec![],
                ));
            }
        } else if let Some(line) = rest.first().filter(|line| line.indent > base) {
            if allow_hole
                && rest.len() == 1
                && self.first(*line) == "?"
                && line.start + 1 == line.end
            {
                self.range(line.start, line.end);
                statements.push(self.take(NodeKind::Hole));
            } else {
                let mut index = 0;
                let suite = self.suite(rest, &mut index, line.indent, 0);
                for line in &rest[index..] {
                    let problem = self.at(
                        self.tokens[line.start].span.start,
                        format!("expected a body statement in column {}", rest[0].indent + 1),
                    );
                    let error = self.recover(problem, line.start, line.end);
                    let end = self.tree.nodes[error].span.end;
                    self.tree.nodes[suite].children.push(error);
                    self.tree.nodes[suite].span.end = end;
                }
                return Ok(suite);
            }
        } else {
            return Err(self.at(arrow_at, "missing body; use '← ?' for a hole"));
        }
        Ok(self.branch(NodeKind::Suite, statements))
    }

    fn suite(&mut self, lines: &[Line], index: &mut usize, indent: usize, depth: usize) -> NodeId {
        let mut statements = Vec::new();
        while let Some(&line) = lines.get(*index).filter(|l| l.indent >= indent) {
            *index += 1;
            self.range(line.start, line.end);
            if line.indent != indent || depth >= MAX_DEPTH {
                let problem = self.error(if depth >= MAX_DEPTH {
                    "suite nesting is too deep".into()
                } else {
                    format!("expected a body statement in column {}", indent + 1)
                });
                statements.push(self.recover(problem, line.start, line.end));
                continue;
            }
            if self.clauses && matches!(self.peek(), "assert" | "requires" | "ensures") {
                self.pos += 1;
            }
            let statement = match self.peek() {
                "requires" | "ensures" => {
                    let problem = self.error("contract clauses must be inside a 'spec' block");
                    self.recover(problem, line.start, line.end)
                }
                _ if self.local_function_head() => {
                    match self.local_function(lines, index, indent, depth) {
                        Ok(function) => function,
                        Err(problem) => self.recover(problem, line.start, line.end),
                    }
                }
                _ if self.peek() != "for" && self.binding_head() => {
                    let pattern = match self.typed_pattern() {
                        Ok(pattern) => pattern,
                        Err(problem) => {
                            statements.push(self.recover(problem, line.start, line.end));
                            continue;
                        }
                    };
                    let arrow = match self.expect("←") {
                        Ok(arrow) => arrow,
                        Err(problem) => {
                            statements.push(self.recover(problem, line.start, line.end));
                            continue;
                        }
                    };
                    let value = self.bound_value(lines, index, indent, depth);
                    self.branch(NodeKind::Binding, vec![pattern, arrow, value])
                }
                _ => self.statement_expr(lines, index, indent, indent, depth),
            };
            statements.push(statement);
        }
        self.branch(NodeKind::Suite, statements)
    }

    /// What stands after the `←` of a statement, on its line or in a block below.
    fn bound_value(
        &mut self,
        lines: &[Line],
        index: &mut usize,
        indent: usize,
        depth: usize,
    ) -> NodeId {
        if self.pos == self.end
            && let Some(next) = lines.get(*index).filter(|l| l.indent > indent)
        {
            self.suite(lines, index, next.indent, depth + 1)
        } else {
            self.statement_expr(lines, index, indent, indent, depth)
        }
    }

    /// Whether `f(x: Int) → Int ← value` starts here, a function in a body.
    fn local_function_head(&self) -> bool {
        if self.peek_kind() != Some(Kind::Name) || self.peek_at(1) != "(" {
            return false;
        }
        let mut depth = 0usize;
        for i in self.pos + 1..self.end {
            match self.word(i) {
                "(" | "[" | "⟨" => depth += 1,
                ")" | "]" | "⟩" => depth = depth.saturating_sub(1),
                _ => {}
            }
            if depth == 0 {
                return i + 1 < self.end && self.word(i + 1) == "→" && self.binding_head();
            }
        }
        false
    }

    fn local_function(
        &mut self,
        lines: &[Line],
        index: &mut usize,
        indent: usize,
        depth: usize,
    ) -> Parsed {
        let name = self.name()?;
        let parameters = self.delimited(NodeKind::Parameters, Self::parameter)?;
        let start = self.leaf();
        let ty = self.ty(0, 0)?;
        let signature = self.branch(NodeKind::Signature, vec![start, ty]);
        let arrow = self.expect("←")?;
        let body = self.bound_value(lines, index, indent, depth);
        Ok(self.branch(
            NodeKind::Definition,
            vec![name, parameters, signature, arrow, body],
        ))
    }

    /// What a binding binds, and its type if one is given.
    fn typed_pattern(&mut self) -> Parsed {
        let pattern = self.pattern(0)?;
        if self.peek() != ":" {
            return Ok(pattern);
        }
        let colon = self.leaf();
        let ty = self.ty(0, 0)?;
        Ok(self.branch(NodeKind::TypedParameter, vec![pattern, colon, ty]))
    }

    /// Parse the expression of one statement. `indent` is the column of the
    /// statement's line. A `then` or `else` line can start at column `keyword`
    /// or deeper, and other continuation lines are deeper than `indent`.
    fn statement_expr(
        &mut self,
        lines: &[Line],
        index: &mut usize,
        indent: usize,
        keyword: usize,
        depth: usize,
    ) -> NodeId {
        if self.peek() == "match" {
            let start = self.pos;
            let end = self.end;
            return match self.match_expression(lines, index, indent, depth) {
                Ok(node) => node,
                Err(problem) => self.recover(problem, start, end),
            };
        }
        let start = self.pos;
        let line_end = self.end;
        match self.long_lambda(lines, index, indent, depth) {
            Ok(Some(node)) => return node,
            Ok(None) => {}
            Err(problem) => return self.recover(problem, start, line_end),
        }
        let checkpoint = self.tree.nodes.len();
        let reported = self.tree.problems.len();
        let conditional = self.peek() == "if";
        if !conditional {
            self.continue_lines(lines, index, |line, last, first| {
                joins(line, last, first, indent)
                    || matches!(first, "then" | "else") && line.indent >= keyword
            });
        }
        let mut end = self.end;
        let result = if conditional {
            let first = *index;
            let layout = Conditional {
                indent,
                keyword,
                row: indent,
            };
            let result = self.if_expression(lines, index, layout, depth);
            if result.is_err() {
                // The rest of the conditional is part of the same mistake.
                while lines.get(*index).is_some_and(|&line| {
                    line.indent > indent
                        || matches!(self.first(line), "then" | "else") && line.indent >= keyword
                }) {
                    *index += 1;
                }
                self.tree.problems.truncate(reported);
            }
            if *index > first {
                end = lines[*index - 1].end;
            }
            result
        } else if self.peek() == "for" {
            self.for_expression(lines, index, indent, depth)
        } else {
            self.expr(0, 0)
        }
        .and_then(|node| {
            if self.pos == end {
                Ok(node)
            } else {
                Err(self.error("unexpected token after expression"))
            }
        });
        result.unwrap_or_else(|problem| {
            self.tree.nodes.truncate(checkpoint);
            // A local binding can have no tokens after the arrow.
            if start == end {
                let at = problem.at;
                self.tree.problems.push(problem);
                self.push(NodeKind::Error, at..at, vec![])
            } else {
                self.recover(problem, start, end)
            }
        })
    }

    /// Extend the current range over the next lines that continue it.
    fn continue_lines(
        &mut self,
        lines: &[Line],
        index: &mut usize,
        continues: impl Fn(Line, &str, &str) -> bool,
    ) {
        let mut pipe_indent = None;
        while let Some(&line) = lines.get(*index) {
            let first = self.first(line);
            let last = line.start.checked_sub(1).map_or("", |i| self.word(i));
            if !continues(line, last, first) {
                break;
            }
            if first == "→" {
                let expected = *pipe_indent.get_or_insert(line.indent);
                if line.indent != expected {
                    self.report(
                        line.start,
                        format!("expected a leading '→' in column {}", expected + 1),
                    );
                }
            }
            *index += 1;
            self.end = line.end;
        }
    }

    /// An `if` that starts a statement or an arm, so its arms can be blocks.
    fn if_expression(
        &mut self,
        lines: &[Line],
        index: &mut usize,
        mut layout: Conditional,
        depth: usize,
    ) -> Parsed {
        self.check_depth(depth)?;
        let mut children = vec![self.leaf()];
        self.pipeline_lines(lines, index, layout.indent);
        children.push(self.expr(0, depth + 1)?);
        for word in ["then", "else"] {
            if self.pos == self.end
                && let Some(&line) = lines.get(*index)
                && self.first(line) == word
                && line.indent >= layout.keyword
            {
                *index += 1;
                self.range(line.start, line.end);
                layout.row = line.indent;
            }
            children.push(self.expect(word)?);
            children.push(self.if_arm(lines, index, layout, depth + 1)?);
        }
        Ok(self.branch(NodeKind::If, children))
    }

    fn if_arm(
        &mut self,
        lines: &[Line],
        index: &mut usize,
        layout: Conditional,
        depth: usize,
    ) -> Parsed {
        let block = lines.get(*index).filter(|line| line.indent > layout.row);
        let node = match self.peek() {
            _ if self.pos == self.end => {
                let Some(line) = block else {
                    return Err(self.error("expected an expression"));
                };
                self.suite(lines, index, line.indent, depth)
            }
            "match" => self.match_expression(lines, index, layout.row, depth)?,
            "for" => self.for_expression(lines, index, layout.row, depth)?,
            "if" => return self.if_expression(lines, index, layout, depth),
            _ => {
                self.pipeline_lines(lines, index, layout.indent);
                return self.expr(0, depth);
            }
        };
        // The nested suite consumed whole lines.
        if let Some(last) = index.checked_sub(1) {
            let end = lines[last].end;
            self.range(end, end);
        }
        Ok(node)
    }

    fn pipeline_lines(&mut self, lines: &[Line], index: &mut usize, indent: usize) {
        self.continue_lines(lines, index, |line, last, first| {
            joins(line, last, first, indent)
        });
    }

    fn match_expression(
        &mut self,
        lines: &[Line],
        index: &mut usize,
        indent: usize,
        depth: usize,
    ) -> Parsed {
        self.check_depth(depth)?;
        let keyword = self.leaf();
        let subject = self.expr(0, depth + 1)?;
        if self.pos != self.end {
            return Err(self.error("unexpected token in match subject"));
        }
        let arm_indent = lines
            .get(*index)
            .filter(|line| line.indent > indent)
            .ok_or_else(|| self.error("expected indented match arms"))?
            .indent;
        let mut children = vec![keyword, subject];
        while let Some(&line) = lines.get(*index).filter(|line| line.indent >= arm_indent) {
            *index += 1;
            self.range(line.start, line.end);
            if line.indent != arm_indent {
                let problem =
                    self.error(format!("expected match arm in column {}", arm_indent + 1));
                children.push(self.recover(problem, line.start, line.end));
                continue;
            }
            let arm = self.match_arm(lines, index, line, depth + 1);
            children
                .push(arm.unwrap_or_else(|problem| self.recover(problem, line.start, line.end)));
        }
        Ok(self.branch(NodeKind::Match, children))
    }

    fn match_arm(&mut self, lines: &[Line], index: &mut usize, line: Line, depth: usize) -> Parsed {
        let mut nesting = 0usize;
        let mut pattern = Vec::new();
        while self.pos < self.end {
            match self.peek() {
                "if" | "→" if nesting == 0 => break,
                "(" | "[" | "⟨" => nesting += 1,
                ")" | "]" | "⟩" => nesting = nesting.saturating_sub(1),
                _ => {}
            }
            pattern.push(self.leaf());
        }
        if pattern.is_empty() {
            return Err(self.error("expected a match pattern"));
        }
        let mut children = vec![self.branch(NodeKind::MatchPattern, pattern)];
        if self.peek() == "if" {
            children.push(self.leaf());
            let mut nesting = 0usize;
            self.end = (self.pos..line.end)
                .find(|&i| {
                    match self.word(i) {
                        "→" if nesting == 0 => return true,
                        "(" | "[" | "⟨" => nesting += 1,
                        ")" | "]" | "⟩" => nesting = nesting.saturating_sub(1),
                        _ => {}
                    }
                    false
                })
                .unwrap_or(line.end);
            let guard = self.expr(0, depth)?;
            if self.pos != self.end {
                return Err(self.error("unexpected token in match guard"));
            }
            children.push(guard);
            self.end = line.end;
        }
        children.push(self.expect("→")?);
        let body = if self.pos == self.end
            && let Some(next) = lines.get(*index).filter(|next| next.indent > line.indent)
        {
            self.suite(lines, index, next.indent, depth)
        } else {
            self.statement_expr(lines, index, line.indent, line.indent + 1, depth)
        };
        children.push(body);
        Ok(self.branch(NodeKind::MatchArm, children))
    }

    fn for_expression(
        &mut self,
        lines: &[Line],
        index: &mut usize,
        indent: usize,
        depth: usize,
    ) -> Parsed {
        self.check_depth(depth)?;
        let keyword = self.leaf();
        let item = if self.peek() == "_" {
            self.take(NodeKind::Wildcard)
        } else {
            self.name()?
        };
        let in_token = self.expect("in")?;
        let items = self.expr(0, depth + 1)?;
        if self.pos != self.end {
            return Err(self.error("unexpected token after for input"));
        }
        let next = lines
            .get(*index)
            .filter(|line| line.indent > indent)
            .ok_or_else(|| self.error("for needs an indented body"))?;
        let header_end = self.end;
        let body = self.suite(lines, index, next.indent, depth + 1);
        // The nested suite consumed the statements; keep the header range
        // for the outer statement's end check and recovery.
        self.range(header_end, header_end);
        Ok(self.branch(NodeKind::For, vec![keyword, item, in_token, items, body]))
    }
}

const MAX_DEPTH: usize = 96;

/// The columns that decide which lines belong to an `if`.
#[derive(Clone, Copy)]
struct Conditional {
    /// The column of the statement's line. Pipelines continue deeper than it.
    indent: usize,
    /// The first column where a `then` or `else` line can start.
    keyword: usize,
    /// The column of the line with the last keyword. Blocks are deeper than it.
    row: usize,
}

impl Parser<'_> {
    fn binding_head(&self) -> bool {
        let mut depth = 0usize;
        for i in self.pos..self.end {
            match self.word(i) {
                "(" | "⟨" => depth += 1,
                ")" | "⟩" => depth = depth.saturating_sub(1),
                "←" if depth == 0 => return true,
                _ => {}
            }
        }
        false
    }

    fn pattern(&mut self, depth: usize) -> Parsed {
        self.check_depth(depth)?;
        match self.peek() {
            "(" => self.parenthesized(|p| p.pattern(depth + 1)),
            "⟨" => self.record(|p| p.pattern(depth + 1)),
            "_" => Ok(self.take(NodeKind::Wildcard)),
            _ => self.name(),
        }
    }

    fn check_depth(&self, depth: usize) -> Result<(), Problem> {
        if depth >= MAX_DEPTH {
            Err(self.error("syntax nesting is too deep"))
        } else {
            Ok(())
        }
    }

    fn delimited(
        &mut self,
        kind: NodeKind,
        mut element: impl FnMut(&mut Self) -> Parsed,
    ) -> Parsed {
        let close = closer(self.peek()).unwrap();
        let mut children = vec![self.leaf()];
        while self.peek() != close {
            children.push(element(self)?);
            if self.peek() != "," {
                break;
            }
            children.push(self.leaf());
        }
        children.push(self.expect(close)?);
        Ok(self.branch(kind, children))
    }

    /// Axis labels such as `[ij,jk→ik]`. The output of `[ii→]` is empty.
    fn subscripts(&mut self) -> Parsed {
        let mut children = vec![self.expect("[")?];
        while self.peek() != "]" {
            children.push(match self.peek() {
                "," | "→" => self.leaf(),
                _ => self.name()?,
            });
        }
        children.push(self.expect("]")?);
        Ok(self.branch(NodeKind::List, children))
    }

    fn parenthesized(&mut self, mut item: impl FnMut(&mut Self) -> Parsed) -> Parsed {
        let node = self.delimited(NodeKind::Tuple, |p| item(p))?;
        let children = &self.tree.nodes[node].children;
        if children.len() == 3 {
            self.tree.nodes[node].kind = NodeKind::Group;
        }
        Ok(node)
    }

    fn record(&mut self, mut item: impl FnMut(&mut Self) -> Parsed) -> Parsed {
        let open = self.expect("⟨")?;
        let children = self.record_fields(vec![open], &mut item)?;
        Ok(self.branch(NodeKind::Record, children))
    }

    fn record_fields(
        &mut self,
        mut children: Vec<NodeId>,
        mut item: impl FnMut(&mut Self) -> Parsed,
    ) -> Result<Vec<NodeId>, Problem> {
        while self.peek() != "⟩" {
            let label = self.name()?;
            let colon = self.expect(":")?;
            let value = item(self)?;
            children.push(self.branch(NodeKind::Field, vec![label, colon, value]));
            if self.peek() == "∥" {
                children.push(self.leaf());
            } else if self.peek_at(1) != ":" {
                break;
            }
        }
        children.push(self.expect("⟩")?);
        Ok(children)
    }

    fn record_expression(&mut self, depth: usize) -> Parsed {
        if !source::record_update_starts(self.peek_at(1), self.peek_at(2)) {
            return self.record(|p| p.expr(0, depth + 1));
        }
        let open = self.expect("⟨")?;
        let base = self.expr(0, depth + 1)?;
        let separator = self.expect("∥")?;
        if self.peek() == "⟩" {
            return Err(self.error("record update needs at least one field"));
        }
        let children = self.record_fields(vec![open, base, separator], |p| p.expr(0, depth + 1))?;
        Ok(self.branch(NodeKind::RecordUpdate, children))
    }

    fn ty(&mut self, minimum: u8, depth: usize) -> Parsed {
        self.check_depth(depth)?;
        let mut terms = vec![self.type_atom(depth)?];
        while self.can_start_type() {
            terms.push(self.type_atom(depth)?);
        }
        let mut lhs = if terms.len() == 1 {
            terms[0]
        } else {
            self.branch(NodeKind::TypeApply, terms)
        };
        while let Some((power, kind)) = match self.peek() {
            "→" => Some((1, NodeKind::TypeFunction)),
            "×" => Some((2, NodeKind::TypeProduct)),
            _ => None,
        } {
            if power < minimum {
                break;
            }
            let operator = self.leaf();
            let rhs = self.ty(if power == 1 { power } else { power + 1 }, depth + 1)?;
            lhs = self.branch(kind, vec![lhs, operator, rhs]);
        }
        Ok(lhs)
    }

    fn can_start_type(&self) -> bool {
        self.pos < self.end
            && self.peek_at(1) != ":"
            && (matches!(self.tokens[self.pos].kind, Kind::Name | Kind::Number)
                || matches!(self.peek(), "(" | "[" | "⟨" | "-" | "_"))
    }

    fn type_atom(&mut self, depth: usize) -> Parsed {
        match self.peek() {
            "(" => self.parenthesized(|p| p.ty(0, depth + 1)),
            "⟨" => self.record(|p| p.ty(0, depth + 1)),
            "[" => self.delimited(NodeKind::List, |p| p.type_bound(depth + 1)),
            "_" => Ok(self.take(NodeKind::Wildcard)),
            "-" => {
                let minus = self.leaf();
                let value = self.number("expected a number after '-' in type")?;
                Ok(self.branch(NodeKind::Negate, vec![minus, value]))
            }
            _ => {
                let mut atom = match self.peek_kind() {
                    Some(Kind::Name) => self.name()?,
                    Some(Kind::Number) => self.take(NodeKind::Number),
                    _ => return Err(self.error("expected a type or dimension")),
                };
                while self.peek() == "." {
                    let dot = self.leaf();
                    let member = self.name()?;
                    atom = self.branch(NodeKind::Access, vec![atom, dot, member]);
                }
                // A dimension may be a product, as in `Vec F32 batch*context`.
                while self.peek() == "*" {
                    let star = self.leaf();
                    let factor = match self.peek_kind() {
                        Some(Kind::Name) => self.name()?,
                        _ => self.number("expected a dimension after '*'")?,
                    };
                    atom = self.branch(NodeKind::TypeProduct, vec![atom, star, factor]);
                }
                if self.peek() != "[" {
                    return Ok(atom);
                }
                let shape = self.delimited(NodeKind::List, |p| p.type_bound(depth + 1))?;
                Ok(self.branch(NodeKind::TypeIndex, vec![atom, shape]))
            }
        }
    }

    fn type_bound(&mut self, depth: usize) -> Parsed {
        let lo = self.ty(0, depth)?;
        if self.peek() != ".." {
            return Ok(lo);
        }
        let dots = self.leaf();
        let hi = self.ty(0, depth)?;
        Ok(self.branch(NodeKind::TypeRange, vec![lo, dots, hi]))
    }

    fn peek_kind(&self) -> Option<Kind> {
        (self.pos < self.end).then(|| self.tokens[self.pos].kind)
    }

    fn number(&mut self, message: &str) -> Parsed {
        if self.peek_kind() == Some(Kind::Number) {
            Ok(self.take(NodeKind::Number))
        } else {
            Err(self.error(message))
        }
    }

    /// A string. The expressions in an f-string are its children.
    fn text_leaf(&mut self) -> Parsed {
        let token = self.tokens[self.pos].clone();
        let mut children = vec![];
        for inner in source::interpolated_tokens(self.tree.source, &token) {
            let saved = (self.pos, self.end, self.tokens.len());
            let inner = compound_symbols(self.tree.source, inner);
            self.tokens.extend(inner);
            self.range(saved.2, self.tokens.len());
            let parsed = self.expr(0, 0).and_then(|id| {
                if self.pos < self.end {
                    Err(self.error("expected '}'"))
                } else {
                    Ok(id)
                }
            });
            self.tokens.truncate(saved.2);
            self.range(saved.0, saved.1);
            children.push(parsed?);
        }
        self.pos += 1;
        Ok(self.push(NodeKind::Text, token.span, children))
    }

    fn atom_leaf(&mut self) -> Parsed {
        let kind = if self.peek() == "_" {
            NodeKind::Wildcard
        } else if matches!(self.peek(), "requires" | "ensures") {
            return Err(self.error("contract clauses must be inside a 'spec' block"));
        } else if self.peek() == ".." {
            return Err(self.error(LONE_SPREAD));
        } else if self.peek() == "?" {
            return Err(self.error("'?' is a whole body hole or postfix propagation"));
        } else {
            match self.peek_kind() {
                Some(Kind::Name) => NodeKind::Name,
                Some(Kind::Number) => NodeKind::Number,
                Some(Kind::Text) => return self.text_leaf(),
                Some(Kind::Rune) => NodeKind::Rune,
                _ => return Err(self.error("expected an expression")),
            }
        };
        Ok(self.take(kind))
    }

    fn lambda_start(&mut self) -> Result<(NodeId, NodeId), Problem> {
        let parameters = if self.peek() == "(" {
            self.delimited(NodeKind::Parameters, Self::typed_lambda_parameter)?
        } else {
            self.lambda_parameter()?
        };
        Ok((parameters, self.expect("↦")?))
    }

    /// A lambda that ends its line can have a body of several lines: a suite
    /// below the arrow, or a `match` after it.
    fn long_lambda(
        &mut self,
        lines: &[Line],
        index: &mut usize,
        indent: usize,
        depth: usize,
    ) -> Result<Option<NodeId>, Problem> {
        if !self.lambda_head() {
            return Ok(None);
        }
        let arrow = (self.pos..self.end).find(|&at| self.word(at) == "↦");
        let after = arrow.expect("lambda head") + 1;
        let next = lines.get(*index).filter(|next| next.indent > indent);
        let Some(next) = next.filter(|_| after == self.end || self.word(after) == "match") else {
            return Ok(None);
        };
        self.check_depth(depth)?;
        let (parameters, arrow) = self.lambda_start()?;
        let body = if self.pos == self.end {
            self.suite(lines, index, next.indent, depth + 1)
        } else {
            self.match_expression(lines, index, indent, depth + 1)?
        };
        Ok(Some(
            self.branch(NodeKind::Lambda, vec![parameters, arrow, body]),
        ))
    }

    fn expr(&mut self, minimum: u8, depth: usize) -> Parsed {
        self.check_depth(depth)?;
        let mut lhs = if self.lambda_head() {
            let (parameters, arrow) = self.lambda_start()?;
            let body = self.expr(0, depth + 1)?;
            self.branch(NodeKind::Lambda, vec![parameters, arrow, body])
        } else if self.peek() == "-" {
            let minus = self.leaf();
            let operand = self.expr(8, depth + 1)?;
            self.branch(NodeKind::Negate, vec![minus, operand])
        } else {
            // Two stages of arrays take several numbers without brackets.
            let most = match self.peek() {
                "swapAxes" => 2,
                "sliceAxis" => 3,
                _ => 1,
            };
            let callee = self.postfixed(depth)?;
            if self.starts_argument() {
                let mut children = vec![callee];
                while children.len() <= most && self.starts_argument() {
                    children.push(self.postfixed(depth)?);
                }
                self.branch(NodeKind::Apply, children)
            } else {
                callee
            }
        };
        while let Some((power, kind)) = infix(self.peek()) {
            if power < minimum {
                break;
            }
            let mut operands = vec![lhs, self.leaf(), self.expr(power + 1, depth + 1)?];
            if kind == NodeKind::Compare {
                while infix(self.peek()) == Some((power, kind)) {
                    operands.push(self.leaf());
                    operands.push(self.expr(power + 1, depth + 1)?);
                }
            }
            lhs = self.chain(kind, operands)?;
            if kind == NodeKind::Range && matches!(self.peek(), "..<" | "..=") {
                return Err(self.error("a range has one start and one end"));
            }
        }
        if self.peek() == ".." {
            return Err(self.error(PLAIN_RANGE));
        }
        Ok(lhs)
    }

    /// An item of a list, or `..xs` for all the items of `xs`.
    fn list_item(&mut self, depth: usize) -> Parsed {
        if self.peek() != ".." {
            return self.expr(0, depth);
        }
        let dots = self.leaf();
        let items = self.expr(0, depth)?;
        Ok(self.branch(NodeKind::Spread, vec![dots, items]))
    }

    /// `_` takes an argument that the body does not use, and `(a, b)` takes a
    /// tuple apart.
    fn lambda_parameter(&mut self) -> Parsed {
        match self.peek() {
            "_" => Ok(self.take(NodeKind::Wildcard)),
            "(" => self.delimited(NodeKind::Tuple, |p| p.lambda_parameter()),
            _ => self.name(),
        }
    }

    /// A parameter of a lambda in brackets, with its type if one is given.
    fn typed_lambda_parameter(&mut self) -> Parsed {
        let parameter = self.lambda_parameter()?;
        if self.peek() != ":" {
            return Ok(parameter);
        }
        let colon = self.leaf();
        let ty = self.ty(0, 0)?;
        Ok(self.branch(NodeKind::TypedParameter, vec![parameter, colon, ty]))
    }

    /// The `,` or `)` after the type that starts at `index`.
    fn after_type(&self, mut index: usize) -> usize {
        let mut depth = 0usize;
        while index < self.end {
            match self.word(index) {
                "(" | "[" | "⟨" => depth += 1,
                "," | ")" if depth == 0 => break,
                ")" | "]" | "⟩" => depth = depth.saturating_sub(1),
                _ => {}
            }
            index += 1;
        }
        index
    }

    /// The token after the lambda parameter at `index`, if one is there.
    fn after_parameter(&self, mut index: usize) -> Option<usize> {
        if index >= self.end {
            return None;
        }
        if self.word(index) != "(" {
            let name = self.tokens[index].kind == Kind::Name || self.word(index) == "_";
            return name.then_some(index + 1);
        }
        let mut items = 0;
        loop {
            index = self.after_parameter(index + 1)?;
            items += 1;
            if index >= self.end || self.word(index) != "," {
                break;
            }
        }
        (items > 1 && index < self.end && self.word(index) == ")").then_some(index + 1)
    }

    fn lambda_head(&self) -> bool {
        let arrow = |index| index < self.end && self.word(index) == "↦";
        if self.peek() != "(" {
            return self.after_parameter(self.pos).is_some_and(arrow);
        }
        if self.peek_at(1) == ")" {
            return arrow(self.pos + 2);
        }
        let mut index = self.pos;
        loop {
            match self.after_parameter(index + 1) {
                Some(next) if next < self.end && self.word(next) == ":" => {
                    index = self.after_type(next + 1);
                }
                Some(next) => index = next,
                None => return false,
            }
            if index >= self.end || self.word(index) != "," {
                break;
            }
        }
        index < self.end && self.word(index) == ")" && arrow(index + 1)
    }

    /// `∑i,j body`. The body goes on over `+` and `×`.
    fn indexed_sum(&mut self, depth: usize) -> Parsed {
        let mut children = vec![self.leaf(), self.name()?];
        while self.peek() == "," {
            children.push(self.leaf());
            children.push(self.name()?);
        }
        children.push(self.expr(6, depth + 1)?);
        Ok(self.branch(NodeKind::IndexedSum, children))
    }

    fn starts_argument(&self) -> bool {
        self.pos < self.end
            && self.peek_at(1) != ":"
            && !matches!(self.peek(), "then" | "else" | "in")
            && infix(self.peek()).is_none()
            && (matches!(
                self.tokens[self.pos].kind,
                Kind::Name | Kind::Number | Kind::Text | Kind::Rune
            ) || matches!(self.peek(), "⟨" | "_"))
    }

    fn postfixed(&mut self, depth: usize) -> Parsed {
        let mut value = match self.peek() {
            "if" => {
                let keyword = self.leaf();
                let condition = self.expr(0, depth + 1)?;
                let then = self.expect("then")?;
                let yes = self.expr(0, depth + 1)?;
                let otherwise = self.expect("else")?;
                let no = self.expr(0, depth + 1)?;
                self.branch(
                    NodeKind::If,
                    vec![keyword, condition, then, yes, otherwise, no],
                )
            }
            "then" | "else" => return Err(self.error("expected an expression")),
            "(" => self.parenthesized(|p| p.expr(0, depth + 1))?,
            "[" => self.delimited(NodeKind::List, |p| p.list_item(depth + 1))?,
            "⟨" => self.record_expression(depth)?,
            "∑" => return self.indexed_sum(depth),
            _ => self.atom_leaf()?,
        };
        loop {
            value = match self.peek() {
                // A list that starts a line is a value of its own.
                "[" if self.tokens[self.pos].line > self.token_end_line(self.pos - 1) => break,
                "." => {
                    let dot = self.leaf();
                    let field = if self.peek_kind() == Some(Kind::Number) {
                        self.take(NodeKind::Number)
                    } else {
                        self.name()?
                    };
                    self.chain(NodeKind::Access, vec![value, dot, field])?
                }
                "[" if self.tree.text(value) == "toInt" => {
                    let bounds = self.delimited(NodeKind::List, |p| p.type_bound(depth + 1))?;
                    self.branch(NodeKind::TypeIndex, vec![value, bounds])
                }
                "[" if self.tree.text(value) == "einsum" => {
                    let axes = self.subscripts()?;
                    self.branch(NodeKind::Index, vec![value, axes])
                }
                "[" => {
                    let indices = self.delimited(NodeKind::List, |p| p.expr(0, depth + 1))?;
                    self.chain(NodeKind::Index, vec![value, indices])?
                }
                "(" => {
                    let args = self.delimited(NodeKind::List, |p| p.expr(0, depth + 1))?;
                    self.chain(NodeKind::Call, vec![value, args])?
                }
                "²" => {
                    let operator = self.leaf();
                    self.chain(NodeKind::Square, vec![value, operator])?
                }
                "?" => {
                    let operator = self.leaf();
                    self.chain(NodeKind::Propagate, vec![value, operator])?
                }
                _ => break,
            };
        }
        Ok(value)
    }
}

/// Whether a line continues the expression that ends with the token `last`: it
/// starts with an operator, or an operator ends the line above.
fn joins(line: Line, last: &str, first: &str, indent: usize) -> bool {
    line.indent > indent && (first == "." || infix(first).is_some())
        || line.indent >= indent && last != "→" && infix(last).is_some()
}

pub(crate) fn infix(word: &str) -> Option<(u8, NodeKind)> {
    Some(match word {
        "→" => (1, NodeKind::Pipeline),
        "∨" | "||" | "or" => (2, NodeKind::Or),
        "∧" | "&&" | "and" => (3, NodeKind::And),
        "=" | "==" | "≠" | "!=" | "<" | ">" | "≤" | ">=" | "≥" | "<=" | "∈" => {
            (4, NodeKind::Compare)
        }
        "..<" | "..=" => (5, NodeKind::Range),
        "+" | "-" => (6, NodeKind::Add),
        "×" | "*" | "@" | "÷" | "/" => (7, NodeKind::Multiply),
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
