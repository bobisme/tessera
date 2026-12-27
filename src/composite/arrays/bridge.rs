//! Value boundary between the ordered scalar graph and a pure ranked graph.
use super::{Bindings, Element, Input, Plan, Tensor, TensorFailure};
use crate::composite::evaluator::Refusal;
use crate::composite::scalars::{Kind, Scalar, product_value};
use crate::integer::OutsideWord;
use crate::modules::Linked;
use crate::products::Layout;
use crate::{ExecutionFailure, SourceSpan};
include!("bridge_runtime.rs");

pub(crate) struct ArrayCall {
    pub(super) name: String,
    pub(super) linked: Linked,
    pub(super) plan: Plan,
    /// Set if the compiler wrote this helper for one operation.
    pub(super) step: Option<super::steps::Origin>,
}

impl std::fmt::Debug for ArrayCall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("ArrayCall").field(&self.name).finish()
    }
}

impl ArrayCall {
    pub(crate) fn mentions_sized(&self) -> bool {
        self.linked.source.contains("I64")
    }

    pub(crate) fn supports(input: &str, result: &str) -> bool {
        super::array_inputs(input)
            && super::calls::Signature::parse(
                &format!("{input} → {result}"),
                SourceSpan::line(1, ""),
            )
            .is_ok()
    }

    pub(crate) fn compile(name: &str, linked: Linked) -> Result<Self, Refusal> {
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
        let (_, plan) = Plan::parse(&source).map_err(|refusal| {
            let inexact = matches!(refusal, Refusal::Inexact(_));
            let missing = refusal.is_missing();
            let message = linked.execution_failure(refusal.into()).to_string();
            if inexact {
                Refusal::Inexact(message.into())
            } else if missing {
                Refusal::missing(message)
            } else {
                message.into()
            }
        })?;
        Ok(Self {
            name: name.into(),
            linked,
            plan,
            step: None,
        })
    }

    /// Whether floats get Int arithmetic of the helper wrong.
    pub(crate) fn inexact(&self) -> bool {
        self.plan.inexact
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// Whether the arrays hold I64 numbers.
    pub(crate) fn sized(&self) -> bool {
        self.plan.inputs[0].sized
    }

    pub(crate) fn arity(&self) -> usize {
        self.plan.inputs.len()
    }

    pub(super) fn parts(&self) -> (&Plan, &Linked) {
        (&self.plan, &self.linked)
    }

    /// Whether a step multiplies matrices.
    pub(crate) fn multiplies(&self) -> bool {
        let mut steps = self.plan.steps.iter();
        steps.any(|step| matches!(step.op, super::ArrayOp::Matmul(_)))
    }

    /// The axis of an argument that gives an axis of the result its length: the
    /// first with its name, as in [`Self::kind`]. `path` leads to an array of
    /// the result.
    pub(crate) fn length_of(&self, path: &[usize], axis: usize) -> Option<(usize, usize)> {
        let mut layout = &self.plan.result_layout;
        for &at in path {
            layout = match layout {
                Layout::Tuple(items) => items.get(at)?,
                Layout::Record(fields) => &fields.get(at)?.1,
                Layout::Leaf(_) => return None,
            };
        }
        let &Layout::Leaf(slot) = layout else {
            return None;
        };
        let name = self.plan.slots[slot].get(axis)?;
        if name.parse::<usize>().is_ok() {
            return None;
        }
        let mut inputs = self.plan.inputs.iter().enumerate();
        inputs.find_map(|(argument, input)| {
            let axis = input.shape.iter().position(|axis| axis == name)?;
            Some((argument, axis))
        })
    }

    fn bind_axes<'a>(&self, shapes: impl Iterator<Item = &'a [usize]>) -> Result<Bindings, String> {
        let mut dims = Bindings::new();
        for (index, (input, shape)) in self.plan.inputs.iter().zip(shapes).enumerate() {
            bind_dense_axes(
                &self.name,
                index,
                &super::refs(&input.shape),
                shape.iter().copied().map(Some),
                &mut dims,
            )?;
        }
        Ok(dims)
    }

