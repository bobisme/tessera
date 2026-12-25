//! Abstract interpretation of value-producing scalar slots. Payload contents
//! and computations outside the supported operations remain unknown.
use super::{
    Kind, Nominal, Plan, Scalar, ScalarOp, Sum, Unary,
    patterns::{Match, Pattern, Projection, Space, SumCase},
};
use crate::{
    SourceSpan,
    modules::{
        Linked,
        machine::{Alternative, Diagnostic, Outcome, Terminal},
        variants::{Constructor, LinkedTypes},
    },
    products::Layout,
};
use std::{collections::BTreeSet, path::Path, rc::Rc};

const MAX_CELLS: usize = 1024;
const MAX_PATHS: usize = 128;
const MAX_DEPTH: usize = 128;
const WORK_PER_CELL: usize = 50_000;

pub(crate) struct Model<'a> {
    plan: &'a Plan,
    linked: &'a Linked,
    types: &'a LinkedTypes,
    state: &'a Nominal,
    event: &'a Nominal,
    event_field: Option<&'a str>,
}

impl<'a> Model<'a> {
    pub(crate) fn new(
        plan: &'a Plan,
        linked: &'a Linked,
        event_field: Option<&'a str>,
    ) -> Result<Self, &'static str> {
        let [Kind::Nominal(state), event] = &plan.inputs[..] else {
            return Err("step requires a nominal State and an Event argument");
        };
        let event = match event_field {
            Some(field) if matches!(event, Kind::Record(_)) => event
                .field(field)
                .map(|(_, kind)| kind)
                .ok_or("event argument has no such field")?,
            Some(_) => return Err("--event-field requires a record event argument"),
            None => event,
        };
        let Kind::Nominal(event) = event else {
            return Err("step requires a nominal Event or a nominal --event-field");
        };
        let shape_error = "step must return Result (Option Change) Rejection with Change = ⟨state: State ∥ commands: Seq Command⟩";
        let Some(Kind::Result(ok, _)) = result_kind(plan) else {
            return Err(shape_error);
        };
        let Kind::Option(change) = ok.as_ref() else {
            return Err(shape_error);
        };
        let Kind::Record(fields) = change.as_ref() else {
            return Err(shape_error);
        };
        if fields.len() != 2
            || !matches!(change.field("state"), Some((_, Kind::Nominal(id))) if id == state)
            || !matches!(change.field("commands"), Some((_, Kind::Seq(_))))
        {
            return Err(shape_error);
        }
        let types = linked
            .linked_types
            .as_ref()
            .ok_or("missing linked machine types")?;
        if types.cases[state]
            .len()
            .saturating_mul(types.cases[event].len())
            > MAX_CELLS
        {
            return Err("machine exceeds the 1024 state/event cell analysis limit");
        }
        Ok(Self {
            plan,
            linked,
            types,
            state,
            event,
            event_field,
        })
    }

    pub(crate) fn state(&self) -> &Nominal {
        self.state
    }

    pub(crate) fn event(&self) -> &Nominal {
        self.event
    }

    fn event_input(&self) -> &Kind {
        &self.plan.inputs[1]
    }

    pub(crate) fn event_value<'v>(&self, input: &'v Scalar) -> &'v Scalar {
        self.event_field.map_or(input, |field| {
            input.field(self.event_input().field(field).unwrap().0)
        })
    }

    pub(crate) fn validate_events(&self, plan: &Plan) -> Result<(), &'static str> {
        if plan.inputs.is_empty()
            && matches!(result_kind(plan), Some(Kind::Seq(item)) if item.as_ref() == self.event_input())
        {
            Ok(())
        } else {
            Err("events must be a nullary function returning Seq of the full step event input")
        }
    }

    pub(crate) fn validate_monitor(&self, plan: &Plan) -> Result<(), &'static str> {
        if matches!(&plan.inputs[..], [Kind::Nominal(id), Kind::Seq(event), Kind::Seq(decision)]
            if id == self.state && event.as_ref() == self.event_input()
                && Some(decision.as_ref()) == result_kind(self.plan))
            && matches!(result_kind(plan), Some(Kind::Bool))
        {
            Ok(())
        } else {
            Err("monitor must have signature State × Seq EventInput × Seq Decision → Bool")
        }
    }

    pub(crate) fn validate_fairness(&self, plan: &Plan) -> Result<(), &'static str> {
        if plan.inputs == self.plan.inputs && matches!(result_kind(plan), Some(Kind::Bool)) {
            Ok(())
        } else {
            Err("fairness must have signature State × EventInput → Bool")
        }
    }

    pub(crate) fn finite_states(&self, limit: usize) -> Option<Vec<Scalar>> {
        self.finite_variant(self.state, limit)
    }

    pub(crate) fn finite_events(&self, limit: usize) -> Option<Vec<Scalar>> {
        self.event_field.is_none().then_some(())?;
        self.finite_variant(self.event, limit)
    }

    // Enumerate only domains whose completeness follows from the resolved type.
    // In particular, constructor tags alone are not a domain for payload values.
    fn finite_variant(&self, nominal: &Nominal, limit: usize) -> Option<Vec<Scalar>> {
        if nominal.opaque {
            return None;
        }
        let mut values = Vec::new();
        let member = Kind::Nominal(nominal.clone());
        for ctor in &self.types.cases[nominal] {
            let kinds = ctor.payload_kinds(&member, &self.types.names).ok()?;
            if !kinds.iter().all(|kind| *kind == Kind::Bool) {
                return None;
            }
            let count = 1usize.checked_shl(kinds.len().try_into().ok()?)?;
            if count > limit - values.len() {
                return None;
            }
            for bits in 0..count {
                let args = (0..kinds.len())
                    .map(|index| Scalar::Bool(bits & (1 << index) != 0))
                    .collect::<Vec<_>>();
                values.push(Scalar::Variant(
                    nominal.clone(),
                    ctor.case.as_str().into(),
                    args.into(),
                ));
            }
        }
        Some(values)
    }

    pub(crate) fn change<'v>(&self, result: &'v Scalar) -> Option<(&'v Scalar, &'v [Scalar])> {
        let Scalar::Result(Ok(decision)) = result else {
            return None;
        };
        let Scalar::Option(Some(value)) = decision.as_ref() else {
            return None;
        };
        let Some(Kind::Result(ok, _)) = result_kind(self.plan) else {
            unreachable!("checked machine step result");
        };
        let Kind::Option(change) = ok.as_ref() else {
            unreachable!("checked machine step decision");
        };
        let Scalar::Seq(commands) = value.field(change.field("commands").unwrap().0) else {
            unreachable!("checked machine command sequence");
        };
        Some((value.field(change.field("state").unwrap().0), commands))
    }

    pub(crate) fn validate_initial(&self, plan: &Plan) -> Result<(), &'static str> {
        if plan.inputs.is_empty()
            && matches!(result_kind(plan), Some(Kind::Nominal(id)) if id == self.state)
        {
            Ok(())
        } else {
            Err("initial must have signature () → State")
        }
    }

    pub(crate) fn validate_terminal(&self, plan: &Plan) -> Result<(), &'static str> {
        self.validate_state_predicate(plan)
            .map_err(|_| "terminal must have signature State → Bool")
    }

    pub(crate) fn validate_state_predicate(&self, plan: &Plan) -> Result<(), &'static str> {
        if matches!(&plan.inputs[..], [Kind::Nominal(id)] if id == self.state)
            && matches!(result_kind(plan), Some(Kind::Bool))
        {
            Ok(())
        } else {
            Err("invariant must have signature State → Bool")
        }
    }

    fn tagged(&self, nominal: &Nominal, name: &str) -> Abstract {
        let ctor = self.types.cases[nominal]
            .iter()
            .find(|ctor| ctor.case == name)
            .unwrap();
        value(
            Form::Case(ctor.clone(), vec![unknown(None); ctor.payload.len()]),
            None,
        )
    }

    pub(crate) fn initial(
        &self,
        plan: &Plan,
        linked: &Linked,
        site: &SourceSpan,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Option<BTreeSet<String>> {
        let root = Analysis::new(plan, linked, vec![], diagnostics).result();
        let tags = leaves(root)
            .into_iter()
            .map(|(leaf, _)| match &leaf.form {
                Form::Case(ctor, _) => Some(ctor.case.clone()),
                _ => None,
            })
            .collect::<Option<BTreeSet<_>>>();
        if tags.is_none() {
            note(
                diagnostics,
                "unknown_initial",
                "initial state case is unknown; all state cases are possible",
                site,
                vec![],
            );
        }
        tags
    }

    pub(crate) fn terminal(
        &self,
        plan: &Plan,
        linked: &Linked,
        site: &SourceSpan,
        state: &str,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Terminal {
        let input = vec![self.tagged(self.state, state)];
        let values = leaves(Analysis::new(plan, linked, input, diagnostics).result());
        if values
            .iter()
            .all(|(v, _)| matches!(v.form, Form::Bool(true)))
        {
            Terminal::Yes
        } else if values
            .iter()
            .all(|(v, _)| matches!(v.form, Form::Bool(false)))
        {
            Terminal::No
        } else {
            note(
                diagnostics,
                "unknown_terminal",
                &format!("terminal status of '{state}' is unknown"),
                site,
                vec![],
            );
            Terminal::Unknown
        }
    }

    pub(crate) fn alternatives(
        &self,
        state: &str,
        event: &str,
        site: &SourceSpan,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Vec<Alternative> {
        let origin = self.tagged(self.state, state);
        let tag = self.tagged(self.event, event);
        let input = if let Some(event_field) = self.event_field {
            let Kind::Record(fields) = &self.plan.inputs[1] else {
                unreachable!()
            };
            value(
                Form::Record(
                    fields
                        .iter()
                        .map(|(name, _)| {
                            (
                                name.clone(),
                                if name == event_field {
                                    tag.clone()
                                } else {
                                    unknown(None)
                                },
                            )
                        })
                        .collect(),
                ),
                None,
            )
        } else {
            tag
        };
        let mut analysis = Analysis::new(self.plan, self.linked, vec![origin, input], diagnostics);
        let root = analysis.result();
        let mut out = vec![];
        decision(root, Goal::Result, Trace::default(), None, site, &mut out);
        if out.len() > MAX_PATHS {
            out.truncate(MAX_PATHS);
            out.push(Alternative {
                outcome: Outcome::Unknown,
                site: site.clone(),
                arms: vec![],
                uncertain: vec![],
            });
        }
        let mut seen = vec![];
        for alternative in out {
            if !seen.contains(&alternative) {
                seen.push(alternative);
            }
        }
        for alternative in &seen {
            if matches!(
                &alternative.outcome,
                Outcome::Unknown
                    | Outcome::Accept {
                        destination: None,
                        ..
                    }
            ) {
                note(
                    analysis.diagnostics,
                    "unknown_transition",
                    &format!("'{state}' × '{event}': transition outcome or destination is unknown"),
                    &alternative.site,
                    alternative.arms.clone(),
                );
            }
        }
        seen
    }
}

fn result_kind(plan: &Plan) -> Option<&Kind> {
    let Layout::Leaf(_) = plan.result_layout else {
        return None;
    };
    plan.output_kinds.first()
}

fn note(
    diagnostics: &mut Vec<Diagnostic>,
    code: &'static str,
    message: &str,
    site: &SourceSpan,
    related: Vec<SourceSpan>,
) {
    let diagnostic = Diagnostic {
        code,
        message: message.into(),
        site: site.clone(),
        related,
    };
    if !diagnostics.contains(&diagnostic) {
        diagnostics.push(diagnostic);
    }
}

type Abstract = Rc<Value>;

struct Value {
    form: Form,
    site: Option<SourceSpan>,
}

enum Form {
    Unknown,
    Unit,
    Bool(bool),
    Int(i64),
    Case(Constructor, Vec<Abstract>),
    Sum(SumCase, Vec<Abstract>),
    Tuple(Vec<Abstract>),
    Record(Vec<(String, Abstract)>),
    Choice(Vec<(Trace, Abstract)>),
}

#[derive(Clone, Default)]
struct Trace {
    arms: Vec<SourceSpan>,
    uncertain: Vec<SourceSpan>,
}

impl Trace {
    fn followed_by(&self, more: &Self) -> Self {
        Self {
            arms: self.arms.iter().chain(&more.arms).cloned().collect(),
            uncertain: self
                .uncertain
                .iter()
                .chain(&more.uncertain)
                .cloned()
                .collect(),
        }
    }
}

fn value(form: Form, site: Option<SourceSpan>) -> Abstract {
    Rc::new(Value { form, site })
}

fn unknown(site: Option<SourceSpan>) -> Abstract {
    value(Form::Unknown, site)
}

struct Analysis<'a> {
    plan: &'a Plan,
    linked: &'a Linked,
    args: Vec<Abstract>,
    cache: Vec<Option<Abstract>>,
    work: usize,
    diagnostics: &'a mut Vec<Diagnostic>,
}

struct PriorArm<'a> {
    pattern: &'a Pattern,
    site: Option<SourceSpan>,
    guard: Option<SourceSpan>,
    covered_before: usize,
}

