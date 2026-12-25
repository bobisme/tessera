//! `test --examples`: call one function on each example and compare the results.
use crate::{
    ExecutionFailure,
    composite::scalars::examples::Mismatch,
    modules::{EffectBindings, EffectGrants, Linked, StreamProvider},
};
use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeSet, fmt};

pub struct Example {
    name: Option<String>,
    input: Value,
    output: Value,
}

impl Example {
    /// The arguments, if `input` has the form of them.
    pub(super) fn arguments(&self, one: bool) -> Option<&[Value]> {
        match &self.input {
            input if one => Some(std::slice::from_ref(input)),
            Value::Array(args) => Some(args),
            _ => None,
        }
    }
}

/// Read a list of `{"input": …, "output": …, "name": …}`.
pub fn read(text: &str) -> Result<Vec<Example>, String> {
    const FORM: &str = r#"expected a JSON list of {"input": …, "output": …}"#;
    let items: Vec<Value> = serde_json::from_str(text).map_err(|e| format!("{FORM}: {e}"))?;
    if items.is_empty() {
        return Err("the list has no examples".into());
    }
    let read = |(i, item): (usize, Value)| {
        let number = i + 1;
        let Value::Object(mut fields) = item else {
            return Err(format!("example {number} is not an object; {FORM}"));
        };
        let taken = ["input", "output"].map(|key| fields.remove(key));
        let name = fields.remove("name");
        let [Some(input), Some(output)] = taken else {
            let missing = if taken[0].is_none() {
                "input"
            } else {
                "output"
            };
            let mut message = format!("example {number} has no \"{missing}\"");
            if !fields.is_empty() {
                let others: Vec<_> = fields.keys().map(|key| format!("{key:?}")).collect();
                message += &format!("; unknown: {}", others.join(", "));
            }
            return Err(message);
        };
        let name = match name {
            None | Some(Value::Null) => None,
            Some(Value::String(name)) => Some(name),
            Some(_) => return Err(format!("the name of example {number} is not a text")),
        };
        Ok(Example {
            name,
            input,
            output,
        })
    };
    items.into_iter().enumerate().map(read).collect()
}

#[derive(Serialize)]
pub struct Report {
    pub suite: &'static str,
    pub function: String,
    pub passed: usize,
    pub failed: usize,
    pub failures: Vec<Failed>,
    /// Warnings of all runs, each once.
    #[serde(skip)]
    pub warnings: BTreeSet<String>,
}

