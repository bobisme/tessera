use super::*;
use serde::{Deserialize, Serialize};

/// AdamW hyperparameters, in the same precision as the weights.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdamWOptions<T> {
    pub learning_rate: T,
    pub beta1: T,
    pub beta2: T,
    pub epsilon: T,
    pub weight_decay: T,
}

/// Versioned CPU optimizer state. Floating values are serialized as their
/// integer bit patterns so a round trip preserves every bit in either precision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdamWCheckpoint {
    version: u32,
    recipe: String,
    step: i32,
    slots: Vec<CheckpointSlot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct CheckpointSlot {
    shape: Vec<usize>,
    weight: Vec<u64>,
    first: Vec<u64>,
    second: Vec<u64>,
}

impl AdamWCheckpoint {
    pub fn step(&self) -> i32 {
        self.step
    }
}

struct Slot<T> {
    weight: Tensor<T>,
    first: Vec<T>,
    second: Vec<T>,
}

/// CPU AdamW for one checked grouped gradient request. Slots are stored in
/// declaration order; aliases have no separate weights or moments.
pub struct GroupedAdamW<'a, 'p, T> {
    request: GroupedGradient<'a, 'p>,
    batch: Layout<usize>,
    options: AdamWOptions<T>,
    recipe: String,
    slots: Vec<Slot<T>>,
    step: i32,
}

impl<T> GroupedAdamW<'_, '_, T> {
    pub fn step_count(&self) -> i32 {
        self.step
    }

    /// Immutable weights in `optimizer_slots()` order. A cloned view retains
    /// its pre-step values after subsequent updates and restores.
    pub fn weight_views(&self) -> impl ExactSizeIterator<Item = &ArrayView<T>> + '_ {
        self.slots.iter().map(|slot| &slot.weight.0)
    }

    /// First and second moments in slot order, each in logical row-major order.
    pub fn moments(&self) -> impl ExactSizeIterator<Item = (&[T], &[T])> + '_ {
        self.slots
            .iter()
            .map(|slot| (slot.first.as_slice(), slot.second.as_slice()))
    }
}

trait AdamFloat: Element + std::fmt::Debug {
    fn valid_options(options: &AdamWOptions<Self>) -> bool;
    fn corrections(options: &AdamWOptions<Self>, step: i32) -> (Self, Self);
    fn update(
        values: (Self, Self, Self, Self),
        options: &AdamWOptions<Self>,
        corrections: (Self, Self),
    ) -> Option<(Self, Self, Self)>;
    fn bits(self) -> u64;
    fn from_bits(bits: u64) -> Option<Self>;
}

macro_rules! adam_float {
    ($ty:ty, $bits:ty, $create:ident, $create_views:ident) => {
        impl Default for AdamWOptions<$ty> {
            fn default() -> Self {
                Self {
                    learning_rate: 0.001,
                    beta1: 0.9,
                    beta2: 0.999,
                    epsilon: 1e-8,
                    weight_decay: 0.01,
                }
            }
        }

        impl AdamFloat for $ty {
            fn valid_options(o: &AdamWOptions<Self>) -> bool {
                o.learning_rate.is_finite()
                    && o.learning_rate > 0.
                    && (0. ..1.).contains(&o.beta1)
                    && (0. ..1.).contains(&o.beta2)
                    && o.epsilon.is_finite()
                    && o.epsilon > 0.
                    && o.weight_decay.is_finite()
                    && o.weight_decay >= 0.
            }

            fn corrections(o: &AdamWOptions<Self>, step: i32) -> (Self, Self) {
                (1. - o.beta1.powi(step), 1. - o.beta2.powi(step))
            }

            fn update(
                (weight, first, second, grad): (Self, Self, Self, Self),
                o: &AdamWOptions<Self>,
                (c1, c2): (Self, Self),
            ) -> Option<(Self, Self, Self)> {
                let first = o.beta1 * first + (1. - o.beta1) * grad;
                let second = o.beta2 * second + (1. - o.beta2) * grad * grad;
                let numerator = first / c1;
                let denominator = (second / c2).sqrt() + o.epsilon;
                let weight =
                    weight - o.learning_rate * (numerator / denominator + o.weight_decay * weight);
                [weight, first, second, numerator, denominator]
                    .into_iter()
                    .all(Self::is_finite)
                    .then_some((weight, first, second))
            }

            fn bits(self) -> u64 {
                self.to_bits().into()
            }

            fn from_bits(bits: u64) -> Option<Self> {
                let bits = <$bits>::try_from(bits).ok()?;
                let value = Self::from_bits(bits);
                value.is_finite().then_some(value)
            }
        }

        impl<'a, 'p> GroupedGradient<'a, 'p> {
            /// Initialize selected parameters and zero moments from a full input record.
            pub fn $create(
                &self,
                initial: &ArrayRecord<$ty>,
                options: AdamWOptions<$ty>,
            ) -> Result<GroupedAdamW<'a, 'p, $ty>, ExecutionFailure> {
                GroupedAdamW::new(self, self.group.record_inputs(initial)?, options)
            }

            /// Initialize from checked owning views in entry argument order.
            pub fn $create_views(
                &self,
                initial: &[ArrayView<$ty>],
                options: AdamWOptions<$ty>,
            ) -> Result<GroupedAdamW<'a, 'p, $ty>, ExecutionFailure> {
                GroupedAdamW::new(self, initial.iter().cloned().map(Tensor).collect(), options)
            }
        }

        impl GroupedAdamW<'_, '_, $ty> {
            /// Evaluate the objective and take one AdamW step. Supply only the
            /// unselected leaves, in the original nesting, omitting empty branches.
            /// The returned loss is from before the update.
            pub fn step(&mut self, batch: &ArrayRecord<$ty>) -> Result<$ty, ExecutionFailure> {
                self.step_batch(batch)
            }

            /// Apply gradients in the request's pruned canonical record layout.
            pub fn apply_gradients(
                &mut self,
                gradients: &ArrayRecord<$ty>,
            ) -> Result<(), ExecutionFailure> {
                self.apply(gradients)
            }

            /// Capture weights, both moments and the committed step count.
            pub fn checkpoint(&self) -> AdamWCheckpoint {
                self.snapshot()
            }

            /// Replace state with a compatible checkpoint after validating it.
            /// The batch remains caller-owned.
            pub fn restore(
                &mut self,
                checkpoint: &AdamWCheckpoint,
            ) -> Result<(), ExecutionFailure> {
                self.restore_state(checkpoint)
            }
        }
    };
}