impl<'a> Analysis<'a> {
    fn new(
        plan: &'a Plan,
        linked: &'a Linked,
        args: Vec<Abstract>,
        diagnostics: &'a mut Vec<Diagnostic>,
    ) -> Self {
        let mut cache = vec![None; plan.slots.len()];
        cache[0] = args.first().cloned();
        Self {
            plan,
            linked,
            args,
            cache,
            work: WORK_PER_CELL,
            diagnostics,
        }
    }

    fn result(&mut self) -> Abstract {
        let Layout::Leaf(id) = self.plan.result_layout else {
            unreachable!()
        };
        let returned = self.slot(id, 0);
        // The entry itself may propagate without a Boundary node. Nested
        // boundaries consume their own early returns, as in scalar typing.
        let mut escapes = vec![];
        for (i, step) in self.plan.steps.iter().enumerate() {
            match &step.op {
                ScalarOp::Sum(Sum::Propagate) => escapes.push(i),
                ScalarOp::Boundary(block) => {
                    escapes.truncate(escapes.partition_point(|&i| i < block.steps.start));
                }
                _ => {}
            }
        }
        if let Some(&first) = escapes.first() {
            let site = self.plan.steps[first]
                .origin
                .as_ref()
                .and_then(|span| self.site(span));
            return early_return(returned, site);
        }
        returned
    }

