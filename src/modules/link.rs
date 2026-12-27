//! Bridge resolved helpers and scoped vector contracts to the graph frontend.
//! Replace only resolved references, never parameters, fields or comments.
use super::variants::LinkedTypes;
use super::{
    Definition, EffectBindings, EffectGrants, Fragment, HostOp, NetworkCeiling, Project, Reference,
    Target, forms, stdlib,
};
use crate::composite::evaluator::{Evaluator, Refusal};
use crate::composite::scalars::{self, TypeNames, recursion::Function};
use crate::{ExecutionFailure, FailureClass, SourceSpan};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) struct LinkedOrigin {
    pub(super) fragment: SourceSpan,
    rewritten_body: Option<RewrittenBody>,
}

impl LinkedOrigin {
    /// Where a column of the original line went.
    pub(super) fn linked_column(&self, original: usize) -> Option<usize> {
        let body = self.rewritten_body.as_ref()?;
        let mut cursor = (body.indent, self.fragment.start);
        for (rewritten, from) in &body.references {
            if original < from.start {
                break;
            }
            cursor = (rewritten.end, from.end);
        }
        Some(cursor.0 + original.checked_sub(cursor.1)?)
    }
}

struct RewrittenBody {
    indent: usize,
    references: Vec<(Range<usize>, Range<usize>)>,
}

struct LinkedDefinition {
    label: String,
    target: Target,
}

pub(super) fn source_span(file: &std::path::Path, fragment: &Fragment) -> SourceSpan {
    SourceSpan {
        file: Some(file.to_owned()),
        line: fragment.line + 1,
        start: fragment.start,
        end: fragment.end,
    }
}

impl LinkedOrigin {
    fn original_span(&self, span: SourceSpan) -> SourceSpan {
        let mut location = self.fragment.clone();
        if let Some(body) = &self.rewritten_body {
            let column = |generated: usize| {
                let mut cursor = (body.indent, self.fragment.start);
                for (rewritten, original) in &body.references {
                    if generated < rewritten.start {
                        break;
                    }
                    if generated < rewritten.end {
                        return original.start;
                    }
                    cursor = (rewritten.end, original.end);
                }
                cursor.1 + generated.saturating_sub(cursor.0)
            };
            location.start = column(span.start);
            location.end = column(span.end);
        }
        location
    }
}

#[derive(Default)]
pub struct Linked {
    helpers: BTreeMap<String, LinkedDefinition>,
    pub source: String,
    /// The declared result of a `Vec Int n` entry that mentions I64, which only
    /// lengths can give there. `source` has no signature for such an entry.
    i64_result: Option<String>,
    pub(super) origins: Vec<LinkedOrigin>,
    standalone: Option<PathBuf>,
    pub(crate) entry_name: Option<String>,
    pub(crate) completion_sites: BTreeMap<usize, Target>,
    pub(super) hosts: BTreeMap<String, HostOp>,
    pub(super) package_grants: Vec<EffectGrants>,
    pub(crate) linked_types: Option<LinkedTypes>,
    /// The evaluator that runs this program, on every backend.
    pub(crate) evaluator: Evaluator,
    /// The types stated in bodies, with their lines and columns in `source`.
    pub(super) local_types: Vec<super::local_types::Placed>,
}

/// How to link an entry.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EntryAs {
    /// For the evaluator that its signature and body select.
    Declared,
    /// For the array evaluator, as a helper that a scalar entry calls.
    Ranked,
    /// For the scalar evaluator, whatever its signature.
    Scalar,
}

/// A resolved, type-checked scalar plan with explicit host dispatch.
pub struct OrderedPlan<'a> {
    linked: &'a Linked,
    scalar: scalars::Plan,
    pub(super) expanded: BTreeSet<String>,
}

