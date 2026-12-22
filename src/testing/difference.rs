//! Search for an input that tells a surviving mutant from the original.
use super::mutation::MutationSite;
use crate::{
    ExecutionFailure, FailureClass,
    composite::scalars::{
        Plan, Scalar,
        mutate::{Operator, literal},
        shown,
    },
    modules::{Linked, NativeSuite, Target},
};
use serde::Serialize;
use std::{collections::BTreeMap, path::PathBuf};

const DRAWS: u32 = 1000;
/// Changes tried to inputs that reached the operator without showing in the
/// result.
const VARIATIONS: u32 = 2000;
const CORPUS: usize = 256;
const SHRINK_CHECKS: u32 = 5000;
/// Work allowed for the original. A width or a count near 2^63 often makes a
/// loop run for ever, and a useful test is short.
const FUEL: usize = 50_000;
/// More for the changed version, so that a little extra work is no difference.
const CHANGED_FUEL: usize = super::CASE_FUEL;
/// Inputs that may use up the original's work before the search moves on.
const SLOW: u32 = 200;

/// What the search learned about a surviving mutant. No difference is not a
/// proof that there is none.
#[derive(Serialize)]
pub struct Search {
    /// Functions that reach the operator and whose inputs can be drawn.
    pub functions: Vec<String>,
    /// Inputs that the original accepts.
    pub inputs: usize,
    /// Inputs for which the changed operator gave another value.
    pub reached: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub difference: Option<DifferingInput>,
}

/// An input that no test covers.
#[derive(Serialize)]
pub struct DifferingInput {
    pub function: String,
    pub input: String,
    pub original: String,
    pub changed: String,
    /// An assertion of the original answer, if both have literals.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
    #[serde(skip)]
    pub(super) file: PathBuf,
    /// Functions that also reach the operator, where the search found no
    /// difference. They may need a rarer input, or never pass such a one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_through: Vec<String>,
}

/// A function with drawable inputs, compiled as an entry.
struct Entry {
    file: PathBuf,
    name: String,
    parameters: Vec<String>,
    linked: Linked,
    plan: Plan,
    /// How many definitions it needs. Fewer means closer to the operator.
    size: usize,
    sites: BTreeMap<MutationSite, Vec<usize>>,
}

pub(super) struct Entries {
    all: Vec<Entry>,
    /// Inputs that became tests, by entry. One often shows several changes.
    found: Vec<(usize, Vec<Scalar>)>,
}

type Outcome = Result<Scalar, ExecutionFailure>;

impl Entries {
    /// Every typed function of the package under test that can be searched.
    pub(super) fn new(suite: &NativeSuite) -> Self {
        let project = &suite.project;
        let root = &project.workspace.root;
        let mut entries: Vec<_> = project
            .files
            .iter()
            .filter(|(_, file)| file.package_root == *root)
            .flat_map(|(path, file)| file.module.definitions.iter().map(move |def| (path, def)))
            .filter(|(_, def)| !def.signature.is_empty() && !def.is_type_declaration())
            .filter_map(|(path, def)| {
                let parameters = def.parameters.as_ref()?;
                if parameters.is_empty() {
                    return None;
                }
                let mut linked = project.link_definition(path, def).ok()?;
                let plan = linked.function_plan().ok()?;
                let types = linked.linked_types.get_or_insert_default();
                if plan.replay_capabilities().next().is_some() || plan.domain(types).is_err() {
                    return None;
                }
                let mut sites = BTreeMap::<_, Vec<_>>::new();
                for (step, _, span) in plan.operators(true) {
                    if let Some(site) = suite.mutation_site(&linked, span) {
                        sites.entry(site).or_default().push(step);
                    }
                }
                let target = Target {
                    module: path.clone(),
                    definition: Some(def.name.text.clone()),
                };
                Some(Entry {
                    file: path.clone(),
                    name: def.name.text.clone(),
                    parameters: parameters.iter().map(|name| name.text.clone()).collect(),
                    size: project.reachable(&target).len(),
                    linked,
                    plan,
                    sites,
                })
            })
            .collect();
        entries.sort_by(|a, b| (a.size, &a.name).cmp(&(b.size, &b.name)));
        Self {
            all: entries,
            found: vec![],
        }
    }

