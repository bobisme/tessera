//! Native test declarations are source data until a test runner lowers them.
use super::{Fragment, Reference, Target};
use crate::source::{Kind, Token, scan};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::BTreeSet,
    ops::Range,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "name",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum TestDeclarationId {
    Test(String),
    Table(String),
    Property(String),
    Bench(String),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum TestRowId {
    Label(String),
    Ordinal(usize),
}

#[derive(Debug, Serialize)]
pub struct TestRow {
    pub id: TestRowId,
    pub arguments: Fragment,
    pub expected: Fragment,
}

#[derive(Debug, Serialize)]
pub struct PropertyGenerator {
    pub name: Fragment,
    pub ty: Fragment,
}

#[derive(Debug, Serialize)]
pub struct TestDeclaration {
    pub id: TestDeclarationId,
    pub header: Fragment,
    pub docs: Vec<Fragment>,
    pub body: Vec<Fragment>,
    pub rows: Vec<TestRow>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub generators: Vec<PropertyGenerator>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub local_types: Vec<super::LocalType>,
}

impl TestDeclaration {
    /// Whether the body or a row may have a syntax error, a line that is no
    /// statement, or no assertion. A compiler has to confirm it.
    pub(crate) fn suspect(&self) -> bool {
        let row = |part: &Fragment| super::forms::malformed(std::slice::from_ref(part), true);
        if (self.rows.iter()).any(|r| row(&r.arguments) || row(&r.expected))
            || super::forms::malformed(&self.body, false)
        {
            return true;
        }
        let property = match self.id {
            TestDeclarationId::Bench(_) => return true,
            TestDeclarationId::Table(_) => return false,
            TestDeclarationId::Test(_) => false,
            TestDeclarationId::Property(_) => true,
        };
        let body = &self.body[usize::from(property)..];
        let Some(first) = body.first() else {
            return true;
        };
        let mut requirements = property;
        let mut asserts = false;
        for part in body.iter().filter(|part| part.start <= first.start) {
            let tokens = scan(&part.text).tokens;
            let mut words = tokens.iter().map(|token| text(&part.text, token));
            let head = words.next().unwrap_or_default();
            if head == "requires" && requirements {
                continue;
            }
            requirements = false;
            match head {
                "assert" | "assertNear" | "expectFailure" => asserts = true,
                "if" | "match" | "requires" => return true,
                _ if words.any(|word| word == "←") => {}
                _ => return true,
            }
        }
        !asserts
    }
}

/// A package-relative identity, scoped by the caller to the source revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestCaseId {
    /// Logical module path including the `src` or `tests` suite prefix.
    pub module: String,
    pub declaration: TestDeclarationId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row: Option<TestRowId>,
}

#[derive(Debug, Serialize)]
pub struct TestCase {
    pub id: TestCaseId,
    pub file: PathBuf,
    pub site: Fragment,
    /// The callable under test, for table cases.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    /// Direct helper references in this case's expressions.
    pub references: Vec<Reference>,
}

fn text<'a>(source: &'a str, token: &Token) -> &'a str {
    &source[token.span.clone()]
}

fn fragment(source: &str, tokens: &[Token]) -> Fragment {
    let first = &tokens[0];
    let last = tokens.last().unwrap();
    let spelling = &source[first.span.start..last.span.end];
    Fragment {
        text: spelling.into(),
        line: first.line,
        start: first.column,
        end: first.column + spelling.lines().next().unwrap().len(),
    }
}

struct Region {
    bytes: Range<usize>,
    tokens: Range<usize>,
    docs: Vec<usize>,
}

struct NativeSource<'a> {
    source: &'a str,
    scan: crate::source::Scan,
    regions: Vec<Region>,
}