    fn site(&self, span: &SourceSpan) -> Option<SourceSpan> {
        self.linked
            .observation_span(span)
            .or_else(|| self.linked.observation_fragment(span.line).cloned())
    }

    fn slot(&mut self, id: usize, depth: usize) -> Abstract {
        if let Some(value) = &self.cache[id] {
            return value.clone();
        }
        let Some(step) = id.checked_sub(1).and_then(|i| self.plan.steps.get(i)) else {
            return unknown(None);
        };
        let site = step.origin.as_ref().and_then(|span| self.site(span));
        if depth >= MAX_DEPTH || self.work == 0 {
            return unknown(site);
        }
        self.work -= 1;
        let next = depth + 1;
        let form = match &step.op {
            ScalarOp::Argument(index) => {
                return self
                    .args
                    .get(*index)
                    .cloned()
                    .unwrap_or_else(|| unknown(site));
            }
            ScalarOp::Ascribe(..) => return self.slot(step.src, next),
            ScalarOp::Constant(Scalar::Bool(b), _) => Form::Bool(*b),
            ScalarOp::Constant(Scalar::Int(n), _) => {
                n.word_or_error().map_or(Form::Unknown, Form::Int)
            }
            ScalarOp::Constant(Scalar::Unit, _) => Form::Unit,
            ScalarOp::Unary(Unary::Not) => {
                boolean(self.slot(step.src, next)).map_or(Form::Unknown, |b| Form::Bool(!b))
            }
            ScalarOp::Construct(ctor, args) => Form::Case(
                ctor.clone(),
                args.iter().map(|&id| self.slot(id, next)).collect(),
            ),
            ScalarOp::Product(layout, _) => return self.layout(layout, &site, next),
            ScalarOp::Field(field) => {
                let input = self.slot(step.src, next);
                return self.project(&input, &Projection::Field(field.clone()), &site, next);
            }
            ScalarOp::MatchProject(projection) => {
                let input = self.slot(step.src, next);
                return self.project(&input, projection, &site, next);
            }
            ScalarOp::Sum(Sum::None) => Form::Sum(SumCase::None, vec![]),
            ScalarOp::Sum(Sum::Some) => Form::Sum(SumCase::Some, vec![self.slot(step.src, next)]),
            ScalarOp::Sum(Sum::Ok) => Form::Sum(SumCase::Ok, vec![self.slot(step.src, next)]),
            ScalarOp::Sum(Sum::Err) => Form::Sum(SumCase::Err, vec![]),
            ScalarOp::Match(branch) => self.branch(step.src, branch, &site, next),
            ScalarOp::Select { arms, .. } => {
                let condition = self.slot(step.src, next);
                if let Some(b) = boolean(condition.clone()) {
                    return self.slot(arms[usize::from(!b)].result, next);
                }
                let trace = Trace {
                    arms: vec![],
                    uncertain: condition
                        .site
                        .clone()
                        .or(site.clone())
                        .into_iter()
                        .collect(),
                };
                Form::Choice(
                    arms.iter()
                        .map(|arm| (trace.clone(), self.slot(arm.result, next)))
                        .collect(),
                )
            }
            // A postfix `?` can return Err before the normal result.
            ScalarOp::Boundary(block) => return early_return(self.slot(block.result, next), site),
            _ => Form::Unknown,
        };
        let value = value(form, site);
        self.cache[id] = Some(value.clone());
        value
    }

