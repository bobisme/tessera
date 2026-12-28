//! Several independent errors of one file in one report (bn-2qphe).
//!
//! The first error is the one that stops a run, with the same text as if it
//! were alone. The others follow in source order, each on a line of its own
//! that starts with its place, and lines that belong to an error are indented.
//! An error that can follow from an earlier one is left out, so a name that a
//! broken declaration or import would have bound is never called unknown.
//! Nothing here runs for a file without errors.
use super::{Fragment, Module, Selection, imports, syntax::parse_code};
use crate::language::Language;
use crate::source::{self, Kind};
use std::{collections::BTreeSet, path::Path};

/// How many errors a report shows. It counts the rest.
pub const SHOWN: usize = 20;
/// A file with more broken declarations than this is not searched further.
const SEARCHED: usize = 100;

const FORMATTER: &str = "`tessera fmt` adds ";

/// Where an error is: its file as written, then its one-based line and column.
/// The column is 0 for errors that only know their line.
pub fn place(error: &str) -> Option<(&str, usize, usize)> {
    let numbers = |text: &str| {
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        text[..digits].parse::<usize>().ok().map(|n| (n, digits))
    };
    let first = error.lines().next()?;
    let (at, line) = first
        .match_indices(':')
        .find_map(|(at, _)| {
            let rest = &first[at + 1..];
            let rest = rest.strip_prefix("line ").unwrap_or(rest);
            let (line, digits) = numbers(rest)?;
            rest[digits..]
                .starts_with([':', ','])
                .then(|| (at, (line, &rest[digits..])))
        })
        .filter(|(at, _)| *at > 0)?;
    let (line, rest) = line;
    let column = rest.strip_prefix(':').and_then(numbers);
    let column = column.map_or(0, |(column, _)| column);
    Some((&first[..at], line, column))
}

/// The errors of a report, one by one, and its closing lines.
pub fn separate(report: &str) -> (Vec<String>, Vec<String>) {
    let mut errors: Vec<String> = vec![];
    let mut closing = vec![];
    for line in report.split('\n') {
        let own =
            line.starts_with(FORMATTER) || line.starts_with("and ") && line.contains(" more error");
        if own && !errors.is_empty() {
            closing.push(line.to_owned());
        } else if !errors.is_empty() && (line.starts_with(' ') || place(line).is_none()) {
            let last = errors.last_mut().unwrap();
            last.push('\n');
            last.push_str(line);
        } else {
            errors.push(line.to_owned());
        }
    }
    (errors, closing)
}

/// Put `others` below `first`, in source order and without repetition, and
/// `closing` at the end if there is more than one.
pub fn report(first: String, others: Vec<String>, closing: Option<String>) -> String {
    let closing = closing.filter(|_| !others.is_empty());
    list(first, others, false, closing)
}

fn list(first: String, mut others: Vec<String>, unsearched: bool, last: Option<String>) -> String {
    let line = |error: &String| place(error).map_or((0, 0), |(_, line, column)| (line, column));
    others.sort_by_key(line);
    let mut seen = BTreeSet::from([first.clone()]);
    others.retain(|error| seen.insert(error.clone()));
    let hidden = (others.len() + 1).saturating_sub(SHOWN);
    others.truncate(SHOWN - 1);
    let mut lines = vec![first];
    lines.append(&mut others);
    if hidden > 0 {
        let least = if unsearched { "at least " } else { "" };
        let s = if hidden == 1 { "" } else { "s" };
        lines.push(format!("and {least}{hidden} more error{s}"));
    }
    lines.extend(last);
    lines.join("\n")
}

/// The errors found so far while a file is resolved.
#[derive(Default)]
pub(super) struct Errors {
    found: Vec<String>,
    /// How many were met, also those that were not reported again.
    met: usize,
    /// Names that were reported.
    reported: BTreeSet<String>,
    /// Names whose declaration or import is broken.
    unsure: BTreeSet<String>,
    /// Whether any name can come from a broken `use m (*)`.
    open: bool,
    /// Unknown names that the standard library exports.
    importable: BTreeSet<String>,
    unsearched: bool,
}

impl Errors {
    pub fn is_empty(&self) -> bool {
        self.found.is_empty()
    }

    pub fn count(&self) -> usize {
        self.met
    }

    pub fn push(&mut self, error: impl Into<String>) {
        self.met += 1;
        self.found.push(error.into());
    }

    /// An error about a name, or about a member such as `seq.other`. Each is
    /// reported once.
    pub fn name(&mut self, path: &[Fragment], error: String) {
        self.met += 1;
        let name = &path[0].text;
        let unknown = error.contains(&format!(": unknown name '{name}'"));
        if self.unsure.contains(name) || self.open && unknown {
            return;
        }
        let parts = if unknown { &path[..1] } else { path };
        let parts: Vec<_> = parts.iter().map(|part| part.text.as_str()).collect();
        if !self.reported.insert(parts.join(".")) {
            return;
        }
        if error.contains("; import it with 'use std.") {
            self.importable.insert(name.clone());
        }
        self.found.push(error);
    }

    /// Nothing is known about the names that this import binds.
    pub fn unbound(&mut self, import: &super::Import) {
        match &import.selection {
            Selection::All => self.open = true,
            _ => {
                let names = imports::bound(&import.selection, &import.path);
                self.unsure.extend(names.map(|name| name.text.clone()));
            }
        }
    }

    /// The report about the file with this text.
    pub fn finish(mut self, text: &str, language: Language) -> String {
        let first = self.found.remove(0);
        if self.found.is_empty() {
            return first;
        }
        let formatter = self.formatter(text, language);
        list(first, self.found, self.unsearched, formatter)
    }

