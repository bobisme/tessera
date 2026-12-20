//! Direct counters for one CPU interpreter plan and dispatch mode.
use super::{Counts, Inventory};
use crate::{
    ExecutionFailure, FailureClass,
    composite::Program,
    observe::{
        CapturePolicy, Classification, Mode, Progress,
        arrays::{
            ArrayBoundary, ArrayFailure, ArrayFallback, ArrayGuard, ArrayInput, ArrayPath,
            ArrayPrecision, ArraySite, RecordArray, SelectPath,
        },
        events::Count,
    },
};
use serde::{Serialize, Serializer};
use std::{collections::BTreeMap, fmt::Debug};

/// Cases with a runtime witness at a physical CPU array site.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryCase {
    /// The designated kernel loop took its zero-work path.
    Empty,
    /// The map has one invocation or the nonempty kernel has one term per result.
    Singleton,
    /// A runtime dimension equality or matrix product shape check failed.
    Incompatible,
    /// An integer dense product did not fit the SIMD tile dimensions.
    Unaligned,
    /// A checked kernel accumulation failed (including a nonfinite result).
    Overflow,
}

#[derive(Debug, Serialize)]
pub struct ArrayVariant {
    #[serde(serialize_with = "label")]
    pub path: ArrayPath,
    #[serde(serialize_with = "optional_label")]
    pub fallback: Option<ArrayFallback>,
    /// Distinct site attempts that selected this path with this reason.
    pub attempts: Count,
}

#[derive(Debug, Serialize)]
pub struct ArrayCoverageSite {
    #[serde(serialize_with = "label")]
    pub site: ArraySite,
    pub operation: &'static str,
    /// Absent for logical work without an independent physical execution site.
    pub counts: Option<Counts>,
    /// Only structurally eligible cases are listed. Zero is not a feasibility claim.
    pub boundaries: BTreeMap<BoundaryCase, Count>,
    /// Actual selections, without a guessed inventory of feasible alternatives.
    pub variants: Vec<ArrayVariant>,
    pub exclusion: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct ArrayCoverageReport<'a> {
    pub format_version: u16,
    pub target: &'static str,
    #[serde(serialize_with = "label")]
    pub mode: Mode,
    #[serde(serialize_with = "label")]
    pub precision: ArrayPrecision,
    pub sites: Vec<&'a ArrayCoverageSite>,
    pub physical_sites: Inventory,
    pub boundary_cases: Inventory,
    pub lower_bound: bool,
    pub unavailable: &'static [&'static str],
}

fn label<S: Serializer>(value: &impl Debug, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(&format_args!("{value:?}"))
}

fn optional_label<S: Serializer>(
    value: &Option<impl Debug>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match value {
        Some(value) => label(value, serializer),
        None => serializer.serialize_none(),
    }
}

pub struct ArrayCoverage<'p> {
    program: &'p Program,
    mode: Mode,
    precision: ArrayPrecision,
    inventory: ArrayInventory,
}

impl<'p> ArrayCoverage<'p> {
    /// Authorize metadata for all supplied inputs, checked failures and paths.
    pub fn new(
        program: &'p Program,
        mode: Mode,
        policy: CapturePolicy,
        class: Classification,
    ) -> Result<Self, String> {
        policy.check_metadata(class)?;
        let (precision, inventory) = program.array_coverage_inventory(mode)?;
        Ok(Self {
            program,
            mode,
            precision,
            inventory,
        })
    }

    /// Executes exactly once through the normal CPU array interpreter.
    pub fn run(&mut self, input: ArrayInput<'_>, dims: &str) -> Result<String, ExecutionFailure> {
        self.program
            .run_array_recorded(input, dims, self.mode, &mut self.inventory)
    }