adam_float!(f32, u32, adamw_f32, adamw_f32_views);
adam_float!(f64, u64, adamw_real, adamw_real_views);

impl<'a, 'p, T> GroupedAdamW<'a, 'p, T> {
    fn new(
        request: &GroupedGradient<'a, 'p>,
        mut initial: Vec<Tensor<T>>,
        options: AdamWOptions<T>,
    ) -> Result<Self, ExecutionFailure>
    where
        T: AdamFloat,
    {
        let group = request.group;
        let plan = group.plan;
        if !T::valid_options(&options) {
            return Err(plan.input_failure(
                "adamw",
                TensorFailure::precondition("invalid AdamW options"),
            ));
        }
        group.bind(&mut initial)?;
        for (tensor, input) in initial.iter().zip(&plan.inputs) {
            T::validate_values(tensor.values(), input.range)
                .map_err(|e| plan.input_failure("input", e))?;
        }
        let slots = request
            .slots
            .iter()
            .map(|slot| {
                let weight = initial[slot.input].clone();
                let len = weight.len();
                Slot {
                    weight,
                    first: vec![T::default(); len],
                    second: vec![T::default(); len],
                }
            })
            .collect();
        let batch = prune_layout(&group.layout, &|i| !request.targets.contains(&i))
            .unwrap_or_else(|| Layout::Record(Vec::new()));
        let recipe = format!(
            "{} {} {:?} {:?} {} {:?} {:?}",
            plan.source_id,
            T::NAME,
            group.layout,
            group.roots,
            request.loss,
            request.slots,
            options,
        );
        Ok(Self {
            request: request.clone(),
            batch,
            options,
            recipe: blake3::hash(recipe.as_bytes()).to_hex().to_string(),
            slots,
            step: 0,
        })
    }

    fn step_batch(&mut self, batch: &ArrayRecord<T>) -> Result<T, ExecutionFailure>
    where
        T: AdamFloat,
    {
        let group = self.request.group;
        let mut inputs = vec![None; group.plan.inputs.len()];
        group.collect_record(&self.batch, batch, &mut inputs)?;
        for (slot, state) in self.request.slots.iter().zip(&self.slots) {
            inputs[slot.input] = Some(state.weight.clone());
        }
        for &i in &self.request.targets {
            inputs[i] = inputs[group.roots[i]].clone();
        }
        let result = self
            .request
            .run(inputs.into_iter().map(Option::unwrap).collect())?;
        self.apply(&result.gradients)?;
        Ok(result.loss)
    }

