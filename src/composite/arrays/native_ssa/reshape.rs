//! Resolve only shape witnesses already available at this execution boundary.
use super::*;

pub(super) fn bind_axis(plan: &Plan, step: &Step, index: usize, axis: &str) -> Option<ViewAxis> {
    if axis == "_" {
        return Some(ViewAxis::Infer);
    }
    if let Ok(value) = axis.parse() {
        return Some(ViewAxis::Fixed(value));
    }
    if let Some((_, extent)) = step.reshape_axes.iter().find(|(name, _)| name == axis) {
        return match *extent {
            calls::Extent::Fixed(value) => Some(ViewAxis::Fixed(value)),
            calls::Extent::Axis(slot, axis) if slot <= index => Some(ViewAxis::Slot(slot, axis)),
            _ => None,
        };
    }
    for (input, declaration) in plan.inputs.iter().enumerate() {
        let Some(axis_index) = declaration.shape.iter().position(|name| name == axis) else {
            continue;
        };
        let slot = if input == 0 {
            0
        } else {
            plan.steps[..index]
                .iter()
                .position(|step| matches!(step.op, Argument(i) if i == input))?
                + 1
        };
        return Some(ViewAxis::Slot(slot, axis_index));
    }
    if axis.contains('*') {
        let factors = axis
            .split('*')
            .map(|factor| match bind_axis(plan, step, index, factor)? {
                ViewAxis::Fixed(value) => Some(ViewFactor::Fixed(value)),
                ViewAxis::Slot(slot, axis) => Some(ViewFactor::Slot(slot, axis)),
                ViewAxis::Infer | ViewAxis::Product(_) => None,
            })
            .collect::<Option<Vec<_>>>()?;
        if (2..=64).contains(&factors.len()) {
            return Some(ViewAxis::Product(factors));
        }
    }
    None
}
