//! Passive binding summaries from one checked integer interpreter build.
use super::{CapturePolicy, Classification, Mode, Origins};
use crate::{ExecutionFailure, Graph, RunOutput, Value, language::Language, modules, syntax_tree};
use serde::Serialize;
use std::{fmt, mem::size_of};

pub const MAX_REQUESTS: usize = 128;

/// Names and run status require their own grants. Value capture is a separate
/// opt-in, intersected across all four participants when this is constructed.
#[derive(Clone, Copy, Debug, Default)]
pub struct Authorization {
    capture: CapturePolicy,
    source: Classification,
    presence: Classification,
    values: Classification,
    allow_values: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ValueGrants {
    pub application: bool,
    pub host: bool,
    pub requester: bool,
    pub destination: bool,
}

impl Authorization {
    /// Classifications are supplied by the trusted host and cover derived data,
    /// including dependencies controlling presence. The value permissions are
    /// supplied independently by application, host, requester and destination.
    pub fn new(
        capture: CapturePolicy,
        source: Classification,
        presence: Classification,
        values: Classification,
        grants: ValueGrants,
    ) -> Self {
        Self {
            capture,
            source,
            presence,
            values,
            allow_values: grants.application
                && grants.host
                && grants.requester
                && grants.destination,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// Exact spelling of `definition.binding` in the authored unit.
    pub selector: &'a str,
    pub summary: Summary,
}

#[derive(Clone, Copy, Debug)]
pub enum Summary {
    Scalar,
    MinMax,
}

/// Per-invocation limits. A passive request has no materialization allowance.
#[derive(Clone, Copy, Debug, Default)]
pub struct Budget {
    pub scan_bytes: usize,
    pub copy_bytes: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Cost {
    pub scanned_bytes: usize,
    pub copied_bytes: usize,
    pub materialized_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Observation {
    Int {
        value: i64,
    },
    #[serde(rename = "f64")]
    Real {
        value: f64,
    },
    Bool {
        value: bool,
    },
    IntRange {
        min: i64,
        max: i64,
    },
    #[serde(rename = "f64_range")]
    RealRange {
        min: f64,
        max: f64,
    },
    Empty,
    Eliminated,
    NotMaterialized,
    Withheld,
    NotReached,
    UnsupportedSummary,
    BudgetExceeded,
}

#[derive(Debug, Serialize)]
pub struct Report {
    /// In request order, without authored names, values of adjacent bindings,
    /// or diagnostic text from the application.
    pub observations: Vec<Observation>,
    pub cost: Cost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupError {
    Withheld,
    UnsupportedSource,
    TooManyRequests,
    InvalidSelector(usize),
    Missing(usize),
    Ambiguous(usize),
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Withheld => f.write_str("binding selectors withheld by policy"),
            Self::UnsupportedSource => {
                f.write_str("binding selectors require an authored integer graph")
            }
            Self::TooManyRequests => f.write_str("too many binding selectors"),
            Self::InvalidSelector(i) => write!(f, "invalid binding selector at request {i}"),
            Self::Missing(i) => write!(f, "missing binding selector at request {i}"),
            Self::Ambiguous(i) => write!(f, "ambiguous binding selector at request {i}"),
        }
    }
}

impl std::error::Error for SetupError {}

pub(crate) struct Binding {
    pub(crate) owner: String,
    pub(crate) name: String,
    pub(crate) slot: Option<usize>,
}

struct Selected {
    slot: usize,
    row: usize,
    summary: Summary,
}

/// Owns the exact lowered graph to which selectors resolved. There is no
/// attach-by-slot API and no way to reuse the resolution against a new graph.
pub struct Capture {
    graph: Graph,
    mode: Mode,
    build_id: String,
    budget: Budget,
    initial: Vec<Observation>,
    selected: Vec<Selected>,
}

impl Capture {
    /// Bind to an authored standalone integer source revision. Refuse before
    /// parsing or looking up names if the host has not authorized the view.
    pub fn new(
        source: &str,
        mode: Mode,
        authority: Authorization,
        requests: &[Request<'_>],
        budget: Budget,
    ) -> Result<Self, SetupError> {
        authority
            .capture
            .check_metadata(authority.presence)
            .map_err(|_| SetupError::Withheld)?;
        if !authority.capture.allows_source(authority.source) {
            return Err(SetupError::Withheld);
        }
        if requests.len() > MAX_REQUESTS {
            return Err(SetupError::TooManyRequests);
        }
        let mut graph = super::lower_integer_source(
            source,
            Some(Origins {
                bindings_only: true,
                ..Origins::default()
            }),
        )
        .map_err(|_| SetupError::UnsupportedSource)?;
        let origins = graph
            .observation_origins
            .take()
            .filter(|origins| !origins.synthetic)
            .ok_or(SetupError::UnsupportedSource)?;
        let allow_values = authority.allow_values && authority.values == Classification::Public;
        let mut initial = Vec::with_capacity(requests.len());
        let mut selected = Vec::with_capacity(requests.len());
        let erased = crate::modules::without_local_types(source);
        // A source that stands alone.
        let language = Language::of(modules::EDITION);
        let mut syntax = None;
        for (row, request) in requests.iter().enumerate() {
            let (owner, name) = request
                .selector
                .split_once('.')
                .filter(|(owner, name)| {
                    !owner.is_empty() && !name.is_empty() && !name.contains('.')
                })
                .ok_or(SetupError::InvalidSelector(row))?;
            let mut matching = origins
                .bindings
                .iter()
                .filter(|binding| binding.owner == owner && binding.name == name);
            let status = match (matching.next(), matching.next()) {
                (_, Some(_)) => return Err(SetupError::Ambiguous(row)),
                (Some(_), None) if !allow_values => Observation::Withheld,
                (Some(binding), None) => match binding.slot {
                    Some(slot) => {
                        selected.push(Selected {
                            slot,
                            row,
                            summary: request.summary,
                        });
                        Observation::NotReached
                    }
                    None => Observation::NotMaterialized,
                },
                (None, None)
                    if !origins.expanded_definitions.contains(owner)
                        && declared(
                            syntax.get_or_insert_with(|| syntax_tree::parse(&erased, language)),
                            owner,
                            name,
                        ) =>
                {
                    if allow_values {
                        Observation::Eliminated
                    } else {
                        Observation::Withheld
                    }
                }
                _ => return Err(SetupError::Missing(row)),
            };
            initial.push(status);
        }
        selected.sort_unstable_by_key(|selection| (selection.slot, selection.row));
        Ok(Self {
            graph,
            mode,
            build_id: super::digest(
                "binding summary build",
                &(env!("TESSERA_BUILD_ID"), source, mode),
            ),
            budget,
            initial,
            selected,
        })
    }

    pub fn build_id(&self) -> &str {
        &self.build_id
    }

    /// Execute once, preserving ordinary first failure and application output.
    /// A checked failure leaves subsequent selections `NotReached`.
    pub fn run_with<T>(
        &self,
        input: Vec<i64>,
        encode: impl Fn(&Value) -> T,
    ) -> (Result<RunOutput<T>, ExecutionFailure>, Report) {
        let mut report = Report {
            observations: self.initial.clone(),
            cost: Cost::default(),
        };
        let mut selected = self.selected.iter().peekable();
        let optimize = self.mode == Mode::Optimized;
        let result = if self.selected.is_empty() {
            self.graph.execute_checked(input, optimize)
        } else {
            self.graph
                .execute_with_values(input, optimize, |slot, value| {
                    while let Some(selection) = selected.next_if(|next| next.slot == slot) {
                        report.observations[selection.row] =
                            value.map_or(Observation::NotMaterialized, |value| {
                                summarize(value, selection.summary, self.budget, &mut report.cost)
                            });
                    }
                })
        };
        (
            result.map(|slots| RunOutput {
                trace: Vec::new(),
                fields: self.graph.encode_fields(&slots, encode),
            }),
            report,
        )
    }
}

// Only authored declarations in an unexpanded definition can take this path.
// Walk the binding pattern, never the RHS or a record field label.
fn declared(tree: &syntax_tree::Tree<'_>, owner: &str, name: &str) -> bool {
    use syntax_tree::NodeKind::*;
    fn names(tree: &syntax_tree::Tree<'_>, id: usize, name: &str) -> bool {
        let node = &tree.nodes[id];
        match node.kind {
            Name => tree.text(id) == name,
            Group | Tuple | Record => node.children.iter().any(|&id| names(tree, id, name)),
            Field => node
                .children
                .last()
                .is_some_and(|&id| names(tree, id, name)),
            _ => false,
        }
    }
    tree.nodes[tree.root].children.iter().any(|&id| {
        let node = &tree.nodes[id];
        if node.kind != Definition {
            return false;
        }
        let mut children = node.children.iter().copied();
        children
            .find(|&id| tree.nodes[id].kind == Name)
            .is_some_and(|id| tree.text(id) == owner)
            && children.any(|id| {
                tree.nodes[id].kind == Suite
                    && tree.nodes[id].children.iter().any(|&id| {
                        let node = &tree.nodes[id];
                        node.kind == Binding && names(tree, node.children[0], name)
                    })
            })
    })
}

fn summarize(value: &Value, summary: Summary, budget: Budget, cost: &mut Cost) -> Observation {
    use Observation::*;
    let (scan, copy) = match (summary, value) {
        (Summary::Scalar, Value::Int(_)) => (0, size_of::<i64>()),
        (Summary::Scalar, Value::Real(_)) => (0, size_of::<f64>()),
        (Summary::Scalar, Value::Bool(_)) => (0, size_of::<bool>()),
        (Summary::MinMax, Value::Vector(xs)) if !xs.is_empty() => {
            (size_of_val(xs.as_slice()), 2 * size_of::<i64>())
        }
        (Summary::MinMax, Value::Reals(xs)) if !xs.is_empty() => {
            (size_of_val(xs.as_slice()), 2 * size_of::<f64>())
        }
        (Summary::MinMax, Value::Vector(_) | Value::Reals(_)) => return Empty,
        _ => return UnsupportedSummary,
    };
    if scan > budget.scan_bytes - cost.scanned_bytes || copy > budget.copy_bytes - cost.copied_bytes
    {
        return BudgetExceeded;
    }
    cost.scanned_bytes += scan;
    cost.copied_bytes += copy;
    match (summary, value) {
        (Summary::Scalar, Value::Int(value)) => Int { value: *value },
        (Summary::Scalar, Value::Real(value)) => Real { value: *value },
        (Summary::Scalar, Value::Bool(value)) => Bool { value: *value },
        (Summary::MinMax, Value::Vector(xs)) => {
            let (min, max) = range(xs, i64::cmp);
            IntRange { min, max }
        }
        (Summary::MinMax, Value::Reals(xs)) => {
            let (min, max) = range(xs, f64::total_cmp);
            RealRange { min, max }
        }
        _ => unreachable!("only supported summaries are charged"),
    }
}

fn range<T: Copy>(xs: &[T], cmp: impl Fn(&T, &T) -> std::cmp::Ordering) -> (T, T) {
    let (first, rest) = xs.split_first().unwrap();
    let (mut min, mut max) = (*first, *first);
    for &x in rest {
        if cmp(&x, &min).is_lt() {
            min = x;
        }
        if cmp(&x, &max).is_gt() {
            max = x;
        }
    }
    (min, max)
}
