//! Helpers that are compiled once and called, because a program that expands
//! each of their calls would be too large (bn-26i5m).
//!
//! A program that fits is expanded as always. If one does not, the parser says
//! which helpers it copied most, `Plan::parse_mode` marks some of them, and the
//! program is lowered again with calls in place of those copies. So the choice
//! depends only on the source, and only programs that were refused change.
use super::{Actual, MAX_EXPANDED_NODES, MAX_EXPANSIONS, Operand, Parameter, Parser};
use crate::SourceSpan;
use crate::composite::scalars::{Repetition, ScalarOp, recursion, symbolic};
use std::{collections::BTreeMap, sync::Arc};

/// The helpers to call, by linked name.
#[derive(Default)]
pub(crate) struct Called {
    pub functions: BTreeMap<String, Arc<recursion::Function>>,
    /// The same for calls with an I64, of helpers that take either type. The
    /// type check finds out which calls those are.
    pub sized: BTreeMap<String, Arc<recursion::Function>>,
    /// Whether the program has an I64 anywhere. If not, signatures mean what
    /// they say.
    pub mentions_sized: bool,
}

/// Why a program was not lowered.
pub(crate) struct Error {
    pub message: String,
    /// Helpers to call instead of expanding them, if it was too large.
    pub call: Vec<String>,
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self {
            message,
            call: vec![],
        }
    }
}

/// The expanded copies of one helper.
#[derive(Default)]
pub(super) struct Copies {
    count: usize,
    /// Calls in the largest copy, with the call of the helper itself.
    size: usize,
    /// Whether some copy has a step that a called function cannot have.
    uncallable: bool,
}

impl Copies {
    /// Calls that one copy would save.
    fn repeated(&self) -> usize {
        self.count.saturating_sub(1) * self.size
    }
}

/// A called function has no provider and no scheduler. Recursive functions
/// have the same rule. That a countdown ends is often known only from the
/// arguments of a call, so it stays there.
pub(super) fn uncallable(op: &ScalarOp) -> bool {
    op.effect().is_some()
        || matches!(
            op,
            ScalarOp::Stream(_) | ScalarOp::Bracket(_) | ScalarOp::BracketOutcome
        )
        || matches!(op, ScalarOp::Repeat(repeat) if repeat.kind == Repetition::LoopDecreasing)
}

impl<'a> Parser<'a> {
    pub(super) fn count_copy(&mut self, name: &'a str, before: (usize, usize)) {
        let copies = self.copies.entry(name).or_default();
        copies.count += 1;
        copies.size = copies.size.max(self.expansions - before.0 + 1);
        copies.uncallable |= self.uncallable != before.1;
    }

    /// Whether the signature alone gives the types of a call.
    fn concrete(&self, name: &str) -> bool {
        self.linked_types
            .and_then(|types| types.helpers.get(name))
            .is_some_and(|helper| helper.is_concrete())
    }

    fn is_full(&self) -> bool {
        let nodes = self.graph.nodes.len();
        self.expansions >= MAX_EXPANSIONS
            || nodes >= MAX_EXPANDED_NODES
            // Tests have smaller budgets.
            || self.integration_calls_left.is_some_and(|left| {
                left == 0 || nodes >= crate::testing::MAX_NODES
            })
    }

    pub(super) fn too_large(&self, message: String) -> Error {
        let mut call = vec![];
        if self.is_full() && self.scalars.is_some() {
            let callable = self
                .copies
                .iter()
                .filter(|(name, copies)| !copies.uncallable && self.concrete(name));
            let mut found: Vec<_> = callable
                .map(|(&name, copies)| (copies.repeated(), copies.size, name))
                .filter(|&(repeated, ..)| repeated > 0)
                .collect();
            let most = found.iter().map(|found| found.0).max().unwrap_or(0);
            // Of helpers that save about as much, call the outer ones: they
            // run less often than those inside them.
            found.sort_by_key(|&(repeated, size, _)| {
                std::cmp::Reverse((2 * repeated >= most, size))
            });
            // Few calls are best, but a program must not take many attempts.
            let known = self.called.map_or(0, |called| called.functions.len());
            let names = found.into_iter().map(|(.., name)| name.to_owned());
            call = names.take(known.max(1)).collect();
        }
        Error { message, call }
    }