    fn layout(
        &mut self,
        layout: &Layout<usize>,
        site: &Option<SourceSpan>,
        depth: usize,
    ) -> Abstract {
        let form = match layout {
            Layout::Leaf(id) => return self.slot(*id, depth),
            Layout::Tuple(items) => Form::Tuple(
                items
                    .iter()
                    .map(|item| self.layout(item, site, depth))
                    .collect(),
            ),
            Layout::Record(fields) => Form::Record(
                fields
                    .iter()
                    .map(|(name, item)| (name.clone(), self.layout(item, site, depth)))
                    .collect(),
            ),
        };
        value(form, site.clone())
    }

    fn project(
        &mut self,
        input: &Abstract,
        projection: &Projection,
        site: &Option<SourceSpan>,
        depth: usize,
    ) -> Abstract {
        if depth >= MAX_DEPTH || self.work == 0 {
            return unknown(site.clone());
        }
        self.work -= 1;
        let found = match (&input.form, projection) {
            (Form::Record(fields), Projection::Field(key)) => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            (Form::Tuple(items), Projection::Field(key)) => {
                key.parse::<usize>().ok().and_then(|i| items.get(i))
            }
            (Form::Case(ctor, items), Projection::Payload(expected, i))
                if ctor.nominal == expected.nominal && ctor.case == expected.case =>
            {
                items.get(*i)
            }
            (Form::Sum(case, items), Projection::SumPayload(expected)) if case == expected => {
                items.first()
            }
            (Form::Choice(branches), _) => {
                return value(
                    Form::Choice(
                        branches
                            .iter()
                            .map(|(trace, input)| {
                                (
                                    trace.clone(),
                                    self.project(input, projection, site, depth + 1),
                                )
                            })
                            .collect(),
                    ),
                    input.site.clone().or(site.clone()),
                );
            }
            _ => None,
        };
        found.cloned().unwrap_or_else(|| unknown(site.clone()))
    }

