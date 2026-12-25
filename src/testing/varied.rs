//! `test --examples`, second part: properties on inputs made by varying the
//! inputs of the examples.
use super::{
    CaseResult, Status, TrialCounts,
    examples::Example,
    value_property::{Outcome, Progress, Trial},
};
use crate::{
    ExecutionFailure, ExecutionLimits, FailureClass, SourceSpan,
    composite::scalars::{Plan, Scalar, examples::written, generate::Domain, reach::Arms},
    modules::{Linked, NativeSuite, Project, TestCase, TestDeclarationId},
};
use serde::Serialize;
use serde_json::Value;
use std::{
    cell::Cell,
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    path::{Path, PathBuf},
    time::Duration,
};

/// Inputs for each property unless `--inputs` says otherwise.
pub const INPUTS: u32 = 1000;
/// Time for all properties together unless `--inputs` is given.
pub const TIME: Duration = Duration::from_secs(10);
/// Time for reducing all failures together. One takes at most half of the rest.
const REDUCING: Duration = Duration::from_secs(10);
/// Calls of the function beyond one for each input, to find inputs that are not
/// dull: so many at first, and so many for each one found. A function that
/// always gives the same few results soon gets no extra calls.
const EXTRA: usize = 30;
/// The most extra calls for each input.
const EXTRA_EACH: usize = 9;
/// Draws in a row without a new input that end the search.
const FRUITLESS: usize = 200;
/// Work and memory for a call, or more if the examples need more. A number near
/// 2^63 often makes a loop run for ever.
const LEAST: ExecutionLimits = ExecutionLimits {
    work: Some(100_000),
    memory: Some(1_000_000),
    require_termination: false,
};
const MOST_WORK: Option<usize> = Some(100_000_000);

/// How much to run, and what to tell while it runs.
pub struct Options<'a> {
    pub seed: u64,
    pub inputs: u32,
    /// Time for all properties together.
    pub limit: Option<Duration>,
    /// The time since some start.
    pub now: &'a dyn Fn() -> Duration,
    pub progress: &'a dyn Fn(Step),
}

#[derive(Clone, Copy)]
pub enum Step {
    /// Varied inputs that ran so far.
    Inputs(usize),
    /// A failure was found and is being reduced.
    Reducing,
}

#[derive(Serialize)]
pub struct Report {
    pub seed: u64,
    /// Varied inputs that each property ran on, unless it failed before. They
    /// are the first ones of the sequence that the seed gives.
    pub inputs: usize,
    /// Varied inputs that were asked for. There can be fewer of a small type.
    pub inputs_wanted: u32,
    /// The time limit in seconds, if it ended the run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped_after: Option<u64>,
    pub properties: Vec<Property>,
    /// Branches of the program that neither the examples nor the varied inputs
    /// reached.
    pub unreached: Vec<Place>,
    /// Varied inputs that the called function ran on to find those.
    #[serde(skip)]
    pub calls: usize,
    /// How many properties belong to the suite of the called function itself.
    #[serde(skip)]
    pub here: usize,
}

#[derive(Serialize)]
pub struct Property {
    #[serde(flatten)]
    pub result: CaseResult,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counterexample: Option<Counterexample>,
}

#[derive(Serialize)]
pub struct Counterexample {
    /// The names of the property for its inputs.
    pub names: Vec<String>,
    pub input: Vec<Value>,
    /// Whether the time for reducing ended before a smallest input was found.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub partly_reduced: bool,
    /// What the called function returns for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
    /// How the called function stops on it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stops: Option<String>,
}