impl OrderedPlan<'_> {
    #[cfg(test)]
    pub(crate) fn into_scalar(self) -> scalars::Plan {
        self.scalar
    }

    /// Require durable eligibility and derive the versioned continuation
    /// codecs from the already checked scalar plan. No providers are invoked.
    pub fn durable_plan(
        &self,
        workflow: &str,
        version: u32,
    ) -> Result<crate::durable::Plan, Box<crate::durable::Ineligible>> {
        self.scalar.check_durable(workflow, version, |span| {
            self.linked
                .observation_span(span)
                .or_else(|| self.linked.observation_fragment(span.line).cloned())
                .unwrap_or_else(|| span.clone())
        })
    }

    /// Emit a standalone Rust library exposing `start`, `resume`, and
    /// `validate_state`. The caller schedules and completes the emitted timer
    /// intents. Generated code uses serde (derive), serde_json and blake3.
    pub fn durable_cpu_artifact(
        &self,
        workflow: &str,
        version: u32,
    ) -> Result<crate::composite::CpuArtifact, ExecutionFailure> {
        let durable = self.durable_plan(workflow, version).map_err(|error| {
            ExecutionFailure::unsupported_target("durable", "cpu", error.to_string())
        })?;
        if self
            .linked
            .package_grants
            .iter()
            .any(|grants| !grants.native_clock_ceiling().2)
        {
            return Err(super::provider_grant_denied(super::Capability::Timer));
        }
        self.scalar.linked_durable_rust(self.linked, &durable)
    }

    /// Keep the checked source schedule and disable interpreter data rewrites.
    pub fn disable_data_optimizations(&mut self) {
        self.scalar.disable_data_optimizations();
    }

    /// Keep UTF-8 indexing optimizations but materialize the rune sequence
    /// before `fromRunes`, for comparisons against direct string output.
    pub fn materialize_gathered_runes(&mut self) {
        self.scalar.materialize_gathered_runes();
    }

    pub fn cpu_artifact(&self) -> Result<crate::composite::CpuArtifact, ExecutionFailure> {
        self.native_artifact(
            None,
            #[cfg(test)]
            None,
        )
    }

    /// Generate the same checked entry with an isolated native launcher.
    /// Compile the returned Rust with `--cfg tessera_simulation`.
    pub fn simulation_artifact(
        &self,
        replay_only: bool,
    ) -> Result<crate::composite::CpuArtifact, ExecutionFailure> {
        self.native_artifact(
            Some(replay_only),
            #[cfg(test)]
            None,
        )
    }

    #[cfg(test)]
    pub(crate) fn task_probe_artifact(
        &self,
        kernels: &scalars::TaskKernels,
    ) -> Result<crate::composite::CpuArtifact, ExecutionFailure> {
        self.native_artifact(None, Some(kernels))
    }

    fn native_artifact(
        &self,
        replay_only: Option<bool>,
        #[cfg(test)] task_kernels: Option<&scalars::TaskKernels>,
    ) -> Result<crate::composite::CpuArtifact, ExecutionFailure> {
        self.check_disclosure(false)?;
        let row_only = self.linked.only_row_origins();
        self.scalar.linked_scalar_rust(
            self.linked,
            (!row_only || replay_only.is_some()).then_some(self.linked.package_grants.as_slice()),
            replay_only,
            #[cfg(test)]
            task_kernels,
        )
    }

    /// Refuse optional scalar interpreter transforms without evidence that
    /// they preserve authority, flow, effects, resources, and failure order.
    pub fn require_verified_optimizations(&mut self) {
        self.scalar.require_verified_optimizations();
    }

    /// For a plan that is only lowered to native code and never run.
    #[cfg(not(feature = "evaluator"))]
    pub(crate) fn erase_origins(&mut self) {
        self.scalar.erase_origins();
    }

    /// Explain why an invocation retains source execution, if it does.
    /// The answer describes policy, without input or provider payloads.
    pub fn optimization_refusal(
        &self,
        bindings: Option<&EffectBindings<'_>>,
        limits: crate::ExecutionLimits,
        observing: bool,
    ) -> Option<&'static str> {
        self.scalar
            .optimization_refusal(bindings, limits, observing)
    }

    pub(crate) fn scalar_plan(&self) -> &scalars::Plan {
        &self.scalar
    }

    pub(crate) fn linked(&self) -> &Linked {
        self.linked
    }

    /// Exact file keys each reachable package manifest lets it read, and write.
    pub(crate) fn file_ceilings(&self) -> impl ExactSizeIterator<Item = [&BTreeSet<OsString>; 2]> {
        self.linked.package_grants.iter().map(|grants| {
            let (reads, writes, ..) = grants.native_ceiling();
            [reads, writes]
        })
    }

    /// The names in the environment that each reachable package manifest grants.
    pub(crate) fn environment_ceilings(&self) -> impl Iterator<Item = &BTreeSet<String>> {
        let grants = self.linked.package_grants.iter();
        grants.map(EffectGrants::native_environment_ceiling)
    }

    /// The sockets each reachable package manifest lets it use: to connect to,
    /// to listen at, and hosts to resolve.
    pub(crate) fn network_ceilings(&self) -> impl ExactSizeIterator<Item = NetworkCeiling<'_>> {
        let grants = self.linked.package_grants.iter();
        grants.map(EffectGrants::native_network_ceiling)
    }

    pub(crate) fn run_machine<const TRACE: bool>(
        &self,
        args: &[scalars::Scalar],
        mut record: impl FnMut(SourceSpan),
    ) -> Result<scalars::Scalar, ExecutionFailure> {
        self.scalar
            .run_machine::<TRACE>(args, |site| {
                if let Some(site) = self.linked.observation_span(site) {
                    record(site);
                }
            })
            .map_err(|failure| self.linked.execution_failure(failure))
    }

    pub(crate) fn run_recording(
        &self,
        raw: &str,
        inspect: bool,
        bindings: &mut EffectBindings<'_>,
        reference: bool,
        record: impl FnMut(crate::observe::coverage::ScalarEvent),
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.with_bindings(bindings, |bindings| {
            self.scalar
                .run_recording(raw, inspect, Some(bindings), reference, record)
        })
    }

    pub fn explain(&self) -> String {
        self.scalar.describe()
    }

    /// Reject classified inputs and result/inspection sinks before opening input.
    pub fn check_disclosure(&self, inspect: bool) -> Result<(), ExecutionFailure> {
        self.scalar
            .check_disclosure(inspect)
            .map_err(|failure| self.linked.execution_failure(failure))
    }

    pub fn primitive_plan(&self) -> serde_json::Value {
        self.scalar.primitive_plan()
    }

    pub fn refinement_obligations(&self) -> Vec<super::RefinementObligation> {
        self.scalar.refinement_obligations(|span| {
            self.linked
                .observation_span(span)
                .or_else(|| self.linked.observation_fragment(span.line).cloned())
        })
    }

    pub fn first_intrinsic(&self) -> &'static str {
        self.scalar.first_intrinsic()
    }

    pub fn lints(&self) -> &[String] {
        self.scalar.lints()
    }

    pub fn notes(&self) -> Vec<String> {
        self.scalar.subtractions()
    }

    /// Whether the entry has parameters to read from the launcher's input.
    pub fn takes_input(&self) -> bool {
        self.scalar.takes_input()
    }

    /// Whether the program does something before it stops: it has a bracket or
    /// a serve loop.
    pub fn handles_stop(&self) -> bool {
        self.scalar.handles_stop()
    }

    /// Whether any operation of the program needs this capability.
    pub fn uses(&self, capability: super::Capability) -> bool {
        self.scalar.uses(capability)
    }

    /// Check all possible operations before reading launcher input or dispatching.
    pub fn preflight(&self, bindings: &EffectBindings<'_>) -> Result<(), ExecutionFailure> {
        self.scalar
            .preflight(bindings, &self.linked.package_grants)
            .map_err(|failure| self.linked.execution_failure(failure))
    }

    /// Execute the lowered sequence with an explicitly bound provider and grants.
    pub fn run(
        &self,
        raw: &str,
        inspect: bool,
        bindings: &mut EffectBindings<'_>,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.execute(raw, inspect, bindings, false, false)
    }

    /// Execute as a launcher entry: a returned top-level `Err` is an
    /// unsuccessful exit. Earlier host actions remain committed.
    pub fn run_entry(
        &self,
        raw: &str,
        inspect: bool,
        bindings: &mut EffectBindings<'_>,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.execute(raw, inspect, bindings, false, true)
    }

    /// A warning from a run, with the file and line it was written on.
    pub fn warning(&self, warning: &str) -> String {
        self.linked
            .diagnostic(warning.replacen(':', ": warning:", 1))
    }

    /// Check support and any static termination contract before reading input.
    pub fn check_execution_limits(
        &self,
        limits: crate::ExecutionLimits,
    ) -> Result<(), ExecutionFailure> {
        self.scalar
            .check_execution_limits(limits)
            .map_err(|failure| self.linked.execution_failure(failure))
    }

    /// Run a scalar launcher with one meter shared by the owner and its tasks.
    pub fn run_entry_limited(
        &self,
        raw: &str,
        inspect: bool,
        bindings: &mut EffectBindings<'_>,
        limits: crate::ExecutionLimits,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.check_execution_limits(limits)?;
        self.with_bindings(bindings, |bindings| {
            self.scalar.run_limited(
                raw,
                inspect,
                Some(bindings),
                false,
                !inspect || self.linked.has_host_calls(),
                limits,
            )
        })
    }

    /// Where the author wrote the operation at `site` of this plan.
    pub(crate) fn written_site(&self, site: SourceSpan) -> SourceSpan {
        let linked = self.linked;
        linked
            .observation_span(&site)
            .or_else(|| linked.observation_fragment(site.line).cloned())
            .unwrap_or(site)
    }

    pub(crate) fn run_simulation(
        &self,
        args: &[serde_json::Value],
        bindings: &mut EffectBindings<'_>,
    ) -> Result<crate::simulation::ApplicationResult, ExecutionFailure> {
        self.check_disclosure(false)?;
        self.with_bindings(bindings, |bindings| {
            self.scalar.run_simulation(args, bindings)
        })
    }

    /// Run a `Result` entry with explicit provider bindings, returning its
    /// JSON-compatible success value and numerical warnings.
    pub fn run_json_entry(
        &self,
        raw: &str,
        bindings: &mut EffectBindings<'_>,
    ) -> Result<(serde_json::Value, Vec<String>), ExecutionFailure> {
        self.check_disclosure(false)?;
        self.with_bindings(bindings, |bindings| {
            self.scalar.run_json_entry(raw, Some(bindings))
        })
    }

    /// Traverse the typed source blocks directly, without the lowered schedule.
    pub fn reference(
        &self,
        raw: &str,
        inspect: bool,
        bindings: &mut EffectBindings<'_>,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.execute(raw, inspect, bindings, true, false)
    }

    fn execute(
        &self,
        raw: &str,
        inspect: bool,
        bindings: &mut EffectBindings<'_>,
        reference: bool,
        entry: bool,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.check_disclosure(inspect)?;
        self.with_bindings(bindings, |bindings| {
            self.scalar
                .run_ordered(raw, inspect, Some(bindings), reference, entry)
        })
    }

    pub(crate) fn with_bindings<T>(
        &self,
        bindings: &mut EffectBindings<'_>,
        run: impl FnOnce(&mut EffectBindings<'_>) -> Result<T, ExecutionFailure>,
    ) -> Result<T, ExecutionFailure> {
        self.preflight(bindings)?;
        let outcome = {
            let mut application = bindings.for_application(&self.linked.package_grants);
            run(&mut application)
        };
        outcome.map_err(|failure| self.linked.execution_failure(failure))
    }
}

impl Linked {
    pub(crate) fn run_integration(
        &self,
        plan: scalars::Plan,
        bindings: &mut EffectBindings<'_>,
    ) -> Result<(), ExecutionFailure> {
        OrderedPlan {
            linked: self,
            scalar: plan,
            expanded: BTreeSet::new(),
        }
        .run("", false, bindings)
        .map(|_| ())
    }

    pub fn standalone(file: &std::path::Path, source: String) -> Self {
        Self {
            helpers: BTreeMap::new(),
            evaluator: Evaluator::of(&source),
            local_types: vec![],
            source,
            i64_result: None,
            origins: vec![],
            standalone: Some(file.into()),
            entry_name: None,
            completion_sites: BTreeMap::new(),
            hosts: BTreeMap::new(),
            package_grants: vec![],
            linked_types: None,
        }
    }

    /// A source that the compiler wrote. No place in it is one that a user knows.
    pub(crate) fn generated(source: String) -> Self {
        Self {
            standalone: None,
            evaluator: Evaluator::Array,
            ..Self::standalone(std::path::Path::new(""), source)
        }
    }

