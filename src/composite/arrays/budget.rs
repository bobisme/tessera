use super::*;
use crate::memory::{Budget, Domain, Lease};

/// Keep the payload and its lease together. Views share both owners.
#[derive(Clone)]
struct Slot<T> {
    tensor: Tensor<T>,
    lease: Lease,
}

impl<T: Element> Slot<T> {
    fn try_overwrite(&mut self, op: &str, budget: &Budget, retained: bool) -> TensorResult<bool> {
        if !budget.reuse {
            budget.decision(|r| r.disabled += 1);
        } else if retained {
            budget.decision(|r| r.retained += 1);
        } else if !self.lease.exclusive() {
            budget.decision(|r| r.shared_or_pending += 1);
        } else if self.tensor.as_slice().is_none() || self.tensor.len() != self.tensor.data.len() {
            budget.decision(|r| r.incompatible_layout += 1);
        } else if let Some(data) = std::sync::Arc::get_mut(&mut self.tensor.0.data) {
            // Only the private input copy or a fresh intermediate can reach
            // here. An error drops the entire unobservable partial result.
            for (index, item) in data.iter_mut().enumerate() {
                *item = Tensor::unary_element(item.clone(), op, index)?;
            }
            budget.decision(|r| r.reused += 1);
            return Ok(true);
        } else {
            budget.decision(|r| r.shared_or_pending += 1);
        }
        Ok(false)
    }
}

impl Budget {
    fn buffer<T>(&self, shape: &[usize]) -> Result<(Vec<T>, Lease), ExecutionFailure> {
        self.buffer_with(shape, Vec::try_reserve_exact)
    }

    fn buffer_with<T>(
        &self,
        shape: &[usize],
        reserve: impl FnOnce(&mut Vec<T>, usize) -> Result<(), std::collections::TryReserveError>,
    ) -> Result<(Vec<T>, Lease), ExecutionFailure> {
        let len = volume_checked(shape).map_err(|e| e.execution("allocation"))?;
        let lease = self.acquire(Domain::Host, shape, size_of::<T>())?;
        let mut data = Vec::new();
        reserve(&mut data, len).map_err(|_| {
            ExecutionFailure::new(
                FailureClass::HostAbort,
                "allocation",
                "host allocator refused array payload",
            )
        })?;
        Ok((data, lease))
    }
}

#[test]
fn pending_transfer_or_inspection_vetoes_overwrite() {
    let budget = Budget::new(16).with_reuse();
    let mut value = Slot {
        tensor: Tensor::new(vec![2], vec![-1i64, -2]).unwrap(),
        lease: budget.acquire(Domain::Host, &[2], 8).unwrap(),
    };
    // A queued transfer retains the backing allocation and the lease until
    // its completion callback, even if the initiating view disappears.
    let pending = value.clone();
    assert!(!value.try_overwrite("abs", &budget, false).unwrap());
    let complete = move || {
        assert_eq!(pending.tensor.as_slice(), Some(&[-1, -2][..]));
        drop(pending);
    };
    complete();
    let inspected = value.tensor.clone();
    assert!(!value.try_overwrite("abs", &budget, false).unwrap());
    assert_eq!(inspected.as_slice(), Some(&[-1, -2][..]));
    drop(inspected);
    assert!(value.try_overwrite("abs", &budget, false).unwrap());
    assert_eq!(value.tensor.as_slice(), Some(&[1, 2][..]));
    assert_eq!(budget.report().reuse.shared_or_pending, 2);
}

#[test]
fn a_delayed_transfer_keeps_the_original_backing_charge_alive() {
    let budget = Budget::new(16);
    let view = Slot {
        tensor: Tensor::new(vec![2], vec![4i64, 9]).unwrap(),
        lease: budget.acquire(Domain::Host, &[2], 8).unwrap(),
    };
    let complete = {
        let source = view.clone();
        move || {
            assert_eq!(source.tensor.as_slice(), Some(&[4, 9][..]));
            drop(source);
        }
    };
    drop(view);
    assert_eq!(budget.report().host.live, 16);
    assert!(budget.acquire(Domain::Host, &[1], 8).is_err());
    complete();
    assert_eq!(budget.report().host.live, 0);
}

