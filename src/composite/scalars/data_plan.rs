//! Interpreter-only choices over the checked graph. The source graph stays
//! intact for native capability checks, reference execution and observation.
use super::{Binary, Evaluation, Kind, Plan, ScalarOp, origins::Op, runtime::BrandRole};
use crate::{ExecutionLimits, modules::EffectBindings};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};
pub(super) mod fields;
mod gather;
mod markers;
pub(super) mod owned_tables;
pub(super) mod sorted_folds;

#[derive(Default)]
pub(super) struct DataPlan {
    pub markers: BTreeMap<usize, markers::Search>,
    pub direct_strings: BTreeSet<usize>, // fromRunes steps fed by a private gather
    pub gathers: BTreeMap<usize, usize>, // ordered map step -> captured string slot
    pub field_counts: BTreeMap<usize, (usize, usize)>, // length step -> text and separator slots
    pub joined: BTreeSet<usize>,         // map step whose result the next step joins
    pub deferred_splits: BTreeSet<usize>,
    pub filters: BTreeMap<usize, usize>, // ordered map step -> select or filter step
    pub marker_counts: BTreeSet<usize>,  // length step consuming a private marker filter
    pub borrowed_records: BTreeMap<usize, (usize, usize)>, // map step -> text and separator slots
    pub elided_masks: BTreeSet<usize>,
    pub selected: BTreeSet<usize>,
    pub segments: BTreeMap<usize, (usize, Binary)>, // repeat step -> arithmetic site
    pub sorted_folds: BTreeMap<usize, sorted_folds::Kernel>, // fold step -> body
    pub owned_tables: BTreeMap<usize, owned_tables::Release>, // step that takes a value -> what to clear
    pub owned_lists: OnceLock<BTreeMap<usize, owned_tables::Release>>, // the same for lists, planned when one is long
    pub enabled: bool,
}