    fn branch(
        &mut self,
        src: usize,
        branch: &Match,
        site: &Option<SourceSpan>,
        depth: usize,
    ) -> Form {
        let Some(types) = &self.linked.linked_types else {
            return Form::Unknown;
        };
        let input = self.slot(src, depth);
        let owner = branch.owner.as_deref();
        let query = pattern(&input, owner, &mut self.work, 0);
        let space = Space {
            types,
            owner,
            delta: None,
        };
        let ty = &self.plan.slots[src];
        let mut covered = vec![];
        let mut prior: Vec<PriorArm<'_>> = vec![];
        let mut choices = vec![];
        for (arm, [guard, body]) in branch.arms.iter().zip(branch.blocks.as_chunks::<2>().0) {
            let Some(matched) = query.intersect(arm.written()) else {
                continue;
            };
            match space.possible(ty, &covered, &matched, &mut self.work) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(_) => return Form::Unknown,
            }
            let at = self.site(&arm.site).or(site.clone());
            let condition = arm.given_guard.then(|| self.slot(guard.result, depth));
            let truth = condition.clone().and_then(boolean);
            if truth == Some(false) {
                continue;
            }
            let guard_unknown = arm.given_guard && truth.is_none();
            let guard_uncertainty = condition
                .as_ref()
                .filter(|_| guard_unknown)
                .and_then(|v| v.site.clone().or(at.clone()));
            let mut trace = Trace {
                arms: at.clone().into_iter().collect(),
                uncertain: vec![],
            };
            match space.possible(ty, &[arm.written()], &query, &mut self.work) {
                Ok(true) => trace.uncertain.extend(at.clone()),
                Ok(false) => {}
                Err(_) => return Form::Unknown,
            }
            trace.uncertain.extend(guard_uncertainty.clone());
            for earlier in &prior {
                let Some(shared) = matched.intersect(earlier.pattern) else {
                    continue;
                };
                match space.possible(
                    ty,
                    &covered[..earlier.covered_before],
                    &shared,
                    &mut self.work,
                ) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(_) => return Form::Unknown,
                }
                trace.uncertain.extend(earlier.guard.iter().cloned());
                trace.uncertain.extend(earlier.site.iter().cloned());
                // An unguarded arm strictly containing an earlier pattern is
                // the usual ordered fallback, even when it names a case.
                let fallback = if !arm.given_guard {
                    match (
                        space.possible(ty, &[arm.written()], earlier.pattern, &mut self.work),
                        space.possible(ty, &[earlier.pattern], arm.written(), &mut self.work),
                    ) {
                        (Ok(false), Ok(true)) => true,
                        (Ok(_), Ok(_)) => false,
                        _ => return Form::Unknown,
                    }
                } else {
                    false
                };
                if !fallback && let (Some(at), Some(earlier_site)) = (&at, &earlier.site) {
                    let code = if arm.given_guard || earlier.guard.is_some() {
                        "guarded_overlap"
                    } else {
                        "pattern_overlap"
                    };
                    note(
                        self.diagnostics,
                        code,
                        "match patterns overlap; the first matching arm with a true guard takes precedence",
                        at,
                        vec![earlier_site.clone()],
                    );
                }
            }
            prior.push(PriorArm {
                pattern: arm.written(),
                site: at,
                guard: guard_uncertainty,
                covered_before: covered.len(),
            });
            if !guard_unknown {
                covered.push(arm.written());
            }
            choices.push((trace, self.slot(body.result, depth)));
        }
        if choices.is_empty() {
            Form::Unknown
        } else {
            Form::Choice(choices)
        }
    }
}

