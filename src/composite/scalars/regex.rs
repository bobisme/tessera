//! The search behind `std.regex`. It depends only on the `regex` crate, so that
//! native programs can compile the same file (bn-yz57o).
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

/// Start and end in bytes, or `None` for a group that took no part.
pub(super) type Span = Option<[usize; 2]>;

/// Calls `found` with the spans of each match: its own, then those of its
/// groups. A limit of 0 finds all.
pub(super) fn search(
    pattern: &str,
    text: &str,
    limit: usize,
    mut found: impl FnMut(&mut dyn ExactSizeIterator<Item = Span>),
) -> Result<(), String> {
    let regex = compiled(pattern)?;
    let limit = if limit == 0 { usize::MAX } else { limit };
    for one in regex.captures_iter(text).take(limit) {
        let mut spans = one.iter().map(|it| it.map(|at| [at.start(), at.end()]));
        found(&mut spans);
    }
    Ok(())
}
