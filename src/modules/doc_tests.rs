//! Fenced documentation examples are opt-in and have no output channel.
use super::{Fragment, Project, Target, TestCase, TestCaseId, TestDeclarationId, native, syntax};
use crate::language::Language;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

const CONSUMER: &str = "<doc-example>";
const ENVIRONMENT: &str = "native-pure/no-host/v1";
pub(super) const TOOLCHAIN: &str = env!("TESSERA_BUILD_ID");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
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

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct Site {
    /// Portable package instance, including distinct same-name dependencies.
    #[serde(default)]
    pub package: usize,
    pub module: PathBuf,
    pub line: usize,
}

#[derive(Debug, Deserialize, Serialize)]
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
        reason: String,
    },
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ExampleResult {
    pub fence: Site,
    /// Lines point to the original documentation, never the virtual consumer.
    pub line: usize,
    #[serde(flatten)]
    pub result: ResultKind,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Report {
    pub environment: String,
    pub toolchain: String,
    pub snapshot: String,
    pub passed: usize,
    pub failed: usize,
    pub illustrations: usize,
    pub cases: Vec<ExampleResult>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Run,
    Usage,
    Illustration,
    Reject(Diagnostic),
    Invalid,
}

pub(super) struct Example {
    pub file: PathBuf,
    pub line: usize,
    pub end_line: usize,
    edition: &'static str,
    pub mode: Mode,
    pub source: String,
    lines: Vec<usize>,
}

fn mode(info: &str) -> Option<Mode> {
    let mut words = info.split_whitespace();
    if words.next()? != "tes" {
        return None;
    }
    Some(match (words.next(), words.next(), words.next()) {
        (None, None, None) => Mode::Run,
        (Some("usage"), None, None) => Mode::Usage,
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

pub(super) fn extract(
    file: &Path,
    edition: &'static str,
    docs: &[Fragment],
    examples: &mut Vec<Example>,
) {
    let mut open: Option<(usize, u8, usize, Option<Example>)> = None;
    for doc in docs {
        let text = super::interface::prose_line(doc);
        if let Some((indent, symbol, width, example)) = &mut open {
            if marker(text)
                .is_some_and(|(_, ch, n, tail)| ch == *symbol && n >= *width && tail.is_empty())
            {
                if let Some((_, _, _, Some(mut example))) = open.take() {
                    example.end_line = doc.line + 1;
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
                    end_line: doc.line + 1,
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
        example.end_line = docs.last().unwrap().line + 1;
        examples.push(example);
    }
}

impl Example {
    pub(super) fn usage(&self) -> Option<super::TestDeclaration> {
        if self.mode != Mode::Usage {
            return None;
        }
        let (_, mut declarations) = native::declarations(Path::new(CONSUMER), &self.source).ok()?;
        if declarations.len() == 1 && matches!(declarations[0].id, TestDeclarationId::Table(_)) {
            declarations.pop()
        } else {
            None
        }
    }
}

impl Project {
    /// Execute documentation on the selected interface, once per defining
    /// source location, including public namespace members and re-exports.
    pub fn test_docs(mut self) -> Report {
        self.run_doc_tests()
    }

    pub(super) fn run_doc_tests(&mut self) -> Report {
        // Doc consumers can resolve additional embedded modules. Their bytes
        // are already in the toolchain identity; the preview sees only the
        // interface's source closure.
        let snapshot = self.doc_snapshot(&self.workspace.entry);
        let sites = self.doc_sites();
        let cases: Vec<_> = self
            .doc_examples()
            .into_iter()
            .map(|example| {
                let (line, result) = self.run_doc_example(&example);
                let (package, module) = &sites[&example.file];
                ExampleResult {
                    fence: Site {
                        package: *package,
                        module: module.clone(),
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
            environment: ENVIRONMENT.into(),
            toolchain: TOOLCHAIN.into(),
            snapshot,
            passed,
            failed: cases.len() - illustrations - passed,
            illustrations,
            cases,
        }
    }

    pub(super) fn doc_sites(&self) -> BTreeMap<PathBuf, (usize, PathBuf)> {
        let (_, ids) = self.package_order();
        self.files
            .iter()
            .map(|(file, resolved)| {
                let root = &resolved.package_root;
                let package = ids.get(root).copied().unwrap_or(ids.len());
                let relative = file.strip_prefix(root).unwrap_or(file);
                let module = if root == &self.workspace.root {
                    relative.to_owned()
                } else {
                    let meta = &self.workspace.packages[root];
                    PathBuf::from(format!(
                        "{}@{}",
                        meta.name,
                        meta.version.as_deref().unwrap_or("local")
                    ))
                    .join(relative)
                };
                (file.clone(), (package, module))
            })
            .collect()
    }

    pub(super) fn doc_snapshot(&self, module: &Path) -> String {
        let mut snapshot = blake3::Hasher::new();
        snapshot.update(b"tessera.doc-tests/2\0");
        snapshot.update(self.source_snapshot().as_bytes());
        let mut part = |bytes: &[u8]| {
            snapshot.update(&(bytes.len() as u64).to_le_bytes());
            snapshot.update(bytes);
        };
        part(
            module
                .strip_prefix(&self.workspace.root)
                .unwrap_or(module)
                .as_os_str()
                .as_encoded_bytes(),
        );
        part(ENVIRONMENT.as_bytes());
        part(TOOLCHAIN.as_bytes());
        let (roots, _) = self.package_order();
        for root in roots {
            if let Some(git) = self.workspace.observation_git.get(root) {
                part(b"git");
                part(git.origin.as_deref().unwrap_or("").as_bytes());
                part(git.commit.as_bytes());
                part(git.subtree.as_os_str().as_encoded_bytes());
            } else {
                part(b"local");
                part(
                    super::git::relative_path(&self.workspace.root, root)
                        .as_os_str()
                        .as_encoded_bytes(),
                );
            }
        }
        snapshot.finalize().to_hex().to_string()
    }

    pub(super) fn current_doc_report(&self, module: &Path, report: &Report) -> bool {
        report.environment == ENVIRONMENT
            && report.toolchain == TOOLCHAIN
            && report.snapshot == self.doc_snapshot(module)
    }

    pub(super) fn doc_examples(&self) -> Vec<Example> {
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
            Mode::Run | Mode::Usage => None,
        };
        let programs = match self.compile_doc(example) {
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
        for (linked, program) in programs {
            if let Err((line, reason)) = program.run_doc() {
                let line = linked
                    .origin(line)
                    .filter(|(file, _)| *file == Path::new(CONSUMER))
                    .map_or(0, |(_, line)| line);
                return (
                    line,
                    ResultKind::ExecutionFailed {
                        reason: reason.into(),
                    },
                );
            }
        }
        (0, ResultKind::Passed)
    }

    fn compile_doc(
        &mut self,
        example: &Example,
    ) -> Result<Vec<(super::Linked, crate::testing::Program)>, (usize, Diagnostic)> {
        let file = Path::new(CONSUMER);
        let syntax_error = |error: String| (consumer_line(&error).unwrap_or(0), Diagnostic::Syntax);
        let (production, tests) =
            native::declarations(file, &example.source).map_err(syntax_error)?;
        let module =
            syntax::parse_code(file, &production, example.edition).map_err(syntax_error)?;
        let [test] = tests.as_slice() else {
            return Err((0, Diagnostic::Structure));
        };
        let valid = match example.mode {
            Mode::Usage => matches!(test.id, TestDeclarationId::Table(_)),
            _ => matches!(test.id, TestDeclarationId::Test(_)),
        };
        if !valid || !module.definitions.is_empty() {
            return Err((test.header.line + 1, Diagnostic::Structure));
        }
        let mut consumer = self
            .doc_consumer(module)
            .map_err(|line| (line, Diagnostic::Import))?;
        let mut cases = Vec::new();
        let case_id = |row| TestCaseId {
            module: CONSUMER.into(),
            declaration: test.id.clone(),
            row,
        };
        if matches!(test.id, TestDeclarationId::Table(_)) {
            let mut target =
                self.doc_references(&consumer, std::slice::from_ref(&test.header), false)?;
            // Usage rows describe a public member of this consumer interface.
            let Some(reference) = target.pop().filter(|r| r.site.end == test.header.end) else {
                return Err((test.header.line + 1, Diagnostic::Structure));
            };
            for row in &test.rows {
                let mut references =
                    self.doc_references(&consumer, std::slice::from_ref(&row.arguments), true)?;
                references.extend(self.doc_references(
                    &consumer,
                    std::slice::from_ref(&row.expected),
                    true,
                )?);
                cases.push(TestCase {
                    id: case_id(Some(row.id.clone())),
                    file: file.to_owned(),
                    site: row.arguments.clone(),
                    target: Some(reference.target.clone()),
                    through: reference.through.clone(),
                    references,
                });
            }
        } else {
            cases.push(TestCase {
                id: case_id(None),
                file: file.to_owned(),
                site: test.header.clone(),
                target: None,
                through: vec![],
                references: self.doc_references(&consumer, &test.body, false)?,
            });
        }
        consumer.module.tests = tests;
        self.files.insert(file.to_owned(), consumer);
        let compiled = cases
            .iter()
            .map(|case| self.compile_native(case, None))
            .collect::<Result<_, _>>();
        self.files.remove(file);
        compiled.map_err(|error| {
            consumer_line(&error)
                .map_or((0, Diagnostic::Backend), |line| (line, Diagnostic::Compile))
        })
    }

    fn doc_references(
        &mut self,
        consumer: &super::resolve::Resolved,
        fragments: &[Fragment],
        arguments: bool,
    ) -> Result<Vec<super::Reference>, (usize, Diagnostic)> {
        let mut references =
            super::forms::of_parts(fragments, Language::of(consumer.module.edition), arguments)
                .map_err(|(at, _)| (at.line + 1, Diagnostic::Syntax))?;
        if !references.is_empty() {
            self.load_forms(Path::new(CONSUMER), &mut vec![])
                .map_err(|_| (0, Diagnostic::Import))?;
        }
        for path in crate::names::test_references(fragments) {
            let reference = self.value_reference(consumer, &path).map_err(|error| {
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
        Ok(references)
    }
}

fn consumer_line(error: &str) -> Option<usize> {
    let tail = error.strip_prefix(CONSUMER)?.strip_prefix(':')?;
    let tail = tail.strip_prefix("line ").unwrap_or(tail);
    tail.split_once(':')?.0.parse().ok()
}
