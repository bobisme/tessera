//! Mixed programs share the pipeline graph but cannot enter the selection verifier.
use super::*;
use evaluator::{Evaluator, Refusal};
use std::fmt::Write;
pub(crate) mod arrays;
#[cfg(feature = "native-ir-trial")]
#[path = "../../performance/native-ir/src/ir.rs"]
pub mod trial;
pub use arrays::{ArrayOutput, RealOutput};
pub(crate) mod beyond;
mod circuit;
pub use circuit::CircuitLibrary;

#[cfg(test)]
#[path = "../../performance/discovery/trial.rs"]
mod discovery;
pub(crate) mod evaluator;
mod extract;
mod fusion;
mod native;
#[cfg(not(feature = "evaluator"))]
mod native_entry;
pub use native::CpuArtifact;
mod specialize;
mod train;
pub use specialize::NativePlan;
mod prefix;
mod queries;
mod recurrence;
pub(crate) mod scalars;
pub use scalars::FoldBudget;
mod schedule;
pub(crate) mod stages;
mod stream;
use queries::Cache;
pub use queries::{Live, Workload};
use schedule::{Moments, Route, Schedule};

pub struct Program {
    circuit: Option<circuit::Circuit>,
    regions: Option<recurrence::Regions>,
    recurrences: Option<recurrence::Plans>,
    graph: Graph,
    schedule: Schedule,
    input: types::Input,
    arrays: Option<arrays::Plan>,
    scalars: Option<scalars::Plan>,
}

/// Why `vectorOnly`, which only `std.stats` may call, refuses a value. It stands
/// in for a signature that cannot be written yet (bn-14c8f).
fn needs_vector(actual: impl std::fmt::Display) -> String {
    format!("std.stats needs a Vec or Seq of numbers, got {actual}")
}

fn scalar_arguments(xs: &[i64]) -> String {
    xs.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" ")
}

impl Program {
    /// Disable interpreter data rewrites for a typed scalar entry.
    pub fn disable_data_optimizations(&mut self) -> Result<(), String> {
        let plan = self
            .scalars
            .as_mut()
            .ok_or("--no-data-opt requires a typed scalar entry")?;
        plan.disable_data_optimizations();
        Ok(())
    }

    /// Exact-integer identities only. Each field quantifies over the vector
    /// at its own source slot, independently of upstream transformations.
    pub fn algebra(programs: &[Self]) -> Result<String, String> {
        if programs
            .iter()
            .any(|p| p.arrays.is_some() || p.scalars.is_some())
        {
            return Err("array and scalar graph certification is not supported".into());
        }
        let fields =
            indexed::Program::combine(programs.iter().flat_map(|p| &p.graph.nodes).filter_map(
                |n| {
                    if let Op::Indexed(p) = &n.op {
                        Some(p.as_ref())
                    } else {
                        None
                    }
                },
            ));
        let mut lean = fields
            .plan()
            .ok_or("indexed expansion exceeds proof limits")?
            .lean()?;
        lean.push_str(
            include_str!("../../verification/Streams.lean").trim_start_matches("import Std"),
        );
        if programs
            .iter()
            .any(|p| p.recurrences.is_some() || p.regions.is_some() || p.circuit.is_some())
        {
            lean.push_str(
                include_str!("../../verification/Recurrence.lean")
                    .trim_start_matches("import Streams"),
            );
            for (i, p) in programs.iter().enumerate() {
                if let Some(c) = &p.circuit {
                    c.export(&p.graph, i, &mut lean);
                    continue;
                } else if let Some(plans) = &p.recurrences {
                    plans.export(i, &mut lean)?;
                } else if let Some(regions) = &p.regions {
                    regions.export(i, &mut lean)?;
                } else {
                    continue;
                }
                recurrence::export_rolling(&p.graph, i, &mut lean);
            }
        }
        Ok(format!(
            "-- Integer identities only. No certificate for the composite graph or executable.\n{lean}"
        ))
    }
    /// Slot types of an array or scalar program, in slot order.
    pub(crate) fn typed_labels(&self) -> Option<(Vec<String>, &Graph)> {
        let labels = if let Some(p) = &self.scalars {
            p.labels()
        } else {
            self.arrays.as_ref()?.labels()
        };
        Some((labels, &self.graph))
    }
    pub fn uses_extensions(source: &str) -> bool {
        let source = &crate::modules::production_source(source);
        types::signature(source).is_some()
            || source.contains('∑')
            || source.lines().any(|line| {
                line.split_once('←').is_some_and(|(lhs, rhs)| {
                    lhs.contains(',')
                        || (line.starts_with(char::is_whitespace)
                            && (rhs.trim_start().starts_with('⟨')
                                || matches!(
                                    rhs.trim_start().split(['(', ' ', '\t']).next(),
                                    Some("some" | "none" | "pair")
                                )))
                })
            })
            || source.split('→').skip(1).any(|tail| {
                let tail = tail.trim_start();
                let word = &tail[..crate::source::name_len(tail)];
                stages::Stage::parse(word, 1).is_some() || matches!(word, "abs" | "sign")
            })
    }