    pub(crate) fn at_scalar_call(
        mut failure: ExecutionFailure,
        invocation: Option<SourceSpan>,
        caller: Option<SourceSpan>,
    ) -> ExecutionFailure {
        failure.related = failure
            .related
            .into_vec()
            .into_iter()
            .chain(failure.call.take().map(|span| *span))
            .chain(caller)
            .collect();
        failure.call = invocation.map(Box::new);
        failure
    }

    /// The type of the numbers in every argument.
    fn element(&self) -> Kind {
        match &self.plan.inputs[0] {
            Input { single: true, .. } => Kind::F32,
            Input { real: true, .. } => Kind::Real,
            Input { sized: true, .. } => Kind::I64,
            _ => Kind::Int(None),
        }
    }

    /// The type of a one-dimensional argument, of any length.
    pub(crate) fn vector(&self, argument: usize) -> Option<String> {
        let input = self.plan.inputs.get(argument)?;
        let any = || Kind::Dense(self.element().into(), [None].into()).to_string();
        (input.shape.len() == 1).then(any)
    }

    pub(crate) fn kind<'a>(&self, args: impl Iterator<Item = &'a Kind>) -> Result<Kind, String> {
        let element = self.element();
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
        let dims = self
            .bind_axes(args.iter().map(|(shape, _)| *shape))
            .map_err(|e| {
                self.linked.remap_execution_failure(
                    self.plan
                        .input_failure("array_call_shape", TensorFailure::precondition(e)),
                )
            })?;
        match &self.plan.inputs[0] {
            Input { single: true, .. } => self.run_typed(
                &args,
                &dims,
                fast,
                |cell| match cell {
                    Scalar::F32(value) => Ok(*value),
                    _ => unreachable!("checked F32 cell"),
                },
                Scalar::F32,
            ),
            Input { real: true, .. } => self.run_typed(
                &args,
                &dims,
                fast,
                |cell| match cell {
                    Scalar::Real(value) => Ok(*value),
                    _ => unreachable!("checked F64 cell"),
                },
                Scalar::Real,
            ),
            _ => {
                let cell = |cell: &Scalar| match cell {
                    Scalar::Int(value) => value.clone(),
                    _ => unreachable!("checked Int cell"),
                };
                let words = args.iter().all(|(_, cells)| {
                    cells
                        .iter()
                        .all(|value| cell(value).word_or_error().is_ok())
                });
                let exact = || {
                    let read = |value: &Scalar| Ok(cell(value));
                    self.run_typed(&args, &dims, false, read, Scalar::Int)
                };
                if words {
                    let read = |value: &Scalar| cell(value).word_or_error();
                    let found = self.run_typed(&args, &dims, fast, read, Scalar::int);
                    self.plan.or_exact(found, exact)
                } else {
                    exact()
                }
            }
        }
        .map_err(|failure| self.linked.remap_execution_failure(failure))
    }

    fn run_typed<T: Element>(
        &self,
        args: &[(&[usize], &[Scalar])],
        dims: &Bindings,
        fast: bool,
        read: impl Fn(&Scalar) -> Result<T, OutsideWord>,
        write: impl Fn(T) -> Scalar,
    ) -> Result<Scalar, ExecutionFailure> {
        let (slots, _) = self.plan.execute_bound(dims, fast, false, &mut (), |i| {
            let (shape, cells) = args[i];
            let cells: Vec<_> = (cells.iter().map(&read).collect::<Result<_, _>>())
                .map_err(|outside| TensorFailure::precondition(outside.to_string()))?;
            T::validate(&cells, self.plan.inputs[i].range)?;
            Tensor::new(shape.to_vec(), cells)
        })?;
        Ok(product_value(
            &self.plan.result_layout,
            &|&id| {
                let tensor = &slots[id];
                Some(if tensor.shape.is_empty() {
                    write(tensor.get(0).expect("rank-zero tensor").clone())
                } else {
                    Scalar::Dense {
                        shape: tensor.shape.clone().into(),
                        cells: tensor.values().map(&write).collect(),
                    }
                })
            },
            |items| Scalar::Tuple(items.into()),
            |fields| Scalar::record(fields),
        )
        .unwrap())
    }
}