impl DataPlan {
    pub(super) fn plan(plan: &Plan) -> Self {
        let mut data = Self {
            enabled: true,
            ..Self::default()
        };
        if plan.has_secret_data {
            return data;
        }
        data.sorted_folds = sorted_folds::recognize(plan);
        data.owned_tables = owned_tables::plan(plan);
        let mut uses = vec![0; plan.slots.len()];
        // Consecutive steps can straddle a lazy arm or callback. Never
        // forward a destination across those evaluation boundaries.
        let mut boundary = vec![false; plan.slots.len()];
        for step in &plan.steps {
            for block in step.op.nested() {
                boundary[block.steps.start] = true;
                boundary[block.steps.end] = true;
                boundary[block.result] = true;
            }
            for operand in std::iter::once(step.src).chain(step.op.operands()) {
                uses[operand] += 1;
            }
        }
        for (_, slot) in &plan.outputs {
            uses[*slot] += 1;
        }
        for (i, step) in plan.steps.iter().enumerate() {
            if let ScalarOp::Map {
                item,
                body,
                parallel: false,
            } = &step.op
                && let Some(markers) = markers::recognize(plan, *item, body)
            {
                data.markers.insert(i, markers);
            }
            if let ScalarOp::Map {
                item,
                body,
                parallel: false,
            } = &step.op
                && let [param, index] = &plan.steps[body.steps.clone()]
                && matches!(param.op, ScalarOp::MapItem)
                && *item == body.steps.start + 1
                && body.result == body.steps.end
                && let ScalarOp::Text(super::TextOp::Index, [Some(offset), None]) = index.op
                && offset == *item
                && index.src <= body.steps.start
                && matches!(plan.slots[index.src], Kind::String)
            {
                data.gathers.insert(i, index.src);
                if uses[i + 1] == 1
                    && !boundary[i + 1]
                    && let Some(next) = plan.steps.get(i + 1)
                    && next.src == i + 1
                    && matches!(next.op, ScalarOp::Text(super::TextOp::FromRunes, _))
                {
                    data.direct_strings.insert(i + 1);
                }
            }
            if let ScalarOp::Map { .. } = step.op
                && !boundary[i + 1]
                && let Some(next) = plan.steps.get(i + 1)
                && next.src == i + 1
                && matches!(next.op, ScalarOp::Text(super::TextOp::ConcatSeq, _))
                && plan.slots[i + 2] != Kind::Bytes
            {
                data.joined.insert(i);
            }
            if matches!(step.op, ScalarOp::Text(super::TextOp::Length, _)) {
                data.plan_fields(plan, i, &uses);
            }
            if let ScalarOp::Origin(Op::Select(mask)) = step.op
                && let Some((map, derive)) = plan.filter_steps(i, mask, &uses)
            {
                data.filters.insert(map, i);
                data.elided_masks.insert(derive);
                data.selected.insert(i);
            }
            // Ordinary filter has no origin wrapper. Identical input slots
            // prove both row alignment and equal mask length. Forward only
            // across adjacent steps with a single consumer in this region.
            if let ScalarOp::Text(super::TextOp::Filter, [Some(mask), None]) = step.op
                && mask == i
                && i > 0
                && data.markers.contains_key(&(i - 1))
                && step.src == plan.steps[i - 1].src
                && matches!(plan.slots[step.src], Kind::Seq(_))
                && uses[mask] == 1
                && !boundary[i]
            {
                data.filters.insert(i - 1, i);
                data.selected.insert(i);
                if uses[i + 1] == 1
                    && !boundary[i + 1]
                    && let Some(next) = plan.steps.get(i + 1)
                    && next.src == i + 1
                    && matches!(next.op, ScalarOp::Text(super::TextOp::Length, _))
                {
                    data.marker_counts.insert(i + 1);
                }
                // The selected rows may escape. Only the split input and
                // its mask must be private to borrow records during the scan.
                if let ScalarOp::Map { body, .. } = &plan.steps[i - 1].op
                    && body.steps.start == step.src
                    && plan.steps[body.steps.start].src == step.src
                    && let Some(inputs) = data.defer_split(plan, step.src, &uses)
                {
                    data.borrowed_records.insert(i - 1, inputs);
                }
            }
            // The same without markers, so that a range is not turned into a mask
            // of the same length first.
            if let ScalarOp::Text(super::TextOp::Filter, [Some(mask), None]) = step.op
                && mask == i
                && i > 0
                && !data.filters.contains_key(&(i - 1))
                && matches!(
                    plan.steps[i - 1].op,
                    ScalarOp::Map {
                        parallel: false,
                        ..
                    }
                )
                && step.src == plan.steps[i - 1].src
                && matches!(&plan.slots[step.src], Kind::Seq(item) if item.whole())
                && uses[mask] == 1
                && !boundary[i]
            {
                data.filters.insert(i - 1, i);
                data.selected.insert(i);
            }
            if let ScalarOp::Repeat(repeat) = &step.op
                && repeat.kind.segmented()
                && let Some(kernel) = plan.segment_arithmetic(step.src, repeat)
            {
                data.segments.insert(i, kernel);
            }
        }
        data
    }
}