/// The suites of `path`. For a file outside a package they include the files
/// beside it that import it and have properties; the second list says which of
/// those could not be read.
pub fn suites(path: &Path) -> Result<(Vec<NativeSuite>, Vec<String>), String> {
    let mut suites = vec![Project::discover_tests(path)?];
    let mut unread = vec![];
    let entry = suites[0].project.workspace.entry.clone();
    let packaged = suites[0].project.workspace.packaged();
    let (Some(folder), Some(name)) = (entry.parent(), entry.file_stem()) else {
        return Ok((suites, unread));
    };
    if packaged {
        return Ok((suites, unread));
    }
    let name = name.to_string_lossy();
    let imports = |line: &str| {
        line.trim_start_matches("pub ")
            .strip_prefix("use ")
            .and_then(|rest| rest.split([' ', '.', '(']).find(|word| !word.is_empty()))
            == Some(&name)
    };
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .map_err(|e| format!("{}: {e}", folder.display()))?
        .filter_map(|file| Some(file.ok()?.path()))
        .filter(|file| *file != entry && file.extension().is_some_and(|end| end == "tes"))
        .collect();
    files.sort();
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        if text.lines().any(imports) && text.lines().any(|line| line.starts_with("property ")) {
            match Project::discover_tests(&file) {
                Ok(suite) => suites.push(suite),
                Err(why) => unread.push(why),
            }
        }
    }
    Ok((suites, unread))
}

/// Run the properties whose inputs have the types of the called function. None
/// if there are none, or if its inputs cannot be varied.
pub fn run(
    called: &Linked,
    file: &Path,
    suites: &[NativeSuite],
    examples: &[Example],
    options: &Options<'_>,
) -> Result<Option<Report>, String> {
    let ordered = called.scalar_plan()?;
    let plan = ordered.scalar_plan();
    let none = Default::default();
    let types = called.linked_types.as_ref().unwrap_or(&none);
    let Ok(mut domain) = plan.domain(types) else {
        return Ok(None);
    };
    let one = plan.parameter_count() == 1;
    let given: Vec<Vec<Scalar>> = examples
        .iter()
        .filter_map(|example| example.arguments(one))
        .filter_map(|args| plan.example_inputs(args))
        .collect();
    if plan.parameter_count() == 0 || given.is_empty() {
        return Ok(None);
    }
    let compiled = suites.iter().enumerate().flat_map(|(index, suite)| {
        let cases = suite.cases.iter();
        cases.filter_map(move |case| Some((index, case, suite.varied_case(case, file, plan)?)))
    });
    let compiled: Vec<_> = compiled.collect();
    if compiled.is_empty() {
        return Ok(None);
    }
    let own = |span: &SourceSpan| own_file(called, &suites[0], span).is_some();
    domain.learn(&given, plan, own);
    // Reducing a failure does not count as time for the properties.
    let reducing = Cell::new(Duration::ZERO);
    let start = (options.now)();
    let late = || {
        let limit = options.limit;
        limit.is_some_and(|limit| (options.now)() - start >= limit + reducing.get())
    };
    let mut search = Search::new(plan, &domain, options, &given, &late);
    // A property often calls the function more than once.
    let limits = scaled(search.limits, 4);
    let mut running: Vec<_> = compiled
        .iter()
        .map(|(index, case, (_, compiled))| {
            let trial = compiled.as_ref().map(|(linked, plan)| Trial {
                suite: &suites[*index],
                case,
                linked,
                plan,
                domain: &domain,
                limits,
            });
            (trial, Progress::default(), None)
        })
        .collect();
    // Every property runs on an input before the next one is drawn, so that all
    // have the same inputs when the time ends.
    let most = given.len() + options.inputs as usize;
    let mut stopped = false;
    while search.given < most {
        // Each property gets at least one input.
        if search.given > 0 && late() {
            stopped = true;
            break;
        }
        let input = match search.next(&given, &late) {
            Next::Input(input) => input,
            Next::Late => {
                stopped = true;
                break;
            }
            Next::End => break,
        };
        for (trial, state, end) in &mut running {
            let (Some(trial), None) = (trial, &end) else {
                continue;
            };
            let begun = Cell::new(None);
            let cut = Cell::new(false);
            let least = (REDUCING.saturating_sub(reducing.get())) / 2;
            let enough = || {
                let now = (options.now)();
                if begun.get().is_none() {
                    begun.set(Some(now));
                    (options.progress)(Step::Reducing);
                }
                let spent = now - begun.get().unwrap_or(now);
                cut.set(options.limit.is_some() && spent >= least);
                cut.get()
            };
            *end = trial
                .step(state, input.clone(), &enough)
                .map(|outcome| (outcome, cut.get()));
            if let Some(begun) = begun.get() {
                reducing.set(reducing.get() + ((options.now)() - begun));
            }
        }
        (options.progress)(Step::Inputs(search.given.saturating_sub(given.len())));
    }
    let ends: Vec<_> = running
        .into_iter()
        .map(|(_, state, end)| (state.counts, end))
        .collect();
    let mut properties = vec![];
    let mut here = 0;
    for ((index, case, (mut result, compiled)), (counts, end)) in compiled.into_iter().zip(ends) {
        let mut counterexample = None;
        if compiled.is_some() {
            let end = end.or_else(|| {
                let why = match counts {
                    TrialCounts { valid: 1.., .. } => return None,
                    TrialCounts { rejected: 0, .. } => "every input needs too much work",
                    _ => "requires refused every input",
                };
                Some((Outcome::Inconclusive(why), false))
            });
            result.trials = Some(counts);
            match end {
                None | Some((Outcome::Passed, _)) => {}
                Some((Outcome::Inconclusive(reason), _)) => {
                    result.status = Status::Inconclusive;
                    result.detail = Some(reason.into());
                }
                Some((Outcome::Failed(inputs, failure), cut)) => {
                    result.status = Status::Failed;
                    result.failure = Some(failure);
                    let found = suites[index].counterexample(case, &inputs, &mut search);
                    counterexample = Some(Counterexample {
                        partly_reduced: cut,
                        ..found
                    });
                }
            }
        }
        here += usize::from(index == 0);
        properties.push(Property {
            result,
            counterexample,
        });
    }
    Ok(Some(Report {
        unreached: unreached(called, &suites[0], plan, &search.arms),
        seed: options.seed,
        inputs: search.given.saturating_sub(given.len()),
        inputs_wanted: options.inputs,
        stopped_after: options
            .limit
            .filter(|_| stopped)
            .map(|limit| limit.as_secs()),
        properties,
        calls: search.calls,
        here,
    }))
}

