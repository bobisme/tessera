//! Pointwise analysis of hypothetical successful returns from unresolved definitions.
use super::{Linked, Project, Target};
use crate::{
    Graph, Ty, Value,
    inference::spec::{declared, result_candidates},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

const ASSIGNMENT_LIMIT: usize = 4096;
const CALL_LIMIT: usize = 32;
const INPUT_LENGTH_LIMIT: usize = 64;

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletionStatus {
    Determined,
    Ambiguous,
    Inconclusive,
}

#[derive(Debug, Serialize)]
pub struct CompletionAnalysis {
    pub input: Vec<i64>,
    pub selection: String,
    pub status: CompletionStatus,
    pub dependencies: Vec<Target>,
    pub exhaustive: bool,
    pub successful_paths: usize,
    pub checked_failure: Option<String>,
    pub min: Option<CompletionWitness>,
    pub max: Option<CompletionWitness>,
    pub search_limit: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct CompletionWitness {
    pub value: i64,
    pub choices: Vec<HoleChoice>,
}

#[derive(Debug, Serialize)]
pub struct HoleChoice {
    pub declaration: Target,
    pub argument: Vec<i64>,
    pub result: Vec<i64>,
}

impl Project {
    /// Analyze one scalar output of an unfinished integer-vector body on a
    /// concrete input. Choices are shared per resolved declaration and equal
    /// argument value, including calls lowered to different graph slots.
    pub fn analyze_completions(
        &self,
        definition: &str,
        selection: &str,
        input: &[i64],
    ) -> Result<CompletionAnalysis, String> {
        let start = Target {
            module: self.workspace.entry.clone(),
            definition: Some(definition.into()),
        };
        let main = self
            .definition(&start)
            .ok_or_else(|| format!("no local definition '{definition}'"))?;
        if main.is_hole() || main.is_type_declaration() {
            return Err("completion analysis requires an implemented caller".into());
        }
        let reachable = self.reachable(&start);
        let holes = self.completion_holes(&reachable)?;
        if holes.is_empty() {
            return Err("the selected definition has no reachable holes".into());
        }
        let linked = self.lower(start, reachable, false, true)?;
        let graph = crate::parser::lower_integer(&linked.source, None, None)
            .map_err(|e| linked.diagnostic(e.into()))?;
        graph.admit(input).map_err(|e| linked.diagnostic(e))?;
        let slot = graph
            .outputs
            .iter()
            .find_map(|(name, slot)| (name == selection).then_some(*slot))
            .ok_or_else(|| format!("unknown result field '{selection}'"))?;
        if graph.ty(slot) != Ty::Int {
            return Err("completion analysis requires a scalar Int selection".into());
        }
        let mut search = Search {
            linked: &linked,
            graph: &graph,
            holes: &holes,
            slot,
            remaining: ASSIGNMENT_LIMIT,
            pools: BTreeMap::new(),
            report: CompletionAnalysis {
                input: input.to_vec(),
                selection: selection.into(),
                status: CompletionStatus::Inconclusive,
                dependencies: holes.keys().cloned().collect(),
                exhaustive: true,
                successful_paths: 0,
                checked_failure: None,
                min: None,
                max: None,
                search_limit: None,
            },
        };
        search.visit(&mut BTreeMap::new());
        let report = &mut search.report;
        if let (Some(min), Some(max)) = (&report.min, &report.max) {
            if min.value != max.value {
                report.status = CompletionStatus::Ambiguous;
            } else if report.exhaustive && report.checked_failure.is_none() {
                report.status = CompletionStatus::Determined;
            }
        }
        Ok(search.report)
    }

    pub(crate) fn completion_holes(
        &self,
        reachable: &BTreeSet<Target>,
    ) -> Result<BTreeMap<Target, Graph>, String> {
        let mut holes = BTreeMap::new();
        for target in reachable {
            let Some(def) = self.definition(target).filter(|d| d.is_hole()) else {
                continue;
            };
            let contract = (|| {
                let def = self.with_expanded_signature(&target.module, def)?;
                if !matches!(def.parameters.as_deref(), None | Some([_])) {
                    return Err("expected a unary hole".into());
                }
                let graph = declared(&def.claims_header()?)?;
                if !matches!(graph.outputs.as_slice(), [(name, slot)] if name == "result" && graph.ty(*slot) == Ty::Vector)
                {
                    return Err("expected a single integer-vector result".into());
                }
                Ok::<_, String>(graph)
            })()
            .map_err(|e| format!("{}:{}: {e}", target.module.display(), def.name.text))?;
            holes.insert(target.clone(), contract);
        }
        Ok(holes)
    }
}

type Call = (Target, Vec<i64>);
type Choices = BTreeMap<Call, Vec<i64>>;
type Pool = Rc<Vec<Vec<i64>>>;

struct Search<'a> {
    linked: &'a Linked,
    graph: &'a Graph,
    holes: &'a BTreeMap<Target, Graph>,
    slot: usize,
    remaining: usize,
    pools: BTreeMap<Call, Pool>,
    report: CompletionAnalysis,
}

impl Search<'_> {
    fn limit(&mut self, reason: &'static str) {
        self.report.search_limit.get_or_insert(reason);
        self.report.exhaustive = false;
    }

    fn pool(&mut self, call: &Call) -> Result<Pool, String> {
        if let Some(pool) = self.pools.get(call) {
            return Ok(Rc::clone(pool));
        }
        let (target, input) = call;
        if self.pools.len() >= CALL_LIMIT || input.len() > INPUT_LENGTH_LIMIT {
            self.limit("Hole argument length or distinct call limit reached.");
            return Ok(Rc::default());
        }
        let contract = &self.holes[target];
        contract.admit(input).map_err(|e| {
            format!(
                "{}:{}: {e}",
                target.module.display(),
                target.definition.as_deref().unwrap_or_default()
            )
        })?;
        let (values, exhaustive) = result_candidates(contract, "result", Ty::Vector, input)?;
        if !exhaustive {
            self.limit("The legal result pool was not exhausted.");
        }
        let mut vectors = Vec::with_capacity(values.len());
        for value in values {
            let Value::Vector(vector) = value else {
                unreachable!("validated vector declaration")
            };
            vectors.push(vector);
        }
        vectors.sort_unstable();
        vectors.dedup();
        let pool = Rc::new(vectors);
        self.pools.insert(call.clone(), Rc::clone(&pool));
        Ok(pool)
    }

    fn visit(&mut self, choices: &mut Choices) {
        if self.remaining == 0 {
            self.limit("Completion assignment limit reached.");
            return;
        }
        self.remaining -= 1;
        let mut values = vec![Value::Vector(self.report.input.clone())];
        for node in &self.graph.nodes {
            let value = if let Some(target) = self.linked.completion_sites.get(&node.line) {
                let Value::Vector(argument) = &values[node.source] else {
                    unreachable!("typed vector placeholder")
                };
                let call = (target.clone(), argument.clone());
                if let Some(choice) = choices.get(&call) {
                    Value::Vector(choice.clone())
                } else {
                    match self.pool(&call) {
                        Ok(pool) => {
                            for result in pool.iter() {
                                if self.remaining == 0 {
                                    self.limit("Completion assignment limit reached.");
                                    break;
                                }
                                choices.insert(call.clone(), result.clone());
                                self.visit(choices);
                                choices.remove(&call);
                            }
                        }
                        Err(error) => {
                            self.report.checked_failure.get_or_insert(error);
                        }
                    }
                    return;
                }
            } else {
                match self.graph.execute_node(node, &values, false) {
                    Ok(value) => value,
                    Err(error) => {
                        self.report.checked_failure.get_or_insert_with(|| {
                            self.linked.execution_failure(error).to_string()
                        });
                        return;
                    }
                }
            };
            values.push(value);
        }
        for clause in &self.graph.contracts {
            if clause.output.is_some()
                && let Err(error) = self.graph.check_postcondition(clause, &values)
            {
                self.report
                    .checked_failure
                    .get_or_insert_with(|| self.linked.execution_failure(error).to_string());
                return;
            }
        }
        let Value::Int(value) = values[self.slot] else {
            unreachable!("validated Int selection")
        };
        self.report.successful_paths += 1;
        let witness = || CompletionWitness {
            value,
            choices: choices
                .iter()
                .map(|((declaration, argument), result)| HoleChoice {
                    declaration: declaration.clone(),
                    argument: argument.clone(),
                    result: result.clone(),
                })
                .collect(),
        };
        if self.report.min.as_ref().is_none_or(|min| value < min.value) {
            self.report.min = Some(witness());
        }
        if self.report.max.as_ref().is_none_or(|max| value > max.value) {
            self.report.max = Some(witness());
        }
    }
}
