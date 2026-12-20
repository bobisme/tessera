//! Fenced documentation examples are opt-in and have no output channel.
use super::{Fragment, Project, Target, TestCase, TestCaseId, TestDeclarationId, native, syntax};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

const CONSUMER: &str = "<doc-example>";
const ENVIRONMENT: &str = "native-pure/no-host/v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Diagnostic {
    Fence,
    Syntax,
    Structure,
    Import,
    Name,
    Private,
    Capability,
    Compile,
    Backend,
}

impl Diagnostic {
    fn expected(class: &str) -> Option<Self> {
        Some(match class {
            "syntax" => Self::Syntax,
            "import" => Self::Import,
            "name" => Self::Name,
            "private" => Self::Private,
            "capability" => Self::Capability,
            "compile" => Self::Compile,
            _ => return None,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct Site {
    pub module: PathBuf,
    pub line: usize,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ResultKind {
    Illustration,
    Passed,
    ExpectedDiagnostic {
        diagnostic: Diagnostic,
    },
    UnexpectedDiagnostic {
        diagnostic: Diagnostic,
        expected: Option<Diagnostic>,
    },
    UnexpectedPass {
        expected: Diagnostic,
    },
    ExecutionFailed {
        reason: &'static str,
    },
}

#[derive(Debug, Serialize)]
pub struct ExampleResult {
    pub fence: Site,
    /// Lines point to the original documentation, never the virtual consumer.
    pub line: usize,
    #[serde(flatten)]
    pub result: ResultKind,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub environment: &'static str,
    pub toolchain: &'static str,
    pub snapshot: String,
    pub passed: usize,
    pub failed: usize,
    pub illustrations: usize,
    pub cases: Vec<ExampleResult>,
}

#[derive(Clone, Copy)]
enum Mode {
    Run,
    Illustration,
    Reject(Diagnostic),
    Invalid,
}

struct Example {
    file: PathBuf,
    line: usize,
    edition: &'static str,
    mode: Mode,
    source: String,
    lines: Vec<usize>,
}

fn mode(info: &str) -> Option<Mode> {
    let mut words = info.split_whitespace();
    if words.next()? != "tes" {
        return None;
    }
    Some(match (words.next(), words.next(), words.next()) {
        (None, None, None) => Mode::Run,
        (Some("illustration"), None, None) => Mode::Illustration,
        (Some("compile-fail"), Some(class), None) => {
            Diagnostic::expected(class).map_or(Mode::Invalid, Mode::Reject)
        }
        _ => Mode::Invalid,
    })
}

/// Recognize Markdown fences, including non-Tessera fences so their contents
/// cannot accidentally become examples.
fn marker(text: &str) -> Option<(usize, u8, usize, &str)> {
    let trimmed = text.trim_start_matches(' ');
    let indent = text.len() - trimmed.len();
    let symbol = *trimmed.as_bytes().first()?;
    if indent > 3 || !matches!(symbol, b'`' | b'~') {
        return None;
    }
    let width = trimmed.bytes().take_while(|&b| b == symbol).count();
    (width >= 3).then(|| (indent, symbol, width, trimmed[width..].trim()))
}

fn extract(file: &Path, edition: &'static str, docs: &[Fragment], examples: &mut Vec<Example>) {
    let mut open: Option<(usize, u8, usize, Option<Example>)> = None;
    for doc in docs {
        let text = doc
            .text
            .strip_prefix("## ")
            .or_else(|| doc.text.strip_prefix("##"))
            .unwrap_or(&doc.text);
        if let Some((indent, symbol, width, example)) = &mut open {
            if marker(text)
                .is_some_and(|(_, ch, n, tail)| ch == *symbol && n >= *width && tail.is_empty())
            {
                if let Some((_, _, _, Some(example))) = open.take() {
                    examples.push(example);
                }
            } else if let Some(example) = example {
                let trimmed = text.trim_start_matches(' ');
                let drop = (*indent).min(text.len() - trimmed.len());
                example.source.push_str(&text[drop..]);
                example.source.push('\n');
                example.lines.push(doc.line + 1);
            }
        } else if let Some((indent, symbol, width, info)) = marker(text)
            && (symbol != b'`' || !info.contains('`'))
        {
            open = Some((
                indent,
                symbol,
                width,
                mode(info).map(|mode| Example {
                    file: file.to_owned(),
                    line: doc.line + 1,
                    edition,
                    mode,
                    source: String::new(),
                    lines: vec![],
                }),
            ));
        }
    }
    if let Some((_, _, _, Some(mut example))) = open {
        example.mode = Mode::Invalid;
        examples.push(example);
    }
}

impl Project {
    /// Execute documentation on the selected interface, once per defining
    /// source location, including public namespace members and re-exports.
    pub fn test_docs(mut self) -> Report {
        let cases: Vec<_> = self
            .doc_examples()
            .into_iter()
            .map(|example| {
                let (line, result) = self.run_doc_example(&example);
                let root = &self.files[&example.file].package_root;
                let path = example.file.strip_prefix(root).unwrap_or(&example.file);
                let module = if root == &self.workspace.root {
                    path.to_owned()
                } else {
                    let package = &self.workspace.packages[root];
                    PathBuf::from(format!(
                        "{}@{}",
                        package.name,
                        package.version.as_deref().unwrap_or("local")
                    ))
                    .join(path)
                };
                ExampleResult {
                    fence: Site {
                        module,
                        line: example.line,
                    },
                    line: line
                        .checked_sub(1)
                        .and_then(|index| example.lines.get(index).copied())
                        .unwrap_or(example.line),
                    result,
                }
            })
            .collect();
        let mut snapshot = blake3::Hasher::new();
        snapshot.update(b"tessera.doc-tests/1\0");
        snapshot.update(self.native_source_snapshot().as_bytes());
        let toolchain = env!("CARGO_PKG_VERSION");
        for part in [
            self.workspace
                .entry
                .strip_prefix(&self.workspace.root)
                .unwrap_or(&self.workspace.entry)
                .as_os_str()
                .as_encoded_bytes(),
            ENVIRONMENT.as_bytes(),
            toolchain.as_bytes(),
        ] {
            snapshot.update(&(part.len() as u64).to_le_bytes());
            snapshot.update(part);
        }
        let illustrations = cases
            .iter()
            .filter(|case| matches!(case.result, ResultKind::Illustration))
            .count();
        let passed = cases
            .iter()
            .filter(|case| {
                matches!(
                    case.result,
                    ResultKind::Passed | ResultKind::ExpectedDiagnostic { .. }
                )
            })
            .count();
        Report {
            environment: ENVIRONMENT,
            toolchain,
            snapshot: snapshot.finalize().to_hex().to_string(),
            passed,
            failed: cases.len() - illustrations - passed,
            illustrations,
            cases,
        }
    }

    fn doc_examples(&self) -> Vec<Example> {
        let mut examples = Vec::new();
        let mut seen = BTreeSet::new();
        let mut docs = BTreeMap::new();
        let mut walk = vec![Target {
            module: self.workspace.entry.clone(),
            definition: None,
        }];
        while let Some(target) = walk.pop() {
            if !seen.insert(target.clone()) {
                continue;
            }
            let resolved = &self.files[&target.module];
            if let Some(definition) = self.definition(&target) {
                if let Some(first) = definition.docs.first() {
                    docs.insert((&resolved.module.file, first.line), &definition.docs);
                }
            } else {
                for import in &resolved.module.imports {
                    if import.public
                        && let Some(first) = import.docs.first()
                    {
                        docs.insert((&resolved.module.file, first.line), &import.docs);
                    }
                }
                walk.extend(
                    resolved
                        .bindings
                        .values()
                        .filter(|binding| binding.public)
                        .map(|binding| binding.target.clone()),
                );
            }
        }
        for ((file, _), docs) in docs {
            extract(file, self.files[file].module.edition, docs, &mut examples);
        }
        examples
    }

    fn run_doc_example(&mut self, example: &Example) -> (usize, ResultKind) {
        let expected = match example.mode {
            Mode::Illustration => return (0, ResultKind::Illustration),
            Mode::Invalid => {
                return (
                    0,
                    ResultKind::UnexpectedDiagnostic {
                        diagnostic: Diagnostic::Fence,
                        expected: None,
                    },
                );
            }
            Mode::Reject(class) => Some(class),
            Mode::Run => None,
        };
        let (linked, program) = match self.compile_doc(example) {
            Ok(compiled) => compiled,
            Err((line, diagnostic)) => {
                return (
                    line,
                    if expected == Some(diagnostic) {
                        ResultKind::ExpectedDiagnostic { diagnostic }
                    } else {
                        ResultKind::UnexpectedDiagnostic {
                            diagnostic,
                            expected,
                        }
                    },
                );
            }
        };
        if let Some(expected) = expected {
            return (0, ResultKind::UnexpectedPass { expected });
        }
        match program.run_doc() {
            Ok(()) => (0, ResultKind::Passed),
            Err((line, reason)) => {
                let line = linked
                    .origin(line)
                    .filter(|(file, _)| *file == Path::new(CONSUMER))
                    .map_or(0, |(_, line)| line);
                (line, ResultKind::ExecutionFailed { reason })
            }
        }
    }

    fn compile_doc(
        &mut self,
        example: &Example,
    ) -> Result<(super::Linked, crate::testing::Program), (usize, Diagnostic)> {
        let file = Path::new(CONSUMER);
        let syntax_error = |error: String| (consumer_line(&error).unwrap_or(0), Diagnostic::Syntax);
        let (production, tests) =
            native::declarations(file, &example.source).map_err(syntax_error)?;
        let module =
            syntax::parse_code(file, &production, example.edition).map_err(syntax_error)?;
        let [test] = tests.as_slice() else {
            return Err((0, Diagnostic::Structure));
        };
        if !matches!(test.id, TestDeclarationId::Test(_)) || !module.definitions.is_empty() {
            return Err((test.header.line + 1, Diagnostic::Structure));
        }
        let mut references = Vec::new();
        let consumer = self
            .doc_consumer(module)
            .map_err(|line| (line, Diagnostic::Import))?;
        for path in crate::names::test_references(&test.body) {
            let reference = self.resolve_reference(&consumer, &path).map_err(|error| {
                (
                    error.line,
                    if error.private {
                        Diagnostic::Private
                    } else {
                        Diagnostic::Name
                    },
                )
            })?;
            if let Some(reference) = reference {
                if self.effects(&reference.target).is_some_and(|summary| {
                    !summary.inferred.is_empty() || summary.unresolved_callback
                }) {
                    return Err((reference.site.line + 1, Diagnostic::Capability));
                }
                references.push(reference);
            }
        }
        let case = TestCase {
            id: TestCaseId {
                module: CONSUMER.into(),
                declaration: test.id.clone(),
                row: None,
            },
            file: file.to_owned(),
            site: test.header.clone(),
            target: None,
            references,
        };
        let mut consumer = consumer;
        consumer.module.tests = tests;
        self.files.insert(file.to_owned(), consumer);
        let compiled = self.compile_native(&case, None);
        self.files.remove(file);
        compiled.map_err(|error| {
            consumer_line(&error)
                .map_or((0, Diagnostic::Backend), |line| (line, Diagnostic::Compile))
        })
    }
}

fn consumer_line(error: &str) -> Option<usize> {
    let tail = error.strip_prefix(CONSUMER)?.strip_prefix(':')?;
    let tail = tail.strip_prefix("line ").unwrap_or(tail);
    tail.split_once(':')?.0.parse().ok()
}
