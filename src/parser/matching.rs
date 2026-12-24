use super::{Operand, Parser};
use crate::SourceSpan;
use crate::composite::scalars::{
    Scalar, ScalarOp, TextOp,
    patterns::{Arm, Match, Pattern, Projection, SumCase},
};
use crate::modules::variants::Constructor;
use std::collections::HashSet;

/// A pattern as written. Text, runes and lists are tested by comparisons that
/// run as part of the arm's guard, so every backend supports them.
struct Tree<'a> {
    node: Node<'a>,
    span: SourceSpan,
}

enum Node<'a> {
    Any,
    Bind(&'a str),
    /// `true`, `()` or a range of integers.
    Leaf(Pattern),
    Tuple(Vec<Tree<'a>>),
    Record(Vec<(String, Tree<'a>)>),
    Case(Constructor, Vec<Tree<'a>>),
    Sum(SumCase, Vec<Tree<'a>>),
    Text(String),
    Rune(char, char),
    List(Vec<Tree<'a>>, Rest<'a>),
    /// Two or more patterns, any of which may match. They bind no names.
    Or(Vec<Tree<'a>>),
}

#[derive(Clone, Copy)]
enum Rest<'a> {
    None,
    Ignored,
    Bound(&'a str),
}

impl<'a> Tree<'a> {
    fn children(&self) -> Vec<(Option<Projection>, &Self)> {
        match &self.node {
            Node::Tuple(items) => items
                .iter()
                .enumerate()
                .map(|(i, item)| (Some(Projection::Field(i.to_string())), item))
                .collect(),
            Node::Record(fields) => fields
                .iter()
                .map(|(key, item)| (Some(Projection::Field(key.clone())), item))
                .collect(),
            Node::Case(ctor, items) => items
                .iter()
                .enumerate()
                .map(|(i, item)| (Some(Projection::Payload(ctor.clone(), i)), item))
                .collect(),
            Node::Sum(case, items) => items
                .iter()
                .map(|item| (Some(Projection::SumPayload(*case)), item))
                .collect(),
            Node::List(items, _) => items.iter().map(|item| (None, item)).collect(),
            _ => vec![],
        }
    }

    fn binds(&self) -> bool {
        matches!(self.node, Node::Bind(_) | Node::List(_, Rest::Bound(_)))
            || self.children().iter().any(|(_, child)| child.binds())
    }

    /// Whether some value of the pattern's type does not match.
    fn refutable(&self) -> bool {
        match &self.node {
            Node::Any | Node::Bind(_) | Node::Leaf(Pattern::Unit) => false,
            Node::Tuple(_) | Node::Record(_) => {
                self.children().iter().any(|(_, child)| child.refutable())
            }
            Node::List(items, rest) => !items.is_empty() || matches!(rest, Rest::None),
            Node::Or(items) => items.iter().all(Self::refutable),
            _ => true,
        }
    }

    /// The pattern that coverage checks see, or only the part that a match
    /// tests by itself before the guard.
    fn pattern(&self, complete: bool) -> Pattern {
        let all = |items: &[Tree]| items.iter().map(|item| item.pattern(complete)).collect();
        match &self.node {
            Node::Any | Node::Bind(_) => Pattern::Any,
            Node::Leaf(pattern) => pattern.clone(),
            Node::Tuple(items) => Pattern::Tuple(all(items)),
            Node::Record(fields) => Pattern::Record(
                fields
                    .iter()
                    .map(|(key, item)| (key.clone(), item.pattern(complete)))
                    .collect(),
            ),
            Node::Case(ctor, items) => Pattern::Case(ctor.clone(), all(items)),
            Node::Sum(case, items) => Pattern::Sum(*case, all(items)),
            _ if !complete => Pattern::Any,
            Node::Text(text) => Pattern::Text(text.clone()),
            Node::Rune(lo, hi) => Pattern::Rune(*lo, *hi),
            Node::List(items, rest) => Pattern::List(all(items), !matches!(rest, Rest::None)),
            Node::Or(items) => Pattern::Or(all(items)),
        }
    }
}

impl<'a> Parser<'a> {
    pub(super) fn row_start(&self, at: usize) -> usize {
        let line = self.tokens[at].1;
        let mut start = at;
        while start > 0 && self.tokens[start - 1].1 == line && !self.tokens[start - 1].0.is_empty()
        {
            start -= 1;
        }
        start
    }

    pub(super) fn row_end(&self, at: usize) -> usize {
        let line = self.tokens[at].1;
        at + self.tokens[at..self.limit.min(self.tokens.len())]
            .iter()
            .take_while(|&&(word, row)| row == line && !word.is_empty())
            .count()
    }

    pub(super) fn until<T>(
        &mut self,
        limit: usize,
        parse: impl FnOnce(&mut Self) -> Result<T, String>,
    ) -> Result<T, String> {
        let saved = std::mem::replace(&mut self.limit, limit);
        let result = parse(self).and_then(|value| {
            self.end()?;
            Ok(value)
        });
        self.limit = saved;
        result
    }

    pub(super) fn match_expression(&mut self, start: usize) -> Result<Operand, String> {
        let span = self.token_span(start);
        if self.scalars.is_none() {
            return Err(format!(
                "line {}: match requires a scalar entry signature",
                span.line
            ));
        }
        if self.control_suite_depth == 64 {
            return Err(format!("line {}: match nesting is too deep", span.line));
        }
        self.control_suite_depth += 1;
        let result = self.match_suite(start);
        self.control_suite_depth -= 1;
        result
    }

    fn match_suite(&mut self, start: usize) -> Result<Operand, String> {
        let span = self.token_span(start);
        let indent = self.token_columns[self.row_start(start)].start;
        let subject = self.until(self.row_end(start), Self::pipeline)?;
        let subject = self.scalar_value(subject, &span)?;
        let mut branch = Match {
            arms: vec![],
            blocks: vec![],
            generated: false,
            owner: self.match_owner(),
        };
        let arm_indent = self.token_columns[self.pos].start;
        let mut parts = vec![];
        while !self.current().0.is_empty()
            && arm_indent > indent
            && self.token_columns[self.pos].start == arm_indent
        {
            if branch.arms.len() == 1024 {
                return Err(format!("line {}: match exceeds 1024 arms", span.line));
            }
            let site = self.token_span(self.pos);
            let row_end = self.row_end(self.pos);
            let end = row_end
                + self.tokens[row_end..self.limit.min(self.tokens.len())]
                    .iter()
                    .enumerate()
                    .take_while(|&(offset, &(word, _))| {
                        !word.is_empty() && self.token_columns[row_end + offset].start > arm_indent
                    })
                    .count();
            let names = self.names.clone();
            let options = self.options.clone();
            let tree = self.match_pattern(&mut HashSet::new(), 0)?;
            let mut pending = vec![];
            let mut generated = vec![];
            let mut given = false;
            let mut tested = false;
            let guard = self.lazy_block(|parser| {
                parser.bind_match(subject, &tree, Some(&mut pending))?;
                let start = parser.graph.nodes.len();
                let mut test = None;
                for &(value, at) in &pending {
                    test = parser.also(test, at, |p| p.test_pattern(value, at))?;
                }
                generated.push(start..parser.graph.nodes.len());
                tested = test.is_some();
                given = parser.eat("if");
                if !given {
                    return Ok(test.unwrap_or(subject));
                }
                // The guard may use what a list binds, which exists only if
                // the list has that many items.
                let mut bound = 0..0;
                let mut guard = |p: &mut Self| {
                    let start = p.graph.nodes.len();
                    p.bind_lists(&pending)?;
                    bound = start..p.graph.nodes.len();
                    let arrow = p.arm_arrow(row_end)?;
                    p.until(arrow, Self::pipeline)
                };
                let Some(test) = test else {
                    let guard = guard(parser);
                    generated.push(bound);
                    return guard;
                };
                let rhs = parser.lazy_block(guard)?;
                generated.push(bound);
                let end = parser.graph.nodes.len();
                generated.push(end..end + 1);
                parser.scalar(test, ScalarOp::Logical { rhs, and: true }, site.clone())
            })?;
            if self.pos >= row_end {
                return Err(format!(
                    "line {}: expected '→' after match pattern",
                    site.line
                ));
            }
            self.expect("→")?;
            let body = self.lazy_block(|p| {
                let start = p.graph.nodes.len();
                p.bind_lists(&pending)?;
                generated.push(start..p.graph.nodes.len());
                p.until(end, |p| {
                    let value = p.body_expression(arm_indent)?;
                    p.scalar_value(value, &span)
                })
            })?;
            self.names = names;
            self.options = options;
            generated.retain(|steps| !steps.is_empty());
            branch.arms.push(Arm {
                complete: (!pending.is_empty()).then(|| tree.pattern(true)),
                pattern: tree.pattern(false),
                site,
                guarded: given || tested,
                given_guard: given,
                generated,
            });
            parts.extend(self.dropped_parts(body.result, span.line));
            branch.blocks.extend([guard, body]);
        }
        if branch.arms.is_empty() {
            return Err(format!("line {}: expected indented match arms", span.line));
        }
        // The arms cover every value, so the last one needs no test.
        if let Some(last) = branch.arms.last_mut() {
            last.guarded = last.given_guard;
        }
        let value = self.scalar(subject, ScalarOp::Match(branch), span)?;
        Ok(self.set_droppable(value, parts))
    }

    fn match_owner(&self) -> Option<std::path::PathBuf> {
        self.linked_types
            .and_then(|linked| linked.owners.get(self.active.last().unwrap().code.owner()))
            .cloned()
    }

    fn compare(
        &mut self,
        value: Operand,
        token: &str,
        with: Scalar,
        span: &SourceSpan,
    ) -> Result<Operand, String> {
        let with = self.constant(with, span)?;
        let compare = ScalarOp::comparison(token, with).expect("comparison token");
        self.scalar(value, compare, span.clone())
    }

    fn constant(&mut self, value: Scalar, span: &SourceSpan) -> Result<usize, String> {
        let constant = ScalarOp::Constant(value, None);
        self.scalar(Operand::Slot(0), constant, span.clone())?
            .slot(span.line)
    }

    /// Run a pattern's test only if the ones before it passed.
    fn also(
        &mut self,
        test: Option<Operand>,
        at: &Tree<'a>,
        next: impl FnOnce(&mut Self) -> Result<Option<Operand>, String>,
    ) -> Result<Option<Operand>, String> {
        if !at.refutable() {
            return Ok(test);
        }
        let Some(test) = test else {
            return next(self);
        };
        let rhs = self.lazy_block(|p| Ok(next(p)?.expect("a refutable pattern has a test")))?;
        let both = ScalarOp::Logical { rhs, and: true };
        self.scalar(test, both, at.span.clone()).map(Some)
    }

    fn list_item(
        &mut self,
        list: Operand,
        index: usize,
        span: &SourceSpan,
    ) -> Result<Operand, String> {
        let index = self.constant(Scalar::Int(index as i64), span)?;
        let op = ScalarOp::Text(TextOp::Index, [Some(index), None]);
        self.scalar(list, op, span.clone())
    }

    fn list_length(&mut self, list: Operand, span: &SourceSpan) -> Result<Operand, String> {
        let op = ScalarOp::Text(TextOp::Length, [None, None]);
        self.scalar(list, op, span.clone())
    }

    /// Whether `value` matches, or `None` if every value does.
    fn test_pattern(&mut self, value: Operand, tree: &Tree<'a>) -> Result<Option<Operand>, String> {
        let span = &tree.span;
        if !tree.refutable() {
            return Ok(None);
        }
        let (lo, hi) = match &tree.node {
            Node::Text(text) => {
                let text = Scalar::String(text.as_str().into());
                return self.compare(value, "=", text, span).map(Some);
            }
            Node::Leaf(Pattern::Bool(expected)) => {
                let expected = Scalar::Bool(*expected);
                return self.compare(value, "=", expected, span).map(Some);
            }
            Node::Rune(lo, hi) => (Scalar::Rune(*lo), Scalar::Rune(*hi)),
            Node::Leaf(Pattern::Int(lo, hi)) => (Scalar::Int(*lo), Scalar::Int(*hi)),
            Node::List(items, rest) => {
                let length = self.list_length(value, span)?;
                let count = Scalar::Int(items.len() as i64);
                let exact = matches!(rest, Rest::None);
                let token = if exact { "=" } else { "≥" };
                let mut test = Some(self.compare(length, token, count, span)?);
                for (i, item) in items.iter().enumerate() {
                    test = self.also(test, item, |p| {
                        let part = p.list_item(value, i, &item.span)?;
                        p.test_pattern(part, item)
                    })?;
                }
                return Ok(test);
            }
            Node::Or(items) => {
                let mut test = None;
                for item in items {
                    test = match test {
                        None => self.test_pattern(value, item)?,
                        Some(test) => {
                            let rhs = self.lazy_block(|p| {
                                Ok(p.test_pattern(value, item)?
                                    .expect("a refutable pattern has a test"))
                            })?;
                            let either = ScalarOp::Logical { rhs, and: false };
                            Some(self.scalar(test, either, item.span.clone())?)
                        }
                    };
                }
                return Ok(test);
            }
            _ => return self.test_shape(value, tree).map(Some),
        };
        if lo == hi {
            return self.compare(value, "=", lo, span).map(Some);
        }
        let above = self.compare(value, "≥", lo, span)?;
        self.also(Some(above), tree, |p| {
            p.compare(value, "≤", hi, span).map(Some)
        })
    }

    /// Test a constructor or product by matching on it.
    fn test_shape(&mut self, value: Operand, tree: &Tree<'a>) -> Result<Operand, String> {
        let span = &tree.span;
        let mut arms = vec![];
        let mut blocks = vec![];
        for expected in [true, false] {
            let mut tested = false;
            let guard = self.lazy_block(|p| {
                let mut test = None;
                if expected {
                    let mut pending = vec![];
                    p.project_tests(value, tree, &mut pending)?;
                    for (value, at) in pending {
                        test = p.also(test, at, |p| p.test_pattern(value, at))?;
                    }
                }
                tested = test.is_some();
                Ok(test.unwrap_or(value))
            })?;
            let body = self.lazy_block(|p| {
                let result = ScalarOp::boolean(expected);
                p.scalar(Operand::Slot(0), result, span.clone())
            })?;
            blocks.extend([guard, body]);
            arms.push(Arm {
                pattern: if expected {
                    tree.pattern(false)
                } else {
                    Pattern::Any
                },
                complete: None,
                site: span.clone(),
                guarded: tested,
                given_guard: tested,
                generated: vec![],
            });
        }
        let branch = Match {
            arms,
            blocks,
            generated: true,
            owner: self.match_owner(),
        };
        self.scalar(value, ScalarOp::Match(branch), span.clone())
    }

    /// Collect the parts of a constructor or product that need their own test.
    fn project_tests<'t>(
        &mut self,
        value: Operand,
        tree: &'t Tree<'a>,
        pending: &mut Vec<(Operand, &'t Tree<'a>)>,
    ) -> Result<(), String> {
        if matches!(
            tree.node,
            Node::Text(_) | Node::Rune(..) | Node::List(..) | Node::Or(_)
        ) {
            pending.push((value, tree));
            return Ok(());
        }
        for (field, child) in tree.children() {
            if child.pattern(true).tested_by_guard() {
                let field = ScalarOp::MatchProject(field.expect("list items are not projected"));
                let part = self.scalar(value, field, child.span.clone())?;
                self.project_tests(part, child, pending)?;
            }
        }
        Ok(())
    }

    /// Name the parts of a value. With `pending`, this runs before the tests,
    /// so it leaves the parts that need one for later.
    fn bind_match<'t>(
        &mut self,
        value: Operand,
        tree: &'t Tree<'a>,
        mut pending: Option<&mut Vec<(Operand, &'t Tree<'a>)>>,
    ) -> Result<(), String> {
        match (&tree.node, &mut pending) {
            (Node::Bind(name), _) => {
                self.options.remove(name);
                self.names.insert(name, value);
            }
            (Node::Text(_) | Node::Rune(..) | Node::List(..) | Node::Or(_), Some(pending)) => {
                pending.push((value, tree));
            }
            (Node::List(items, rest), None) => {
                for (i, item) in items.iter().enumerate().filter(|(_, item)| item.binds()) {
                    let part = self.list_item(value, i, &item.span)?;
                    self.bind_match(part, item, None)?;
                }
                if let Rest::Bound(name) = rest {
                    let from = self.constant(Scalar::Int(items.len() as i64), &tree.span)?;
                    let to = self.list_length(value, &tree.span)?.slot(tree.span.line)?;
                    let op = ScalarOp::Text(TextOp::Slice, [Some(from), Some(to)]);
                    let rest = self.scalar(value, op, tree.span.clone())?;
                    self.options.remove(name);
                    self.names.insert(name, rest);
                }
            }
            _ => {
                for (field, child) in tree.children() {
                    if pending.is_some() || child.binds() {
                        let field = field.expect("list items are not projected");
                        let field = ScalarOp::MatchProject(field);
                        let part = self.scalar(value, field, child.span.clone())?;
                        self.bind_match(part, child, pending.as_deref_mut())?;
                    }
                }
            }
        }
        Ok(())
    }

    fn bind_lists(&mut self, pending: &[(Operand, &Tree<'a>)]) -> Result<(), String> {
        pending
            .iter()
            .filter(|(_, tree)| tree.binds())
            .try_for_each(|&(value, tree)| self.bind_match(value, tree, None))
    }

    fn arm_arrow(&self, end: usize) -> Result<usize, String> {
        let mut depth = 0usize;
        for (offset, &(word, _)) in self.tokens[self.pos..end].iter().enumerate() {
            match word {
                "(" | "[" | "⟨" => depth += 1,
                ")" | "]" | "⟩" => depth = depth.saturating_sub(1),
                "→" if depth == 0 => return Ok(self.pos + offset),
                _ => {}
            }
        }
        Err(format!(
            "line {}: expected '→' after match guard",
            self.current().1
        ))
    }

    fn match_pattern(
        &mut self,
        bindings: &mut HashSet<&'a str>,
        depth: usize,
    ) -> Result<Tree<'a>, String> {
        let span = self.token_span(self.pos);
        let node = self.pattern_node(bindings, depth)?;
        let first = Tree { node, span };
        if self.current().0 != "|" {
            return Ok(first);
        }
        let span = first.span.clone();
        let mut items = vec![first];
        while self.eat("|") {
            let span = self.token_span(self.pos);
            let node = self.pattern_node(bindings, depth)?;
            items.push(Tree { node, span });
        }
        if let Some(item) = items.iter().find(|item| item.binds()) {
            return Err(format!(
                "line {}: patterns joined by '|' cannot bind names; use '_' or write an arm for each",
                item.span.line
            ));
        }
        Ok(Tree {
            node: Node::Or(items),
            span,
        })
    }

    fn pattern_binder(&mut self, bindings: &mut HashSet<&'a str>) -> Result<&'a str, String> {
        let line = self.current().1;
        let name = self.name()?;
        if !bindings.insert(name) {
            return Err(format!("line {line}: repeated pattern binder '{name}'"));
        }
        Ok(name)
    }

    fn pattern_node(
        &mut self,
        bindings: &mut HashSet<&'a str>,
        depth: usize,
    ) -> Result<Node<'a>, String> {
        let (name, line) = self.current();
        if depth >= 64 {
            return Err(format!("line {line}: pattern nesting is too deep"));
        }
        if self.eat("⟨") {
            let mut fields = Vec::new();
            while !self.eat("⟩") {
                let key = self.name()?.to_owned();
                if fields.iter().any(|(seen, _)| seen == &key) {
                    return Err(format!("line {line}: duplicate pattern field {key}"));
                }
                self.expect(":")?;
                let pattern = self.match_pattern(bindings, depth + 1)?;
                fields.push((key, pattern));
                if self.current().0 != "⟩"
                    && !self.eat("∥")
                    && self.tokens.get(self.pos + 1).is_none_or(|t| t.0 != ":")
                {
                    self.expect("∥")?;
                }
            }
            return Ok(Node::Record(fields));
        }
        if self.eat("[") {
            let mut items = Vec::new();
            let mut rest = Rest::None;
            while !self.eat("]") {
                if self.eat("..") {
                    rest = if self.eat("_") || matches!(self.current().0, "]" | ",") {
                        Rest::Ignored
                    } else {
                        Rest::Bound(self.pattern_binder(bindings)?)
                    };
                    self.eat(",");
                    if !self.eat("]") {
                        return Err(format!(
                            "line {line}: '..' must come last in a list pattern"
                        ));
                    }
                    break;
                }
                items.push(self.match_pattern(bindings, depth + 1)?);
                if !self.eat(",") {
                    self.expect("]")?;
                    break;
                }
            }
            return Ok(Node::List(items, rest));
        }
        if self.eat("(") {
            if self.eat(")") {
                return Ok(Node::Leaf(Pattern::Unit));
            }
            // A parenthesized pattern without a comma is grouping.
            let mut bracket_depth = 0usize;
            let tuple = self.tokens[self.pos..self.row_end(self.pos)]
                .iter()
                .find_map(|&(word, _)| {
                    match word {
                        "," if bracket_depth == 0 => return Some(true),
                        ")" if bracket_depth == 0 => return Some(false),
                        "(" | "[" | "⟨" => bracket_depth += 1,
                        ")" | "]" | "⟩" => bracket_depth = bracket_depth.saturating_sub(1),
                        _ => {}
                    }
                    None
                })
                .unwrap_or(false);
            if !tuple {
                let inner = self.match_pattern(bindings, depth + 1)?;
                self.expect(")")?;
                return Ok(inner.node);
            }
            let mut items = Vec::new();
            while !self.eat(")") {
                items.push(self.match_pattern(bindings, depth + 1)?);
                if !self.eat(",") {
                    self.expect(")")?;
                    break;
                }
            }
            return Ok(Node::Tuple(items));
        }
        let constructor = self
            .linked_types
            .and_then(|linked| linked.constructors.get(name))
            .cloned();
        let sum = SumCase::named(name);
        if let Some((case, arity)) = constructor
            .as_ref()
            .map(|ctor| (ctor.case.as_str(), ctor.payload.len()))
            .or_else(|| sum.map(|case| (case.name(), case.arity())))
        {
            self.pos += 1;
            let mut items = Vec::new();
            if self.eat("(") {
                while !self.eat(")") {
                    if items.len() == arity {
                        return Err(format!(
                            "line {line}: {case} pattern has too many arguments"
                        ));
                    }
                    items.push(self.match_pattern(bindings, depth + 1)?);
                    if !self.eat(",") {
                        self.expect(")")?;
                        break;
                    }
                }
            }
            if items.len() != arity {
                return Err(format!(
                    "line {line}: {case} pattern expects {arity} arguments",
                ));
            }
            return Ok(match constructor {
                Some(ctor) => Node::Case(ctor, items),
                None => Node::Sum(sum.expect("known sum constructor"), items),
            });
        }
        if name.starts_with("f\"") {
            return Err(format!(
                "line {line}: a pattern needs fixed text; compare with an f-string in a guard"
            ));
        }
        if name.starts_with('\'') || crate::source::fixed_text(name) {
            return self.text_pattern();
        }
        if matches!(name, "-" | "−") || name.starts_with(|c: char| c.is_ascii_digit()) {
            let lo = self.int_bound()?;
            let hi = if self.eat("..") {
                self.int_bound()?
            } else {
                lo
            };
            if lo > hi {
                return Err(format!("line {line}: expected an ascending pattern range"));
            }
            return Ok(Node::Leaf(Pattern::Int(lo, hi)));
        }
        if self.eat("_") {
            return Ok(Node::Any);
        }
        if self.eat("true") || self.eat("false") {
            return Ok(Node::Leaf(Pattern::Bool(name == "true")));
        }
        if name.starts_with(char::is_uppercase)
            || crate::names::keywords().any(|word| word == name)
                // These mean something only where a declaration starts.
                && !matches!(name, "test" | "property" | "type" | "input")
        {
            return Err(format!("line {line}: expected a pattern, got '{name}'"));
        }
        self.pattern_binder(bindings).map(Node::Bind)
    }

    /// `"text"`, `'r'` or `'a'..'z'`.
    fn text_pattern(&mut self) -> Result<Node<'a>, String> {
        let (word, line) = self.current();
        self.pos += 1;
        let lo = match ScalarOp::text_literal(word).map_err(|e| format!("line {line}: {e}"))? {
            ScalarOp::Constant(Scalar::Rune(lo), _) => lo,
            ScalarOp::Constant(Scalar::String(text), _) => return Ok(Node::Text(text.to_string())),
            _ => unreachable!("text literals are constants"),
        };
        if !self.eat("..") {
            return Ok(Node::Rune(lo, lo));
        }
        let (word, line) = self.current();
        self.pos += 1;
        match ScalarOp::text_literal(word) {
            Ok(ScalarOp::Constant(Scalar::Rune(hi), _)) if lo <= hi => Ok(Node::Rune(lo, hi)),
            Ok(ScalarOp::Constant(Scalar::Rune(_), _)) => {
                Err(format!("line {line}: expected an ascending pattern range"))
            }
            _ => Err(format!("line {line}: expected a rune after '..'")),
        }
    }
}