/// Chooses the inputs by what the called function does with them. The sequence
/// depends only on the program, the examples and the seed.
struct Search<'a> {
    plan: &'a Plan,
    domain: &'a Domain<'a>,
    seed: u64,
    limits: ExecutionLimits,
    arms: Arms,
    /// How many inputs gave each result, by its hash.
    results: HashMap<u64, u32>,
    known: HashSet<String>,
    /// Inputs to vary. The first `examples` of them were given.
    bases: Vec<Vec<Scalar>>,
    examples: usize,
    draws: u32,
    /// Varied inputs that the function ran on.
    calls: usize,
    /// Inputs handed out, the examples too, and the dull ones among them.
    given: usize,
    dull: usize,
    /// Varied inputs that were not dull.
    found: usize,
    /// Dull inputs that were not handed out yet.
    spare: VecDeque<Vec<Scalar>>,
}

enum Next {
    Input(Vec<Scalar>),
    /// There are no more new inputs.
    End,
    /// The time ended first.
    Late,
}

impl<'a> Search<'a> {
    fn new(
        plan: &'a Plan,
        domain: &'a Domain<'a>,
        options: &Options<'_>,
        given: &[Vec<Scalar>],
        late: &dyn Fn() -> bool,
    ) -> Self {
        let mut search = Self {
            plan,
            domain,
            seed: options.seed,
            limits: LEAST,
            arms: plan.arms(),
            results: HashMap::new(),
            known: given.iter().map(|input| format!("{input:?}")).collect(),
            bases: vec![],
            examples: 0,
            draws: 0,
            calls: 0,
            given: 0,
            dull: 0,
            found: 0,
            spare: VecDeque::new(),
        };
        let mut dull = vec![];
        for (at, input) in given.iter().enumerate() {
            if at > 0 && late() {
                break;
            }
            // Inputs that need much more than the examples run for ever, or nearly.
            let is_dull = loop {
                match search.is_dull(input) {
                    None if search.limits.work < MOST_WORK => {
                        search.limits = scaled(search.limits, 4);
                    }
                    is_dull => break is_dull,
                }
            };
            if is_dull == Some(false) {
                search.bases.push(input.clone());
            } else {
                dull.push(input.clone());
            }
            (options.progress)(Step::Inputs(0));
        }
        if search.bases.is_empty() {
            search.bases = dull;
        }
        search.examples = search.bases.len();
        search.limits = scaled(search.limits, 4);
        search
    }