    pub(super) fn search(&mut self, site: &MutationSite, replacement: Operator) -> Search {
        let mut search = Search {
            functions: vec![],
            inputs: 0,
            reached: 0,
            difference: None,
        };
        for (index, inputs) in &self.found {
            let entry = &self.all[*index];
            if let Some(steps) = entry.sites.get(site)
                && let Some(changed) = entry.changed(steps, replacement)
                && differs(
                    &run(&entry.plan, inputs, FUEL),
                    &run(&changed, inputs, CHANGED_FUEL),
                )
            {
                search.functions.push(entry.name.clone());
                search.inputs = 1;
                search.reached = 1;
                search.difference = Some(entry.difference(&changed, inputs));
                return search;
            }
        }
        let mut found = None;
        for (index, entry) in self.all.iter().enumerate() {
            let Some(steps) = entry.sites.get(site).cloned() else {
                continue;
            };
            search.functions.push(entry.name.clone());
            // Prefer the outermost function, which is the most like real use.
            // One that can be written as a test is better still.
            if let Some((difference, inputs)) = entry.search(&steps, replacement, &mut search) {
                if difference.test.is_some() || found.is_none() {
                    found = difference.test.is_some().then_some((index, inputs));
                    search.difference = Some(difference);
                }
            } else if let Some(difference) = &mut search.difference {
                difference.not_through.push(entry.name.clone());
            }
        }
        self.found.extend(found);
        search
    }
}

impl Entry {
    fn changed(&self, steps: &[usize], replacement: Operator) -> Option<Plan> {
        let mut changed = self.linked.function_plan().ok()?;
        changed.replace_operators(steps, replacement).ok()?;
        Some(changed)
    }

    fn difference(&self, changed: &Plan, inputs: &[Scalar]) -> DifferingInput {
        let input: Vec<_> = self
            .parameters
            .iter()
            .zip(inputs)
            .map(|(name, value)| format!("{name} = {}", shown(value)))
            .collect();
        let original = run(&self.plan, inputs, FUEL);
        let test = original
            .as_ref()
            .ok()
            .and_then(|answer| self.assertion(inputs, answer));
        DifferingInput {
            function: self.name.clone(),
            input: input.join(", "),
            original: describe(original),
            changed: describe(run(changed, inputs, CHANGED_FUEL)),
            test,
            file: self.file.clone(),
            not_through: vec![],
        }
    }

    fn assertion(&self, inputs: &[Scalar], answer: &Scalar) -> Option<String> {
        let inputs: Option<Vec<_>> = inputs.iter().map(literal).collect();
        let call = format!("{}({})", self.name, inputs?.join(", "));
        Some(match answer {
            Scalar::Bool(true) => format!("assert {call}"),
            Scalar::Bool(false) => format!("assert not {call}"),
            answer => format!("assert {call} = {}", literal(answer)?),
        })
    }

    fn search(
        &self,
        steps: &[usize],
        replacement: Operator,
        search: &mut Search,
    ) -> Option<(DifferingInput, Vec<Scalar>)> {
        let types = self.linked.linked_types.as_ref().expect("linked types");
        let changed = self.changed(steps, replacement)?;
        let domain = self.plan.search_domain(types).expect("checked domain");
        // Whether the input shows a difference, and whether it reached the
        // operator, and whether to give up. The original must accept it.
        let mut slow = 0;
        let mut check = |inputs: &[Scalar]| {
            let (before, seen) = self.plan.run_observed(inputs, FUEL, steps);
            if let Err(failure) = &before {
                slow += u32::from(failure.class == FailureClass::ResourceLimit);
                return (false, false, slow == SLOW);
            }
            let (after, now) = changed.run_observed(inputs, CHANGED_FUEL, steps);
            search.inputs += 1;
            search.reached += usize::from(seen != now);
            (differs(&before, &after), seen != now, false)
        };
        let mut corpus = vec![];
        let mut found = None;
        for draw in 0..DRAWS {
            let inputs = domain.draw(0, draw);
            let (different, reached, stop) = check(&inputs);
            if different || stop {
                found = different.then_some(inputs);
                break;
            }
            if reached && corpus.len() < CORPUS {
                corpus.push(inputs);
            }
        }
        if found.is_none() && !corpus.is_empty() {
            for draw in 0..VARIATIONS {
                let inputs = domain.vary(0, draw, &corpus[draw as usize % corpus.len()]);
                let (different, reached, stop) = check(&inputs);
                if different || stop {
                    found = different.then_some(inputs);
                    break;
                }
                if reached && corpus.len() < CORPUS {
                    corpus.push(inputs);
                }
            }
        }
        let found = found?;
        let inputs = domain.shrink(found, SHRINK_CHECKS, |inputs| {
            let outcome = run(&self.plan, inputs, FUEL);
            outcome.is_ok() && differs(&outcome, &run(&changed, inputs, CHANGED_FUEL))
        });
        Some((self.difference(&changed, &inputs), inputs))
    }
}

fn run(plan: &Plan, inputs: &[Scalar], fuel: usize) -> Outcome {
    plan.run_observed(inputs, fuel, &[]).0
}

fn differs(original: &Outcome, changed: &Outcome) -> bool {
    match (original, changed) {
        (Ok(a), Ok(b)) => a != b,
        _ => true,
    }
}

fn describe(outcome: Outcome) -> String {
    match outcome {
        Ok(value) => shown(&value),
        Err(failure) if failure.class == FailureClass::ResourceLimit => {
            format!("still running after {CHANGED_FUEL} steps")
        }
        Err(failure) => format!("fails: {}", failure.message),
    }
}
