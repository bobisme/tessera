//! The search behind `std.regex`.
use super::Scalar;
use super::integer::Integer;
use regex::Regex;
use std::{cell::RefCell, collections::HashMap};

/// Programs use the same few patterns on many texts.
const KEPT: usize = 64;

thread_local! {
    static COMPILED: RefCell<HashMap<Box<str>, Regex>> = RefCell::default();
}

fn compiled(pattern: &str) -> Result<Regex, String> {
    COMPILED.with_borrow_mut(|known| {
        if let Some(regex) = known.get(pattern) {
            return Ok(regex.clone());
        }
        let regex = Regex::new(pattern).map_err(|error| {
            // The full message draws the pattern over several lines.
            let error = error.to_string();
            let reason = error.lines().last().unwrap_or_default();
            let reason = reason.trim_start_matches("error: ");
            format!("invalid regular expression {pattern:?}: {reason}")
        })?;
        if known.len() == KEPT {
            known.clear();
        }
        known.insert(pattern.into(), regex.clone());
        Ok(regex)
    })
}

/// The byte span of each match and of its groups. A limit of 0 finds all.
pub(super) fn spans(pattern: &str, text: &str, limit: &Integer) -> Result<Scalar, String> {
    let regex = compiled(pattern)?;
    // A larger number is above any count, so it finds all as well.
    let limit = match limit.word_or_error().map(usize::try_from) {
        Ok(Ok(limit @ 1..)) => limit,
        _ => usize::MAX,
    };
    let span = |found: Option<regex::Match>| {
        Scalar::Option(found.map(|found| {
            let ends = [found.start(), found.end()].map(|at| Scalar::int(at as i64));
            Scalar::Tuple(ends.into()).into()
        }))
    };
    let matches = regex.captures_iter(text).take(limit);
    Ok(Scalar::Seq(
        matches
            .map(|found| Scalar::Seq(found.iter().map(span).collect()))
            .collect(),
    ))
}
