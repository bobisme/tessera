//! Recognize the expanded, typed std.text Result wrappers. Erased payloads
//! cannot be inspected: only the tag, the successful view and the split
//! count are represented in the native plan.
use super::{super::super::Sum, *};

#[derive(Clone, Copy, Default)]
pub(super) enum Slot {
    #[default]
    Ordinary,
    Elided,
    OptionalView,
    ViewResult,
    CountResult,
    Count,
}

impl Slot {
    pub(super) fn cases(self) -> Option<[SumCase; 2]> {
        match self {
            Self::OptionalView => Some([SumCase::Some, SumCase::None]),
            Self::ViewResult | Self::CountResult => Some([SumCase::Ok, SumCase::Err]),
            _ => None,
        }
    }
}

pub(super) struct Wrappers {
    pub(super) slots: Vec<Slot>,
    pub(super) split: Vec<Option<(usize, usize)>>,
    pub(super) uses: Vec<usize>,
}

impl Wrappers {
    pub(super) fn none(plan: &super::super::Plan) -> Self {
        let n = plan.slots.len();
        Self {
            slots: vec![Slot::Ordinary; n],
            split: vec![None; n],
            uses: vec![0; n],
        }
    }

    pub(super) fn build(plan: &super::super::Plan) -> Self {
        let n = plan.slots.len();
        let mut uses = vec![0; n];
        for step in &plan.steps {
            uses[step.src] += 1;
            for slot in step.op.operands() {
                uses[slot] += 1;
            }
        }
        for (_, slot) in &plan.outputs {
            uses[*slot] += 1;
        }
        let mut state = Self {
            slots: vec![Slot::Ordinary; n],
            split: vec![None; n],
            uses,
        };
        for (i, step) in plan.steps.iter().enumerate() {
            let slot = i + 1;
            let input = state.slots[step.src];
            match &step.op {
                ScalarOp::Text(TextOp::SliceBytes, _) => state.slots[slot] = Slot::OptionalView,
                ScalarOp::Ascribe(_, None) if input.cases().is_some() => state.slots[slot] = input,
                ScalarOp::MatchProject(Projection::SumPayload(SumCase::Ok))
                    if matches!(input, Slot::CountResult) =>
                {
                    state.slots[slot] = Slot::Count
                }
                ScalarOp::Match(branch) if matches!(input, Slot::OptionalView) => {
                    if let Some([yes, no]) = slice_result(plan, step.src, branch) {
                        state.slots[slot] = Slot::ViewResult;
                        state.slots[slots(&yes)].fill(Slot::Elided);
                        state.slots[slots(&no)].fill(Slot::Elided);
                    }
                }
                ScalarOp::Select { arms, lazy: true } => {
                    if let Some((source, separator, literal)) =
                        split_result(plan, &state.uses, step.src, arms)
                    {
                        state.split[slot] = Some((source, separator));
                        state.slots[slot] = Slot::CountResult;
                        state.slots[literal] = Slot::Elided;
                        state.slots[step.src] = Slot::Elided;
                        for arm in arms {
                            state.slots[slots(arm)].fill(Slot::Elided);
                        }
                    }
                }
                _ => {}
            }
        }
        state
    }
}

fn slots(block: &Block) -> std::ops::Range<usize> {
    (block.steps.start + 1)..(block.steps.end + 1)
}

fn slice_result<'a>(
    plan: &super::super::Plan,
    source: usize,
    branch: &'a Match,
) -> Option<[Block; 2]> {
    let (yes, no) = tagged_arms(branch, [SumCase::Some, SumCase::None])?;
    let [binding, body] = yes;
    let [projection] = plan.steps.get(binding.steps.clone())? else {
        return None;
    };
    let [ok] = plan.steps.get(body.steps.clone())? else {
        return None;
    };
    if projection.src != source
        || !matches!(
            projection.op,
            ScalarOp::MatchProject(Projection::SumPayload(SumCase::Some))
        )
        || !matches!(ok.op, ScalarOp::Sum(Sum::Ok))
        || ok.src != binding.steps.end
        || body.result != body.steps.end
        || binding.steps.end != body.steps.start
        || !no[0].steps.is_empty()
        || !error_arm(plan, &no[1], "InvalidRange")
    {
        return None;
    }
    Some([
        Block {
            steps: binding.steps.start..body.steps.end,
            result: body.result,
        },
        no[1].clone(),
    ])
}

fn split_result(
    plan: &super::super::Plan,
    uses: &[usize],
    condition: usize,
    [err, ok]: &[Block; 2],
) -> Option<(usize, usize, usize)> {
    let comparison = plan.steps.get(condition.checked_sub(1)?)?;
    let ScalarOp::Binary(Binary::Equal, literal) = comparison.op else {
        return None;
    };
    let separator = comparison.src;
    if uses[condition] != 1
        || uses[literal] != 1
        || !matches!(plan.steps.get(literal.checked_sub(1)?)?.op, ScalarOp::Constant(Scalar::String(ref s), _) if s.is_empty())
        || !error_arm(plan, err, "EmptyNeedle")
    {
        return None;
    }
    let [split, result] = plan.steps.get(ok.steps.clone())? else {
        return None;
    };
    if !matches!(split.op, ScalarOp::Text(TextOp::SplitLiteral, [Some(s), None]) if s == separator)
        || !matches!(result.op, ScalarOp::Sum(Sum::Ok))
        || result.src != ok.steps.start + 1
        || ok.result != ok.steps.end
    {
        return None;
    }
    Some((split.src, separator, literal))
}

fn error_arm(plan: &super::super::Plan, arm: &Block, name: &str) -> bool {
    let Some([ctor, err]) = plan.steps.get(arm.steps.clone()) else {
        return false;
    };
    matches!(&ctor.op, ScalarOp::Construct(ctor, args) if args.is_empty() && ctor.case == name)
        && matches!(err.op, ScalarOp::Sum(Sum::Err))
        && err.src == arm.steps.start + 1
        && arm.result == arm.steps.end
}