#[test]
fn quota_precedes_reservation_and_allocator_failure_releases_charge() {
    let budget = Budget::new(4096);
    let denied = budget.buffer_with::<f32>(&[1025], |_, _| panic!("allocator called"));
    assert_eq!(denied.unwrap_err().class, FailureClass::ResourceLimit);
    assert_eq!(budget.report().total.peak, 0);
    let failed = budget.buffer_with::<f32>(&[1024], |data, len| {
        assert_eq!(len, 1024);
        assert_eq!(budget.report().host.live, 4096);
        data.try_reserve_exact(usize::MAX)
    });
    assert_eq!(failed.unwrap_err().class, FailureClass::HostAbort);
    assert_eq!(budget.report().total.live, 0);
}

impl Program {
    pub fn run_int_budgeted(
        &self,
        input: &[i64],
        dims: &str,
        budget: &Budget,
    ) -> Result<String, ExecutionFailure> {
        self.arrays
            .as_ref()
            .ok_or("expected an array signature")?
            .budgeted(input, dims, budget)
    }

    pub fn run_real_budgeted(
        &self,
        input: &[f64],
        dims: &str,
        budget: &Budget,
    ) -> Result<String, ExecutionFailure> {
        self.real_plan()?.budgeted(input, dims, budget)
    }

    /// Execute a forward CPU array graph with a caller-owned payload budget.
    /// Input copies are charged. Metadata, caller slices and rendered text are excluded.
    pub fn run_f32_budgeted(
        &self,
        input: &[f32],
        dims: &str,
        budget: &Budget,
    ) -> Result<String, ExecutionFailure> {
        self.real_plan()?.budgeted(input, dims, budget)
    }
}