    fn call(&mut self, input: &[Scalar]) -> Result<Scalar, ExecutionFailure> {
        self.plan.run_reaching(input, self.limits, &mut self.arms)
    }

    /// Whether the function says little about this input: it refuses it, or
    /// gives a result that other inputs gave before. None if it does not end.
    fn is_dull(&mut self, input: &[Scalar]) -> Option<bool> {
        let dull = match self.call(input) {
            Ok(Scalar::Result(Err(_))) => true,
            Ok(value) => {
                let mut hasher = DefaultHasher::new();
                format!("{value:?}").hash(&mut hasher);
                let before = self.results.entry(hasher.finish()).or_default();
                *before += 1;
                *before > 3
            }
            Err(failure) if limited(&failure) => return None,
            Err(_) => true,
        };
        Some(dull)
    }

    /// Whether another call for the same input is likely to be worth it.
    fn patient(&self, examples: usize) -> bool {
        let varied = self.given - examples;
        let extra = self.calls - varied;
        extra < EXTRA * (1 + self.found) && extra < EXTRA_EACH * (varied + 2 * EXTRA)
    }

    /// The given inputs, then variations of them. Dull ones are at most a
    /// quarter while others can be found: a strict format refuses nine of ten
    /// variations.
    fn next(&mut self, given: &[Vec<Scalar>], late: &dyn Fn() -> bool) -> Next {
        if let Some(input) = given.get(self.given) {
            self.given += 1;
            return Next::Input(input.clone());
        }
        let mut fruitless = 0;
        let input = loop {
            if fruitless == FRUITLESS {
                let Some(input) = self.spare.pop_front() else {
                    return Next::End;
                };
                self.dull += 1;
                break input;
            }
            if late() {
                return Next::Late;
            }
            // Often start from an example, or the inputs drift away from them.
            let from = if self.draws.is_multiple_of(3) {
                self.examples
            } else {
                self.bases.len()
            };
            let base = self.domain.pick(self.seed, self.draws, from);
            let input = self.domain.vary(self.seed, self.draws, &self.bases[base]);
            self.draws += 1;
            fruitless += 1;
            if !self.known.insert(format!("{input:?}")) {
                continue;
            }
            self.calls += 1;
            match self.is_dull(&input) {
                None => {}
                Some(false) => {
                    self.found += 1;
                    self.bases.push(input.clone());
                    break input;
                }
                Some(true) => self.spare.push_back(input),
            }
            let few = self.dull * 4 <= self.given;
            if (few || !self.patient(given.len()))
                && let Some(input) = self.spare.pop_front()
            {
                self.dull += 1;
                break input;
            }
        };
        self.given += 1;
        Next::Input(input)
    }
}

fn limited(failure: &ExecutionFailure) -> bool {
    failure.class == FailureClass::ResourceLimit
}

fn scaled(limits: ExecutionLimits, by: usize) -> ExecutionLimits {
    ExecutionLimits {
        work: limits.work.map(|work| work * by),
        memory: limits.memory.map(|memory| memory * by),
        ..limits
    }
}

/// Where a branch starts.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Place {
    pub file: PathBuf,
    pub line: usize,
}

/// Branches of the package's own code that no input reached, without those
/// inside another one.
fn unreached(called: &Linked, suite: &NativeSuite, plan: &Plan, arms: &Arms) -> Vec<Place> {
    let root = &suite.project.workspace.root;
    let own = |span: &SourceSpan| own_file(called, suite, span);
    let mut arms = plan.reached(arms);
    arms.retain(|arm| own(&arm.branch).is_some());
    let outer: Vec<_> = arms
        .iter()
        .filter(|arm| !arm.reached)
        .map(|arm| arm.steps.clone())
        .collect();
    let (mut reached, mut unreached) = (BTreeSet::new(), BTreeSet::new());
    for arm in &arms {
        let place = arm.starts.iter().find_map(|span| {
            let file = super::relative_path(&own(span)?, root);
            let span = called.observation_span(span)?;
            // Both arms can be on one line.
            Some((file, span.line, span.start))
        });
        let inside = |outer: &Range<usize>| {
            *outer != arm.steps && outer.start <= arm.steps.start && arm.steps.end <= outer.end
        };
        if arm.reached {
            reached.extend(place);
        } else if !outer.iter().any(inside) {
            unreached.extend(place);
        }
    }
    unreached.retain(|place| !reached.contains(place));
    let places = unreached
        .into_iter()
        .map(|(file, line, _)| Place { file, line });
    let mut places: Vec<_> = places.collect();
    places.dedup();
    places
}