    pub fn uses_typed_scalars(source: &str) -> bool {
        Evaluator::of(source) == Evaluator::Scalar
    }
    pub fn parse(source: &str) -> Result<Self, String> {
        Self::parse_with_failure(source).map_err(|e| e.to_string())
    }
    pub fn parse_with_failure(source: &str) -> Result<Self, crate::ExecutionFailure> {
        Self::parse_with_options(
            source,
            &mut CircuitLibrary::default(),
            2048,
            FoldBudget::default(),
        )
    }
    /// Reuse previously checked factors before spending up to `trials` new
    /// quotient attempts. Zero permits reuse and direct taps only.
    pub fn parse_with_circuits(
        source: &str,
        library: &mut CircuitLibrary,
        trials: usize,
    ) -> Result<Self, String> {
        Self::parse_with_options(source, library, trials, FoldBudget::default())
            .map_err(|e| e.to_string())
    }

    /// Parse with explicit deterministic limits for optional scalar folding.
    pub fn parse_with_fold_budget(source: &str, budget: FoldBudget) -> Result<Self, String> {
        Self::parse_with_options(source, &mut CircuitLibrary::default(), 2048, budget)
            .map_err(|e| e.to_string())
    }

    fn parse_with_options(
        source: &str,
        library: &mut CircuitLibrary,
        trials: usize,
        budget: FoldBudget,
    ) -> Result<Self, crate::ExecutionFailure> {
        let text = &crate::source::strip(&crate::modules::production_source(source))?;
        let evaluator = Evaluator::first(text);
        if evaluator == Evaluator::Scalar {
            return Self::parse_linked_scalars(text, &Default::default(), budget);
        }
        let refusal = match Self::parse_graph(source, text, evaluator, library, trials) {
            Err(refusal) if refusal.is_missing() && types::signature(text).is_some() => refusal,
            Ok(program) if program.arrays.as_ref().is_some_and(|arrays| arrays.inexact) => {
                let scalar = Self::parse_linked_scalars(text, &Default::default(), budget);
                return Ok(scalar.unwrap_or(program));
            }
            parsed => return Ok(parsed?),
        };
        Ok(refusal.or_scalar(Self::parse_linked_scalars(
            text,
            &Default::default(),
            budget,
        ))?)
    }

    /// Why `evaluator` refuses this program or should not have it, if so. This only
    /// parses, because the plans that [`Self::parse_graph`] derives never refuse one.
    pub(crate) fn refusal(source: &str, evaluator: Evaluator) -> Option<Refusal> {
        let text = &crate::source::strip(&crate::modules::production_source(source)).ok()?;
        if evaluator == Evaluator::Array {
            return arrays::Plan::parse(text).map_or_else(Some, |(_, plan)| {
                plan.inexact
                    .then(|| Refusal::Inexact("this needs exact Int arithmetic".into()))
            });
        }
        match Self::has_contract_graph(text) {
            Ok(true) => Self::contracted(source).err().map(Refusal::from),
            Ok(false) => types::parse(text).err(),
            Err(message) => Some(message.into()),
        }
    }