fn pattern(value: &Abstract, owner: Option<&Path>, work: &mut usize, depth: usize) -> Pattern {
    if depth == 16 || *work == 0 {
        return Pattern::Any;
    }
    *work -= 1;
    let mut part = |child: &Abstract| pattern(child, owner, work, depth + 1);
    match &value.form {
        Form::Bool(b) => Pattern::Bool(*b),
        Form::Int(n) => Pattern::Int(*n, *n),
        Form::Unit => Pattern::Unit,
        Form::Case(ctor, items)
            if !ctor.nominal.opaque || owner == Some(ctor.nominal.module.as_path()) =>
        {
            Pattern::Case(ctor.clone(), items.iter().map(part).collect())
        }
        Form::Sum(SumCase::Err, _) => Pattern::Sum(SumCase::Err, vec![Pattern::Any]),
        Form::Sum(case, items) => Pattern::Sum(*case, items.iter().map(part).collect()),
        Form::Tuple(items) => Pattern::Tuple(items.iter().map(part).collect()),
        Form::Record(fields) => Pattern::Record(
            fields
                .iter()
                .map(|(name, child)| (name.clone(), part(child)))
                .collect(),
        ),
        _ => Pattern::Any,
    }
}

fn leaves(root: Abstract) -> Vec<(Abstract, Trace)> {
    let mut out = vec![];
    let mut todo = vec![(root, Trace::default())];
    while let Some((root, trace)) = todo.pop() {
        if out.len() == MAX_PATHS {
            out.push((unknown(root.site.clone()), trace));
            break;
        }
        if let Form::Choice(choices) = &root.form {
            todo.extend(
                choices
                    .iter()
                    .rev()
                    .map(|(branch, v)| (v.clone(), trace.followed_by(branch))),
            );
        } else {
            out.push((root, trace));
        }
    }
    out
}

