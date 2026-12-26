//! The test cases of the `regex` crate, as input of `matches.tes`.
use serde_json::{Value, json};
use std::{fs, path::Path};

type Spans = Vec<Option<(usize, usize)>>;

/// Those for bytes, sets, bounds and other rules than "leftmost, first
/// alternative" are left out: the language has nothing like them.
#[derive(Default)]
pub struct Cases {
    /// Text and pattern, and the spans of every match and its groups.
    pub all: Vec<(Value, Vec<Spans>)>,
    /// The same for the first match only.
    pub first: Vec<(Value, Option<Spans>)>,
    /// Patterns that are refused.
    pub refused: Vec<String>,
}

pub fn read() -> Cases {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/regex-1.13.2");
    let files = [dir.clone(), dir.join("fowler")].map(|dir| fs::read_dir(dir).unwrap());
    let mut files: Vec<_> = files
        .into_iter()
        .flatten()
        .map(|file| file.unwrap().path())
        .filter(|file| file.extension().is_some_and(|it| it == "toml"))
        .collect();
    files.sort();
    let mut cases = Cases::default();
    // As in the crate's own suite: these are the rules of another crate.
    files.retain(|file| !file.ends_with("regex-lite.toml"));
    for file in files {
        let table: toml::Table = fs::read_to_string(&file).unwrap().parse().unwrap();
        for case in table["test"].as_array().unwrap() {
            cases.add(case);
        }
    }
    cases
}

impl Cases {
    fn add(&mut self, case: &toml::Value) {
        let is = |key: &str, usual: bool| case.get(key).map_or(usual, |it| it.as_bool().unwrap());
        let usual =
            |key: &str, usual: &str| case.get(key).is_none_or(|it| it.as_str() == Some(usual));
        let has = |key: &str| case.get(key).is_some();
        let Some(pattern) = case["regex"].as_str() else {
            return;
        };
        if has("bounds")
            || has("line-terminator")
            || !is("unicode", true)
            || !is("utf8", true)
            || !usual("match-kind", "leftmost-first")
            || !usual("search-kind", "leftmost")
        {
            return;
        }
        let flag = if is("case-insensitive", false) {
            "(?i)"
        } else {
            ""
        };
        if !is("compiles", true) {
            self.refused.push(format!("{flag}{pattern}"));
            return;
        }
        let mut found = case["matches"].as_array().unwrap().iter().map(spans);
        let text = case["haystack"].as_str().unwrap();
        let text = if is("unescape", false) {
            unescaped(text)
        } else {
            text.into()
        };
        if is("anchored", false) || has("match-limit") {
            let start = if is("anchored", false) { r"\A" } else { "" };
            let input = json!([text, format!("{start}(?:{flag}{pattern})")]);
            self.first.push((input, found.next()));
        } else {
            let input = json!([text, format!("{flag}{pattern}")]);
            self.all.push((input, found.collect()));
        }
    }

    /// The arguments of `matches.tes`.
    pub fn input(&self) -> String {
        let all: Vec<_> = self.all.iter().map(|case| &case.0).collect();
        let first: Vec<_> = self.first.iter().map(|case| &case.0).collect();
        json!([all, first]).to_string()
    }

    /// Compares its result with what the crate expects.
    pub fn check(&self, result: &str) {
        let result: Value = serde_json::from_str(result).unwrap();
        let [all, first] = [0, 1].map(|at| result[at].as_array().unwrap());
        assert_eq!((all.len(), first.len()), (self.all.len(), self.first.len()));
        for ((case, expected), shown) in self.all.iter().zip(all) {
            let shown = shown.as_array().unwrap();
            assert_eq!(shown.len(), expected.len(), "{case}: {shown:?}");
            for (expected, shown) in expected.iter().zip(shown) {
                same(case, expected, shown);
            }
        }
        for ((case, expected), shown) in self.first.iter().zip(first) {
            match expected {
                Some(expected) => same(case, expected, shown),
                None => assert!(shown.is_null(), "{case}: {shown}"),
            }
        }
    }
}

/// Undoes the escapes of the crate's cases and of a String that `run` shows.
pub fn unescaped(text: &str) -> String {
    let mut rest = text.chars();
    let mut plain = String::new();
    while let Some(next) = rest.next() {
        plain.push(match next {
            '\\' => match rest.next() {
                Some('n') => '\n',
                Some('r') => '\r',
                Some('t') => '\t',
                Some(same @ ('\\' | '"')) => same,
                Some('u') => {
                    let digits: String = rest.by_ref().take_while(|&next| next != '}').collect();
                    let code = u32::from_str_radix(digits.strip_prefix('{').unwrap(), 16);
                    char::from_u32(code.unwrap()).unwrap()
                }
                Some('x') => {
                    let digits: String = rest.by_ref().take(2).collect();
                    let byte = u8::from_str_radix(&digits, 16).unwrap();
                    assert!(byte.is_ascii(), "{text:?} is not text");
                    byte.into()
                }
                other => panic!("an unknown escape {other:?} in {text:?}"),
            },
            next => next,
        });
    }
    plain
}

/// A match is `[start, end]`, or a list with such a span or `[]` for each group.
fn spans(found: &toml::Value) -> Spans {
    let ends = |span: &toml::Value| {
        let at = |index: usize| span[index].as_integer().unwrap().try_into().unwrap();
        (!span.as_array().unwrap().is_empty()).then(|| (at(0), at(1)))
    };
    match found.get(0) {
        Some(toml::Value::Array(_)) => found.as_array().unwrap().iter().map(ends).collect(),
        _ => vec![ends(found)],
    }
}

/// Many cases give only the span of the whole match, also if there are groups.
fn same(case: &Value, expected: &Spans, shown: &Value) {
    let text = case[0].as_str().unwrap();
    let (start, end) = expected[0].unwrap();
    let whole = [&text[start..end], &start.to_string(), &end.to_string()];
    let groups = expected[1..].iter();
    let groups = groups.map(|span| span.map(|(from, to)| &text[from..to]));
    let expected: Vec<_> = whole.into_iter().map(Some).chain(groups).collect();
    let shown = shown.as_array().unwrap();
    let count = if expected.len() > 3 { shown.len() } else { 3 };
    assert_eq!(json!(shown[..count]), json!(expected), "{case}");
}