    /// Which helper makes the program too large, for the message.
    pub(super) fn most_expanded(&self) -> String {
        let most = self
            .copies
            .iter()
            .max_by_key(|(_, copies)| copies.repeated());
        let Some((name, copies)) = most.filter(|(_, copies)| copies.count > 1) else {
            return String::new();
        };
        let each = match copies.size {
            1 => String::new(),
            size => format!(", {size} calls each time"),
        };
        let untyped = self.linked_types.is_some_and(|types| {
            let library = types.owners.get(*name);
            !types.helpers.contains_key(*name)
                && library.is_none_or(|file| !crate::modules::in_library(file))
        });
        let advice = if untyped {
            "; with a signature it could be compiled once"
        } else {
            ""
        };
        format!(
            "; '{name}' was expanded {} times{each}{advice}",
            copies.count
        )
    }

    /// Whether an I64 may stand for each Int in the signature.
    pub(super) fn takes_either(&self, helper: &symbolic::Helper) -> bool {
        helper.either && self.called.is_some_and(|called| called.mentions_sized)
    }

    /// Compare the arguments with the signature, then call the function.
    pub(super) fn call_function(
        &mut self,
        name: &str,
        callee: recursion::Callee,
        args: Vec<Actual>,
        site: SourceSpan,
    ) -> Result<Operand, String> {
        let helper = &self.linked_types.unwrap().helpers[name];
        let either = self.takes_either(helper).then(|| {
            self.helper_starts.push(self.graph.nodes.len());
            self.helper_starts.len() - 1
        });
        let operands = args
            .into_iter()
            .zip(&helper.arguments)
            .enumerate()
            .map(|(index, ((arg, span), ty))| {
                let value = self.scalar_value(arg, &span)?;
                let boundary = either.map(|call| helper.either_boundary(call, Some(index)));
                let op = ScalarOp::Ascribe(ty.text.clone(), boundary);
                self.scalar(value, op, span.clone())?.slot(span.line)
            })
            .collect::<Result<_, String>>()?;
        self.scalar(Operand::Slot(0), ScalarOp::Recurse(callee, operands), site)
    }

    /// Call a helper that would otherwise be expanded here.
    pub(super) fn call_once(
        &mut self,
        name: &str,
        function: &Arc<recursion::Function>,
        args: Vec<Actual>,
        site: SourceSpan,
    ) -> Result<Operand, String> {
        debug_assert!(!function.recursive);
        let mut callee = function.callee();
        if self.takes_either(&self.linked_types.unwrap().helpers[name]) {
            callee.either = Some(name.into());
        }
        if !self.first_calls.contains_key(name) {
            let mut lines = vec![site.line];
            lines.extend(self.call_lines());
            self.first_calls.insert(name.into(), lines);
        }
        // An expanded call compares its arguments at the place of the call.
        let args = args.into_iter().map(|(arg, _)| (arg, site.clone()));
        self.call_function(name, callee, args.collect(), site.clone())
    }

    /// Move to the body of a function that is not the last one, with its
    /// parameters as `program` reads them.
    #[allow(clippy::type_complexity)]
    pub(super) fn function_entry(
        &mut self,
        name: &'a str,
    ) -> Result<(&'a str, Option<Parameter<'a>>, Vec<Parameter<'a>>, usize), String> {
        let definition = self
            .defs
            .get(name)
            .ok_or_else(|| format!("missing definition of {name}"))?;
        let mut parameters = definition.parameters.clone().unwrap_or_default();
        let last = parameters.pop();
        self.pos = definition.body;
        let header = self.tokens[definition.contracts.start - 1].1;
        Ok((name, last, parameters, header))
    }
}