    /// Compile an ordered interpreter entry. Other entries use their existing
    /// integer, array or scalar execution paths.
    pub fn ordered_plan(&self) -> Result<Option<OrderedPlan<'_>>, String> {
        if self.hosts.is_empty() {
            return Ok(None);
        }
        self.scalar_plan().map(Some)
    }

    /// Compile only the scalar interpreter, with no native backend fallback.
    pub fn scalar_plan(&self) -> Result<OrderedPlan<'_>, String> {
        let source = crate::source::strip(&self.source).map_err(|e| self.diagnostic(e))?;
        self.compile_scalar(&source)
    }

    /// Compile a function as an entry, so that it can be called directly.
    pub(crate) fn function_plan(&self) -> Result<scalars::Plan, String> {
        self.scalar_plan().map(|plan| plan.scalar)
    }

    pub(crate) fn simulation_plan(&self) -> Result<OrderedPlan<'_>, ExecutionFailure> {
        let source = crate::source::strip(&self.source).map_err(|e| self.diagnostic(e))?;
        if self.evaluator != Evaluator::Scalar {
            return Err(ExecutionFailure::unsupported_target(
                "entry",
                "simulation",
                "simulation requires a typed scalar interpreter entry",
            ));
        }
        self.compile_scalar(&source).map_err(ExecutionFailure::from)
    }

    /// Whether the scalar evaluator accepts this program, or with `lengths` also
    /// if it refuses the lengths of a call or would round an Int. Then its refusal
    /// is the one to show.
    fn compiles(&self, lengths: bool) -> bool {
        crate::source::strip(&self.source).is_ok_and(|source| {
            self.compile_typed(&source)
                .map_or_else(|no| lengths && (no.lengths || no.rounds), |_| true)
        })
    }

    /// Why the scalar evaluator refuses this program, if it accepts the same
    /// program without the types in its bodies.
    fn refused_local_type(&mut self) -> Option<String> {
        if self.local_types.is_empty() {
            return None;
        }
        match self.judge(self.local_types.clone()) {
            super::local_types::Verdict::Wrong(why) => Some(why),
            _ => None,
        }
    }

    /// The type of every value of this program on the scalar evaluator.
    pub(super) fn typed_slots(&self, source: &str) -> Result<Vec<scalars::Kind>, scalars::Refused> {
        Ok(self.compile_typed(source)?.scalar.slots)
    }

    fn compile_scalar(&self, source: &str) -> Result<OrderedPlan<'_>, String> {
        self.compile_typed(source)
            .map_err(|refused| self.diagnostic(refused.message))
    }

    fn compile_typed(&self, source: &str) -> Result<OrderedPlan<'_>, scalars::Refused> {
        let empty = LinkedTypes::default();
        scalars::Plan::parse_with_hosts(
            source,
            (!self.hosts.is_empty()).then_some(&self.hosts),
            scalars::FoldBudget::default(),
            self.linked_types.as_ref().unwrap_or(&empty),
        )
        .map(|(graph, scalar)| OrderedPlan {
            linked: self,
            scalar,
            expanded: graph.expanded,
        })
    }
    pub fn has_nominal_types(&self) -> bool {
        self.linked_types
            .as_ref()
            .is_some_and(|types| !types.names.is_empty())
    }

    pub fn requires_linked_scalars(&self) -> bool {
        self.linked_types.is_some()
    }

    pub(crate) fn has_host_calls(&self) -> bool {
        !self.hosts.is_empty()
    }

    /// Whether a native build needs the launcher that performs effects and runs
    /// tasks. The plain launcher runs every other program.
    pub(crate) fn needs_provider(&self) -> bool {
        self.has_host_calls() && !self.only_row_origins()
    }

    /// Whether all its ordered operations are origins of rows, which reach no
    /// host.
    pub(crate) fn only_row_origins(&self) -> bool {
        self.has_host_calls()
            && self
                .hosts
                .values()
                .all(|op| matches!(op, HostOp::Origin(intrinsic) if intrinsic.native_supported()))
    }

    pub fn composite_program(&self) -> Result<crate::composite::Program, String> {
        self.composite_program_with_failure()
            .map_err(|e| e.to_string())
    }

    pub fn composite_program_with_failure(
        &self,
    ) -> Result<crate::composite::Program, ExecutionFailure> {
        if self.has_host_calls() {
            return Err("ordered host effects require an explicit provider".into());
        }
        self.program_with_origins()
    }

    /// The graph of an entry on one integer vector.
    pub fn graph(&self) -> Result<crate::Graph, String> {
        let graph = crate::parse(&self.source)?;
        self.state_numbers(graph)
    }

    /// Tell a graph parsed from `source` what its signature says about I64.
    pub(crate) fn state_numbers(&self, mut graph: crate::Graph) -> Result<crate::Graph, String> {
        if let Some(result) = &self.i64_result {
            graph.state_numbers(crate::types::Input::default(), result)?;
        }
        Ok(graph)
    }

    /// The plan that a native program needs to run again with Ints of any size, as
    /// bytes (bn-ox7c5), or what it has that has no second run. It is the plan that
    /// `tessera run` uses.
    pub fn second_run_plan(&self) -> Result<Vec<u8>, String> {
        let plan = if self.needs_provider() {
            self.scalar_plan()?.scalar
        } else {
            let program = self.program_with_origins();
            let program = program.map_err(|failure| self.execution_failure(failure).message)?;
            (program.into_scalar_plan()).ok_or("arrays of numbers alone, or a pipeline of them")?
        };
        scalars::stored::write(&plan, self).map_err(|refused| refused.0)
    }

    /// The program of an entry without host calls or with only row origins.
    pub(crate) fn program_with_origins(
        &self,
    ) -> Result<crate::composite::Program, ExecutionFailure> {
        match self.evaluator {
            Evaluator::Scalar => crate::composite::Program::parse_with_hosts(
                &self.source,
                self.has_host_calls().then_some(&self.hosts),
                self.linked_types
                    .as_ref()
                    .unwrap_or(&LinkedTypes::default()),
                scalars::FoldBudget::default(),
            ),
            evaluator => {
                let mut program = crate::composite::Program::parse_routed(&self.source, evaluator)?;
                if self.i64_result.is_some() {
                    program.state_numbers(|graph| self.state_numbers(graph))?;
                }
                Ok(program)
            }
        }
    }

    /// The inferred type of each named value, as [`crate::types::bindings`].
    pub fn bindings(&self) -> Result<Vec<(String, usize, String)>, String> {
        crate::types::bindings_of(&self.source, self.evaluator, || {
            self.composite_program_with_failure()
        })
    }

    /// The types of the program, as [`crate::types::describe_with_failure`].
    pub fn describe_types(&self) -> Result<String, ExecutionFailure> {
        crate::types::describe_of(&self.source, self.evaluator, || {
            self.composite_program_with_failure()
        })
    }

    /// Where the program can still fail, as [`crate::types::failure_sites`].
    pub fn failure_sites(&self) -> Result<Vec<(usize, String)>, String> {
        crate::types::sites(&self.source, self.evaluator, None)
    }

    /// As [`crate::types::failure_sites_at_calls`], with the authored names.
    pub fn failure_sites_at_calls(&self) -> Result<Vec<(usize, String)>, String> {
        let name = |name: &str| self.source_name(name).unwrap_or(name).to_owned();
        crate::types::sites(&self.source, self.evaluator, Some(&name))
    }

    pub(super) fn push(&mut self, file: &std::path::Path, fragment: &Fragment, text: &str) {
        self.origins.push(LinkedOrigin {
            fragment: source_span(file, fragment),
            rewritten_body: None,
        });
        self.source.push_str(text);
        self.source.push('\n');
    }

    pub(super) fn lines(&self) -> usize {
        self.origins.len()
    }

    pub(super) fn push_body<'a>(
        &mut self,
        file: &std::path::Path,
        part: &Fragment,
        refs: &[Reference],
        name_for: impl Fn(&Target) -> &'a str,
    ) {
        self.push_indented_body(file, part, 2, refs, name_for);
    }

    pub(super) fn push_indented_body<'a>(
        &mut self,
        file: &std::path::Path,
        part: &Fragment,
        indent: usize,
        refs: &[Reference],
        name_for: impl Fn(&Target) -> &'a str,
    ) {
        let mut text = " ".repeat(indent);
        let mut cursor = 0;
        let mut rewritten = vec![];
        for edit in forms::edits(refs, part, name_for) {
            let original = edit.start..edit.end;
            text.push_str(&part.text[cursor..original.start - part.start]);
            let start = text.len();
            text.push_str(&edit.text);
            rewritten.push((start..text.len(), original.clone()));
            cursor = original.end - part.start;
        }
        text.push_str(&part.text[cursor..]);
        self.push(file, part, &text);
        self.origins.last_mut().unwrap().rewritten_body = Some(RewrittenBody {
            indent,
            references: rewritten,
        });
    }

    /// The file and one-based line that a one-based line of `source` came
    /// from. A standalone source maps to itself.
    pub fn origin(&self, line: usize) -> Option<(&std::path::Path, usize)> {
        if let Some(file) = &self.standalone {
            return Some((file, line));
        }
        let origin = &self.origins.get(line.checked_sub(1)?)?.fragment;
        Some((origin.file.as_deref()?, origin.line))
    }

    /// Rewrite the first `line N` on each line of a report about `source` to
    /// where that code was written. Lines outside `file` also name their file.
    pub fn original_lines(&self, file: &std::path::Path, report: &str) -> String {
        let rewrite = |text: &str| {
            let (before, rest) = text.split_once("line ")?;
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            let (path, line) = self.origin(rest[..digits].parse().ok()?)?;
            let place = if path == file {
                String::new()
            } else {
                format!("{}:", path.display())
            };
            Some(format!("{before}{place}line {line}{}", &rest[digits..]))
        };
        report
            .split('\n')
            .map(|text| rewrite(text).unwrap_or_else(|| text.to_owned()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(crate) fn observation_span(&self, span: &SourceSpan) -> Option<SourceSpan> {
        if let Some(file) = &self.standalone {
            let mut span = span.clone();
            span.file = Some(file.clone());
            return Some(span);
        }
        let origin = self.origins.get(span.line.checked_sub(1)?)?;
        if self.completion_sites.contains_key(&span.line) {
            return Some(origin.fragment.clone());
        }
        origin.rewritten_body.as_ref()?;
        Some(origin.original_span(span.clone()))
    }

    pub(crate) fn observation_fragment(&self, line: usize) -> Option<&SourceSpan> {
        Some(&self.origins.get(line.checked_sub(1)?)?.fragment)
    }

    pub(crate) fn definition_label(&self, name: &str) -> Option<&str> {
        self.helpers
            .get(name)
            .map(|definition| definition.label.as_str())
    }

    /// The source name of a definition this link renamed, as `mean` for
    /// a generated helper name.
    pub fn source_name(&self, name: &str) -> Option<&str> {
        self.definition_target(name)?.definition.as_deref()
    }

    pub(super) fn definition_target(&self, name: &str) -> Option<&Target> {
        self.helpers.get(name).map(|definition| &definition.target)
    }

    /// Write `limit` for a name such as `tesMod3` that the linker made up.
    fn with_source_names(&self, message: String) -> String {
        let Some(first) = self.helpers.keys().next() else {
            return message;
        };
        let prefix = first.trim_end_matches(|c: char| c.is_ascii_digit());
        if prefix.is_empty() || !message.contains(prefix) {
            return message;
        }
        let mut out = String::new();
        let mut rest = message.as_str();
        while let Some(at) = rest.find(prefix) {
            let (before, tail) = rest.split_at(at);
            out.push_str(before);
            let digits = tail[prefix.len()..].bytes();
            let digits = digits.take_while(u8::is_ascii_digit).count();
            let (id, tail) = tail.split_at(prefix.len() + digits);
            let name = self.source_name(id).unwrap_or(id);
            out.push_str(name);
            rest = tail;
        }
        out + rest
    }

    pub fn diagnostic(&self, message: String) -> String {
        if message.contains("\nline ") {
            let mut errors = message.split("\nline ");
            let first = self.diagnostic(errors.next().unwrap_or_default().to_owned());
            let others = errors.map(|error| self.diagnostic(format!("line {error}")));
            return std::iter::once(first)
                .chain(others)
                .collect::<Vec<_>>()
                .join("\n");
        }
        const CALL: &str = "\n  called from ";
        if message.contains(CALL) {
            let mut parts = message.split(CALL);
            let head = parts.next().unwrap_or_default();
            let place = |at: &str| {
                let mapped = self.diagnostic(format!("{at}:"));
                mapped.trim_end_matches(':').to_owned()
            };
            let calls: Vec<_> = parts.map(place).collect();
            let library = |place: &String| place.starts_with("tessera-std:");
            // Lead with the author's own line when the library reports an
            // argument it was given.
            if let Some((at, why)) = head.split_once(':')
                && at.starts_with("line ")
                && library(&place(at))
                && let Some(own) = calls.iter().position(|call| !library(call))
            {
                let mut mapped = format!("{}:{why}\n  reported by {}", calls[own], place(at));
                for call in &calls[own + 1..] {
                    mapped = mapped + CALL + call;
                }
                return mapped;
            }
            let mut mapped = self.diagnostic(head.to_owned());
            for call in calls {
                mapped = mapped + CALL + &call;
            }
            return mapped;
        }
        if let Some((name, why)) = message
            .strip_prefix("helper ")
            .and_then(|s| s.split_once(':'))
            && let Some(origin) = self.definition_label(name)
        {
            return format!("{origin}: helper contracts:{why}");
        }
        if let Some(file) = &self.standalone {
            return format!("{}: {message}", file.display());
        }
        let message = self.with_source_names(message);
        if let Some((n, why)) = message
            .strip_prefix("line ")
            .and_then(|s| s.split_once(':'))
            && let (line, byte) = n.split_once(", byte ").map_or((n, None), |(n, b)| {
                (n, b.parse::<usize>().ok().and_then(|b| b.checked_sub(1)))
            })
            && let Ok(line) = line.parse::<usize>()
            && let Some(origin) = line.checked_sub(1).and_then(|i| self.origins.get(i))
        {
            let location = &origin.fragment;
            if let Some(byte) = byte {
                let original = origin.original_span(SourceSpan {
                    file: None,
                    line,
                    start: byte,
                    end: byte + 1,
                });
                return format!(
                    "{}:line {}, byte {}:{why}",
                    location.file.as_ref().unwrap().display(),
                    location.line,
                    original.start + 1,
                );
            }
            return format!(
                "{}:line {}:{why}",
                location.file.as_ref().unwrap().display(),
                location.line
            );
        }
        message
    }

    /// Where the user wrote a part of the linked text.
    pub(crate) fn original_span(&self, mut span: SourceSpan) -> Option<SourceSpan> {
        if span.file.is_some() {
            return Some(span);
        }
        if let Some(file) = &self.standalone {
            span.file = Some(file.clone());
            return Some(span);
        }
        let origin = self.origins.get(span.line.checked_sub(1)?)?;
        Some(origin.original_span(span))
    }

    pub(crate) fn remap_execution_failure(
        &self,
        mut failure: ExecutionFailure,
    ) -> ExecutionFailure {
        failure.map_cleanup(|cleanup| self.remap_execution_failure(cleanup));
        failure.message = self.diagnostic(failure.message);
        let remap = |span| self.original_span(span);
        failure.declaration = failure
            .declaration
            .and_then(|span| remap(*span).map(Box::new));
        failure.call = failure.call.and_then(|span| remap(*span).map(Box::new));
        failure.related = failure
            .related
            .into_vec()
            .into_iter()
            .filter_map(remap)
            .collect();
        failure
    }

    pub fn execution_failure(&self, failure: ExecutionFailure) -> ExecutionFailure {
        let mut failure = self.remap_execution_failure(failure);
        if matches!(
            failure.operation.as_deref(),
            Some("array_call_shape" | "array_call_type")
        ) {
            for (label, span) in failure
                .declaration
                .iter()
                .map(|s| ("declaration", s.as_ref()))
                .chain(failure.call.iter().map(|s| ("call", s.as_ref())))
                .chain(failure.related.iter().map(|s| ("related", s)))
            {
                if let Some(file) = &span.file {
                    use std::fmt::Write;
                    write!(
                        failure.message,
                        "\n  {label}: {}:{} bytes {}..{}",
                        file.display(),
                        span.line,
                        span.start,
                        span.end
                    )
                    .unwrap();
                }
            }
        }
        failure
    }
}

impl Project {
    pub fn specification_implementation(
        &self,
        name: &str,
        domain: &crate::Claim,
    ) -> crate::ImplementationClaims {
        use crate::{
            ClaimStatus::*,
            ImplementationClaims,
            inference::spec::{declared, implementation_claims},
        };
        let entry = &self.workspace.entry;
        let start = Target {
            module: entry.clone(),
            definition: Some(name.into()),
        };
        let Some(main) = self.definition(&start) else {
            return ImplementationClaims::unavailable(
                Inconclusive,
                "Selected definition was not resolved.",
            );
        };
        if main.is_hole() {
            return ImplementationClaims::unavailable(
                Missing,
                "The selected definition has no body.",
            );
        }
        let dependencies = self
            .reachable(&start)
            .into_iter()
            .filter(|target| self.definition(target).is_some_and(Definition::is_hole))
            .collect::<Vec<_>>();
        if !dependencies.is_empty() {
            let mut claims = ImplementationClaims::unavailable(
                Blocked,
                "Execution requires the named dependencies.",
            );
            let refs = &self.files[entry].references[name];
            if domain.status == Witnessed
                && let ([reference], [body], [dependency]) = (
                    refs.as_slice(),
                    main.body.as_slice(),
                    dependencies.as_slice(),
                )
                && reference.target == *dependency
                && forwards_input(main, &body.text, &reference.site.text)
                && let (Ok(caller), Ok(callee)) = (
                    main.claims_header(),
                    self.definition(dependency).unwrap().claims_header(),
                )
            {
                claims.assume_forwarded_contract(&caller, &callee);
            }
            claims.dependencies = dependencies;
            return claims;
        }
        // Do not test a body on inputs from an unsupported declaration.
        if matches!(domain.scope, crate::EvidenceScope::NoEvidence) {
            return ImplementationClaims::unavailable(
                Inconclusive,
                "The declaration is outside the supported input model.",
            );
        }
        if domain.status == Empty {
            return ImplementationClaims::unavailable(Blocked, "The input domain is empty.");
        }
        let graph = main.claims_header().and_then(|header| {
            let declaration = declared(&header)?;
            let linked = self.link_definition(entry, main)?;
            let graph = linked.graph().map_err(|e| linked.diagnostic(e))?;
            Ok((graph, declaration))
        });
        match graph {
            Ok((graph, declaration)) => implementation_claims(&graph, &declaration, domain),
            Err(reason) => ImplementationClaims::unavailable(Inconclusive, reason),
        }
    }

    /// Identify the resolved declarations used by a check. The statement
    /// proved by Lean has its own key, independent of source locations.
    pub fn verification_id(&self, start: &Target) -> Result<blake3::Hash, String> {
        let mut hash = blake3::Hasher::new_derive_key("tessera resolved check v1");
        let mut add = |bytes: &[u8]| {
            hash.update(&(bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        };
        add(start.module.as_os_str().as_encoded_bytes());
        add(start.definition.as_deref().unwrap_or_default().as_bytes());
        for target in self.reachable(start) {
            let def = self
                .definition(&target)
                .ok_or("missing resolved definition")?;
            let file = &self.files[&target.module];
            add(target.module.as_os_str().as_encoded_bytes());
            let package = &self.workspace.packages[&file.package_root];
            add(file.module.edition.as_bytes());
            add(package.name.as_bytes());
            add(package.version.as_deref().unwrap_or_default().as_bytes());
            add(&serde_json::to_vec(def).map_err(|e| e.to_string())?);
            for r in &file.references[&def.name.text] {
                add(r.target.module.as_os_str().as_encoded_bytes());
                add(r
                    .target
                    .definition
                    .as_deref()
                    .unwrap_or_default()
                    .as_bytes());
            }
        }
        Ok(hash.finalize())
    }
    /// Re-exports keep their defining module and declaration identity.
    pub fn public_definitions(&self) -> BTreeSet<Target> {
        self.files[&self.workspace.entry]
            .bindings
            .values()
            .filter(|b| {
                b.public
                    && self
                        .definition(&b.target)
                        .is_some_and(|d| !d.is_type_declaration())
            })
            .map(|b| b.target.clone())
            .collect()
    }

    pub fn learning_graph(&self, target: &Target) -> Result<crate::Graph, String> {
        let def = self
            .definition(target)
            .ok_or("missing learning definition")?;
        let linked = self.link_definition(&target.module, def)?;
        let graph = linked.graph().map_err(|e| linked.diagnostic(e))?;
        graph
            .validate_promises(false)
            .map_err(|e| format!("{}:{}: {e}", target.module.display(), def.name.text))?;
        Ok(graph)
    }

    pub fn definition(&self, target: &Target) -> Option<&Definition> {
        let name = target.definition.as_ref()?;
        self.files
            .get(&target.module)?
            .module
            .definitions
            .iter()
            .find(|d| d.name.text == *name)
    }

    pub fn link(&self) -> Result<Linked, String> {
        self.link_entry(None, true)
    }

    /// Check a template signature without choosing types for its body.
    pub fn check_symbolic_helper(&self, file: &Path, def: &Definition) -> Result<bool, String> {
        let symbolic = has_symbolic_signature(def);
        let expanded = self.with_expanded_signature(file, def)?;
        if expanded.takes_function() || expanded.signature.is_empty() {
            return Ok(false);
        }
        let helper = self.check_helper_signature(file, def);
        if symbolic {
            return helper.map(|_| true);
        }
        // No entry can name the length of an item, so only a call can say it.
        Ok(helper.is_ok_and(|helper| helper.names_inner_lengths()))
    }

    pub(super) fn check_helper_signature(
        &self,
        file: &Path,
        def: &Definition,
    ) -> Result<scalars::symbolic::Helper, String> {
        let names = self.nominal_names();
        let def = self.with_linked_signature(file, def, &names)?;
        let (input, result) = def.signature_parts().ok_or("missing helper signature")?;
        scalar_helper(
            file,
            &def,
            &input,
            result,
            &self.classified_nominals(&names)?.into(),
        )
    }

    /// Untyped row helpers need concrete argument layouts from their callers.
    pub fn is_row_template(&self, file: &Path, def: &Definition) -> bool {
        def.signature.is_empty()
            && self.reaches_record_update(&self.reachable(&Target {
                module: file.to_owned(),
                definition: Some(def.name.text.clone()),
            }))
    }

    /// An unannotated origin helper gets its branded arguments from a
    /// specialized call, since scoped origins cannot occur in a signature.
    pub fn uses_contextual_origins(&self, file: &Path, def: &Definition) -> bool {
        def.signature.is_empty()
            && def
                .parameters
                .as_ref()
                .is_some_and(|params| !params.is_empty())
            && self
                .reachable(&Target {
                    module: file.to_owned(),
                    definition: Some(def.name.text.clone()),
                })
                .iter()
                .any(|target| matches!(host_op(target), Some(HostOp::Origin(_))))
    }

    pub fn link_entry(&self, only: Option<&str>, package_path: bool) -> Result<Linked, String> {
        self.link_entry_with_failure(only, package_path)
            .map_err(|e| e.to_string())
    }

    pub fn link_entry_with_failure(
        &self,
        only: Option<&str>,
        package_path: bool,
    ) -> Result<Linked, ExecutionFailure> {
        let entry = &self.workspace.entry;
        let root = &self.workspace.packages[&self.workspace.root];
        if package_path
            && root.version.is_some()
            && (root.main.as_ref() != Some(entry) || only.is_some())
        {
            return Err(format!(
                "{}: package execution requires src/main.tes",
                entry.display()
            )
            .into());
        }
        let main = self.entry_definition(only).ok_or_else(|| match only {
            Some(name) => format!("{}: no local definition '{name}'", entry.display()),
            None => format!("{}: missing main definition", entry.display()),
        })?;
        self.link_definition_with_failure(entry, main)
    }

    /// Select the entry definition in the already loaded module.
    pub fn entry_definition(&self, only: Option<&str>) -> Option<&Definition> {
        let defs = &self.files.get(&self.workspace.entry)?.module.definitions;
        defs.iter()
            .find(|d| d.name.text == only.unwrap_or("main"))
            .or_else(|| {
                (only.is_none()
                    && self.workspace.packages[&self.workspace.root]
                        .version
                        .is_none())
                .then(|| defs.iter().rfind(|d| !d.is_type_declaration()))
                .flatten()
            })
    }

    pub fn link_definition(
        &self,
        entry: &std::path::Path,
        main: &Definition,
    ) -> Result<Linked, String> {
        self.link_definition_with_failure(entry, main)
            .map_err(|e| e.to_string())
    }

    pub(super) fn link_definition_with_failure(
        &self,
        entry: &std::path::Path,
        main: &Definition,
    ) -> Result<Linked, ExecutionFailure> {
        if main.is_type_declaration() {
            return Err(format!(
                "{}: {} is a type alias, not an executable definition",
                entry.display(),
                main.name.text
            )
            .into());
        }
        let start = Target {
            module: entry.to_owned(),
            definition: Some(main.name.text.clone()),
        };
        let reachable = self.reachable(&start);
        let provider_entry = self.provider_entry(entry, main, &reachable)?;
        for target in &reachable {
            let def = self
                .definition(target)
                .ok_or("missing resolved definition")?;
            if def.is_hole() && !(provider_entry && self.has_host_provider(target)) {
                let mut failure = ExecutionFailure::new(
                    FailureClass::MissingImplementation,
                    "link",
                    format!(
                        "{}:{}: {} has no implementation (← ?)",
                        target.module.display(),
                        def.name.line + 1,
                        def.name.text
                    ),
                );
                failure.declaration = Some(Box::new(source_span(&target.module, &def.name)));
                return Err(failure);
            }
        }
        Ok(self.lower(start, reachable, true, false)?)
    }

    /// Whether `main` can link the host-provided declarations it reaches:
    /// it reaches one and its signature or types give the provider a typed
    /// scalar boundary.
    fn provider_entry(
        &self,
        entry: &Path,
        main: &Definition,
        reachable: &BTreeSet<Target>,
    ) -> Result<bool, String> {
        if !reachable.iter().any(|target| host_op(target).is_some()) {
            return Ok(false);
        }
        // Only the scalar evaluator has effects, so any signature selects it.
        Ok(!self
            .with_expanded_signature(entry, main)?
            .signature
            .is_empty()
            || self.uses_nominal_types(reachable, &self.nominal_names())?
            || self.uses_secret_types(reachable)?)
    }

    /// A helper that reaches a host-provided declaration but cannot link it
    /// on its own, such as `notice() ← print("once")`. Its body is checked
    /// when an entry that calls it links.
    pub fn provider_helper(&self, file: &Path, def: &Definition) -> Result<bool, String> {
        if def.is_hole() {
            return Ok(false);
        }
        let reachable = self.reachable(&Target {
            module: file.to_owned(),
            definition: Some(def.name.text.clone()),
        });
        Ok(reachable.iter().any(|target| host_op(target).is_some())
            && !self.provider_entry(file, def, &reachable)?)
    }

    /// Embedded host declarations are implemented by an explicit provider.
    pub fn has_host_provider(&self, target: &Target) -> bool {
        host_op(target).is_some()
    }

    pub fn reachable(&self, start: &Target) -> BTreeSet<Target> {
        let mut work = vec![start.clone()];
        let mut reachable = BTreeSet::new();
        while let Some(target) = work.pop() {
            if !reachable.insert(target.clone()) {
                continue;
            }
            if let Some(def) = self.definition(&target) {
                work.extend(
                    self.files[&target.module].references[&def.name.text]
                        .iter()
                        .map(|r| r.target.clone()),
                );
            }
        }
        reachable
    }

    fn reaches_repetition(&self, reachable: &BTreeSet<Target>) -> bool {
        reachable.iter().any(|target| {
            self.definition(target).is_some_and(|def| {
                def.body
                    .iter()
                    .any(|part| scalars::has_repetition(&part.text))
            })
        })
    }

    /// Whether a reached definition takes a `Seq`, which the ranked array
    /// backend does not have.
    fn reaches_sequence_input(&self, reachable: &BTreeSet<Target>) -> bool {
        reachable.iter().any(|target| {
            self.definition(target)
                .and_then(Definition::signature_parts)
                .is_some_and(|(input, _)| {
                    crate::source::scan(&input)
                        .tokens
                        .iter()
                        .any(|token| &input[token.span.clone()] == "Seq")
                })
        })
    }

    fn reaches_record_update(&self, reachable: &BTreeSet<Target>) -> bool {
        reachable.iter().any(|target| {
            self.definition(target).is_some_and(|def| {
                let body = def
                    .body
                    .iter()
                    .map(|part| part.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                crate::source::has_record_update(&body)
            })
        })
    }

    pub(crate) fn lower(
        &self,
        start: Target,
        reachable: BTreeSet<Target>,
        check_helpers: bool,
        completions: bool,
    ) -> Result<Linked, String> {
        let link = |entry_as| {
            let (start, reachable) = (start.clone(), reachable.clone());
            self.lower_mode(start, reachable, check_helpers, completions, entry_as, None)
        };
        let signed = self
            .definition(&start)
            .is_some_and(|def| !def.signature.is_empty());
        if completions || !signed {
            let linked = link(EntryAs::Declared)?;
            if !completions {
                let scalar = || Err("no signature".into());
                linked.check_local_types(linked.evaluator, scalar)?;
            }
            return Ok(linked);
        }
        if reachable.iter().any(|target| host_op(target).is_some()) {
            return Ok(link(EntryAs::Scalar)?);
        }
        let linked = link(EntryAs::Declared);
        // The scalar evaluator cannot read the signatures of helpers that a link
        // for arrays leaves in the source (bn-or5ij).
        if let Ok(declared) = &linked
            && declared.evaluator == Evaluator::Scalar
            && declared.linked_types.is_none()
            && reachable.len() > 1
            && !declared.compiles(true)
            && let Ok(scalar) = link(EntryAs::Scalar)
            && scalar.compiles(true)
        {
            return Ok(scalar);
        }
        let refusal = match &linked {
            Ok(linked) if linked.evaluator != Evaluator::Scalar => {
                crate::composite::Program::refusal(&linked.source, linked.evaluator)
            }
            _ => None,
        };
        let wrong = match &linked {
            Ok(linked) if refusal.is_none() => linked
                .check_local_types(linked.evaluator, || link(EntryAs::Scalar))
                .err(),
            _ => None,
        };
        // Compiling the chosen program reports its own refusal.
        let moves = |refusal: &Refusal, scalar: &Linked| match refusal {
            Refusal::Missing(_) => scalar.compiles(true),
            Refusal::MissingType(_) => true,
            // A helper that only arrays can run would be as wrong as before.
            Refusal::Inexact(_) => {
                let types = scalar.linked_types.as_ref();
                scalar.compiles(false)
                    && !types.is_some_and(|types| types.arrays.values().any(|call| call.inexact()))
            }
            Refusal::Wrong(_) => false,
        };
        if let Some(refusal) = (refusal.as_ref())
            .or(wrong.as_ref())
            .or(linked.as_ref().err())
            && refusal.is_missing()
            && let Ok(mut scalar) = link(EntryAs::Scalar)
        {
            if moves(refusal, &scalar) {
                return Ok(scalar);
            }
            if wrong.is_none()
                && let Some(why) = scalar.refused_local_type()
            {
                return Err(why);
            }
        }
        if let Some(wrong) = wrong {
            return Err(wrong.into());
        }
        Ok(linked?)
    }

    /// Link `start` and what it reaches. A test case is not a definition of
    /// any module, so it supplies its own entry and `reachable` omits `start`.
    pub(super) fn lower_mode(
        &self,
        start: Target,
        reachable: BTreeSet<Target>,
        check_helpers: bool,
        completions: bool,
        entry_as: EntryAs,
        test: Option<&super::test_link::TestEntry<'_>>,
    ) -> Result<Linked, Refusal> {
        let mut recursive = BTreeMap::new();
        let mut linked = self.lower_group(
            start,
            reachable,
            check_helpers,
            completions,
            entry_as,
            test,
            &mut recursive,
        )?;
        if let Some(types) = &mut linked.linked_types {
            types.owned = recursive.into_values().collect();
        }
        Ok(linked)
    }

    pub(super) fn is_recursive(&self, target: &Target) -> bool {
        self.files
            .get(&target.module)
            .zip(target.definition.as_ref())
            .is_some_and(|(file, name)| file.is_recursive(name))
    }

    /// Compile a recursive function once, as an entry of its own.
    fn recursive_function(
        &self,
        target: &Target,
        result: &str,
        entry_as: EntryAs,
        recursive: &mut BTreeMap<Target, Arc<Function>>,
    ) -> Result<Arc<Function>, String> {
        if let Some(function) = recursive.get(target) {
            return Ok(function.clone());
        }
        let name = target.definition.as_deref().unwrap_or_default();
        let function = Arc::new(Function::new(name, result.into()));
        recursive.insert(target.clone(), function.clone());
        let reachable = self.reachable(target);
        let linked = self.lower_group(
            target.clone(),
            reachable,
            false,
            false,
            entry_as,
            None,
            recursive,
        )?;
        function.compile(linked)?;
        Ok(function)
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_group(
        &self,
        start: Target,
        mut reachable: BTreeSet<Target>,
        check_helpers: bool,
        completions: bool,
        entry_as: EntryAs,
        test: Option<&super::test_link::TestEntry<'_>>,
        recursive: &mut BTreeMap<Target, Arc<Function>>,
    ) -> Result<Linked, Refusal> {
        let entry = start.module.clone();
        let ranked_entry = entry_as == EntryAs::Ranked;
        let names = self.nominal_names();
        let test_entry = test
            .map(|test| self.with_linked_signature(&entry, &test.definition, &names))
            .transpose()?;
        // A property can draw a variant that its helpers never mention.
        let nominal = self.uses_nominal_types(&reachable, &names)?
            || match (test, &test_entry) {
                (Some(test), Some(linked)) => {
                    linked.signature
                        != self
                            .with_expanded_signature(&entry, &test.definition)?
                            .signature
                }
                _ => false,
            };
        let repetition = self.reaches_repetition(&reachable);
        let record_update =
            self.reaches_record_update(&reachable) || self.reaches_sequence_input(&reachable);
        let mut signatures = reachable
            .iter()
            .map(|target| {
                let def = self
                    .definition(target)
                    .ok_or("missing resolved definition")?;
                Ok((
                    target.clone(),
                    self.with_linked_signature(&target.module, def, &names)?,
                ))
            })
            .collect::<Result<BTreeMap<_, _>, String>>()?;
        if let Some(definition) = test_entry {
            signatures.insert(start.clone(), definition);
        }
        let main = &signatures[&start];
        if has_symbolic_signature(main) {
            return Err(format!(
                "{}:{}: a symbolic Type requires a helper called from a concrete entry",
                entry.display(),
                main.name.line + 1
            )
            .into());
        }
        if main.takes_function() {
            return Err(format!(
                "{}:{}: '{}' takes a function, so it can only be called from another function",
                entry.display(),
                main.name.line + 1,
                main.name.text
            )
            .into());
        }
        let classified = nominal || signatures.values().any(Definition::has_secret_signature);
        let scalar_signature = !ranked_entry
            && (test.is_some()
                || classified
                || has_scalar_signature(main, repetition || record_update));
        // An array signature on the scalar evaluator.
        let moved = entry_as == EntryAs::Scalar && !scalar_signature;
        let scalar_signature = scalar_signature || moved;
        let linked_scalar = classified || scalar_signature && repetition;
        let scalar_record_update = scalar_signature && record_update || moved;
        if (!scalar_signature || completions)
            && let Some(target) = reachable.iter().find(|target| self.is_recursive(target))
        {
            let name = &signatures[target].name;
            return Err(format!(
                "{}:{}: '{}' calls itself, which is not supported for this entry",
                target.module.display(),
                name.line + 1,
                name.text
            )
            .into());
        }
        let array_inputs = crate::composite::arrays::array_inputs;
        let array_entry = ranked_entry
            || !scalar_signature
                && main.signature_parts().is_some_and(|(input, result)| {
                    let mut source = format!("entry : {input} → {result}\n");
                    if main.spec.is_none()
                        && array_inputs(&input)
                        && reachable.iter().any(|target| {
                            target != &start
                                && signatures[target].signature_parts().is_some_and(
                                    |(args, ret)| {
                                        crate::composite::arrays::helper_inputs(&args)
                                            && (crate::composite::arrays::recognized(&format!(
                                                "helper : {args} → {ret}\n"
                                            )) || !array_inputs(&args))
                                    },
                                )
                        })
                    {
                        return true;
                    }
                    for part in &main.body {
                        source.push_str(&part.text);
                        source.push('\n');
                    }
                    crate::composite::arrays::recognized(&source)
                });
        let vector = !(linked_scalar || array_entry || scalar_record_update)
            && main.vector_signature()?.is_some();
        let array_signature = !main.signature.is_empty() && !vector;
        let array_helper = |def: &Definition| {
            array_entry
                && def
                    .signature_parts()
                    .is_some_and(|(input, _)| crate::composite::arrays::helper_inputs(&input))
        };
        for target in reachable.iter() {
            if scalar_signature && host_op(target).is_some() {
                continue;
            }
            let def = &signatures[target];
            let loc = || {
                format!(
                    "{}:{}: {}",
                    target.module.display(),
                    def.name.line + 1,
                    def.name.text
                )
            };
            let product_input = def.product_input()?;
            if scalar_signature {
                if completions || (def.spec.is_some() && !def.has_scalar_contract()) {
                    return Err(format!(
                        "{}: linked scalar execution does not support contracts or completion analysis",
                        loc()
                    )
                    .into());
                }
                if target == &start && def.signature_parts().is_none() {
                    return Err(format!(
                        "{}: linked scalar execution requires an explicit signature",
                        loc()
                    )
                    .into());
                }
                continue;
            }
            if completions
                && (!def.is_hole() && !def.signature.is_empty()
                    || target != &start && !def.is_hole() && def.spec.is_some()
                    || def
                        .effects
                        .as_ref()
                        .is_some_and(|effects| !effects.is_empty()))
            {
                return Err(format!(
                    "{}: completion analysis requires pure untyped integer-vector bodies and uncontracted implemented helpers",
                    loc()
                )
                .into());
            }
            if completions && def.is_hole() && target != &start {
                continue;
            }
            if product_input && target == &start && !scalar_signature {
                return Err(format!(
                    "{}: product parameters require a call within a checked integer-vector entry",
                    loc()
                )
                .into());
            }
            if !def.signature.is_empty()
                && def.vector_signature()?.is_none()
                && ((target != &start
                    && !array_helper(def)
                    && !scalar_signature
                    && !product_input
                    && def.integer_vector()?.is_none())
                    || def.spec.is_some())
            {
                let unsigned = self
                    .definition(&start)
                    .is_some_and(|caller| caller.signature.is_empty());
                if unsigned && target != &start && def.spec.is_none() {
                    let caller = start.definition.as_deref().unwrap_or("the entry");
                    return Err(format!(
                        "{}: '{caller}' needs a signature here, because it uses '{}', which has one",
                        start.module.display(),
                        def.name.text
                    )
                    .into());
                }
                // Workaround until bn-9iso2.
                let sized = def
                    .integer_vector()?
                    .is_some_and(|sig| sig.input.contains("I64"));
                let why = if sized && def.spec.is_some() {
                    "a spec about a Vec I64 is not supported yet; use Vec Int here"
                } else {
                    "execution of module signatures and contracts is not supported yet"
                };
                return Err(Refusal::missing(format!("{}: {why}", loc())));
            }
            if target == &start
                && def.parameters.as_ref().is_some_and(Vec::is_empty)
                && !scalar_signature
            {
                return Err(format!(
                    "{}: an entry without an input needs a result type, as in {}() → Int ← …",
                    loc(),
                    def.name.text
                )
                .into());
            }
            if def.parameters.as_ref().is_some_and(|p| p.len() > 1)
                && !(array_signature && target == &start)
                && !scalar_signature
                && !(target != &start && def.signature.is_empty())
                && !array_helper(def)
            {
                return Err(format!(
                    "{}: module execution currently requires unary definitions",
                    loc()
                )
                .into());
            }
        }
        // Use a fresh prefix so even unresolved source tokens cannot capture
        // generated helper names. Keep one name per origin through re-exports.
        let mut prefix = "tesMod".to_string();
        while self
            .files
            .values()
            .flat_map(|m| &m.module.definitions)
            .any(|d| {
                d.parameters
                    .iter()
                    .flatten()
                    .chain(&d.body)
                    .chain(&d.clauses)
                    .any(|p| p.text.contains(&prefix))
            })
            || test.is_some_and(|test| test.mentions(&prefix))
        {
            prefix.push('_');
        }
        reachable.remove(&start);
        let entry_name = start.definition.clone();
        let order: Vec<_> = reachable.into_iter().chain([start]).collect();
        let ids: BTreeMap<_, _> = order
            .iter()
            .enumerate()
            .map(|(i, t)| (t, format!("{prefix}{i}")))
            .collect();
        let linked_types = if scalar_signature {
            let mut types = LinkedTypes {
                names: if nominal {
                    self.classified_nominals(&names)?.into()
                } else {
                    TypeNames::default()
                },
                ..Default::default()
            };
            for (target, name) in &names {
                if let Some(id) = types.names.get(name) {
                    types
                        .cases
                        .insert(id.clone(), self.variant_cases(target, id, &names)?);
                }
            }
            types.owners = ids
                .iter()
                .map(|(target, id)| (id.clone(), target.module.clone()))
                .collect();
            types.scalar_contracts = ids
                .iter()
                .filter(|(target, _)| signatures[*target].has_scalar_contract())
                .map(|(_, id)| id.clone())
                .collect();
            for target in order.iter().filter(|target| self.is_recursive(target)) {
                let (input, result) = signatures[target]
                    .signature_parts()
                    .ok_or("missing recursive signature")?;
                let helper = scalar_helper(
                    &target.module,
                    &signatures[target],
                    &input,
                    result,
                    &types.names,
                )?;
                let function =
                    self.recursive_function(target, &helper.result.text, entry_as, recursive)?;
                types.recursive.insert(ids[target].clone(), function);
                types.helpers.insert(ids[target].clone(), helper);
            }
            for target in order.iter().filter(|target| Some(*target) != order.last()) {
                if self.is_recursive(target) {
                    continue;
                }
                if host_op(target).is_some() {
                    continue;
                }
                if let Some((owner, case)) = self.constructor(&self.files[&target.module], target) {
                    let ty = Target {
                        module: target.module.clone(),
                        definition: Some(owner.name.text.clone()),
                    };
                    let id = &types.names[&names[&ty]];
                    let constructor = types.cases[id]
                        .iter()
                        .find(|ctor| ctor.case == case.name.text)
                        .ok_or("missing linked constructor")?;
                    types
                        .constructors
                        .insert(ids[target].clone(), constructor.clone());
                } else if let Some((input, result)) = signatures[target].signature_parts() {
                    if !scalars::symbolic::explicit(&input)
                        && !scalars::symbolic::explicit(&result)
                        && crate::composite::arrays::ArrayCall::supports(&input, &result)
                    {
                        let reachable = self.reachable(target);
                        let pure = !reachable.iter().any(|callee| {
                            let def = &signatures[callee];
                            host_op(callee).is_some()
                                || def.spec.is_some()
                                || def.effects.as_ref().is_some_and(|e| !e.is_empty())
                        });
                        let call = if pure {
                            self.lower_mode(
                                target.clone(),
                                reachable,
                                false,
                                false,
                                EntryAs::Ranked,
                                None,
                            )
                            .and_then(|linked| {
                                linked.check_local_types(Evaluator::Array, || {
                                    let (target, reachable) =
                                        (target.clone(), self.reachable(target));
                                    let entry = EntryAs::Scalar;
                                    self.lower_mode(target, reachable, false, false, entry, None)
                                })?;
                                crate::composite::arrays::ArrayCall::compile(
                                    &signatures[target].name.text,
                                    linked,
                                )
                            })
                        } else {
                            Err(format!(
                                "{}:{}: crossing into array helper '{}' requires a pure graph without contracts",
                                target.module.display(),
                                signatures[target].name.line + 1,
                                signatures[target].name.text
                            )
                            .into())
                        };
                        let compiles = || {
                            let (target, reachable) = (target.clone(), self.reachable(target));
                            self.lower_mode(target, reachable, false, false, EntryAs::Scalar, None)
                                .is_ok_and(|scalar| scalar.compiles(false))
                        };
                        match call {
                            // The scalar evaluator gets its Ints right.
                            Ok(call) if call.inexact() && compiles() => {}
                            Err(refusal @ Refusal::Inexact(_)) if !compiles() => {
                                return Err(refusal);
                            }
                            Ok(call) => {
                                types.arrays.insert(ids[target].clone(), call.into());
                                continue;
                            }
                            // Its body needs a construct that only the scalar
                            // evaluator has, such as `filter`. If that one refuses
                            // the body too, its refusal is the one to show.
                            Err(refusal) if refusal.is_missing() => {}
                            Err(refusal) => {
                                // Fixed dense types can also describe an ordinary
                                // scalar helper, e.g. a collection sort. A signature
                                // with named dimensions requires the ranked frontend.
                                let scalar_signature = crate::products::split(&input, '×')
                                    .chain([result.as_str()])
                                    .all(|ty| scalars::validate_type(ty, &types.names).is_ok());
                                if !scalar_signature {
                                    return Err(refusal);
                                }
                            }
                        }
                    }
                    let helper = scalar_helper(
                        &target.module,
                        &signatures[target],
                        &input,
                        result,
                        &types.names,
                    )?;
                    types.helpers.insert(ids[target].clone(), helper);
                }
            }
            Some(types)
        } else {
            None
        };
        let mut out = Linked {
            helpers: ids
                .iter()
                .map(|(&t, id)| {
                    let def = &signatures[t];
                    (
                        id.clone(),
                        LinkedDefinition {
                            label: format!(
                                "{}:{}: {}",
                                t.module.display(),
                                def.name.line + 1,
                                def.name.text
                            ),
                            target: t.clone(),
                        },
                    )
                })
                .collect(),
            standalone: None,
            source: String::new(),
            i64_result: if vector {
                main.vector_signature()?
                    .map(|(_, result)| result)
                    .filter(|result| result.contains("I64"))
            } else {
                None
            },
            origins: vec![],
            entry_name,
            completion_sites: BTreeMap::new(),
            hosts: ids
                .iter()
                .filter_map(|(target, id)| Some((id.clone(), host_op(target)?)))
                .collect(),
            linked_types,
            evaluator: Evaluator::default(),
            local_types: vec![],
            package_grants: self.provider_restrictions(order.iter()),
        };
        if array_signature {
            let signature = if !(linked_scalar || scalar_record_update)
                && !array_entry
                && let Some(sig) = main.integer_vector()?
            {
                let input = sig.input.replace(" _", " n");
                format!(": {input} → {}", sig.result)
            } else {
                main.signature
                    .iter()
                    .map(|p| p.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            out.push(
                &entry,
                &main.signature[0],
                &format!("{} {signature}", ids[order.last().unwrap()]),
            );
        }
        for target in order.iter().take(order.len() - 1) {
            let def = &signatures[target];
            if array_helper(def) {
                if def.spec.is_some() || def.effects.as_ref().is_some_and(|e| !e.is_empty()) {
                    return Err(format!(
                        "{}:{}: typed array helpers require a pure signature without a spec",
                        target.module.display(),
                        def.name.line + 1
                    )
                    .into());
                }
                let (input, result) = def.signature_parts().unwrap();
                out.push(
                    &target.module,
                    &def.signature[0],
                    &format!("{} : {input} → {result}", ids[target]),
                );
            }
        }
        if !scalar_signature {
            for target in &order {
                let def = &signatures[target];
                if completions && def.is_hole() {
                    continue;
                }
                let helper = (Some(target) != order.last()).then(|| ids[target].as_str());
                let clauses = def
                    .predicates(helper)
                    .map_err(|e| format!("{}: {e}", target.module.display()))?;
                if !clauses.is_empty() && array_signature {
                    return Err("typed entry with helper contracts is unsupported".into());
                }
                for (c, text) in def.clauses.iter().zip(clauses) {
                    out.push(&target.module, c, &text);
                }
            }
        }
        for target in &order {
            if out.hosts.contains_key(&ids[target])
                || out
                    .linked_types
                    .as_ref()
                    .is_some_and(|types| types.arrays.contains_key(&ids[target]))
                || Some(target) != order.last() && self.is_recursive(target)
            {
                continue;
            }
            let file = &target.module;
            let def = &signatures[target];
            if def.is_type_declaration() {
                // A codec alias also denotes a nullary revision descriptor
                // in scalar expressions. Re-exports resolve to this same alias.
                if scalar_signature && let Some(codec) = self.files[file].codecs.get(&def.name.text)
                {
                    out.push(
                        file,
                        &def.name,
                        &format!("{}() ← {}", ids[target], codec.revision_value()),
                    );
                }
                continue;
            }
            if completions && def.is_hole() {
                // This generated reverse node supplies the vector type only.
                // The completion evaluator intercepts it by its unique line.
                let id = &ids[target];
                out.push(file, &def.name, &format!("{id}({id}Arg) ←"));
                out.completion_sites.insert(out.lines() + 1, target.clone());
                out.push(file, &def.body[0], &format!("  {id}Arg → reverse"));
                continue;
            }
            let params = def
                .parameters
                .as_ref()
                .map(|p| {
                    // Only the parser knows the names of given parameters.
                    let owner = if def.gives > 0 { &ids[target] } else { "" };
                    let names = p.iter().map(|v| format!("{owner}{}", v.text));
                    format!("({})", names.collect::<Vec<_>>().join(", "))
                })
                .unwrap_or_default();
            out.push(file, &def.name, &format!("{}{} ←", ids[target], params));
            if Some(target) == order.last()
                && let Some(test) = test
            {
                test.push_body(&mut out, |target| {
                    super::stdlib::test_intrinsic(target).unwrap_or_else(|| ids[target].as_str())
                });
                continue;
            }
            let refs = &self.files[file].references[&def.name.text];
            let refs = &*super::local_types::outside(refs, &def.local_types);
            if scalar_signature {
                for clause in &def.clauses {
                    // Keep clauses at body indentation so subsequent lambda
                    // bindings remain separate statements in the syntax tree.
                    let indent = def.inline_body_indent().unwrap_or(def.body[0].start) + 1;
                    out.push_indented_body(file, clause, indent, refs, |target| {
                        ids[target].as_str()
                    });
                }
            }
            for (i, part) in def.body.iter().enumerate() {
                if scalar_signature {
                    // Keep relative indentation, including arms below an inline
                    // match. The added column keeps local ← off column zero.
                    let indent = if i == 0 {
                        def.inline_body_indent().unwrap_or(part.start)
                    } else {
                        part.start
                    };
                    out.push_indented_body(file, part, indent + 1, refs, |target| {
                        ids[target].as_str()
                    });
                } else {
                    out.push_body(file, part, refs, |target| ids[target].as_str());
                }
            }
        }
        if out.hosts.values().any(|op| matches!(op, HostOp::Origin(_)))
            && let Some(types) = out.linked_types.as_mut()
        {
            types.origin_sites = out
                .origins
                .iter()
                .enumerate()
                .map(|(line, origin)| (line + 1, origin.fragment.clone()))
                .collect();
        }
        for target in &order {
            let stated = &signatures[target].local_types;
            self.place_local_types(&target.module, stated, &names, &mut out)?;
        }
        if let Some(types) = out.linked_types.as_mut() {
            types.local_types = super::local_types::by_place(&out.local_types);
            let lines = out.origins.iter().map(|origin| origin.fragment.line);
            types.lines = lines.collect();
        }
        out.evaluator = if scalar_signature {
            Evaluator::Scalar
        } else {
            Evaluator::first(&out.source)
        };
        if completions || scalar_signature {
            return Ok(out);
        }
        let typed_helpers: Vec<_> = order
            .iter()
            .take(order.len() - 1)
            .filter(|t| {
                !signatures[*t].signature.is_empty()
                    && !array_helper(&signatures[*t])
                    && !out.hosts.contains_key(&ids[*t])
            })
            .collect();
        if vector || !typed_helpers.is_empty() {
            if crate::composite::arrays::recognized(&out.source) {
                return Err(format!(
                    "{}:{}: vector signature cannot cross into an array-only operation",
                    entry.display(),
                    main.name.line + 1
                )
                .into());
            }
            let mut calls = vec![];
            let capture = (!typed_helpers.is_empty()).then_some(&mut calls);
            let (graph, input) = if !crate::report_header(&out.source)
                && crate::composite::Program::uses_extensions(&out.source)
            {
                crate::types::parse_calls(&out.source, capture)
                    .map_err(|e| e.map_message(|e| out.diagnostic(e)))?
            } else {
                (
                    crate::parse_calls(&out.source, capture)
                        .map_err(|e| e.map_message(|e| out.diagnostic(e)))?,
                    crate::types::Input::default(),
                )
            };
            main.validate_candidate(&graph)
                .map_err(|e| format!("{}:{}: {e}", entry.display(), main.name.line + 1))?;
            let graph = out
                .state_numbers(graph)
                .map_err(|e| format!("{}:{}: {e}", entry.display(), main.name.line + 1))?;
            let mut inputs = BTreeMap::new();
            for t in typed_helpers {
                let def = &signatures[t];
                // Check each declaration on an arbitrary vector, not just its
                // specialization at this call site.
                let product = def.product_input()?;
                if check_helpers && !product {
                    let reachable = self.reachable(t);
                    self.lower_mode(t.clone(), reachable, false, false, EntryAs::Declared, None)?;
                }
                let (input, result) = if product {
                    let (input, result) =
                        def.signature_parts().ok_or("missing product signature")?;
                    (input, Some(result))
                } else {
                    let sig = def.integer_vector()?.ok_or("missing vector signature")?;
                    (sig.input, None)
                };
                inputs.insert(
                    ids[t].as_str(),
                    crate::types::ModuleSignature {
                        origin: format!(
                            "{}:{}: {}",
                            t.module.display(),
                            def.name.line + 1,
                            def.name.text
                        ),
                        input,
                        result,
                    },
                );
            }
            if !inputs.is_empty() {
                crate::types::check_module_inputs(&graph, input, &calls, &inputs)
                    .map_err(|e| out.diagnostic(e))?;
            }
        }
        Ok(out)
    }

    pub(super) fn provider_restrictions<'a>(
        &self,
        targets: impl Iterator<Item = &'a Target>,
    ) -> Vec<EffectGrants> {
        targets
            .map(|target| &self.files[&target.module].package_root)
            .chain([&self.workspace.root])
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter_map(|root| self.workspace.packages[root].grants.clone())
            .collect()
    }
}

pub(super) fn host_op(target: &Target) -> Option<HostOp> {
    stdlib::host_op(&target.module, target.definition.as_deref()?)
}

pub(super) fn has_symbolic_signature(def: &Definition) -> bool {
    def.signature
        .iter()
        .any(|part| scalars::symbolic::explicit(&part.text))
}

fn scalar_helper(
    file: &Path,
    def: &Definition,
    input: &str,
    result: String,
    names: &TypeNames,
) -> Result<scalars::symbolic::Helper, String> {
    let args = if input == "()" {
        vec![]
    } else {
        crate::products::split(input, '×')
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let arity = def.parameters.as_ref().map_or(1, Vec::len);
    let origin = format!(
        "{}:{}: helper '{}'",
        file.display(),
        def.name.line + 1,
        def.name.text
    );
    if args.len() != arity {
        return Err(format!(
            "{origin}: signature requires {} arguments, declaration has {arity}",
            args.len()
        ));
    }
    let parameters: Vec<_> = def
        .parameters
        .iter()
        .flatten()
        .map(|p| p.text.as_str())
        .collect();
    let mut helper = scalars::symbolic::Helper::parse(args, &parameters, result, origin, names)?;
    helper.either = stdlib::takes_either_whole(file, &def.name.text);
    Ok(helper)
}

fn has_scalar_signature(def: &Definition, requires_scalar: bool) -> bool {
    let signature = def
        .signature
        .iter()
        .map(|part| part.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let signature = signature.trim_start_matches(':');
    scalars::signature(signature) || requires_scalar && scalars::interpreter_signature(signature)
}

fn forwards_input(main: &Definition, body: &str, callee: &str) -> bool {
    let Some([param]) = main.parameters.as_deref() else {
        return main.parameters.is_none() && body == callee;
    };
    if body
        .strip_prefix(callee)
        .is_some_and(|rest| rest.starts_with(char::is_whitespace) && rest.trim() == param.text)
    {
        return true;
    }
    let compact = |text: &str| {
        text.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
    };
    let body = compact(body);
    let callee = compact(callee);
    body == format!("{callee}({})", param.text) || body == format!("{}→{callee}", param.text)
}