    pub fn report(&self) -> ArrayCoverageReport<'_> {
        let sites = &self.inventory.0;
        let boundaries = || sites.values().flat_map(|site| site.boundaries.values());
        let lower_bound = boundaries().any(|count| count.overflow)
            || sites.values().any(|site| {
                site.counts.as_ref().is_some_and(Counts::saturated)
                    || site
                        .variants
                        .iter()
                        .any(|variant| variant.attempts.overflow)
            });
        ArrayCoverageReport {
            format_version: 1,
            target: "cpu_array_interpreter",
            mode: self.mode,
            precision: self.precision,
            sites: sites.values().collect(),
            physical_sites: Inventory::new(
                sites.len(),
                sites.values().filter_map(|site| {
                    site.counts
                        .as_ref()
                        .map(|counts| counts.attempts.value != 0)
                }),
            ),
            boundary_cases: Inventory::new(
                boundaries().count(),
                boundaries().map(|count| count.value != 0),
            ),
            lower_bound,
            unavailable: &[
                "Generated CPU and device target coverage.",
                "Independent constituent counts for fused attention and reverse passes.",
                "Independent callback body counts and exact loop iteration counts.",
            ],
        }
    }
}

#[derive(Default)]
pub(crate) struct ArrayInventory(BTreeMap<ArraySite, ArrayCoverageSite>);

impl ArrayInventory {
    pub(crate) fn add(
        &mut self,
        site: ArraySite,
        operation: &'static str,
        boundaries: &[BoundaryCase],
        exclusion: Option<&'static str>,
    ) {
        self.0.insert(
            site,
            ArrayCoverageSite {
                site,
                operation,
                counts: exclusion.is_none().then(Counts::default),
                boundaries: boundaries
                    .iter()
                    .map(|&case| (case, Count::default()))
                    .collect(),
                variants: Vec::new(),
                exclusion,
            },
        );
    }
}

pub(crate) struct ArraySelection {
    paths: Vec<(ArrayPath, Option<ArrayFallback>)>,
    singleton: bool,
    unaligned: bool,
}

impl SelectPath for ArraySelection {
    fn select(&mut self, path: ArrayPath, fallback: Option<ArrayFallback>) {
        if !self.paths.contains(&(path, fallback)) {
            self.paths.push((path, fallback));
        }
    }

    fn boundary(&mut self, case: ArrayBoundary) {
        match case {
            ArrayBoundary::Singleton => self.singleton = true,
            ArrayBoundary::Unaligned => self.unaligned = true,
        }
    }
}

impl RecordArray for ArrayInventory {
    type Selection = ArraySelection;

    fn measure<R, E: ArrayFailure>(
        &mut self,
        id: ArraySite,
        _: ArrayPrecision,
        initial: ArrayPath,
        run: impl FnOnce(&mut ArraySelection) -> Result<R, E>,
    ) -> Result<R, E> {
        let site = self.0.get_mut(&id).expect("frozen CPU array site");
        let counts = site.counts.as_mut().expect("physical CPU array site");
        counts.update(Progress::Enter(None));
        let mut observed = ArraySelection {
            paths: Vec::new(),
            singleton: false,
            unaligned: false,
        };
        let result = run(&mut observed);
        let failure = result.as_ref().err().map(ArrayFailure::array_failure_class);
        counts.update(Progress::Finished(failure));
        if observed.paths.is_empty() {
            observed.paths.push((initial, None));
        }
        let has_path = |wanted| observed.paths.iter().any(|&(path, _)| path == wanted);
        for (case, count) in &mut site.boundaries {
            let reached = match case {
                BoundaryCase::Empty => has_path(ArrayPath::Empty),
                BoundaryCase::Singleton => observed.singleton,
                BoundaryCase::Incompatible => {
                    has_path(ArrayPath::GuardRejected(
                        ArrayGuard::CompatibleProductDimensions,
                    )) || matches!(id, ArraySite::Guard(..))
                        && failure == Some(FailureClass::Bounds)
                }
                BoundaryCase::Unaligned => observed.unaligned,
                BoundaryCase::Overflow => {
                    failure == Some(FailureClass::Arithmetic)
                        && !has_path(ArrayPath::NotEntered)
                        && !has_path(ArrayPath::Empty)
                }
            };
            if reached {
                count.add(1);
            }
        }
        for (path, fallback) in observed.paths {
            if let Some(variant) = site
                .variants
                .iter_mut()
                .find(|row| row.path == path && row.fallback == fallback)
            {
                variant.attempts.add(1);
            } else {
                site.variants.push(ArrayVariant {
                    path,
                    fallback,
                    attempts: Count {
                        value: 1,
                        overflow: false,
                    },
                });
            }
        }
        result
    }
}