    /// Whether the interpreter's own frontend reads this vector program.
    fn has_contract_graph(source: &str) -> Result<bool, String> {
        Ok(
            (crate::report_header(source) || !Self::uses_extensions(source))
                && crate::parser::has_contract_header(source)?,
        )
    }

    /// Compile a program for the vector graph or the array evaluator.
    pub(crate) fn parse_routed(
        source: &str,
        evaluator: Evaluator,
    ) -> Result<Self, crate::ExecutionFailure> {
        let text = &crate::source::strip(&crate::modules::production_source(source))?;
        let library = &mut CircuitLibrary::default();
        Ok(Self::parse_graph(source, text, evaluator, library, 2048)?)
    }

    fn parse_graph(
        original: &str,
        source: &str,
        evaluator: Evaluator,
        library: &mut CircuitLibrary,
        trials: usize,
    ) -> Result<Self, Refusal> {
        if evaluator == Evaluator::Array {
            let (graph, arrays) = arrays::Plan::parse(source)?;
            let schedule = Schedule::new(&graph);
            return Ok(Self {
                circuit: None,
                regions: None,
                recurrences: None,
                graph,
                schedule,
                input: types::Input::default(),
                arrays: Some(arrays),
                scalars: None,
            });
        }
        if Self::has_contract_graph(source)? {
            return Ok(Self::contracted(original)?);
        }
        let (graph, input) = types::parse(source)?;
        let schedule = Schedule::new(&graph);
        Ok(Self {
            circuit: circuit::Circuit::derive(&graph, library, trials.min(2048)),
            regions: recurrence::Regions::derive(&graph),
            recurrences: recurrence::Plans::derive(&graph),
            graph,
            schedule,
            input,
            arrays: None,
            scalars: None,
        })
    }
    /// A program the interpreter evaluates as an ordinary graph with
    /// top-level `requires`/`ensures` clauses. Use the interpreter's own
    /// frontend so CPU builds check exactly the clauses `tessera run` checks.
    /// The algebraic planners are not derived: every evaluation of this
    /// program admits the input, runs the ordered body and then checks each
    /// promise. Helper-scoped clauses still have no build lowering.
    fn contracted(source: &str) -> Result<Self, crate::ExecutionFailure> {
        let graph = crate::parse(source)?;
        if !graph.helper_contracts.is_empty() {
            return Err("contracts are not supported for composite programs".into());
        }
        Ok(Self {
            circuit: None,
            regions: None,
            recurrences: None,
            schedule: Schedule::new(&graph),
            graph,
            input: types::Input::default(),
            arrays: None,
            scalars: None,
        })
    }

    /// Complete the types of a program whose source lacks its signature.
    pub(crate) fn state_numbers(
        &mut self,
        state: impl FnOnce(Graph) -> Result<Graph, String>,
    ) -> Result<(), String> {
        if self.arrays.is_none() && self.scalars.is_none() {
            self.graph = state(std::mem::take(&mut self.graph))?;
        }
        Ok(())
    }

    /// Whether evaluation must check top-level contract clauses.
    pub(crate) fn has_contracts(&self) -> bool {
        !self.graph.contracts.is_empty()
    }

    pub(crate) fn parse_linked_scalars(
        source: &str,
        linked: &crate::modules::variants::LinkedTypes,
        budget: FoldBudget,
    ) -> Result<Self, crate::ExecutionFailure> {
        Self::parse_with_hosts(source, None, linked, budget)
    }

    pub(crate) fn parse_with_hosts(
        source: &str,
        hosts: Option<&std::collections::BTreeMap<String, crate::modules::HostOp>>,
        linked: &crate::modules::variants::LinkedTypes,
        budget: FoldBudget,
    ) -> Result<Self, crate::ExecutionFailure> {
        let (graph, scalars) = scalars::Plan::parse_with_hosts(source, hosts, budget, linked)?;
        Ok(Self {
            circuit: None,
            regions: None,
            recurrences: None,
            schedule: Schedule::new(&graph),
            graph,
            input: types::Input::default(),
            arrays: None,
            scalars: Some(scalars),
        })
    }
    /// Linked names of the helpers whose bodies this program expanded.
    pub(crate) fn expanded(&self) -> &std::collections::BTreeSet<String> {
        &self.graph.expanded
    }

