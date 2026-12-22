use super::{Counts, Inventory};
use crate::{
    ExecutionFailure,
    composite::{Program, scalars::Plan},
    modules::{EffectBindings, OrderedPlan},
    observe::{CapturePolicy, Classification, Mode, Progress, events::Count, opaque_id},
};
use serde::Serialize;

pub(crate) enum ScalarEvent {
    Admission(Progress),
    Entry(Progress),
    ResultValidation(Progress),
    Expression(usize, Progress),
    Boolean(usize, bool),
    ResultClause(usize, bool),
    Arm {
        step: usize,
        decision: usize,
        selected: usize,
    },
    MatchSelected(usize, usize),
}

#[derive(Default)]
pub(crate) struct StepShape {
    pub(crate) expression: Option<(&'static str, bool)>,
    pub(crate) branch: Option<(BranchKind, usize)>,
    pub(crate) result_clause: bool,
}

#[derive(Default, Debug, Serialize)]
pub struct Condition {
    pub true_count: Count,
    pub false_count: Count,
}

#[derive(Default, Debug, Serialize)]
pub struct ResultVariants {
    pub ok: Count,
    pub err: Count,
}

#[derive(Debug, Serialize)]
pub struct Expression {
    pub slot: usize,
    pub operation: &'static str,
    pub counts: Counts,
    /// Boolean results of this expression, if it has scalar Bool type.
    pub condition: Option<Condition>,
    /// Returned variants reaching this postcondition, including failed verdicts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub returned_variants: Option<ResultVariants>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchKind {
    If,
    And,
    Or,
    ComparisonLink,
    MatchArm,
}

#[derive(Debug, Serialize)]
pub struct Arm {
    pub action: &'static str,
    /// Value of the condition at this decision, before entering the arm.
    pub condition: bool,
    pub taken: Count,
}

#[derive(Debug, Serialize)]
pub struct Branch {
    pub slot: usize,
    /// Zero-based index of the decision within the expression.
    pub decision: usize,
    pub kind: BranchKind,
    pub arms: [Arm; 2],
}

#[derive(Debug, Serialize)]
pub struct ScalarReport<'a> {
    pub inventory_id: &'a str,
    pub target: &'static str,
    pub functions: Inventory,
    pub entry_body: &'a Counts,
    pub expressions: Inventory,
    pub branch_arms: Inventory,
    pub boolean_outcomes: Inventory,
    pub expression_sites: &'a [Expression],
    pub branches: &'a [Branch],
    pub admission: &'a Counts,
    pub result_validation: &'a Counts,
    pub lower_bound: bool,
    pub unavailable: &'static [&'static str],
}

pub struct ScalarCoverage<'a> {
    plan: &'a Plan,
    target: &'static str,
    inventory_id: String,
    admission: Counts,
    entry_body: Counts,
    result_validation: Counts,
    expressions: Vec<Expression>,
    branches: Vec<Branch>,
    // A runtime step may be a synthetic argument load and has no expression
    // row. A chain may have several consecutive branch rows.
    expression_index: Vec<Option<usize>>,
    branch_start: Vec<usize>,
    lost: bool,
}

impl<'a> ScalarCoverage<'a> {
    /// Freeze a scalar interpreter inventory. The grant must authorize
    /// outcomes (including Boolean results), counts and errors for every run.
    pub fn new(
        program: &'a Program,
        policy: CapturePolicy,
        class: Classification,
    ) -> Result<Self, String> {
        policy.check_metadata(class)?;
        let plan = program
            .scalar_plan()
            .ok_or("coverage requires a scalar entry")?;
        Self::for_plan(plan, "cpu_scalar_interpreter")
    }

    fn for_plan(plan: &'a Plan, target: &'static str) -> Result<Self, String> {
        if plan.has_secret_data() {
            return Err("coverage cannot disclose Secret data".into());
        }
        let mut coverage = Self {
            plan,
            target,
            inventory_id: opaque_id()?,
            admission: Counts::default(),
            entry_body: Counts::default(),
            result_validation: Counts::default(),
            expressions: Vec::new(),
            branches: Vec::new(),
            expression_index: Vec::new(),
            branch_start: Vec::new(),
            lost: false,
        };
        for (i, shape) in plan.coverage_steps().enumerate() {
            coverage
                .expression_index
                .push(shape.expression.map(|(operation, boolean)| {
                    let index = coverage.expressions.len();
                    coverage.expressions.push(Expression {
                        slot: i + 1,
                        operation,
                        counts: Counts::default(),
                        condition: boolean.then(Condition::default),
                        returned_variants: shape.result_clause.then(ResultVariants::default),
                    });
                    index
                }));
            coverage.branch_start.push(coverage.branches.len());
            if let Some((kind, decisions)) = shape.branch {
                let actions = match kind {
                    BranchKind::If => ["then", "else"],
                    BranchKind::MatchArm => ["select_arm", "try_next_arm"],
                    _ => ["evaluate_rhs", "short_circuit"],
                };
                for decision in 0..decisions {
                    let condition = kind != BranchKind::Or;
                    coverage.branches.push(Branch {
                        slot: i + 1,
                        decision,
                        kind,
                        arms: [(actions[0], condition), (actions[1], !condition)].map(
                            |(action, condition)| Arm {
                                action,
                                condition,
                                taken: Count::default(),
                            },
                        ),
                    });
                }
            }
        }
        Ok(coverage)
    }