impl<'a> NativeSource<'a> {
    fn new(source: &'a str) -> Self {
        let scan = scan(source);
        let tokens = &scan.tokens;
        let mut regions = Vec::new();
        let mut i = 0;
        while i < tokens.len() {
            let start = i;
            let first = &tokens[i];
            i += 1;
            if first.column != 0 || first.kind != Kind::Name {
                continue;
            }
            let head = if text(source, first) == "pub" {
                tokens.get(i).filter(|t| t.line == first.line)
            } else {
                Some(first)
            };
            let Some(head) =
                head.filter(|t| matches!(text(source, t), "test" | "property" | "sim" | "bench"))
            else {
                continue;
            };
            if matches!(text(source, head), "sim" | "bench")
                && !tokens
                    .get(start + if head == first { 1 } else { 2 })
                    .is_some_and(|title| title.line == head.line && title.kind == Kind::Text)
            {
                continue;
            }
            // Contextual keywords: `test(xs) ← …` and `property ← …`
            // remain legal ordinary definitions.
            let tail = &source[head.span.end..];
            if tail
                .trim_start_matches([' ', '\t'])
                .starts_with(['(', ':', '←'])
            {
                continue;
            }
            let next = tokens
                .iter()
                .skip(if first == head { start + 1 } else { start + 2 })
                .find(|t| t.kind != Kind::Comment);
            if next.is_some_and(|t| {
                t.line > first.line && t.column > 0 && matches!(text(source, t), ":" | "←" | "spec")
            }) {
                continue;
            }
            while let Some(t) = tokens.get(i) {
                if t.column == 0 && t.line > first.line && t.kind != Kind::Comment {
                    break;
                }
                i += 1;
            }
            let mut begin = first.span.start;
            let mut docs = Vec::new();
            let mut line = first.line;
            for (j, token) in tokens[..start].iter().enumerate().rev() {
                if token.line + 1 != line || !matches!(token.kind, Kind::Comment | Kind::Doc) {
                    break;
                }
                // Trailing comments belong to the preceding declaration.
                if j > 0 && tokens[j - 1].line == token.line {
                    break;
                }
                line = token.line;
                if token.kind == Kind::Doc {
                    docs.push(j);
                    begin = token.span.start;
                }
            }
            docs.reverse();
            let end = tokens.get(i).map_or(source.len(), |t| t.span.start);
            regions.push(Region {
                bytes: begin..end,
                tokens: start..i,
                docs,
            });
        }
        Self {
            source,
            scan,
            regions,
        }
    }

    fn production(&self) -> Cow<'a, str> {
        if self.regions.is_empty() {
            return Cow::Borrowed(self.source);
        }
        let mut out = String::with_capacity(self.source.len());
        let mut at = 0;
        for region in &self.regions {
            out.push_str(&self.source[at..region.bytes.start]);
            out.extend(
                self.source[region.bytes.clone()]
                    .chars()
                    .filter(|c| matches!(c, '\r' | '\n')),
            );
            at = region.bytes.end;
        }
        out.push_str(&self.source[at..]);
        Cow::Owned(out)
    }
}

/// Keep original line numbers while removing native declarations and their docs.
pub fn production_source(source: &str) -> Cow<'_, str> {
    // Keep legacy frontends' common, test-free path allocation free.
    if !["test", "property", "sim", "bench"]
        .iter()
        .any(|word| source.contains(word))
    {
        return Cow::Borrowed(source);
    }
    NativeSource::new(source).production()
}

pub(crate) fn simulation_regions(source: &str) -> impl Iterator<Item = (usize, &str)> {
    let native = NativeSource::new(source);
    native.regions.into_iter().filter_map(move |region| {
        let tokens = &native.scan.tokens[region.tokens];
        let head = if text(source, &tokens[0]) == "pub" {
            &tokens[1]
        } else {
            &tokens[0]
        };
        (text(source, head) == "sim").then(|| {
            let start = &tokens[0];
            let end = tokens.last().unwrap().span.end;
            (start.line + 1, &source[start.span.start..end])
        })
    })
}

/// Preserve executable evidence declarations while reviewing production edits.
pub fn native_evidence_source(source: &str) -> Vec<&str> {
    let native = NativeSource::new(source);
    native
        .regions
        .iter()
        .map(|region| {
            let tokens = &native.scan.tokens[region.tokens.clone()];
            &source[tokens[0].span.start..tokens.last().unwrap().span.end]
        })
        .collect()
}

/// The shared tree retains native suites as token sequences. Check their
/// declaration boundaries and row identities with the discovery parser too.
pub(crate) fn verify_test_layout(before: &str, after: &str) -> Result<(), String> {
    if !before.contains("test") && !before.contains("property") {
        return Ok(());
    }
    let file = Path::new("<source>");
    let (_, original) = declarations(file, before)?;
    let (_, formatted) = declarations(file, after)?;
    if original.len() != formatted.len()
        || original.iter().zip(&formatted).any(|(a, b)| {
            a.id != b.id
                || a.rows
                    .iter()
                    .map(|row| &row.id)
                    .ne(b.rows.iter().map(|row| &row.id))
                || a.generators
                    .iter()
                    .map(|g| &g.name.text)
                    .ne(b.generators.iter().map(|g| &g.name.text))
        })
    {
        return Err("formatter changed native test declarations; file left unchanged".into());
    }
    Ok(())
}

