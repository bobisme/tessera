//! Value boundary between the ordered scalar graph and a pure ranked graph.
use super::{Bindings, Element, Input, Plan, Tensor, TensorFailure};
use crate::composite::scalars::{Kind, Scalar, product_value};
use crate::modules::Linked;
use crate::{ExecutionFailure, SourceSpan};
include!("bridge_runtime.rs");

pub(crate) struct ArrayCall {
    name: String,
    linked: Linked,
    plan: Plan,
}

impl std::fmt::Debug for ArrayCall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("ArrayCall").field(&self.name).finish()
    }
}

impl ArrayCall {
    pub(crate) fn supports(input: &str, result: &str) -> bool {
        super::array_inputs(input)
            && super::calls::Signature::parse(
                &format!("{input} → {result}"),
                SourceSpan::line(1, ""),
            )
            .is_ok()
    }

    pub(crate) fn compile(name: &str, linked: Linked) -> Result<Self, String> {
        let source = crate::source::strip(&linked.source).map_err(|e| linked.diagnostic(e))?;
        let (line, _, signature) =
            super::types::signature(&source).ok_or("missing array signature")?;
        super::calls::Signature::parse(
            signature,
            SourceSpan::line(line, source.lines().nth(line - 1).unwrap()),
        )?
        .check_helper_products()
        .map_err(|_| {
            format!(
                "array crossing to {name}: product extents are unsupported at the scalar boundary"
            )
        })?;
        let (_, plan) =
            Plan::parse(&source).map_err(|e| linked.execution_failure(e).to_string())?;
        Ok(Self {
            name: name.into(),
            linked,
            plan,
        })
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn arity(&self) -> usize {
        self.plan.inputs.len()
    }

    pub(crate) fn kind<'a>(&self, args: impl Iterator<Item = &'a Kind>) -> Result<Kind, String> {
        let element = match &self.plan.inputs[0] {
            Input { single: true, .. } => Kind::F32,
            Input { real: true, .. } => Kind::Real,
            _ => Kind::Int(None),
        };
        let mut dims = Bindings::new();
        for (i, (input, actual)) in self.plan.inputs.iter().zip(args).enumerate() {
            let Kind::Dense(cell, shape) = actual else {
                return Err(self.type_error(i, &element, actual));
            };
            if !element.accepts(cell) {
                return Err(self.type_error(i, &element, actual));
            }
            bind_dense_axes(
                &self.name,
                i,
                &super::refs(&input.shape),
                shape.iter().copied(),
                &mut dims,
            )?;
        }
        Ok(product_value(
            &self.plan.result_layout,
            &|&id| {
                let shape = &self.plan.slots[id];
                Some(if shape.is_empty() {
                    element.clone()
                } else {
                    Kind::Dense(
                        element.clone().into(),
                        shape.iter().map(|d| extent(d, &dims)).collect(),
                    )
                })
            },
            |items| Kind::Tuple(items.into()),
            |fields| Kind::Record(fields.into()),
        )
        .unwrap())
    }

    fn type_error(&self, index: usize, element: &Kind, actual: &Kind) -> String {
        format!(
            "array crossing to {}: argument {} expects a dense {element} array, got {actual}",
            self.name,
            index + 1
        )
    }

    pub(crate) fn rust(&self, artifact: &mut super::super::native::CpuArtifact, id: usize) {
        self.plan.rust_module(
            artifact,
            true,
            &crate::composite::native::Sites(Some(&self.linked)),
            false,
            Some((id, &self.name)),
            None,
        );
    }

    pub(crate) fn run<'a>(
        &self,
        args: impl Iterator<Item = &'a Scalar>,
        fast: bool,
    ) -> Result<Scalar, ExecutionFailure> {
        let args: Vec<_> = args
            .map(|value| match value {
                Scalar::Dense { shape, cells } => (shape.as_ref(), cells.as_ref()),
                _ => unreachable!("checked dense argument"),
            })
            .collect();
        let mut dims = Bindings::new();
        for (i, (input, (shape, _))) in self.plan.inputs.iter().zip(&args).enumerate() {
            bind_dense_axes(
                &self.name,
                i,
                &super::refs(&input.shape),
                shape.iter().copied().map(Some),
                &mut dims,
            )
            .map_err(|e| {
                self.linked.remap_execution_failure(
                    self.plan
                        .input_failure("array_call_shape", TensorFailure::precondition(e)),
                )
            })?;
        }
        match &self.plan.inputs[0] {
            Input { single: true, .. } => self.run_typed(
                &args,
                &dims,
                fast,
                |cell| match cell {
                    Scalar::F32(value) => *value,
                    _ => unreachable!("checked F32 cell"),
                },
                Scalar::F32,
            ),
            Input { real: true, .. } => self.run_typed(
                &args,
                &dims,
                fast,
                |cell| match cell {
                    Scalar::Real(value) => *value,
                    _ => unreachable!("checked Real cell"),
                },
                Scalar::Real,
            ),
            _ => self.run_typed(
                &args,
                &dims,
                fast,
                |cell| match cell {
                    Scalar::Int(value) => *value,
                    _ => unreachable!("checked Int cell"),
                },
                Scalar::Int,
            ),
        }
        .map_err(|failure| self.linked.remap_execution_failure(failure))
    }

    fn run_typed<T: Element>(
        &self,
        args: &[(&[usize], &[Scalar])],
        dims: &Bindings,
        fast: bool,
        read: impl Fn(&Scalar) -> T,
        write: impl Fn(T) -> Scalar,
    ) -> Result<Scalar, ExecutionFailure> {
        let (slots, _) = self.plan.execute_bound(dims, fast, false, &mut (), |i| {
            let (shape, cells) = args[i];
            let cells: Vec<_> = cells.iter().map(&read).collect();
            T::validate(&cells, self.plan.inputs[i].range)?;
            Tensor::new(shape.to_vec(), cells)
        })?;
        Ok(product_value(
            &self.plan.result_layout,
            &|&id| {
                let tensor = &slots[id];
                Some(if tensor.shape.is_empty() {
                    write(*tensor.get(0).expect("rank-zero tensor"))
                } else {
                    Scalar::Dense {
                        shape: tensor.shape.clone().into(),
                        cells: tensor.values().map(&write).collect(),
                    }
                })
            },
            |items| Scalar::Tuple(items.into()),
            |fields| Scalar::Record(fields.into()),
        )
        .unwrap())
    }
}
