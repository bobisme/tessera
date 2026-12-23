use super::*;
use std::ops::Range;

/// Metadata only. The public ABI adapter must separately admit pointer
/// provenance, alignment, element kinds, byte spans and destination aliasing.
pub(crate) struct DenseInput<'a> {
    pub(crate) shape: &'a [usize],
    pub(crate) strides: &'a [usize],
    pub(crate) offset: usize,
    pub(crate) backing_len: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct InputLayout {
    pub(crate) shape: Vec<usize>,
    /// Initialized logical elements within the input's backing.
    pub(crate) elements: Range<usize>,
}

#[derive(Debug)]
pub(super) struct InputBinding {
    pub(super) inputs: Vec<InputLayout>,
    /// The dimensions of the entry signature.
    pub(super) env: Bindings,
}

impl InputBinding {
    pub(super) fn flat(plan: &Plan, count: usize, dims: &str) -> Result<Self, ExecutionFailure> {
        let axes: Vec<_> = plan.inputs.iter().map(|input| refs(&input.shape)).collect();
        let axes: Vec<_> = axes.iter().map(Vec::as_slice).collect();
        let input_error = |error| plan.input_failure("input_shape", error);
        let env = bind_checked(&axes, count, dims).map_err(input_error)?;
        let mut next = 0usize;
        let inputs = axes
            .into_iter()
            .map(|axes| {
                let shape = resolve(axes, &env)?;
                let count = volume_checked(&shape)?;
                let end = next.checked_add(count).ok_or(TensorFailure::Overflow)?;
                let elements = next..end;
                next = end;
                Ok(InputLayout { shape, elements })
            })
            .collect::<TensorResult<_>>()
            .map_err(input_error)?;
        Ok(Self { inputs, env })
    }

    pub(super) fn shaped(plan: &Plan, inputs: &[DenseInput<'_>]) -> Result<Self, ExecutionFailure> {
        if inputs.len() != plan.inputs.len() {
            return Err(plan.input_failure(
                "input_group",
                TensorFailure::precondition(format!(
                    "expected {} input views, got {}",
                    plan.inputs.len(),
                    inputs.len()
                )),
            ));
        }
        let width = if plan.inputs[0].single { 4 } else { 8 };
        let inputs = inputs
            .iter()
            .map(|input| dense_layout(input, width))
            .collect::<TensorResult<Vec<_>>>()
            .map_err(|error| plan.input_failure("input_shape", error))?;
        let shapes = inputs.iter().map(|input| input.shape.as_slice());
        let env = groups::bind_native_shapes(plan, shapes)?;
        Ok(Self { inputs, env })
    }
}

pub(super) fn dense_layout(input: &DenseInput<'_>, width: usize) -> TensorResult<InputLayout> {
    if input.shape.len() > 8 || input.shape.len() != input.strides.len() {
        return Err(TensorFailure::from(array_view::ViewError::Rank));
    }
    let count = volume_checked(input.shape)?;
    if input.backing_len > isize::MAX as usize / width {
        return Err(TensorFailure::from(array_view::ViewError::Overflow));
    }
    if input.strides != array_view::strides(input.shape) {
        return Err(TensorFailure::bounds(
            "native array input is not canonical row-major",
        ));
    }
    let end = input
        .offset
        .checked_add(count)
        .ok_or(TensorFailure::Overflow)?;
    if end > input.backing_len {
        return Err(TensorFailure::from(array_view::ViewError::Bounds));
    }
    Ok(InputLayout {
        shape: input.shape.to_vec(),
        elements: input.offset..end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_binding_reuses_checked_count_inference_and_empty_shape_rules() {
        let (_, plan) = Plan::parse("f : Matrix Int m n → Int\nf(x) ← sum x\n").unwrap();
        let binding = InputBinding::flat(&plan, 6, "m=2").unwrap();
        assert_eq!(
            binding.inputs,
            [InputLayout {
                shape: vec![2, 3],
                elements: 0..6
            }]
        );
        assert!(
            InputBinding::flat(&plan, 0, "m=0")
                .unwrap_err()
                .message
                .contains("ambiguous empty shape")
        );
        let binding = InputBinding::flat(&plan, 0, "m=0,n=3").unwrap();
        assert_eq!(binding.inputs[0].shape, [0, 3]);
        let count = InputBinding::flat(&plan, 5, "m=2,n=3").unwrap_err();
        assert_eq!(
            count.counts.as_ref().map(|c| (c.observed, c.permitted)),
            Some((5, 6))
        );
        let overflow = InputBinding::flat(&plan, 0, &format!("m={},n=2", usize::MAX)).unwrap_err();
        assert!(matches!(
            overflow.class,
            FailureClass::Arithmetic | FailureClass::ResourceLimit
        ));
    }

    #[test]
    fn shaped_binding_checks_shared_symbols_canonical_strides_and_offsets() {
        let (_, plan) =
            Plan::parse("f : Vec Int n × Vec Int n → Int\nf(x,y) ← sum(x + y)\n").unwrap();
        let first = DenseInput {
            shape: &[3],
            strides: &[1],
            offset: 1,
            backing_len: 4,
        };
        let bad = DenseInput {
            shape: &[2],
            strides: &[1],
            offset: 0,
            backing_len: 2,
        };
        let failure = InputBinding::shaped(&plan, &[first, bad]).unwrap_err();
        assert_eq!(failure.message, "y: extent n is 2, expected 3");
        assert!(
            dense_layout(
                &DenseInput {
                    shape: &[2, 3],
                    strides: &[1, 2],
                    offset: 0,
                    backing_len: 6
                },
                8
            )
            .is_err()
        );
        let empty = dense_layout(
            &DenseInput {
                shape: &[2, 0],
                strides: &[0, 1],
                offset: 4,
                backing_len: 4,
            },
            8,
        )
        .unwrap();
        assert_eq!(empty.elements, 4..4);
        assert_eq!(
            dense_layout(
                &DenseInput {
                    shape: &[],
                    strides: &[],
                    offset: 0,
                    backing_len: 1
                },
                8
            )
            .unwrap()
            .elements,
            0..1
        );
        assert!(
            dense_layout(
                &DenseInput {
                    shape: &[0, LIMIT + 1],
                    strides: &[LIMIT + 1, 1],
                    offset: 0,
                    backing_len: 0
                },
                8
            )
            .is_err()
        );
    }
}
