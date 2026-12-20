use super::{Operand, Parser};
use crate::composite::scalars::{
    ScalarOp,
    patterns::{Arm, Match, Pattern, Projection, SumCase},
};
use std::collections::HashSet;

impl<'a> Parser<'a> {
    fn row_start(&self, at: usize) -> usize {
        let line = self.tokens[at].1;
        let mut start = at;
        while start > 0 && self.tokens[start - 1].1 == line && !self.tokens[start - 1].0.is_empty()
        {
            start -= 1;
        }
        start
    }

    fn row_end(&self, at: usize) -> usize {
        let line = self.tokens[at].1;
        at + self.tokens[at..self.limit.min(self.tokens.len())]
            .iter()
            .take_while(|&&(word, row)| row == line && !word.is_empty())
            .count()
    }

    fn until<T>(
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
        if self.match_depth == 64 {
            return Err(format!("line {}: match nesting is too deep", span.line));
        }
        self.match_depth += 1;
        let result = self.match_suite(start);
        self.match_depth -= 1;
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
            owner: self
                .linked_types
                .and_then(|linked| linked.owners.get(self.active.last().unwrap().code.owner()))
                .cloned(),
        };
        let arm_indent = self.token_columns[self.pos].start;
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
            let mut pattern = None;
            let mut guarded = false;
            let guard = self.lazy_block(|parser| {
                let mut bindings = HashSet::new();
                pattern = Some(parser.match_pattern(subject, &mut bindings, 0)?);
                guarded = parser.eat("if");
                if guarded {
                    let arrow = parser.arm_arrow(row_end)?;
                    parser.until(arrow, Self::pipeline)
                } else {
                    Ok(subject)
                }
            })?;
            if self.pos >= row_end {
                return Err(format!(
                    "line {}: expected '→' after match pattern",
                    site.line
                ));
            }
            self.expect("→")?;
            let body = self.lazy_block(|p| {
                p.until(end, |p| {
                    while p.binding_head() {
                        p.binding()?;
                    }
                    let value = p.pipeline()?;
                    p.scalar_value(value, &span)
                })
            })?;
            self.names = names;
            self.options = options;
            branch.arms.push(Arm {
                pattern: pattern.unwrap(),
                site,
                guarded,
            });
            branch.blocks.extend([guard, body]);
        }
        if branch.arms.is_empty() {
            return Err(format!("line {}: expected indented match arms", span.line));
        }
        self.scalar(subject, ScalarOp::Match(branch), span)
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
        subject: Operand,
        bindings: &mut HashSet<&'a str>,
        depth: usize,
    ) -> Result<Pattern, String> {
        let at = self.token_span(self.pos);
        let (name, line) = self.current();
        if depth >= 64 {
            return Err(format!("line {line}: pattern nesting is too deep"));
        }
        let mut project = |p: &mut Self, field| {
            let value = p.scalar(subject, ScalarOp::MatchProject(field), at.clone())?;
            p.match_pattern(value, bindings, depth + 1)
        };
        if self.eat("⟨") {
            let mut fields = Vec::new();
            while !self.eat("⟩") {
                let key = self.name()?.to_owned();
                if fields.iter().any(|(seen, _)| seen == &key) {
                    return Err(format!("line {line}: duplicate pattern field {key}"));
                }
                self.expect(":")?;
                let pattern = project(self, Projection::Field(key.clone()))?;
                fields.push((key, pattern));
                if self.current().0 != "⟩"
                    && !self.eat("∥")
                    && self.tokens.get(self.pos + 1).is_none_or(|t| t.0 != ":")
                {
                    self.expect("∥")?;
                }
            }
            return Ok(Pattern::Record(fields));
        }
        if self.eat("(") {
            if self.eat(")") {
                return Ok(Pattern::Unit);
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
                let inner = self.match_pattern(subject, bindings, depth + 1)?;
                self.expect(")")?;
                return Ok(inner);
            }
            let mut items = Vec::new();
            while !self.eat(")") {
                items.push(project(self, Projection::Field(items.len().to_string()))?);
                if !self.eat(",") {
                    self.expect(")")?;
                    break;
                }
            }
            return Ok(Pattern::Tuple(items));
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
                    let field = match &constructor {
                        Some(ctor) => Projection::Payload(ctor.clone(), items.len()),
                        None => Projection::SumPayload(sum.expect("known sum constructor")),
                    };
                    items.push(project(self, field)?);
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
                Some(ctor) => Pattern::Case(ctor, items),
                None => Pattern::Sum(sum.expect("known sum constructor"), items),
            });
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
            return Ok(Pattern::Int(lo, hi));
        }
        if self.eat("_") {
            return Ok(Pattern::Any);
        }
        if self.eat("true") || self.eat("false") {
            return Ok(Pattern::Bool(name == "true"));
        }
        if name.starts_with(char::is_uppercase) || crate::names::keywords().any(|word| word == name)
        {
            return Err(format!("line {line}: expected a pattern, got '{name}'"));
        }
        let name = self.name()?;
        if !bindings.insert(name) {
            return Err(format!("line {line}: repeated pattern binder '{name}'"));
        }
        self.options.remove(name);
        self.names.insert(name, subject);
        Ok(Pattern::Any)
    }
}