pub(super) fn declarations<'a>(
    file: &Path,
    source: &'a str,
) -> Result<(Cow<'a, str>, Vec<TestDeclaration>), String> {
    // `parse_code` takes the types out of the definitions.
    let production = production_source(source);
    let erased = super::local_types::erase(source);
    let source = &*erased.text;
    let native = NativeSource::new(source);
    if let Some(problem) = native.scan.problems.first() {
        return Err(format!(
            "{}:{}:{}: {}",
            file.display(),
            problem.line + 1,
            problem.column + 1,
            problem.message
        ));
    }
    let tokens = &native.scan.tokens;
    let mut ids = BTreeSet::new();
    let mut declarations = Vec::new();
    for region in &native.regions {
        let declaration_tokens = &tokens[region.tokens.clone()];
        let head = if text(source, &declaration_tokens[0]) == "pub" {
            &declaration_tokens[1]
        } else {
            &declaration_tokens[0]
        };
        if text(source, head) == "sim" {
            continue;
        }
        let code: Vec<_> = declaration_tokens
            .iter()
            .filter(|t| t.kind != Kind::Comment)
            .cloned()
            .collect();
        let docs = region
            .docs
            .iter()
            .map(|&i| fragment(source, &tokens[i..i + 1]))
            .collect();
        let last = &code[code.len() - 1];
        let lines = code[0].line..last.line + 1;
        if let Some(problem) = erased.problems.iter().find(|p| lines.contains(&p.line)) {
            return Err(format!(
                "{}:{}:{}: {}",
                file.display(),
                problem.line + 1,
                problem.column + 1,
                problem.message
            ));
        }
        let mut declaration = declaration(file, source, &code, docs)?;
        declaration.local_types = super::local_types::within(&erased.types, lines);
        if !ids.insert(declaration.id.clone()) {
            return Err(error(file, &code[0], "duplicate native test declaration"));
        }
        declarations.push(declaration);
    }
    Ok((production, declarations))
}

fn error(file: &Path, token: &Token, message: &str) -> String {
    format!(
        "{}:{}:{}: {message}",
        file.display(),
        token.line + 1,
        token.column + 1
    )
}

