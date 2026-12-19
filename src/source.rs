//! Comments and documentation in Tessera source.
//!
//! `#` starts a comment that runs to the end of the line. A line whose first
//! non-blank characters are `##` is documentation for the next top-level
//! definition. Contract clauses and a type signature may sit between the
//! documentation and the definition, as may plain comment lines; anything
//! else, including a blank line, is an error.
//!
//! Stripping keeps every line in place, so line numbers in diagnostics and
//! editor positions refer to the text the author wrote. Tessera has no string
//! or character literals yet; when it does, `#` inside a literal must not
//! start a comment, and this is the only place that needs to learn that.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doc {
    /// Name of the documented definition.
    pub name: String,
    /// One-based line of the first `##` line.
    pub line: usize,
    /// One-based line of the definition.
    pub target: usize,
    /// Documentation text, one entry per `##` line.
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The program with comments removed and every line kept.
    pub code: String,
    pub docs: Vec<Doc>,
}

/// Remove comments and keep line structure. Fails on documentation that does
/// not precede a definition.
pub fn strip(source: &str) -> Result<String, String> {
    split(source).map(|s| s.code)
}

pub fn split(source: &str) -> Result<Source, String> {
    let lines: Vec<&str> = source.lines().collect();
    let mut code = String::with_capacity(source.len());
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            code.push('\n');
        }
        code.push_str(match line.find('#') {
            Some(at) => line[..at].trim_end(),
            None => line,
        });
    }
    if source.ends_with('\n') {
        code.push('\n');
    }

    let code_lines: Vec<&str> = code.lines().collect();
    let mut docs = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let Some(first) = doc_line(lines[i]) else {
            i += 1;
            continue;
        };
        let start = i;
        let mut text = vec![first];
        i += 1;
        while let Some(more) = lines.get(i).and_then(|l| doc_line(l)) {
            text.push(more);
            i += 1;
        }
        let mut j = i;
        while code_lines.get(j).is_some_and(|l| is_header(l))
            || lines.get(j).is_some_and(|l| {
                let l = l.trim_start();
                l.starts_with('#') && !l.starts_with("##")
            })
        {
            j += 1;
        }
        let name = code_lines
            .get(j)
            .and_then(|l| definition(l))
            .ok_or_else(|| {
                format!(
                    "line {}: documentation must be followed by a definition",
                    start + 1
                )
            })?;
        docs.push(Doc {
            name: name.into(),
            line: start + 1,
            target: j + 1,
            text: text.join("\n"),
        });
    }
    Ok(Source { code, docs })
}

fn doc_line(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("##")?;
    Some(rest.strip_prefix(' ').unwrap_or(rest).trim_end())
}

fn is_header(line: &str) -> bool {
    matches!(line.split_whitespace().next(), Some("requires" | "ensures")) && !line.contains('←')
        || signature(line).is_some()
}

fn name(line: &str) -> Option<(&str, &str)> {
    if !line.starts_with(char::is_alphabetic) {
        return None;
    }
    let end = line
        .find(|c: char| c == '²' || !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(line.len());
    Some(line.split_at(end))
}

/// `name : Type`, the declared type of a definition.
fn signature(line: &str) -> Option<&str> {
    let (name, rest) = name(line)?;
    rest.trim_start().starts_with(':').then_some(name)
}

/// `name ←` or `name(params) ←` at the start of a line.
fn definition(line: &str) -> Option<&str> {
    let (name, rest) = name(line)?;
    let rest = rest.trim_start();
    let rest = match rest.strip_prefix('(') {
        Some(params) => &params[params.find(')')? + 1..],
        None => rest,
    };
    rest.trim_start().starts_with('←').then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_keep_lines() {
        let src = "# heading\nf(xs) ← xs → sort   # ascending\n  # inside\n";
        assert_eq!(strip(src).unwrap(), "\nf(xs) ← xs → sort\n\n");
        assert_eq!(strip("f ← sum").unwrap(), "f ← sum");
    }

    #[test]
    fn docs_attach_to_definitions() {
        let src = "## Arithmetic mean.\nmean ← sum ÷ length\n\n## Three smallest.\n##\n## Sorted ascending.\nrequires input length ≥ 3\nsmallest : Vec Int n → Vec Int 3\nsmallest(xs) ← xs → sort → take 3 ## not a doc\n";
        let s = split(src).unwrap();
        assert_eq!(
            s.docs,
            vec![
                Doc {
                    name: "mean".into(),
                    line: 1,
                    target: 2,
                    text: "Arithmetic mean.".into()
                },
                Doc {
                    name: "smallest".into(),
                    line: 4,
                    target: 9,
                    text: "Three smallest.\n\nSorted ascending.".into()
                },
            ]
        );
        assert!(s.code.lines().nth(8).unwrap().ends_with("take 3"));
    }

    #[test]
    fn programs_accept_comments() {
        let graph =
            crate::parse("## Sum of squares.\n# energy\nf(xs) ← sum (xs²) # done\n").unwrap();
        assert_eq!(graph.run(vec![1, 2, 3], false).unwrap(), "⟨result: 14⟩");
        let err = crate::parse("# one\n# two\nf(xs) ← xs → bogus")
            .err()
            .unwrap();
        assert!(err.contains("line 3"), "{err}");
    }

    #[test]
    fn stray_docs_are_errors() {
        for (src, line) in [
            ("## dangling", 1),
            ("f ← sum\n## dangling\n", 2),
            ("## gap\n\nf ← sum", 1),
            ("f(xs) ←\n  ## binding\n  y ← xs\n  y", 2),
        ] {
            let err = split(src).unwrap_err();
            assert!(err.starts_with(&format!("line {line}:")), "{src:?}: {err}");
        }
    }
}