fn boolean(root: Abstract) -> Option<bool> {
    if let Form::Bool(b) = root.form {
        return Some(b);
    }
    if !matches!(root.form, Form::Choice(_)) {
        return None;
    }
    let values = leaves(root);
    let (first, _) = values.first()?;
    let Form::Bool(b) = first.form else {
        return None;
    };
    values
        .iter()
        .all(|(v, _)| matches!(v.form, Form::Bool(x) if x == b))
        .then_some(b)
}

fn early_return(normal: Abstract, site: Option<SourceSpan>) -> Abstract {
    let trace = Trace {
        arms: vec![],
        uncertain: site.iter().cloned().collect(),
    };
    value(
        Form::Choice(vec![
            (Trace::default(), normal),
            (trace, value(Form::Sum(SumCase::Err, vec![]), site.clone())),
        ]),
        site,
    )
}

#[derive(Clone, Copy)]
enum Goal {
    Result,
    Option,
    Change,
    Destination,
}

fn decision(
    root: Abstract,
    goal: Goal,
    trace: Trace,
    decision_site: Option<SourceSpan>,
    fallback: &SourceSpan,
    out: &mut Vec<Alternative>,
) {
    for (leaf, path) in leaves(root) {
        if out.len() > MAX_PATHS {
            return;
        }
        let trace = trace.followed_by(&path);
        let site = decision_site
            .clone()
            .or_else(|| leaf.site.clone())
            .unwrap_or_else(|| fallback.clone());
        let outcome = match (goal, &leaf.form) {
            (Goal::Result, Form::Sum(SumCase::Err, _)) => Outcome::Reject,
            (Goal::Result, Form::Sum(SumCase::Ok, items)) => {
                decision(
                    items[0].clone(),
                    Goal::Option,
                    trace,
                    Some(site),
                    fallback,
                    out,
                );
                continue;
            }
            (Goal::Option, Form::Sum(SumCase::None, _)) => Outcome::Ignore,
            (Goal::Option, Form::Sum(SumCase::Some, items)) => {
                decision(
                    items[0].clone(),
                    Goal::Change,
                    trace,
                    Some(site),
                    fallback,
                    out,
                );
                continue;
            }
            (Goal::Change, Form::Record(fields)) => {
                let (_, state) = fields.iter().find(|(name, _)| name == "state").unwrap();
                decision(
                    state.clone(),
                    Goal::Destination,
                    trace,
                    Some(site),
                    fallback,
                    out,
                );
                continue;
            }
            (Goal::Destination, Form::Case(ctor, _)) => Outcome::Accept {
                destination: Some(ctor.case.clone()),
                destination_site: leaf.site.clone(),
            },
            (Goal::Change | Goal::Destination, _) => Outcome::Accept {
                destination: None,
                destination_site: leaf.site.clone(),
            },
            _ => Outcome::Unknown,
        };
        out.push(Alternative {
            outcome,
            site,
            arms: trace.arms,
            uncertain: trace.uncertain,
        });
    }
}