fn declaration(
    file: &Path,
    source: &str,
    code: &[Token],
    docs: Vec<Fragment>,
) -> Result<TestDeclaration, String> {
    let head_len = code.partition_point(|t| t.line == code[0].line);
    let head = &code[..head_len];
    if text(source, &head[0]) == "pub" {
        return Err(error(file, &head[0], "native tests cannot be public"));
    }
    let [keyword, title, tail @ ..] = head else {
        return Err(error(
            file,
            &head[0],
            "expected one title or table target after native test keyword",
        ));
    };
    let id = match (text(source, keyword), title.kind) {
        ("test", Kind::Name) => {
            let (segments, remainder) = tail.as_chunks::<2>();
            if !remainder.is_empty()
                || segments
                    .iter()
                    .any(|[dot, name]| text(source, dot) != "." || name.kind != Kind::Name)
            {
                return Err(error(
                    file,
                    title,
                    "expected a name or qualified name as table target",
                ));
            }
            TestDeclarationId::Table(head[1..].iter().map(|t| text(source, t)).collect())
        }
        (word, Kind::Text) if tail.is_empty() => {
            let name = label(source, title)
                .ok_or_else(|| error(file, title, "expected a nonempty quoted title"))?;
            match word {
                "test" => TestDeclarationId::Test(name),
                "bench" => TestDeclarationId::Bench(name),
                _ => TestDeclarationId::Property(name),
            }
        }
        _ => {
            return Err(error(
                file,
                title,
                "expected a quoted title or table target",
            ));
        }
    };
    let Some(first) = code.get(head_len) else {
        return Err(error(file, title, "expected an indented native test body"));
    };
    let base = first.column;
    let mut body = Vec::new();
    let mut rows = Vec::new();
    let mut generators = Vec::new();
    let mut labels = BTreeSet::new();
    let mut at = head_len;
    while at < code.len() {
        let start = at;
        let first = &code[start];
        let property_header = start == head_len && matches!(id, TestDeclarationId::Property(_));
        let mut open = Vec::new();
        let mut arrow = None;
        let mut commas = vec![];
        while let Some(token) = code.get(at) {
            if at > start && token.line > code[at - 1].line && open.is_empty() {
                break;
            }
            match text(source, token) {
                "(" => open.push(")"),
                "[" => open.push("]"),
                "⟨" => open.push("⟩"),
                "{" => open.push("}"),
                ")" | "]" | "⟩" | "}" if open.pop() != Some(text(source, token)) => {
                    return Err(error(file, token, "unmatched delimiter in native test"));
                }
                "⇒" if open.is_empty() && arrow.replace(at - start).is_some() => {
                    return Err(error(file, token, "expected only one '⇒' in a test row"));
                }
                "," if open.is_empty() && property_header => commas.push(at - start),
                _ => {}
            }
            at += 1;
        }
        if !open.is_empty() {
            return Err(error(file, first, "unclosed delimiter in native test"));
        }
        let line = &code[start..at];
        if first.column < base || source_indent_has_tab(source, first) {
            return Err(error(file, first, "invalid native test indentation"));
        }
        if matches!(id, TestDeclarationId::Table(_)) {
            if first.column != base {
                return Err(error(file, first, "table rows must align"));
            }
            let arrow = arrow.ok_or_else(|| error(file, first, "expected '⇒' in a test row"))?;
            let (row_id, lhs) = if line.get(1).is_some_and(|t| text(source, t) == ":")
                && first.kind == Kind::Text
            {
                let name = label(source, first)
                    .ok_or_else(|| error(file, first, "expected a nonempty quoted row label"))?;
                if !labels.insert(name.clone()) {
                    return Err(error(file, first, "duplicate table row label"));
                }
                (TestRowId::Label(name), 2)
            } else {
                (TestRowId::Ordinal(rows.len() + 1), 0)
            };
            if lhs >= arrow || arrow + 1 == line.len() {
                return Err(error(
                    file,
                    &line[arrow],
                    "expected arguments and expected value",
                ));
            }
            rows.push(TestRow {
                id: row_id,
                arguments: fragment(source, &line[lhs..arrow]),
                expected: fragment(source, &line[arrow + 1..]),
            });
        } else {
            if property_header {
                generators = property_generators(file, source, line, commas)?;
            }
            body.push(fragment(source, line));
        }
    }
    if matches!(id, TestDeclarationId::Property(_))
        && (body.len() < 2 || body[1..].iter().any(|line| line.start <= base))
    {
        return Err(error(
            file,
            first,
            "expected 'for' generators and an indented property body",
        ));
    }
    Ok(TestDeclaration {
        id,
        header: fragment(source, &head[1..]),
        docs,
        body,
        rows,
        generators,
        local_types: vec![],
    })
}

fn property_generators(
    file: &Path,
    source: &str,
    line: &[Token],
    mut commas: Vec<usize>,
) -> Result<Vec<PropertyGenerator>, String> {
    if text(source, &line[0]) != "for" {
        return Err(error(file, &line[0], "expected 'for' generators"));
    }
    let mut generators = Vec::new();
    let mut names = BTreeSet::new();
    let mut start = 1;
    commas.push(line.len());
    for end in commas {
        let [name, colon, ty @ ..] = &line[start..end] else {
            return Err(error(
                file,
                &line[start - 1],
                "expected a generator 'name : Type'",
            ));
        };
        if name.kind != Kind::Name || text(source, colon) != ":" || ty.is_empty() {
            return Err(error(file, name, "expected a generator 'name : Type'"));
        }
        if !names.insert(text(source, name)) {
            return Err(error(file, name, "duplicate property generator"));
        }
        generators.push(PropertyGenerator {
            name: fragment(source, std::slice::from_ref(name)),
            ty: fragment(source, ty),
        });
        start = end + 1;
    }
    Ok(generators)
}

fn source_indent_has_tab(source: &str, token: &Token) -> bool {
    source[token.span.start - token.column..token.span.start].contains('\t')
}

/// The scanner already validates escapes. Decode equivalent spellings to the
/// same identity; interpolated and multiline literals are not labels.
fn label(source: &str, token: &Token) -> Option<String> {
    let spelling = text(source, token);
    if !crate::source::fixed_text(spelling) || spelling.starts_with("\"\"\"") {
        return None;
    }
    match crate::source::lower_text(source, token).ok()? {
        crate::source::TextLiteral::Plain(label) if !label.is_empty() => Some(label),
        _ => None,
    }
}