    pub fn reference(&self, xs: &[i64]) -> Result<String, String> {
        if let Some(p) = &self.scalars {
            return p
                .run_ordered(&scalar_arguments(xs), false, None, true, false)
                .map(|(output, _)| output)
                .map_err(|failure| failure.to_string());
        }
        if let Some(p) = &self.arrays {
            return p.eval(xs, "", false, false);
        }
        self.input.check(xs)?;
        self.graph
            .execute(xs.to_vec(), false)
            .map(|slots| self.render(&slots))
    }
    pub fn inspect(&self, xs: &[i64]) -> Result<String, String> {
        if self.scalars.is_some() {
            return self.run_with_failure(xs, true).map_err(|e| e.to_string());
        }
        if let Some(p) = &self.arrays {
            return p.eval(xs, "", false, true);
        }
        self.input.check(xs)?;
        self.graph.run(xs.to_vec(), true)
    }
    fn render(&self, slots: &[Value]) -> String {
        crate::products::render_outputs(
            &self.graph.outputs,
            self.graph.output_layout.as_ref(),
            |id| slots[*id].to_string(),
        )
    }
    pub fn run(&self, xs: &[i64]) -> Result<String, String> {
        self.evaluate(xs, None)
    }

    pub fn scalar_inputs(&self) -> bool {
        self.scalars.is_some()
    }

    /// Whether the entry has parameters to read from the launcher's input.
    pub fn takes_input(&self) -> bool {
        self.scalars.as_ref().is_none_or(scalars::Plan::takes_input)
    }

    pub fn scalar_lints(&self) -> &[String] {
        self.scalars.as_ref().map_or(&[], scalars::Plan::lints)
    }

    /// Notes that only `check` prints: where subtracting from a U8 can stop.
    pub fn scalar_notes(&self) -> Vec<String> {
        self.scalars
            .as_ref()
            .map_or_else(Vec::new, scalars::Plan::subtractions)
    }

    /// The certain failures of the program, or of the function `name` of it.
    pub fn certain(
        &self,
        linked: &crate::modules::Linked,
        name: Option<&str>,
    ) -> Vec<crate::modules::CertainFailure> {
        let plan = self.scalars.as_ref();
        plan.map_or_else(Vec::new, |plan| linked.certain(plan, name))
    }

    pub(crate) fn scalar_plan(&self) -> Option<&scalars::Plan> {
        self.scalars.as_ref()
    }

    pub(crate) fn into_scalar_plan(self) -> Option<scalars::Plan> {
        self.scalars
    }

    /// Reject classified inputs and result/inspection sinks before opening input.
    pub fn check_scalar_disclosure(&self, inspect: bool) -> Result<(), ExecutionFailure> {
        self.scalars
            .as_ref()
            .ok_or("expected scalar signature")?
            .check_disclosure(inspect)
    }

    /// Run a scalar entry and return its output and the compiler's warnings.
    /// Every entry takes a JSON argument array. One whose inputs are all numbers
    /// or arrays of numbers also takes numbers separated by spaces.
    pub fn run_scalars(
        &self,
        raw: &str,
        inspect: bool,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.scalars
            .as_ref()
            .ok_or("expected scalar signature")?
            .run(raw, inspect)
    }

