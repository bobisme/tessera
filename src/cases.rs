//! Portable public cases for deterministic graph and native property runs.
use crate::language::Language;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use crate::{
    FailureClass, Graph, SourceSpan, check,
    modules::{self, Project, Workspace},
};

const SCHEMA_VERSION: u32 = 1;
pub const MAX_CASE_BYTES: usize = 16 * 1024;

mod property;
pub use property::{PropertyCase, PublicPropertySource};
pub mod repair;

/// Read only the case kind. The matching decoder validates the whole case.
pub fn is_property_case(bytes: &[u8]) -> Result<bool, String> {
    #[derive(Deserialize)]
    struct Header {
        kind: Option<String>,
    }
    if bytes.len() > MAX_CASE_BYTES {
        return Err("case exceeds the size limit".into());
    }
    serde_json::from_slice::<Header>(bytes)
        .map(|header| header.kind.as_deref() == Some("native_property"))
        .map_err(|_| "invalid public case schema".into())
}

// Frozen generator v1 parameters. Changes to the separate check search
// should not change the meaning of an existing draw index.
const V1_ALPHABET: &[i64] = &[0, 1, -1, 2, i64::MIN, i64::MAX];
pub(crate) const V1_MAX_LENGTH: u32 = 4;

pub(crate) fn generated_vectors() -> impl Iterator<Item = Vec<i64>> {
    check::inputs(V1_ALPHABET, V1_MAX_LENGTH)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Entry {
    Legacy,
    Main,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceIdentity {
    edition: String,
    snapshot: String,
}

/// A caller must authorize both the exact source snapshot and its derived
/// metadata as public before constructing this identity.
pub struct PublicSource {
    path: PathBuf,
    source: String,
    identity: SourceIdentity,
    entry: Entry,
}

struct CaseGraph {
    graph: Graph,
    linked: Option<modules::Linked>,
}

impl PublicSource {
    pub fn load(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path
            .as_ref()
            .canonicalize()
            .map_err(|_| "could not resolve case source file")?;
        if !path.is_file()
            || path.extension().is_none_or(|ext| ext != "tes")
            || Workspace::owns_file(&path)?
        {
            return Err("case commands require a standalone .tes source file".into());
        }
        let source = fs::read_to_string(&path).map_err(|_| "could not read case source file")?;
        let production = modules::production_source(&source);
        let entry = if modules::has_main(&production)
            || modules::has_interface(&production, Language::of(modules::EDITION))
        {
            Entry::Main
        } else {
            Entry::Legacy
        };
        Ok(Self {
            path,
            identity: SourceIdentity {
                edition: modules::EDITION.into(),
                snapshot: modules::standalone_source_id(modules::EDITION, &source)
                    .to_hex()
                    .to_string(),
            },
            source,
            entry,
        })
    }

    fn graph(&self) -> Result<CaseGraph, String> {
        match self.entry {
            Entry::Legacy => Ok(CaseGraph {
                graph: crate::parse(&self.source)?,
                linked: None,
            }),
            Entry::Main => {
                let path = self.path.clone();
                let production = modules::production_source(&self.source);
                if !modules::parse(&path, &production)?.imports.is_empty() {
                    return Err("case commands do not support source imports".into());
                }
                let root = path.parent().ok_or("missing source directory")?;
                let workspace = Workspace::standalone(path.clone(), root.into());
                let project = Project::from_overlays(
                    workspace,
                    BTreeMap::from([(path, self.source.clone())]),
                )?;
                let linked = project.link_entry(Some("main"), false)?;
                let graph = linked.graph().map_err(|e| linked.diagnostic(e))?;
                Ok(CaseGraph {
                    graph,
                    linked: Some(linked),
                })
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Classification {
    Public,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Input {
    IntVector { values: Vec<i64> },
}

impl Input {
    fn values(&self) -> &[i64] {
        match self {
            Self::IntVector { values } => values,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum GeneratorKind {
    ExhaustiveIntVector,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Generator {
    kind: GeneratorKind,
    version: u32,
}

pub(crate) const GENERATOR: Generator = Generator {
    kind: GeneratorKind::ExhaustiveIntVector,
    version: 1,
};

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bounds {
    max_length: u32,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Provenance {
    Original { draw: u32 },
    Minimized { draw: u32, original_input: Input },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ModelKind {
    Files,
    Network,
    Process,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelReference {
    kind: ModelKind,
    version: u32,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CaseFailureClass {
    Arithmetic,
    Bounds,
    Postcondition,
    PredicateEvaluation,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Site {
    line: u32,
    start: u32,
    end: u32,
}

impl Site {
    pub(crate) fn from_span(span: &SourceSpan) -> Result<Self, String> {
        let position =
            |value: usize| u32::try_from(value).map_err(|_| "failure site is out of range");
        Ok(Self {
            line: position(span.line)?,
            start: position(span.start)?,
            end: position(span.end)?,
        })
    }

    fn valid(&self) -> bool {
        self.line > 0 && self.start <= self.end
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectedFailure {
    class: CaseFailureClass,
    declaration: Site,
    #[serde(skip_serializing_if = "Option::is_none")]
    call: Option<Site>,
}

impl ExpectedFailure {
    fn observe(program: &CaseGraph, input: &[i64]) -> Result<Option<Self>, String> {
        let Err(failure) = program.graph.execute_checked(input.to_vec(), false) else {
            return Ok(None);
        };
        let failure = match &program.linked {
            Some(linked) => linked.execution_failure(failure),
            None => failure,
        };
        let class = match failure.class {
            FailureClass::Arithmetic => CaseFailureClass::Arithmetic,
            FailureClass::Bounds => CaseFailureClass::Bounds,
            FailureClass::Postcondition => CaseFailureClass::Postcondition,
            FailureClass::PredicateEvaluation => CaseFailureClass::PredicateEvaluation,
            _ => return Err("failure class is unsupported for public cases".into()),
        };
        let declaration = failure
            .declaration
            .as_deref()
            .ok_or("failure has no replayable site")?;
        Ok(Some(Self {
            class,
            declaration: Site::from_span(declaration)?,
            call: failure.call.as_deref().map(Site::from_span).transpose()?,
        }))
    }

    fn valid(&self) -> bool {
        self.declaration.valid() && self.call.as_ref().is_none_or(Site::valid)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    schema_version: u32,
    classification: Classification,
    source: SourceIdentity,
    entry: Entry,
    generator: Generator,
    bounds: Bounds,
    input: Input,
    provenance: Provenance,
    expected_failure: ExpectedFailure,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<ModelReference>,
}

impl Case {
    /// Try one generator draw, or enumerate until an admitted input fails.
    pub fn generate(source: &PublicSource, draw: Option<u32>) -> Result<Self, String> {
        let program = source.graph()?;
        let first = draw.unwrap_or(0) as usize;
        let count = if draw.is_some() { 1 } else { usize::MAX };
        let mut admitted = 0;
        for (draw, values) in generated_vectors().enumerate().skip(first).take(count) {
            if program.graph.admit(&values).is_err() {
                continue;
            }
            admitted += 1;
            if let Some(expected_failure) = ExpectedFailure::observe(&program, &values)? {
                return Ok(Self {
                    schema_version: SCHEMA_VERSION,
                    classification: Classification::Public,
                    source: source.identity.clone(),
                    entry: source.entry,
                    generator: GENERATOR,
                    bounds: Bounds {
                        max_length: V1_MAX_LENGTH,
                    },
                    input: Input::IntVector { values },
                    provenance: Provenance::Original { draw: draw as u32 },
                    expected_failure,
                    model: None,
                });
            }
        }
        if admitted == 0 {
            return Err("case generation inconclusive: no admitted inputs".into());
        }
        Err(format!(
            "no failure in {admitted} admitted inputs; search is bounded"
        ))
    }

    pub fn replay(&self, source: &PublicSource) -> Result<(), String> {
        self.check_source(source)?;
        self.replay_graph(&source.graph()?)
    }

    /// Delete one element at a time, preserving the exact failure and keeping
    /// the authorized original input alongside the minimized one.
    pub fn shrink(mut self, source: &PublicSource) -> Result<Self, String> {
        self.check_source(source)?;
        let program = source.graph()?;
        self.replay_graph(&program)?;
        let mut reduced = self.input.values().to_vec();
        loop {
            let mut next = None;
            for i in 0..reduced.len() {
                let mut values = reduced.clone();
                values.remove(i);
                if program.graph.admit(&values).is_ok()
                    && ExpectedFailure::observe(&program, &values)?.as_ref()
                        == Some(&self.expected_failure)
                {
                    next = Some(values);
                    break;
                }
            }
            let Some(next) = next else { break };
            reduced = next;
        }
        if reduced == self.input.values() {
            return Err("no smaller case found by single-element deletion".into());
        }
        let input = std::mem::replace(&mut self.input, Input::IntVector { values: reduced });
        if let Provenance::Original { draw } = self.provenance {
            self.provenance = Provenance::Minimized {
                draw,
                original_input: input,
            };
        }
        Ok(self)
    }

    fn replay_graph(&self, program: &CaseGraph) -> Result<(), String> {
        let reproduce = |input: &Input, mismatch: &str| -> Result<(), String> {
            let values = input.values();
            if program.graph.admit(values).is_err()
                || ExpectedFailure::observe(program, values)?.as_ref()
                    != Some(&self.expected_failure)
            {
                return Err(mismatch.into());
            }
            Ok(())
        };
        match &self.provenance {
            Provenance::Original { .. } => {
                reproduce(&self.input, "original failure did not reproduce")
            }
            Provenance::Minimized { original_input, .. } => {
                reproduce(original_input, "original failure did not reproduce")?;
                reproduce(&self.input, "minimized failure did not reproduce")
            }
        }
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_CASE_BYTES {
            return Err("case exceeds the size limit".into());
        }
        // Serde's diagnostic can quote raw values (including rejected private
        // metadata). Do not copy it to replay diagnostics.
        let case: Self = serde_json::from_slice(bytes).map_err(|_| "invalid public case schema")?;
        case.validate()?;
        Ok(case)
    }

    pub fn to_json(&self) -> Result<String, String> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|_| "could not encode public case".into())
    }

    fn check_source(&self, source: &PublicSource) -> Result<(), String> {
        self.validate()?;
        if self.model.is_some() {
            return Err("case requires an unsupported simulation model".into());
        }
        if self.source != source.identity {
            return Err("case source snapshot does not match".into());
        }
        if self.entry != source.entry {
            return Err("case entry does not match".into());
        }
        Ok(())
    }

    pub fn is_minimized(&self) -> bool {
        matches!(self.provenance, Provenance::Minimized { .. })
    }

    fn validate(&self) -> Result<(), String> {
        if self.schema_version != SCHEMA_VERSION {
            return Err("unsupported case schema version".into());
        }
        if !is_snapshot(&self.source.snapshot) {
            return Err("invalid case source snapshot".into());
        }
        if self.source.edition != crate::modules::EDITION {
            return Err("unsupported case edition".into());
        }
        if !self.expected_failure.valid() {
            return Err("invalid case failure site".into());
        }
        if self.model.as_ref().is_some_and(|model| model.version == 0) {
            return Err("invalid simulation model version".into());
        }
        if self.generator != GENERATOR {
            return Err("unsupported case generator version".into());
        }
        if self.bounds.max_length > V1_MAX_LENGTH {
            return Err("unsupported case bounds".into());
        }
        let (draw, original) = match &self.provenance {
            Provenance::Original { draw } => (*draw, self.input.values()),
            Provenance::Minimized {
                draw,
                original_input,
            } => {
                let original = original_input.values();
                let reduced = self.input.values();
                if reduced.len() >= original.len() || !is_subsequence(reduced, original) {
                    return Err("minimized input must delete elements from the original".into());
                }
                (*draw, original)
            }
        };
        if !check::inputs(V1_ALPHABET, self.bounds.max_length)
            .nth(draw as usize)
            .is_some_and(|input| input == original)
        {
            return Err("case input does not match its original generator draw".into());
        }
        Ok(())
    }
}

fn is_snapshot(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_subsequence(reduced: &[i64], original: &[i64]) -> bool {
    let mut original = original.iter();
    reduced.iter().all(|x| original.any(|y| x == y))
}