#[derive(Serialize)]
pub struct Failed {
    /// The position in the list, from 1.
    pub example: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(flatten)]
    pub reason: Reason,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum Reason {
    /// Texts whose line `line` is the first that differs.
    Text {
        line: usize,
        /// The first character that differs, from 1, if the line is long.
        #[serde(skip_serializing_if = "Option::is_none")]
        character: Option<usize>,
        lines: Vec<Line>,
    },
    /// The texts are equal but for the number of newlines at the end.
    FinalNewline { expected: usize, got: usize },
    TrailingSpaces {
        line: usize,
        expected: String,
        got: String,
    },
    /// Only the carriage returns before newlines differ.
    LineEndings { line: usize, carriage_return: Side },
    Value {
        expected: Value,
        got: Value,
        /// Where the values first differ, such as `[2].name`.
        at: String,
    },
    /// The run stopped, or returned an `Err`.
    Failure {
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        failure: Option<Box<ExecutionFailure>>,
    },
    /// The example does not have the type of the result.
    Example { message: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Both,
    Expected,
    Got,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Line {
    pub of: Side,
    pub number: usize,
    /// None after the last line.
    pub text: Option<String>,
}

/// Run every example. The program is compiled once.
pub fn run(linked: &Linked, examples: &[Example]) -> Result<Report, ExecutionFailure> {
    let plan = linked.scalar_plan()?;
    plan.check_disclosure(false)?;
    if let Some(refusal) = plan.example_refusal() {
        return Err(ExecutionFailure::unsupported_target(
            "test",
            "--examples",
            refusal,
        ));
    }
    // An example is a call of a pure function, so nothing is granted.
    let grants = EffectGrants::default();
    let mut provider = StreamProvider::new(None::<std::io::Stdout>);
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    plan.preflight(&bindings)?;
    let one = plan.scalar_plan().parameter_count() == 1;
    let mut report = Report {
        suite: "examples",
        function: linked.entry_name.clone().unwrap_or_else(|| "main".into()),
        passed: 0,
        failed: 0,
        failures: vec![],
        warnings: BTreeSet::new(),
    };
    for (i, example) in examples.iter().enumerate() {
        let Some(args) = example.arguments(one) else {
            let message = "input must be the list of arguments".into();
            report.fail(i, example, Reason::Example { message });
            continue;
        };
        let reason = match plan.run_example(args, &example.output, &mut bindings) {
            Ok((mismatch, warnings)) => {
                let warnings = warnings.iter().map(|warning| plan.warning(warning));
                report.warnings.extend(warnings);
                mismatch.map(Reason::from)
            }
            Err(failure) => Some(Reason::Failure {
                message: placed(&failure),
                failure: Some(Box::new(failure)),
            }),
        };
        match reason {
            Some(reason) => report.fail(i, example, reason),
            None => report.passed += 1,
        }
    }
    Ok(report)
}

/// The message of a failure with the line it came from.
pub fn placed(failure: &ExecutionFailure) -> String {
    let place = failure
        .declaration
        .as_ref()
        .and_then(|span| Some(format!("{}:{}: ", span.file.as_ref()?.display(), span.line)));
    format!("{}{failure}", place.unwrap_or_default())
}

impl Report {
    fn fail(&mut self, index: usize, example: &Example, reason: Reason) {
        self.failed += 1;
        self.failures.push(Failed {
            example: index + 1,
            name: example.name.clone(),
            reason,
        });
    }
}

impl From<Mismatch> for Reason {
    fn from(mismatch: Mismatch) -> Self {
        match mismatch {
            Mismatch::Text { expected, got } => texts(&expected, &got),
            Mismatch::Value { expected, got } => {
                let mut at = String::new();
                difference(&expected, &got, &mut at);
                Self::Value { expected, got, at }
            }
            Mismatch::Returned(message) => Self::Failure {
                message,
                failure: None,
            },
            Mismatch::Example(why) => Self::Example {
                message: format!("output: {why}"),
            },
        }
    }
}

/// Extend `at` to the first part that differs, and return both sides of it.
fn difference<'a>(a: &'a Value, b: &'a Value, at: &mut String) -> (&'a Value, &'a Value) {
    match (a, b) {
        (Value::Array(x), Value::Array(y)) => {
            if let Some(i) = x.iter().zip(y).position(|(x, y)| x != y) {
                *at += &format!("[{i}]");
                return difference(&x[i], &y[i], at);
            }
        }
        (Value::Object(x), Value::Object(y)) => {
            let part = x.iter().find_map(|(key, x)| {
                let y = y.get(key)?;
                (x != y).then_some((key, x, y))
            });
            if let Some((key, x, y)) = part {
                *at += &format!(".{key}");
                return difference(x, y, at);
            }
        }
        _ => {}
    }
    (a, b)
}

/// Lines shown before and after the ones that differ.
const AROUND: usize = 2;
/// Lines shown of each text from the first that differs.
const DIFFERING: usize = 3;
/// Characters shown of one line.
const WIDTH: usize = 200;

/// The lines of a text. A newline at the end starts no further line.
fn lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<_> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

fn texts(expected: &str, got: &str) -> Reason {
    let bare = [expected, got].map(|text| text.trim_end_matches('\n'));
    if bare[0] == bare[1] {
        return Reason::FinalNewline {
            expected: expected.len() - bare[0].len(),
            got: got.len() - bare[1].len(),
        };
    }
    let (a, b) = (lines(expected), lines(got));
    let first = (0..).find(|&i| a.get(i) != b.get(i)).unwrap_or(0);
    let trimmed = |line: &str| line.trim_end().len();
    if a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| a.trim_end() == b.trim_end()) {
        let endings = |line: &str| line.strip_suffix('\r').unwrap_or(line).len();
        return if a.iter().zip(&b).all(|(a, b)| endings(a) == endings(b)) {
            Reason::LineEndings {
                line: first + 1,
                carriage_return: if a[first].ends_with('\r') {
                    Side::Expected
                } else {
                    Side::Got
                },
            }
        } else {
            // The end of the line is enough.
            let end = |line: &str| {
                let from = line[..trimmed(line)].char_indices().rev().nth(40);
                line[from.map_or(0, |(at, _)| at)..].to_owned()
            };
            Reason::TrailingSpaces {
                line: first + 1,
                expected: end(a[first]),
                got: end(b[first]),
            }
        };
    }
    // The first later line where both agree again, if it is near.
    let next = (first + 1..=first + DIFFERING).find(|&i| i < a.len() && a.get(i) == b.get(i));
    let end = next.unwrap_or(first + DIFFERING).min(a.len().max(b.len()));
    let column = match (a.get(first), b.get(first)) {
        (Some(a), Some(b)) => a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count(),
        _ => 0,
    };
    let cut = |line: &str, near: usize| {
        let length = line.chars().count();
        if length <= WIDTH {
            return line.to_owned();
        }
        let start = near.saturating_sub(WIDTH / 3).min(length - WIDTH);
        let part: String = line.chars().skip(start).take(WIDTH).collect();
        let before = if start > 0 { "…" } else { "" };
        let after = if start + WIDTH < length { "…" } else { "" };
        format!("{before}{part}{after}")
    };
    let mut shown = vec![];
    let both = |range: std::ops::Range<usize>, shown: &mut Vec<Line>| {
        shown.extend(range.map(|i| Line {
            of: Side::Both,
            number: i + 1,
            text: Some(cut(a[i], 0)),
        }));
    };
    both(first.saturating_sub(AROUND)..first, &mut shown);
    for (of, lines) in [(Side::Expected, &a), (Side::Got, &b)] {
        // If the other text goes on, one entry says that this one has ended.
        for i in first..end.min(lines.len().max(first) + 1) {
            shown.push(Line {
                of,
                number: i + 1,
                text: lines
                    .get(i)
                    .map(|line| cut(line, if i == first { column } else { 0 })),
            });
        }
    }
    if let Some(next) = next {
        let same = (next..a.len().min(next + AROUND)).take_while(|&i| a.get(i) == b.get(i));
        both(next..next + same.count(), &mut shown);
    }
    let long = |line: Option<&&str>| line.is_some_and(|line| line.chars().count() > WIDTH);
    Reason::Text {
        line: first + 1,
        character: (long(a.get(first)) || long(b.get(first))).then_some(column + 1),
        lines: shown,
    }
}