    /// Run a scalar launcher entry, reporting a returned Err as an unsuccessful exit.
    pub fn run_scalar_entry(&self, raw: &str) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.scalars
            .as_ref()
            .ok_or("expected scalar signature")?
            .run_ordered(raw, false, None, false, true)
    }

    /// Whether a scalar entry takes `--dims`: it has an array, and all arguments
    /// are numbers or arrays of numbers.
    pub fn takes_dims(&self) -> bool {
        self.scalars.as_ref().is_some_and(scalars::Plan::takes_dims)
    }

    /// Run or inspect a scalar entry with the lengths that `--dims` names.
    pub fn run_scalar_dims(
        &self,
        raw: &str,
        dims: &str,
        inspect: bool,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.scalars
            .as_ref()
            .ok_or("expected scalar signature")?
            .run_dims(raw, dims, inspect)
    }

    /// Run a pure scalar entry returning `Result`, yielding its JSON-compatible
    /// success value and numeric warnings without parsing the display output.
    /// A returned `Err` is reported as a failed entry.
    pub fn run_scalar_json_entry(
        &self,
        raw: &str,
    ) -> Result<(serde_json::Value, Vec<String>), ExecutionFailure> {
        self.scalars
            .as_ref()
            .ok_or("expected scalar signature")?
            .run_json_entry(raw, None)
    }

    pub fn run_with_failure(
        &self,
        xs: &[i64],
        inspect: bool,
    ) -> Result<String, crate::ExecutionFailure> {
        if let Some(p) = &self.scalars {
            return p
                .run(&scalar_arguments(xs), inspect)
                .map(|(output, _)| output);
        }
        if !inspect {
            return self.evaluate_checked(xs, None);
        }
        if self.arrays.is_some() {
            return self.run_dims_with_failure(xs, "", true);
        }
        self.check_input(xs)?;
        self.graph
            .run_with_failure(xs.to_vec(), true, ToString::to_string)
            .map(|output| output.to_string())
    }

    fn check_input(&self, xs: &[i64]) -> Result<(), crate::ExecutionFailure> {
        self.input.check_failure(xs).map_err(|mut failure| {
            failure.declaration = self.graph.span(1).map(Box::new);
            failure
        })
    }
    pub fn explain(&self) -> String {
        self.explain_linked(None)
    }

    pub fn explain_linked(&self, linked: Option<&crate::modules::Linked>) -> String {
        if let Some(p) = &self.scalars {
            return p.describe();
        }
        if let Some(p) = &self.arrays {
            return p.describe_linked(true, linked);
        }
        let mut text = self.schedule.explain(&self.graph);
        if let Some(c) = &self.circuit {
            text.push_str(&c.explain());
        }
        if let Some(plans) = &self.recurrences {
            writeln!(
                text,
                "Linear pipeline: {} stages, output length max(n − {}, 0)",
                plans.stages.len(),
                plans.shrink
            )
            .unwrap();
            for c in &plans.candidates {
                writeln!(
                    text,
                    "  order {}: {} taps, {} suffix scan{}",
                    c.order,
                    c.taps.len(),
                    c.order,
                    if c.order == 1 { "" } else { "s" }
                )
                .unwrap();
            }
            let n = self.input.len.unwrap_or(1024);
            if let Some(c) = plans.sparse(n) {
                writeln!(text, "  Sparse candidate at n={n}: order {}.", c.order).unwrap();
                if c.taps.len() <= 12 {
                    writeln!(text, "  (offset, weight): {:?}", c.taps).unwrap();
                }
            }
            writeln!(
                text,
                "  Selected at n={n}: {}. Ordered fallback on guard failure.",
                plans.choice(n)
            )
            .unwrap();
        } else if let Some(regions) = &self.regions {
            let n = self.input.len.unwrap_or(1024);
            writeln!(
                text,
                "Regions at n={n}: {}. Ordered fallback on guard failure.",
                regions.choice(n)
            )
            .unwrap();
        }
        if !self.input.guard().is_empty() {
            writeln!(text, "\nEntry: {:?}; validated before use", self.input).unwrap();
        }
        if self.byte_sum() {
            text.push_str("Native: Int[0..255] range check fused with sum; checked fallback.\n");
            return text;
        }
        if self.fused().is_some() {
            text.push_str(
                "\nNative: fused positive moments and top-k; scalar or AVX-512, checked fallback.",
            );
        } else if let Some(plan) = self.stream() {
            writeln!(text, "\nNative stream: {}", plan.explain).unwrap();
        }
        if let Some(info) = self.domain() {
            writeln!(text, "\nNative domain: {info}").unwrap();
        }
        text
    }
    fn evaluate(&self, xs: &[i64], cache: Option<&Cache>) -> Result<String, String> {
        self.evaluate_checked(xs, cache).map_err(|e| e.to_string())
    }

    /// Whether the interpreter evaluates this program with the graph's own
    /// selected operations. Its pair distance has different overflow text.
    fn runs_as_graph(&self) -> bool {
        self.graph.output_layout.is_some() || self.has_contracts()
    }

    fn evaluate_checked(
        &self,
        xs: &[i64],
        cache: Option<&Cache>,
    ) -> Result<String, crate::ExecutionFailure> {
        if let Some(p) = &self.scalars {
            return p
                .run(&scalar_arguments(xs), false)
                .map(|(output, _)| output);
        }
        if self.arrays.is_some() {
            return self.run_dims_with_failure(xs, "", false);
        }
        self.check_input(xs)?;
        if self.runs_as_graph() {
            return self
                .graph
                .run_with_failure(xs.to_vec(), false, ToString::to_string)
                .map(|output| output.to_string());
        }
        if let Some(out) = self.window_kernel(xs) {
            return Ok(self.render_linear(out));
        }
        let cache = cache.filter(|cache| cache.complete(self));
        if let Some(saved) = cache
            && let Some(answer) = saved.only(self)
        {
            return Ok(answer);
        }
        let mut slots = vec![Value::Vector(xs.to_vec())];
        let mut local = HashMap::new();
        for (i, node) in self.graph.nodes.iter().enumerate() {
            let src = node.source;
            let x = &slots[src];
            // A route is only faster, and reads words.
            let large = self.graph.reads_large(node, &slots);
            let fast = match (&self.schedule.routes[i], x) {
                _ if large => None,
                (Route::Skip, _) => Some(Value::Vector(vec![])),
                (Route::Rank { input, k, desc }, _) => {
                    let Value::Vector(v) = &slots[*input] else {
                        unreachable!()
                    };
                    cache
                        .and_then(|c| c.top(*input, *k, *desc))
                        .or_else(|| prefix::prefix(v, *k, *desc))
                        .map(Value::Vector)
                }
                (Route::Summary, Value::Vector(v)) => {
                    let group = &self.schedule.groups[&src];
                    let saved = cache.and_then(|c| c.stats.get(&src));
                    if saved.is_none()
                        && group.reductions == 1
                        && let Op::Indexed(p) = &node.op
                    {
                        p.plan()
                            .and_then(|plan| plan.adaptive(v).ok())
                            .map(|d| Value::Int(d.values[0]))
                    } else if saved.is_none() && !group.worthwhile(v.len()) {
                        None
                    } else {
                        let stats = saved.unwrap_or_else(|| {
                            local
                                .entry(src)
                                .or_insert_with(|| Moments::new(v, group.power))
                        });
                        stats
                            .read(&node.op)
                            .or_else(|| match &node.op {
                                Op::Indexed(p) => {
                                    p.plan()?.adaptive(v).ok()?.values.first().copied()
                                }
                                _ => None,
                            })
                            .map(Value::Int)
                    }
                }
                _ => None,
            };
            let result = if let Some(value) = fast {
                Ok(value)
            } else if large {
                self.graph.exact_step(node, &slots)
            } else {
                match &node.op {
                    Op::Binary(op, r) => op.apply(x, &slots[*r], node.ty).map_err(|mut e| {
                        e.message = format!("{op:?} %{src} %{r}: {e}");
                        e
                    }),
                    Op::Take(k) if matches!(self.schedule.routes[i], Route::Rank { .. }) => {
                        let Route::Rank { input, .. } = self.schedule.routes[i] else {
                            unreachable!()
                        };
                        Op::Take(*k).apply(&slots[input])
                    }
                    op => op.apply(x),
                }
            };
            let value = (self.graph.or_exact(result, node, &slots))
                .map_err(|e| self.graph.operation_failure(node, e))?;
            slots.push(value)
        }
        Ok(self.render(&slots))
    }
    fn window_kernel(&self, xs: &[i64]) -> Option<Vec<i64>> {
        if let Some(c) = &self.circuit {
            return c.run(xs);
        }
        if let Some(p) = &self.recurrences {
            p.run(xs)
        } else {
            self.regions.as_ref()?.run(xs)
        }
    }
    fn render_linear(&self, out: Vec<i64>) -> String {
        format!("⟨{}: {}⟩", self.graph.outputs[0].0, Value::Vector(out))
    }
}