/// The file of a step, unless it is from a library.
fn own_file(called: &Linked, suite: &NativeSuite, span: &SourceSpan) -> Option<PathBuf> {
    let file = called.observation_span(span)?.file?;
    let own = suite.project.files.get(&file)?.package_root == suite.project.workspace.root;
    own.then_some(file)
}

impl NativeSuite {
    /// A property of the called function's file, or of one that uses it, that
    /// takes the same inputs. Its plan is missing if it does not compile.
    fn varied_case(
        &self,
        case: &TestCase,
        file: &Path,
        called: &Plan,
    ) -> Option<(CaseResult, Option<(Linked, Plan)>)> {
        if !matches!(case.id.declaration, TestDeclarationId::Property(_)) {
            return None;
        }
        let near = case.file == file
            || case.references.iter().any(|reference| {
                let mut reached = self.project.reachable(&reference.target).into_iter();
                reached.any(|target| target.module == file)
            });
        let generators = &self.project.native_declaration(case).generators;
        if !near || generators.len() != called.parameter_count() {
            return None;
        }
        let mut result = CaseResult {
            id: case.id.clone(),
            status: Status::Passed,
            detail: None,
            failure: None,
            trials: None,
        };
        let vector = |ty: &str| ty.split_whitespace().next() == Some("Vec");
        match self.project.compile_values(case, false) {
            Ok((linked, plan)) if plan.same_inputs(called) => Some((result, Some((linked, plan)))),
            Ok(_) => None,
            Err(_) if generators.iter().any(|g| vector(&g.ty.text)) => None,
            Err(error) => {
                result.status = Status::Failed;
                let root = &self.project.workspace.root;
                result.detail = Some(super::relative_message(&error, root));
                Some((result, None))
            }
        }
    }

    fn counterexample(
        &self,
        case: &TestCase,
        inputs: &[Scalar],
        search: &mut Search<'_>,
    ) -> Counterexample {
        let generators = &self.project.native_declaration(case).generators;
        let (output, stops) = match search.call(inputs) {
            Ok(value) => (Some(written(&value)), None),
            Err(failure) if limited(&failure) => (None, None),
            Err(failure) => (None, Some(failure.message)),
        };
        Counterexample {
            names: generators.iter().map(|g| g.name.text.clone()).collect(),
            input: inputs.iter().map(written).collect(),
            partly_reduced: false,
            output,
            stops,
        }
    }
}