impl Plan {
    fn budgeted<T: Element>(
        &self,
        xs: &[T],
        dims: &str,
        budget: &Budget,
    ) -> Result<String, ExecutionFailure> {
        if self.inputs[0].single != (T::NAME == "F32") || self.inputs[0].real != (T::NAME != "Int")
        {
            return Err(self.input_failure(
                "input",
                TensorFailure::precondition("array input element type mismatch"),
            ));
        }
        for step in &self.steps {
            if !matches!(
                step.op,
                Argument(_)
                    | Literal(_)
                    | IntLiteral(_)
                    | Unary(_)
                    | Binary(..)
                    | Swap(..)
                    | Slice(..)
                    | Compact
                    | Flatten
                    | Reshape(_)
                    | Length
                    | Sum
            ) {
                return Err(ExecutionFailure::unsupported_target(
                    "budget",
                    "cpu",
                    "array operation lacks payload accounting",
                ));
            }
        }
        fn refs(s: &Shape) -> Vec<&str> {
            s.iter().map(String::as_str).collect()
        }
        let axes: Vec<_> = self.inputs.iter().map(|i| refs(&i.shape)).collect();
        let env = bind_checked(
            &axes.iter().map(Vec::as_slice).collect::<Vec<_>>(),
            xs.len(),
            dims,
        )
        .map_err(|error| self.input_failure("input_shape", error))?;
        let mut pos = 0usize;
        let mut input = |i: usize| -> Result<Slot<T>, ExecutionFailure> {
            let shape = resolve(&axes[i], &env)
                .map_err(|error| self.input_failure("input_shape", error))?;
            let end = pos
                .checked_add(volume_checked(&shape).map_err(|e| e.execution("input_shape"))?)
                .ok_or("input size overflow")?;
            let slice = xs.get(pos..end).ok_or("missing array data")?;
            T::validate(slice, self.inputs[i].range)
                .map_err(|error| self.input_failure("input", error))?;
            let (mut data, lease) = budget.buffer(&shape)?;
            data.extend_from_slice(slice);
            pos = end;
            Ok(Slot {
                tensor: Tensor::new(shape, data)
                    .map_err(|error| self.input_failure("input", error))?,
                lease,
            })
        };
        let mut last = vec![0; self.steps.len() + 1];
        for (index, step) in self.steps.iter().enumerate() {
            last[step.src] = index;
            if let Binary(_, rhs) = step.op {
                last[rhs] = index;
            }
            if let Some(shared) = step.shared_forward {
                last[shared] = index;
            }
        }
        for &(_, slot) in &self.outputs {
            last[slot] = self.steps.len();
        }
        let first = input(0)?;
        // Dimension guards can still refer to a moved slot's extents.
        let mut shapes = vec![first.tensor.shape.clone()];
        let mut slots = vec![Some(first)];
        for (index, step) in self.execution_boundaries() {
            let extent = |slot: usize, axis: usize| shapes[slot][axis];
            self.check_guards(index, &extent)?;
            let Some(step) = step else { break };
            if let Some(slot) = step.shared_forward {
                shapes.push(shapes[slot].clone());
                slots.push(slots[slot].clone());
                continue;
            }
            if let Argument(i) = step.op {
                let value = input(i)?;
                shapes.push(value.tensor.shape.clone());
                slots.push(Some(value));
                continue;
            }
            if let Unary(op) = step.op
                && slots[step.src]
                    .as_mut()
                    .unwrap()
                    .try_overwrite(op, budget, last[step.src] != index)
                    .map_err(|e| step.failure(e))?
            {
                let moved = slots[step.src].take();
                shapes.push(shapes[step.src].clone());
                slots.push(moved);
                continue;
            }
            let src = slots[step.src].as_ref().unwrap();
            let x = &src.tensor;
            let failure = |error: TensorFailure| error.execution(step.operation());
            let next = (|| -> Result<Slot<T>, ExecutionFailure> {
                let (tensor, lease) = match &step.op {
                    Unary(op) => {
                        let (data, lease) = budget.buffer(&x.shape)?;
                        (x.unary_into(op, data).map_err(|e| e.execution(op))?, lease)
                    }
                    Binary(op, b) => {
                        let operation = match *op {
                            "+" => "add",
                            "-" => "subtract",
                            "*" => "multiply",
                            "/" => "divide",
                            _ => unreachable!(),
                        };
                        let (shape, views) = x
                            .broadcast_views(&slots[*b].as_ref().unwrap().tensor)
                            .map_err(|e| e.execution(operation))?;
                        let (data, lease) = budget.buffer(&shape)?;
                        (
                            Tensor::binary_into(shape, views, op, data)
                                .map_err(|e| e.execution(operation))?,
                            lease,
                        )
                    }
                    Swap(a, b) => (x.swap(*a, *b, true).map_err(failure)?, src.lease.clone()),
                    Slice(axis, start, end) => (
                        x.slice(*axis, *start, *end).map_err(failure)?,
                        src.lease.clone(),
                    ),
                    Compact => {
                        let (mut data, lease) = budget.buffer(&x.shape)?;
                        data.extend(x.values());
                        (Tensor::new(x.shape.clone(), data).map_err(failure)?, lease)
                    }
                    Flatten | Reshape(_) => {
                        let shape = if let Reshape(d) = &step.op {
                            step.reshape_shape(x, d, &env, &extent).map_err(failure)?
                        } else {
                            vec![x.len()]
                        };
                        if let Some(view) = x
                            .reshape_view(shape.clone())
                            .map_err(|e| failure(e.into()))?
                        {
                            (Tensor(view), src.lease.clone())
                        } else {
                            let (mut data, lease) = budget.buffer(&shape)?;
                            data.extend(x.values());
                            (Tensor::new(shape, data).map_err(failure)?, lease)
                        }
                    }
                    Literal(_) | IntLiteral(_) | Length | Sum => {
                        let value = match step.op {
                            Literal(v) => T::from_real(v),
                            IntLiteral((v, _)) => T::from_int(v),
                            Length => T::from_length(x.shape[0]),
                            Sum => x
                                .values()
                                .try_fold(T::default(), T::checked_add)
                                .ok_or_else(|| {
                                    ExecutionFailure::new(
                                        FailureClass::Arithmetic,
                                        "sum",
                                        "sum overflow",
                                    )
                                })?,
                            _ => unreachable!(),
                        };
                        let (mut data, lease) = budget.buffer(&[])?;
                        data.push(value);
                        (Tensor::new(vec![], data).map_err(failure)?, lease)
                    }
                    _ => unreachable!("preflight"),
                };
                Ok(Slot { tensor, lease })
            })()
            .map_err(|mut e| {
                e.declaration = step.origin.clone().map(Box::new);
                e.call = step.call.clone().map(Box::new);
                e.message = format!("line {}: {e}", step.line);
                e
            })?;
            shapes.push(next.tensor.shape.clone());
            slots.push(Some(next));
        }
        Ok(crate::products::render_outputs(
            &self.outputs,
            self.structured.then_some(&self.result_layout),
            |i| slots[*i].as_ref().unwrap().tensor.to_string(),
        ))
    }
}