    fn count(&mut self, event: ScalarEvent) {
        match event {
            ScalarEvent::Admission(progress) => self.admission.update(progress),
            ScalarEvent::Entry(progress) => self.entry_body.update(progress),
            ScalarEvent::ResultValidation(progress) => self.result_validation.update(progress),
            ScalarEvent::Expression(step, progress) => {
                if let Some(index) = self.expression_index[step] {
                    self.expressions[index].counts.update(progress);
                }
            }
            ScalarEvent::Boolean(step, value) => {
                if let Some(index) = self.expression_index[step] {
                    let condition = self.expressions[index]
                        .condition
                        .as_mut()
                        .expect("Bool slot");
                    if value {
                        condition.true_count.add(1);
                    } else {
                        condition.false_count.add(1);
                    }
                }
            }
            ScalarEvent::ResultClause(step, ok) => {
                let index = self.expression_index[step].expect("contract expression");
                let returned = self.expressions[index].returned_variants.as_mut().unwrap();
                if ok {
                    returned.ok.add(1);
                } else {
                    returned.err.add(1);
                }
            }
            ScalarEvent::Arm {
                step,
                decision,
                selected,
            } => {
                // Tests that a pattern needs have no rows of their own.
                if self.expression_index[step].is_some() {
                    self.branches[self.branch_start[step] + decision].arms[selected]
                        .taken
                        .add(1);
                }
            }
            ScalarEvent::MatchSelected(..) => {}
        }
    }

    /// Evaluate the original typed steps so folded expressions still count
    /// when reached. Outputs and checked failures match `Program::run_scalars`.
    pub fn run(&mut self, raw: &str) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.plan
            .run_recording(raw, false, None, false, |event| self.count(event))
    }

    pub fn mark_loss(&mut self) {
        self.lost = true;
    }

    pub fn report(&self) -> ScalarReport<'_> {
        let arms = || self.branches.iter().flat_map(|branch| &branch.arms);
        let conditions = || {
            self.expressions
                .iter()
                .filter_map(|site| site.condition.as_ref())
        };
        ScalarReport {
            inventory_id: &self.inventory_id,
            target: self.target,
            functions: Inventory::new(1, [self.entry_body.attempts.value != 0]),
            entry_body: &self.entry_body,
            expressions: Inventory::new(
                self.expressions.len(),
                self.expressions
                    .iter()
                    .map(|site| site.counts.attempts.value != 0),
            ),
            branch_arms: Inventory::new(
                self.branches.len() * 2,
                arms().map(|arm| arm.taken.value != 0),
            ),
            boolean_outcomes: Inventory::new(
                conditions().count() * 2,
                conditions().flat_map(|condition| {
                    [
                        condition.true_count.value != 0,
                        condition.false_count.value != 0,
                    ]
                }),
            ),
            expression_sites: &self.expressions,
            branches: &self.branches,
            admission: &self.admission,
            result_validation: &self.result_validation,
            lower_bound: self.lost
                || self.admission.saturated()
                || self.entry_body.saturated()
                || self.result_validation.saturated()
                || self.expressions.iter().any(|site| site.counts.saturated())
                || self.expressions.iter().any(|site| {
                    site.returned_variants
                        .as_ref()
                        .is_some_and(|variants| variants.ok.overflow || variants.err.overflow)
                })
                || conditions().any(|condition| {
                    condition.true_count.overflow || condition.false_count.overflow
                })
                || arms().any(|arm| arm.taken.overflow),
            unavailable: &[
                "Independent invocation counts for inlined helpers.",
                "Array and native targets.",
            ],
        }
    }
}

/// Coverage for one provider-backed plan and dispatch mode.
pub struct OrderedScalarCoverage<'a> {
    plan: &'a OrderedPlan<'a>,
    mode: Mode,
    counts: ScalarCoverage<'a>,
}

impl<'a> OrderedScalarCoverage<'a> {
    /// The grant must cover provider-dependent outcomes as well as input
    /// metadata. It does not grant authorization to perform host effects.
    pub fn new(
        plan: &'a OrderedPlan<'a>,
        mode: Mode,
        policy: CapturePolicy,
        class: Classification,
    ) -> Result<Self, String> {
        policy.check_metadata(class)?;
        let target = match mode {
            Mode::Optimized => "cpu_ordered_scalar",
            Mode::Reference => "cpu_provider_scalar_reference",
        };
        Ok(Self {
            plan,
            mode,
            counts: ScalarCoverage::for_plan(plan.scalar_plan(), target)?,
        })
    }

    /// Dispatch once with the same preflight and grants as the unobserved plan.
    /// A preflight failure does not count as an admission attempt.
    /// Both modes evaluate original typed steps for source coverage.
    pub fn run(
        &mut self,
        raw: &str,
        inspect: bool,
        bindings: &mut EffectBindings<'_>,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.plan.run_recording(
            raw,
            inspect,
            bindings,
            self.mode == Mode::Reference,
            |event| {
                self.counts.count(event);
            },
        )
    }

    pub fn mark_loss(&mut self) {
        self.counts.mark_loss();
    }

    pub fn report(&self) -> ScalarReport<'_> {
        self.counts.report()
    }
}