/// Characters shown of one value.
const VALUE: usize = 400;

fn short(value: &Value) -> String {
    let text = value.to_string();
    match text.char_indices().nth(VALUE) {
        Some((end, _)) => format!("{}… ({} characters)", &text[..end], text.chars().count()),
        None => text,
    }
}

/// Whether a line looks like another one unless it is quoted.
pub fn unclear(line: &str) -> bool {
    line.ends_with(' ')
        || line
            .chars()
            .any(|c| c != ' ' && (c.is_control() || c.is_whitespace()))
}

/// The lines below `FAIL`, indented by two spaces.
impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text {
                line,
                character,
                lines,
            } => {
                write!(f, "  line {line} differs")?;
                if let Some(character) = character {
                    write!(f, " at character {character}")?;
                }
                f.write_str(":")?;
                let width = lines.iter().map(|line| line.number).max().unwrap_or(0);
                let width = width.to_string().len();
                let quote = lines
                    .iter()
                    .filter(|line| line.of != Side::Both)
                    .any(|line| line.text.as_deref().is_some_and(unclear));
                for line in lines {
                    let of = match line.of {
                        Side::Both => "",
                        Side::Expected => "expected",
                        Side::Got => "got",
                    };
                    write!(f, "\n    {of:8} {:width$} | ", line.number)?;
                    match &line.text {
                        None => f.write_str("(the text has ended)")?,
                        Some(text) if quote => write!(f, "{text:?}")?,
                        Some(text) => f.write_str(text)?,
                    }
                }
                Ok(())
            }
            Self::FinalNewline { expected, got } => {
                let count = |n: &usize| match n {
                    0 => "no newline".to_owned(),
                    1 => "one newline".to_owned(),
                    n => format!("{n} newlines"),
                };
                let (expected, got) = (count(expected), count(got));
                write!(
                    f,
                    "  only the end differs: expected {expected} there, got {got}"
                )
            }
            Self::TrailingSpaces {
                line,
                expected,
                got,
            } => write!(
                f,
                "  only spaces at the ends of lines differ, first in line {line}:\n    expected {expected:?}\n    got      {got:?}"
            ),
            Self::LineEndings {
                line,
                carriage_return,
            } => {
                let (with, without) = match carriage_return {
                    Side::Expected => ("expected", "got"),
                    _ => ("got", "expected"),
                };
                write!(
                    f,
                    "  only line endings differ, first in line {line}: {with} \\r\\n, {without} \\n"
                )
            }
            Self::Value { expected, got, at } => {
                write!(
                    f,
                    "  expected {}\n  got      {}",
                    short(expected),
                    short(got)
                )?;
                let (a, b) = difference(expected, got, &mut String::new());
                // Without a place, or in a short value, the lines above show it.
                if !at.is_empty() && expected.to_string().chars().count() > 60 {
                    let (a, b) = (short(a), short(b));
                    write!(f, "\n  first difference at {at}: expected {a}, got {b}")?;
                }
                Ok(())
            }
            Self::Failure { message, .. } | Self::Example { message } => {
                write!(f, "  {}", message.replace('\n', "\n  "))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Reason, texts};

    fn shown(expected: &str, got: &str) -> String {
        texts(expected, got).to_string()
    }

    #[test]
    fn a_text_shows_its_first_differing_lines() {
        assert_eq!(
            shown("a\nb\nc\nd\ne\nf\n", "a\nb\nc\nD\ne\nf\n"),
            "  line 4 differs:\n             2 | b\n             3 | c\n    expected 4 | d\n    got      4 | D\n             5 | e\n             6 | f"
        );
        // More text on one side.
        assert_eq!(
            shown("a\nb\n", "a\n"),
            "  line 2 differs:\n             1 | a\n    expected 2 | b\n    got      2 | (the text has ended)"
        );
        assert_eq!(
            shown("", "x"),
            "  line 1 differs:\n    expected 1 | (the text has ended)\n    got      1 | x"
        );
        // At most three lines of each.
        let (a, b) = ("1\n2\n3\n4\n5\n", "a\nb\nc\nd\ne\n");
        assert_eq!(shown(a, b).lines().count(), 7);
        // A tab and a space look alike.
        assert!(shown("a\tb", "a b").contains("expected 1 | \"a\\tb\"\n"));
        assert!(shown("a\u{a0}b", "a b").contains("\\u{a0}"));
    }

    #[test]
    fn a_long_line_is_cut_around_the_difference() {
        let mut other = "é".repeat(5_000);
        let line = other.clone();
        other.replace_range(2 * 3_000..2 * 3_000 + 2, "x");
        let text = shown(&line, &other);
        assert!(
            text.starts_with("  line 1 differs at character 3001:"),
            "{text}"
        );
        assert!(text.contains('x') && text.chars().count() < 600, "{text}");
    }

    #[test]
    fn the_end_of_a_text_and_of_its_lines_is_named() {
        assert_eq!(
            shown("a\n", "a"),
            "  only the end differs: expected one newline there, got no newline"
        );
        assert_eq!(
            texts("", "\n\n"),
            Reason::FinalNewline {
                expected: 0,
                got: 2
            }
        );
        assert_eq!(
            shown("a\nb  \nc", "a\nb\nc"),
            "  only spaces at the ends of lines differ, first in line 2:\n    expected \"b  \"\n    got      \"b\""
        );
        assert_eq!(
            shown("a\nb\n", "a\r\nb\r\n"),
            "  only line endings differ, first in line 1: got \\r\\n, expected \\n"
        );
    }
}