    /// The errors about the file with this text, one by one, and what
    /// `tessera fmt` would add.
    pub fn parts(self, text: &str, language: Language) -> (Vec<String>, Option<String>) {
        let formatter = self.formatter(text, language);
        (self.found, formatter)
    }

    /// Whether `tessera fmt` would add imports that are missing.
    fn formatter(&self, text: &str, language: Language) -> Option<String> {
        if self.importable.is_empty() || crate::format::format_file(text, language).is_err() {
            return None;
        }
        let added = imports::added(text, language);
        let added: Vec<_> = self.importable.intersection(&added).collect();
        match added.as_slice() {
            [] => None,
            all if all.len() == self.importable.len() => {
                Some(format!("{FORMATTER}the missing imports"))
            }
            some => {
                let some: Vec<_> = some.iter().map(|name| format!("'{name}'")).collect();
                Some(format!("{FORMATTER}the imports of {}", some.join(", ")))
            }
        }
    }

    /// Parse a file that has a syntax error again without the declaration that
    /// has it, until the rest parses. Returns the rest and its text.
    pub fn recover(
        &mut self,
        file: &Path,
        text: &str,
        edition: &str,
        first: String,
    ) -> Option<(Module, String)> {
        let mut text = text.to_owned();
        let mut error = first;
        loop {
            self.push(format!("{error} (edition {edition})"));
            let prefix = format!("{}:", file.display());
            let line = place(&error)
                .filter(|_| error.starts_with(&prefix))
                .and_then(|(_, line, _)| line.checked_sub(1));
            text = self.without(&text, line?)?;
            if self.found.len() > SEARCHED {
                self.unsearched = true;
                return None;
            }
            match parse_code(file, &text, edition) {
                Ok(module) => return Some((module, text)),
                Err(next) => error = next,
            }
        }
    }

    /// Blank the declaration around `line`. None if there is none.
    fn without(&mut self, text: &str, line: usize) -> Option<String> {
        let tokens = source::scan(text).tokens;
        // The first token of each declaration. Documentation belongs to the
        // declaration below it, and a closing bracket to the one above.
        let mut starts = vec![];
        let mut documented = false;
        let mut row = None;
        for (index, token) in tokens.iter().enumerate() {
            let leads = row != Some(token.line);
            row = Some(token.line);
            if !leads || token.column > 0 || token.kind == Kind::Comment {
                continue;
            }
            let closes = matches!(&text[token.span.clone()], ")" | "]" | "⟩");
            if !documented && !closes {
                starts.push(index);
            }
            documented = token.kind == Kind::Doc;
        }
        let after = starts.partition_point(|&start| tokens[start].line <= line);
        let start = starts[after.checked_sub(1)?];
        let end = starts.get(after).copied().unwrap_or(tokens.len());
        let mut lines = tokens[start].line..tokens.get(end).map_or(usize::MAX, |token| token.line);
        let code = (start..end).find(|&at| !matches!(tokens[at].kind, Kind::Doc | Kind::Comment));
        if code.is_none_or(|code| line < tokens[code].line) {
            // Only the documentation is wrong.
            lines.end = line + 1;
        } else {
            let words = tokens[code?..end].iter();
            let words = words.map(|token| (token.kind, &text[token.span.clone()]));
            let mut names = words.filter(|(kind, word)| {
                *kind == Kind::Name && !matches!(*word, "pub" | "opaque" | "use" | "as")
            });
            let first = names.next().map(|(_, name)| name);
            let whole = first == Some("type") || text[tokens[code?].span.clone()] == *"use" || {
                let next = tokens.get(code? + 1);
                next.is_some_and(|next| text[next.span.clone()] == *"use")
            };
            self.unsure.extend(first.map(str::to_owned));
            if whole {
                self.unsure.extend(names.map(|(_, name)| name.to_owned()));
            }
        }
        let mut blanked = false;
        let kept = text.split('\n').enumerate().map(|(at, content)| {
            if lines.contains(&at) {
                blanked |= !content.trim().is_empty();
                ""
            } else {
                content
            }
        });
        let kept = kept.collect::<Vec<_>>().join("\n");
        blanked.then_some(kept)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places() {
        for (error, expected) in [
            ("a/b.tes:3:14: unknown", Some(("a/b.tes", 3, 14))),
            ("b.tes:line 7: add", Some(("b.tes", 7, 0))),
            ("b.tes:line 7, byte 3: add", Some(("b.tes", 7, 0))),
            ("b.tes:7: f: no", Some(("b.tes", 7, 0))),
            (
                "tessera-std:/0.1.0/1/a.tes:3:4: x",
                Some(("tessera-std:/0.1.0/1/a.tes", 3, 4)),
            ),
            ("line 3: x", None),
            ("expected 1: 2", None),
        ] {
            assert_eq!(place(error), expected, "{error}");
        }
    }

    #[test]
    fn a_report_can_be_separated() {
        let errors: Vec<_> = (1..=30).map(|n| format!("a.tes:{n}:1: x\n  y")).collect();
        let text = report(errors[4].clone(), errors.clone(), None);
        let (separate, closing) = separate(&text);
        assert_eq!(separate.len(), SHOWN);
        assert_eq!(separate[0], errors[4]);
        assert_eq!(separate[1], errors[0]);
        assert_eq!(separate[5], errors[5]);
        assert_eq!(closing, ["and 10 more errors"]);
    }
}
