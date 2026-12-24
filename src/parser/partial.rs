//! Partial calls of the built-in functions that have syntax of their own, such
//! as `map(double)`. Like `add(1)`, each is a function that waits for the rest
//! of its arguments (bn-sx1vw). Other built-in functions need nothing special.
use super::{Actual, Callee, Operand, Parser};
use crate::SourceSpan;
use crate::composite::scalars::{Block, ScalarOp, Sum};

/// How many arguments one of these functions takes.
pub(super) fn arity(name: &str) -> usize {
    match name {
        "where" | "tryFold" => 3,
        "streamFrom" | "cancelStream" => 1,
        _ => 2,
    }
}

/// The function that `map` and its relatives call.
#[derive(Clone, Copy)]
pub(super) enum Callback<'a> {
    Value(Operand),
    Constructor(&'a str),
}

/// The arguments between the parentheses of a call.
pub(super) enum Leading {
    All(Vec<Actual>),
    /// Some are missing, so the call is a function.
    Partial(Operand),
}

impl<'a> Parser<'a> {
    pub(super) fn is_special(&self, name: &str) -> bool {
        self.scalars.is_some()
            && !self.defs.contains_key(name)
            && (matches!(name, "where" | "quotient" | "quotientResult")
                || !matches!(name, "None" | "none") && self.is_special_sum_call(name)
                || self.is_stream_call(name))
    }

    /// Read `(a, b)` after `name`, which stands at `start`.
    pub(super) fn leading_arguments(
        &mut self,
        name: &'a str,
        start: usize,
    ) -> Result<Leading, String> {
        self.expect("(")?;
        let mut args = vec![];
        loop {
            let at = self.token_span(self.pos);
            args.push((self.pipeline()?, at));
            if args.len() == arity(name) {
                self.expect(")")?;
                return Ok(Leading::All(args));
            }
            if self.eat(")") {
                let function = self.function(Callee::Named(name), args, self.token_span(start));
                return Ok(Leading::Partial(function));
            }
            self.expect(",")?;
        }
    }

    pub(super) fn where_call(
        &mut self,
        args: Vec<Actual>,
        site: SourceSpan,
    ) -> Result<Operand, String> {
        let [(condition, _), (yes, _), (no, _)] = args.try_into().ok().expect("three arguments");
        let end = self.graph.nodes.len();
        let arms = [yes.slot(site.line)?, no.slot(site.line)?].map(|result| Block {
            steps: end..end,
            result,
        });
        self.scalar(condition, ScalarOp::Select { arms, lazy: false }, site)
    }

    pub(super) fn quotient_call(
        &mut self,
        name: &str,
        args: Vec<Actual>,
        site: SourceSpan,
    ) -> Result<Operand, String> {
        let [(left, _), (right, _)] = args.try_into().ok().expect("two arguments");
        let op = ScalarOp::quotient(right.slot(site.line)?, name == "quotientResult");
        self.scalar(left, op, site)
    }

    pub(super) fn get_or(
        &mut self,
        value: Operand,
        fallback: Operand,
        site: SourceSpan,
    ) -> Result<Operand, String> {
        let fallback = self.scalar_value(fallback, &site)?.slot(site.line)?;
        self.scalar(value, ScalarOp::Sum(Sum::GetOr(fallback)), site)
    }

    /// Call one of these functions once all of its arguments are known.
    pub(super) fn invoke_special(
        &mut self,
        name: &'a str,
        mut args: Vec<Actual>,
        site: SourceSpan,
        start: usize,
    ) -> Result<Operand, String> {
        match name {
            "where" => return self.where_call(args, site),
            "quotient" | "quotientResult" => return self.quotient_call(name, args, site),
            _ => {}
        }
        let input = args.pop().expect("a last argument").0;
        let mut args = args.into_iter();
        let first = args.next();
        if self.is_stream_call(name) {
            let (callback, bound) = match first {
                Some((value @ Operand::Function(_), at)) => (Some((value, start, at)), None),
                Some((value, at)) => (None, Some(value.slot(at.line)?)),
                None => (None, None),
            };
            return self.stream_value(name, callback, bound, input, site);
        }
        let (first, at) = first.expect("a first argument");
        if name == "getOr" {
            let value = self.scalar_value(first, &at)?;
            return self.get_or(value, input, site);
        }
        let seed = args
            .next()
            .map(|(seed, at)| self.scalar_value(seed, &at))
            .transpose()?;
        self.sum_callback_value(name, (Callback::Value(first), start, at), seed, input, site)
    }
}