impl Report {
    pub fn count(&self, status: Status) -> usize {
        let with = |property: &&Property| property.result.status == status;
        self.properties.iter().filter(with).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::examples;

    /// Always the same result, whatever the input.
    const SAME: &str =
        "main(input: String) → String ← if length(input) < 0 then input else \"same\"\n";
    const TAGS: &str = "main(input: String) → String ← f\"<{input}>\"\n";
    const RULES: &str = r#"
property "one"
  for input: String
    assert length(main(input)) > 0

property "two"
  for input: String
    assert length(main(input)) ≥ 4

property "three"
  for input: String
    assert main(input) = main(input)
"#;

    /// Run with a clock that goes on by `tick` whenever someone looks at it.
    fn report(program: &str, inputs: u32, limit: Option<Duration>, tick: Duration) -> Report {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.tes");
        std::fs::write(&path, program).unwrap();
        let project = Project::load_edition(&path, None).unwrap();
        let linked = project.link_called_entry(None, false).unwrap();
        let (suites, _) = suites(&path).unwrap();
        let cases = r#"[{"input": "hall 3\nattic 12\n", "output": ""}, {"input": "yard 7\n", "output": ""}]"#;
        let examples = examples::read(cases).unwrap();
        let clock = Cell::new(Duration::ZERO);
        let options = Options {
            seed: 0,
            inputs,
            limit,
            now: &|| {
                clock.set(clock.get() + tick);
                clock.get()
            },
            progress: &|_| {},
        };
        run(
            &linked,
            &project.workspace.entry,
            &suites,
            &examples,
            &options,
        )
        .unwrap()
        .unwrap()
    }

    fn draws(report: &Report) -> Vec<u32> {
        let trials = |property: &Property| property.result.trials.as_ref().unwrap().draws;
        report.properties.iter().map(trials).collect()
    }

    #[test]
    fn the_time_limit_leaves_every_property_the_same_inputs() {
        let program = format!("{TAGS}{}", RULES.replace("≥ 4", "≥ 2"));
        let run = report(&program, 1000, Some(TIME), Duration::from_millis(20));
        assert_eq!((run.stopped_after, run.inputs_wanted), (Some(10), 1000));
        assert!((50..1000).contains(&run.inputs), "{}", run.inputs);
        assert_eq!(draws(&run), [run.inputs as u32 + 2; 3]);
        assert_eq!(run.count(Status::Passed), 3);
        // Too slow for more than one input.
        let slow = report(&program, 1000, Some(TIME), Duration::from_secs(60));
        assert_eq!((slow.stopped_after, slow.inputs), (Some(10), 0));
        assert_eq!(draws(&slow), [1; 3]);
        // Without a limit the clock does not matter.
        let all = report(&program, 1000, None, Duration::from_secs(60));
        assert_eq!((all.stopped_after, all.inputs), (None, 1000));
        assert_eq!(draws(&all), [1002; 3]);
    }

    #[test]
    fn a_failure_is_reduced_with_time_of_its_own() {
        // Fails on an input of eight characters, which no example has.
        let program = format!("{TAGS}{RULES}").replace("≥ 4", "≠ 10");
        let all = report(&program, 1000, None, Duration::ZERO);
        assert_eq!(all.count(Status::Failed), 1);
        let found = |report: &Report| {
            let mut examples = report
                .properties
                .iter()
                .filter_map(|p| p.counterexample.as_ref());
            let example = examples.next().unwrap();
            (example.input.clone(), example.partly_reduced)
        };
        assert!(!found(&all).1);
        // Looks at the clock cost 40 ms: 5 s are 125 checks.
        let run = report(&program, 1000, Some(TIME), Duration::from_millis(40));
        let failed = draws(&run)[1];
        assert_eq!(run.count(Status::Failed), 1, "{:?}", run.inputs);
        assert_eq!(failed, draws(&all)[1], "the same input fails first");
        // The other two went on after it.
        assert!(draws(&run)[0] > failed && draws(&run)[0] == draws(&run)[2]);
        // Hardly any time to reduce: the failure is reported as it is then.
        let program = program.replace("≠ 10", "< 10");
        let none = report(&program, 1000, Some(TIME), Duration::from_secs(6));
        assert_eq!(none.count(Status::Failed), 1);
        assert!(found(&none).1);
    }

    #[test]
    fn equal_results_cost_few_extra_calls() {
        let run = report(&format!("{SAME}{RULES}"), 1000, None, Duration::ZERO);
        assert_eq!(run.inputs, 1000);
        assert!(run.calls < 1200, "{}", run.calls);
        let other = report(
            &format!("{TAGS}{RULES}").replace("≥ 4", "≥ 2"),
            1000,
            None,
            Duration::ZERO,
        );
        assert_eq!((other.inputs, other.calls), (1000, 1000));
    }

    #[test]
    fn a_shorter_run_has_the_first_inputs_of_a_longer_one() {
        // A failure shows the first input that differs: its number stays.
        for program in [
            format!("{TAGS}{RULES}").replace("≥ 4", "≠ 10"),
            format!("{SAME}{RULES}").replace("length(main(input)) ≥ 4", "length(input) ≠ 8"),
        ] {
            let long = report(&program, 1000, None, Duration::ZERO);
            let at = draws(&long)[1];
            assert!(at > 3, "an example fails");
            assert_eq!(long.count(Status::Failed), 1);
            let same = report(&program, at - 2, None, Duration::ZERO);
            assert_eq!((same.count(Status::Failed), draws(&same)[1]), (1, at));
            let before = report(&program, at - 3, None, Duration::ZERO);
            assert_eq!(before.count(Status::Failed), 0);
        }
    }
}