impl Plan {
    /// Select source execution if any active policy relies on observations
    /// beyond the values and errors covered by the existing rewrite guards.
    pub(crate) fn optimization_refusal(
        &self,
        bindings: Option<&EffectBindings<'_>>,
        limits: ExecutionLimits,
        observing: bool,
    ) -> Option<&'static str> {
        if limits.enabled() {
            Some("execution contracts require source work, allocation, and progress checks")
        } else if bindings.is_some_and(|bindings| bindings.flow_policy().is_some()) {
            Some("information-flow policy checks the source graph")
        } else if self.has_secret_data {
            Some("classified types require source execution")
        } else if observing {
            Some("inspection or recording requires source dispatch")
        } else if bindings.is_some_and(EffectBindings::requires_source_steps) {
            Some("provider requires source dispatch")
        } else if bindings.is_some_and(EffectBindings::schedules_tasks) {
            Some("provider controls task scheduling")
        } else if self.strict_optimization {
            Some(
                "strict policy requires evidence for authority, flow, effects, resources, and failure order",
            )
        } else {
            None
        }
    }

    /// These also apply inside `parMap` workers. Only starting more workers
    /// needs [`Evaluation::parallel`].
    pub(super) fn data_optimizations(&self, run: &Evaluation<'_, '_, '_>) -> bool {
        self.data.enabled && run.optimize
    }

    fn filter_steps(&self, select: usize, mask: usize, uses: &[usize]) -> Option<(usize, usize)> {
        let rows = self.steps[select].src;
        let derive = mask.checked_sub(1)?;
        let mask_step = &self.steps[derive];
        let ScalarOp::Origin(Op::Derive(BrandRole::Mask, parent)) = mask_step.op else {
            return None;
        };
        let map = mask_step.src.checked_sub(1)?;
        let map_step = &self.steps[map];
        let ScalarOp::Map {
            body,
            parallel: false,
            ..
        } = &map_step.op
        else {
            return None;
        };
        let payload = self.steps.get(map_step.src.checked_sub(1)?)?;
        // Only the same rows (not just the same static origin) can be
        // emitted while running the predicate. No intervening source steps.
        if rows != parent
            || payload.src != rows
            || !matches!(payload.op, ScalarOp::Origin(Op::Payload(BrandRole::Rows)))
            || uses[mask] != 1
            || uses[map + 1] != 1
            || map + 1 != derive
            || derive + 1 != select
            || !matches!(self.ordering.as_ref()?.after(select), super::order::After::Success(slot) if slot == mask)
            || !matches!(self.ordering.as_ref()?.after(derive), super::order::After::Success(slot) if slot == map + 1)
            || self.steps[body.steps.clone()].iter().any(|step| {
                step.op.effect().is_some()
                    || matches!(
                        step.op,
                        ScalarOp::Stream(_) | ScalarOp::ArrayCall(..) | ScalarOp::Recurse(..)
                    )
            })
        {
            return None;
        }
        Some((map, derive))
    }

    fn segment_arithmetic(
        &self,
        flat: usize,
        repeat: &super::repetition::Repeat,
    ) -> Option<(usize, Binary)> {
        let seed = repeat.seed?;
        if !self.slots[seed].unbounded() || !self.slots[flat].element()?.unbounded() {
            return None;
        }
        let state = repeat.state?;
        let item = repeat.item?;
        let [state_step, item_step, rest @ ..] = &self.steps[repeat.body.steps.clone()] else {
            return None;
        };
        if state != repeat.body.steps.start + 1
            || item != state + 1
            || !matches!(state_step.op, ScalarOp::LoopInput { item: false })
            || !matches!(item_step.op, ScalarOp::LoopInput { item: true })
        {
            return None;
        }
        // Named helpers introduce argument and return ascriptions. Erase
        // only identity Int checks; refinements, contracts, and every other
        // callback operation retain the ordinary ordered interpreter.
        let mut alias = vec![state, item];
        let mut kernel = None;
        for (index, step) in (item..).zip(rest) {
            let resolve = |id: usize| alias.get(id.checked_sub(state)?).copied();
            if !self.slots[index + 1].unbounded() {
                return None;
            }
            let original = match step.op {
                ScalarOp::Ascribe(..) => resolve(step.src)?,
                ScalarOp::Binary(op @ (Binary::Add | Binary::Sub), rhs)
                    if kernel.is_none()
                        && resolve(step.src) == Some(state)
                        && resolve(rhs) == Some(item) =>
                {
                    kernel = Some((index, op));
                    index + 1
                }
                _ => return None,
            };
            alias.push(original);
        }
        let (site, op) = kernel?;
        (alias.get(repeat.body.result.checked_sub(state)?) == Some(&(site + 1)))
            .then_some((site, op))
    }
}