    fn apply(&mut self, gradients: &ArrayRecord<T>) -> Result<(), ExecutionFailure>
    where
        T: AdamFloat,
    {
        let plan = self.request.group.plan;
        let invalid = |message| plan.input_failure("adamw", TensorFailure::precondition(message));
        let next_step = self
            .step
            .checked_add(1)
            .ok_or_else(|| plan.input_failure("adamw", TensorFailure::Overflow))?;
        let corrections = T::corrections(&self.options, next_step);
        let mut leaves = vec![None; plan.inputs.len()];
        collect_inputs(
            &self.request.layout,
            gradients,
            &mut Vec::new(),
            &mut leaves,
        )
        .map_err(invalid)?;
        // A late failure can discard this staging area without changing
        // any weight view, moment, or the committed step counter.
        let mut next = Vec::with_capacity(self.slots.len());
        for (slot, state) in self.request.slots.iter().zip(&self.slots) {
            let gradient = leaves[slot.input].unwrap();
            let len = state.weight.len();
            if gradient.shape != state.weight.shape || gradient.values.len() != len {
                return Err(invalid(format!(
                    "gradient shape mismatch at {}",
                    slot.path.join(".")
                )));
            }
            let (mut weight, mut first, mut second) = (
                Vec::with_capacity(len),
                Vec::with_capacity(len),
                Vec::with_capacity(len),
            );
            for (i, (w, &g)) in state.weight.values().zip(&gradient.values).enumerate() {
                let (w, m, v) = T::update(
                    (w, state.first[i], state.second[i], g),
                    &self.options,
                    corrections,
                )
                .ok_or_else(|| {
                    plan.input_failure(
                        "adamw",
                        TensorFailure::arithmetic(format!(
                            "non-finite AdamW update at {} element {i}",
                            slot.path.join(".")
                        )),
                    )
                })?;
                weight.push(w);
                first.push(m);
                second.push(v);
            }
            T::validate(&weight, plan.inputs[slot.input].range)
                .map_err(|e| plan.input_failure("adamw", e))?;
            let weight = Tensor::new(gradient.shape.clone(), weight)
                .map_err(|e| plan.input_failure("adamw", e))?;
            next.push(Slot {
                weight,
                first,
                second,
            });
        }
        self.slots = next;
        self.step = next_step;
        Ok(())
    }

    fn snapshot(&self) -> AdamWCheckpoint
    where
        T: AdamFloat,
    {
        AdamWCheckpoint {
            version: 1,
            recipe: self.recipe.clone(),
            step: self.step,
            slots: self
                .slots
                .iter()
                .map(|slot| CheckpointSlot {
                    shape: slot.weight.shape.clone(),
                    weight: slot.weight.values().map(T::bits).collect(),
                    first: slot.first.iter().copied().map(T::bits).collect(),
                    second: slot.second.iter().copied().map(T::bits).collect(),
                })
                .collect(),
        }
    }

    fn restore_state(&mut self, checkpoint: &AdamWCheckpoint) -> Result<(), ExecutionFailure>
    where
        T: AdamFloat,
    {
        let plan = self.request.group.plan;
        let invalid =
            |message| plan.input_failure("adamw_restore", TensorFailure::precondition(message));
        if checkpoint.version != 1
            || checkpoint.recipe != self.recipe
            || checkpoint.step < 0
            || checkpoint.slots.len() != self.slots.len()
        {
            return Err(invalid("incompatible AdamW checkpoint"));
        }
        let next = checkpoint
            .slots
            .iter()
            .zip(&self.slots)
            .zip(&self.request.slots)
            .map(|((saved, current), slot)| {
                let bad = || {
                    plan.input_failure(
                        "adamw_restore",
                        TensorFailure::precondition(format!(
                            "invalid checkpoint payload at {}",
                            slot.path.join(".")
                        )),
                    )
                };
                let len = current.weight.len();
                let decode = |bits: &[u64]| {
                    if bits.len() != len {
                        return Err(bad());
                    }
                    bits.iter()
                        .copied()
                        .map(T::from_bits)
                        .collect::<Option<Vec<_>>>()
                        .ok_or_else(bad)
                };
                if saved.shape != current.weight.shape {
                    return Err(bad());
                }
                let weight = decode(&saved.weight)?;
                let first = decode(&saved.first)?;
                let second = decode(&saved.second)?;
                if second.iter().any(|x| x.real() < 0.)
                    || (checkpoint.step == 0 && first.iter().chain(&second).any(|x| x.real() != 0.))
                {
                    return Err(bad());
                }
                T::validate(&weight, plan.inputs[slot.input].range)
                    .map_err(|e| plan.input_failure("adamw_restore", e))?;
                let weight = Tensor::new(saved.shape.clone(), weight)
                    .map_err(|e| plan.input_failure("adamw_restore", e))?;
                Ok(Slot {
                    weight,
                    first,
                    second,
                })
            })
            .collect::<Result<_, _>>()?;
        self.slots = next;
        self.step = checkpoint.step;
        Ok(())
    }
}
