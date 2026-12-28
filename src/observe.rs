//! Static descriptions of the checked integer interpreter. Selected work is
//! a dispatch decision, not evidence that the work was attempted.
pub mod arrays;
pub mod collection;
pub mod coverage;
pub mod device;
pub mod effects;
pub mod events;
pub mod export;
pub mod output;
pub mod profile;
pub mod query;
pub mod values;

#[derive(Clone, Copy)]
pub(crate) enum Progress {
    Enter(Option<std::cmp::Ordering>),
    Finished(Option<crate::FailureClass>),
    BodyEnter,
    BodyFinished(Option<crate::FailureClass>),
}
mod policy;
mod source;

pub use policy::{CapturePolicy, Classification, Grant};
pub use source::{
    Definition, Dependency, Location, Match, MatchKind, Newlines, Package, Rename, Role, Site,
    Snapshot, Sources,
};

use crate::language::Language;
use crate::{Graph, Op, SourceSpan, Ty, modules, parse_graph, verification::Claim};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const DICTIONARY_VERSION: u32 = 1;
const RUNTIME: &str = concat!("tessera-integer-interpreter-v1/", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    Metadata,
    /// The local requester authorizes fingerprints of the exact source and
    /// resolved syntax, including literals. Use only on shareable sources.
    LocalSource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Optimized,
    Reference,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dictionary {
    pub version: u32,
    pub id: String,
    pub recipe_id: Option<String>,
    pub plan_id: Option<String>,
    pub policy: Policy,
    pub runtime: String,
    pub specialization: Specialization,
    pub sources: Option<Sources>,
    pub slots: Vec<Slot>,
    pub operations: Vec<Operation>,
    pub results: Vec<usize>,
    pub calls: Vec<Call>,
    pub contracts: Vec<Contract>,
    pub work: Vec<Work>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Specialization {
    pub id: usize,
    pub entry: Option<usize>,
    pub input: SlotType,
    pub target: String,
    pub numeric_policy: String,
    pub mode: Mode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotType {
    IntVector,
    OrderedCounts,
    Int,
    // Recordings made before bn-3w3gm say `real`, for the same binary64 values.
    #[serde(rename = "f64", alias = "real")]
    Real,
    #[serde(rename = "f64_vector", alias = "real_vector")]
    RealVector,
    Bool,
    Tuple,
}

impl From<Ty> for SlotType {
    fn from(value: Ty) -> Self {
        match value {
            Ty::Vector => Self::IntVector,
            Ty::Counts => Self::OrderedCounts,
            Ty::Int => Self::Int,
            Ty::Real => Self::Real,
            Ty::Reals => Self::RealVector,
            Ty::Bool => Self::Bool,
            Ty::Tuple => Self::Tuple,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    pub id: usize,
    pub ty: SlotType,
    pub producer: Option<usize>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    pub id: usize,
    pub specialization: usize,
    pub kind: String,
    pub inputs: Vec<usize>,
    pub output: usize,
    pub origin: Option<usize>,
    pub expansion: Option<usize>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub id: usize,
    pub origin: Option<usize>,
    pub parent: Option<usize>,
    /// A cache hit uses the existing expansion, with this call's own origin.
    pub expansion: usize,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    pub id: usize,
    pub kind: ContractKind,
    pub slot: Option<usize>,
    pub origin: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractKind {
    Requires,
    Ensures,
    HelperRequires,
    HelperEnsures,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkKind {
    Interpret,
    StableFrequencyPrefix,
    VectorPrefix,
    PartitionRank,
    LinearDistance,
    CheckRequires,
    CheckEnsures,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Work {
    pub id: usize,
    pub kind: WorkKind,
    /// Operations whose evaluation this work implements; may be many-to-many.
    pub operations: Vec<usize>,
    pub contract: Option<usize>,
    pub selected: bool,
}

pub(crate) fn node_work_id(slot: usize, optimized: bool) -> usize {
    2 * slot - 1 + usize::from(optimized)
}

pub(crate) fn clause_work_id(nodes: usize, clause: usize) -> usize {
    2 * nodes + clause + 1
}

#[derive(Default)]
pub(crate) struct Origins {
    pub(crate) bindings_only: bool,
    pub(crate) synthetic: bool,
    pub(crate) parent: Option<usize>,
    pub(crate) slots: Vec<Option<usize>>,
    pub(crate) calls: Vec<InlineCall>,
    pub(crate) bindings: Vec<values::Binding>,
    pub(crate) expanded_definitions: std::collections::HashSet<String>,
}

pub(crate) struct InlineCall {
    pub(crate) parent: Option<usize>,
    span: SourceSpan,
    expansion: usize,
}

impl Origins {
    pub(crate) fn call(&mut self, span: SourceSpan, expansion: Option<usize>) -> usize {
        let id = self.calls.len();
        self.calls.push(InlineCall {
            parent: self.parent,
            span,
            expansion: expansion.unwrap_or(id),
        });
        id
    }
}

impl Dictionary {
    /// Source granted by the owner of a standalone in-memory revision. The
    /// placeholder is used only as a dictionary key; it is never opened.
    pub(crate) fn for_revision(graph: &Graph, text: &str) -> Result<Self, String> {
        let name = Path::new("revision.tes");
        let linked = modules::Linked::standalone(name, text.into());
        Self::for_linked_revision(graph, text, name, &linked)
    }

    pub(crate) fn for_linked_revision(
        graph: &Graph,
        text: &str,
        name: &Path,
        linked: &modules::Linked,
    ) -> Result<Self, String> {
        let sources = source::Builder::standalone(name, text, modules::EDITION);
        Self::build(graph, Mode::Reference, Some((sources, linked)))
    }

    pub fn inspect_path(
        path: &Path,
        only: Option<&str>,
        edition: Option<&str>,
        mode: Mode,
        policy: Policy,
    ) -> Result<Self, String> {
        // This convenience entry point is for a trusted local caller explicitly
        // requesting an inventory. Hosted callers supply independent grants.
        let grant = match policy {
            Policy::Metadata => Grant::Metadata,
            Policy::LocalSource => Grant::Source,
        };
        Self::inspect_path_with_capture(
            path,
            only,
            edition,
            mode,
            CapturePolicy::new(grant, grant, grant, grant),
            Classification::Public,
            match policy {
                Policy::Metadata => Classification::Unknown,
                Policy::LocalSource => Classification::Public,
            },
        )
    }

    /// `metadata` classifies the static graph inventory; `source` classifies
    /// the entire loaded source closure and derived fingerprints. The caller
    /// must establish these classifications and authorize source loading
    /// independently before using this interface.
    pub fn inspect_path_with_capture(
        path: &Path,
        only: Option<&str>,
        edition: Option<&str>,
        mode: Mode,
        policy: CapturePolicy,
        metadata: Classification,
        source: Classification,
    ) -> Result<Self, String> {
        load_graph(path, only, edition, mode, policy, metadata, source)
            .map(|loaded| loaded.dictionary)
    }
}

struct LoadedGraph {
    graph: Graph,
    dictionary: Dictionary,
    paths: Vec<std::path::PathBuf>,
}

fn load_graph(
    path: &Path,
    only: Option<&str>,
    edition: Option<&str>,
    mode: Mode,
    policy: CapturePolicy,
    metadata: Classification,
    source: Classification,
) -> Result<LoadedGraph, String> {
    policy.check_metadata(metadata)?;
    let source_granted = policy.allows_source(source);
    // Do not fall back to diagnostics that may contain paths or source.
    let unavailable = |_| "dictionary unavailable for this source or entry".to_string();
    let package_path = path.is_dir() || path.ends_with("tessera.toml");
    if !package_path && only.is_none() {
        let exact = std::fs::read_to_string(path)
            .map_err(|_| "dictionary unavailable for this source or entry")?;
        let text = modules::production_source(&exact);
        if !modules::has_main(&text)
            && !modules::has_interface(&text, Language::of(edition.unwrap_or(modules::EDITION)))
            && !modules::Workspace::owns_file(path).map_err(unavailable)?
        {
            let edition = modules::supported_edition(edition.unwrap_or(modules::EDITION))
                .map_err(unavailable)?;
            let stripped = crate::source::strip(&text).map_err(unavailable)?;
            let linked = modules::Linked::standalone(path, stripped);
            let sources =
                source_granted.then(|| source::Builder::standalone(path, &exact, edition));
            return lower_graph(&linked, sources, mode);
        }
    }
    let project =
        modules::Project::load_with_sources(path, edition, source_granted).map_err(unavailable)?;
    let linked = project
        .link_entry(only, package_path)
        .map_err(unavailable)?;
    let sources = source_granted.then(|| source::Builder::project(&project, &linked));
    lower_graph(&linked, sources, mode)
}

fn lower_graph(
    linked: &modules::Linked,
    sources: Option<source::Builder>,
    mode: Mode,
) -> Result<LoadedGraph, String> {
    let graph = lower_integer_source(&linked.source, sources.as_ref().map(|_| Origins::default()))?;
    let paths = sources
        .as_ref()
        .map_or_else(Vec::new, source::Builder::paths);
    let dictionary = Dictionary::build(&graph, mode, sources.map(|sources| (sources, linked)))?;
    Ok(LoadedGraph {
        graph,
        dictionary,
        paths,
    })
}

fn lower_integer_source(source: &str, origins: Option<Origins>) -> Result<Graph, String> {
    if !crate::report_header(source) && crate::composite::Program::uses_extensions(source) {
        return Err("dictionary requires the integer graph interpreter".into());
    }
    parse_graph(source, None, origins)
        .map_err(|_| "dictionary unavailable for this integer graph".into())
}

impl Dictionary {
    fn build(
        graph: &Graph,
        mode: Mode,
        mut source: Option<(source::Builder, &modules::Linked)>,
    ) -> Result<Self, String> {
        let mut dictionary = Self {
            version: DICTIONARY_VERSION,
            id: String::new(),
            recipe_id: None,
            plan_id: None,
            policy: if source.is_some() {
                Policy::LocalSource
            } else {
                Policy::Metadata
            },
            runtime: RUNTIME.into(),
            specialization: Specialization {
                id: 0,
                entry: source.as_ref().and_then(|(s, _)| s.entry()),
                input: SlotType::IntVector,
                target: "cpu".into(),
                numeric_policy: "checked_i64_finite_f64".into(),
                mode,
            },
            sources: None,
            slots: vec![Slot {
                id: 0,
                ty: SlotType::IntVector,
                producer: None,
            }],
            operations: Vec::new(),
            results: graph.outputs.iter().map(|(_, slot)| *slot).collect(),
            calls: Vec::new(),
            contracts: Vec::new(),
            work: Vec::new(),
        };
        let origins = graph.observation_origins.as_ref().filter(|o| !o.synthetic);
        let completion_sites = source.as_ref().map(|(_, linked)| &linked.completion_sites);
        let mut site = |role, line, span| {
            let (source, linked) = source.as_mut()?;
            origins?;
            source.site(linked, role, line, span)
        };
        if let Some(origins) = origins {
            for (id, call) in origins.calls.iter().enumerate() {
                dictionary.calls.push(Call {
                    id,
                    origin: site(source::Role::Call, call.span.line, Some(&call.span)),
                    parent: call.parent,
                    expansion: call.expansion,
                });
            }
        }
        let prefix = graph.prefix_choices();
        for (index, node) in graph.nodes.iter().enumerate() {
            let slot = index + 1;
            let hole = completion_sites.is_some_and(|sites| sites.contains_key(&node.line));
            let mut inputs = vec![node.source];
            if let Op::Binary(_, rhs) = node.op {
                inputs.push(rhs);
            }
            dictionary.slots.push(Slot {
                id: slot,
                ty: node.ty.into(),
                producer: Some(slot),
            });
            dictionary.operations.push(Operation {
                id: slot,
                specialization: 0,
                kind: if hole { "hole" } else { node.op.operation() }.into(),
                inputs,
                output: slot,
                origin: site(
                    source::Role::Operation,
                    node.line,
                    node.operation_span.as_ref(),
                ),
                expansion: origins.and_then(|o| o.slots[index]),
            });
            let optimized = match prefix[index] {
                Some(Claim::StablePrefix { .. }) => Some(WorkKind::StableFrequencyPrefix),
                Some(Claim::VectorPrefix { .. }) => Some(WorkKind::VectorPrefix),
                Some(_) => unreachable!("integer prefix rewrite"),
                None => node.optimized_work(),
            };
            dictionary.work.push(Work {
                id: node_work_id(slot, false),
                kind: WorkKind::Interpret,
                operations: vec![slot],
                contract: None,
                selected: mode == Mode::Reference || optimized.is_none(),
            });
            if let Some(kind) = optimized {
                dictionary.work.push(Work {
                    id: node_work_id(slot, true),
                    kind,
                    operations: vec![slot],
                    contract: None,
                    selected: mode == Mode::Optimized,
                });
            }
        }
        let contracts = graph
            .contracts
            .iter()
            .map(|c| (c, false))
            .chain(graph.helper_contracts.iter().map(|(_, c)| (c, true)));
        for (id, (clause, helper)) in contracts.enumerate() {
            let post = clause.output.is_some();
            dictionary.contracts.push(Contract {
                id,
                kind: match (helper, post) {
                    (false, false) => ContractKind::Requires,
                    (false, true) => ContractKind::Ensures,
                    (true, false) => ContractKind::HelperRequires,
                    (true, true) => ContractKind::HelperEnsures,
                },
                slot: (!helper).then_some(clause.slot),
                origin: site(source::Role::Contract, clause.line, None),
            });
            if !helper {
                dictionary.work.push(Work {
                    id: clause_work_id(graph.nodes.len(), id),
                    kind: if post {
                        WorkKind::CheckEnsures
                    } else {
                        WorkKind::CheckRequires
                    },
                    operations: vec![],
                    contract: Some(id),
                    selected: true,
                });
            }
        }
        if let Some((source, linked)) = source {
            dictionary.sources = Some(source.finish());
            let recipe = digest(
                "recipe",
                &(
                    dictionary.version,
                    &dictionary.runtime,
                    dictionary.policy,
                    &dictionary.specialization,
                    &dictionary.sources,
                ),
            );
            // Lowered source binds static arguments, contracts and result
            // layout, which are deliberately absent from the metadata rows.
            let plan = digest(
                "plan",
                &(
                    &linked.source,
                    &dictionary.slots,
                    &dictionary.operations,
                    &dictionary.results,
                    &dictionary.contracts,
                    &dictionary.work,
                ),
            );
            dictionary.id = digest("dictionary", &(&recipe, &plan));
            dictionary.recipe_id = Some(recipe);
            dictionary.plan_id = Some(plan);
        } else {
            // No stable fingerprints of a withheld source (even its graph).
            dictionary.id = opaque_id().map_err(|_| "dictionary identity unavailable")?;
        }
        Ok(dictionary)
    }
}

fn opaque_id() -> Result<String, &'static str> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| "observation identity unavailable")?;
    Ok(blake3::Hash::from_bytes(bytes).to_hex().to_string())
}

impl Graph {
    /// Metadata-only inventory for this already-lowered graph.
    pub fn execution_dictionary(&self, mode: Mode) -> Result<Dictionary, String> {
        Dictionary::build(self, mode, None)
    }
}

/// Use serde for the data model, with a versioned encoding independent of
/// JSON formatting and map iteration order.
fn digest(domain: &str, value: &impl Serialize) -> String {
    let mut hash = blake3::Hasher::new_derive_key("tessera observation dictionary v1");
    fn bytes(hash: &mut blake3::Hasher, bytes: &[u8]) {
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    fn encode(hash: &mut blake3::Hasher, value: &serde_json::Value) {
        use serde_json::Value;
        match value {
            Value::Null => {
                hash.update(b"n");
            }
            Value::Bool(value) => {
                hash.update(if *value { b"t" } else { b"f" });
            }
            Value::Number(value) => {
                hash.update(b"#");
                bytes(hash, value.to_string().as_bytes());
            }
            Value::String(value) => {
                hash.update(b"s");
                bytes(hash, value.as_bytes());
            }
            Value::Array(values) => {
                hash.update(b"[");
                hash.update(&(values.len() as u64).to_le_bytes());
                for value in values {
                    encode(hash, value);
                }
            }
            Value::Object(values) => {
                hash.update(b"{");
                hash.update(&(values.len() as u64).to_le_bytes());
                let mut entries = values.iter().collect::<Vec<_>>();
                entries.sort_unstable_by_key(|(key, _)| *key);
                for (key, value) in entries {
                    bytes(hash, key.as_bytes());
                    encode(hash, value);
                }
            }
        }
    }
    bytes(&mut hash, domain.as_bytes());
    encode(
        &mut hash,
        &serde_json::to_value(value).expect("dictionary data"),
    );
    hash.finalize().to_hex().to_string()
}
