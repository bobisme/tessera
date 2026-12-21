// Standalone grouped launcher. The compiler supplies the layouts, entry
// metadata and forward/reverse code. JSON is solely a data transport.
use super::{
    json::{self, Value},
    native_stdin,
};
use std::fmt::Write;

enum Schema {
    Leaf(usize),
    Record(&'static [(&'static str, Schema)]),
}

fn unsigned(value: &Value) -> Option<u64> {
    match value {
        Value::Integer(n) => (*n).try_into().ok(),
        Value::Unsigned(n) => Some(*n),
        _ => None,
    }
}

fn numbers<T>(value: Option<&Value>, convert: impl Fn(&Value) -> Option<T>) -> Option<Vec<T>> {
    value?.items()?.iter().map(convert).collect()
}

fn shape(value: &Value) -> Option<Vec<usize>> {
    numbers(value.field("shape"), |value| {
        unsigned(value)?.try_into().ok()
    })
}

fn input_tensor(value: &Value) -> Option<(Vec<usize>, Vec<Scalar>)> {
    if !matches!(value, Value::Object(fields) if fields.len() == 2) {
        return None;
    }
    let dims = shape(value)?;
    let data = numbers(value.field("values"), |value| {
        let number = match value {
            Value::Integer(n) => *n as f64,
            Value::Unsigned(n) => *n as f64,
            Value::Float(n) => *n,
            _ => return None,
        };
        // Leave non-finite narrowing to the ordered element validation pass.
        Some(Scalar::from_real(number))
    })?;
    Some((dims, data))
}

fn collect_group(
    schema: &Schema,
    value: &Value,
    path: &str,
    leaves: &mut [Option<(Vec<usize>, Vec<Scalar>)>],
) -> Result<(), NativeFailure> {
    let invalid = |message| GROUP_SITE.fail(FailureClass::Precondition, message);
    match schema {
        Schema::Leaf(i) => {
            leaves[*i] = Some(input_tensor(value).ok_or_else(|| {
                invalid(format!(
                    "expected tensor with shape and numeric values at {path}"
                ))
            })?);
        }
        Schema::Record(fields) => {
            let Value::Object(actual) = value else {
                return Err(invalid(format!("expected record at {path}")));
            };
            for (name, child) in *fields {
                let value = actual
                    .get(*name)
                    .ok_or_else(|| invalid(format!("missing field {name} in {path}")))?;
                let child_path = if path == "root" {
                    (*name).into()
                } else {
                    format!("{path}.{name}")
                };
                collect_group(child, value, &child_path, leaves)?;
            }
            if let Some(name) = actual
                .keys()
                .find(|key| !fields.iter().any(|(name, _)| *name == key.as_ref()))
            {
                return Err(invalid(format!("extra field {name} in {path}")));
            }
        }
    }
    Ok(())
}

fn tensors(schema: &Schema, value: &Value) -> Result<Vec<Option<Tensor<Scalar>>>, NativeFailure> {
    let mut leaves = vec![None; INPUT_NAMES.len()];
    collect_group(schema, value, "root", &mut leaves)?;
    leaves
        .into_iter()
        .map(|leaf| {
            leaf.map(|(shape, data)| {
                Tensor::new(shape, data).map_err(|error| tensor_failure(error, INPUT_SITE, None))
            })
            .transpose()
        })
        .collect()
}

fn admit(
    mut ordered: Vec<Tensor<Scalar>>,
) -> Result<(Bindings, Vec<Tensor<Scalar>>), NativeFailure> {
    let inputs = INPUT_NAMES
        .iter()
        .copied()
        .zip(SHAPES.iter().map(|axes| axes.iter().copied()));
    let env = bind_group(&mut ordered, inputs, ROOTS, |operation, error| {
        let site = if operation == "input_shape" {
            SHAPE_SITE
        } else {
            GROUP_SITE
        };
        tensor_failure(error, site, None)
    })?;
    for (tensor, &range) in ordered.iter().zip(RANGES) {
        Scalar::validate_values(tensor.values(), range)
            .map_err(|error| tensor_failure(error, INPUT_SITE, None))?;
    }
    Ok((env, ordered))
}

struct Slot {
    weight: Tensor<Scalar>,
    first: Vec<Scalar>,
    second: Vec<Scalar>,
}

struct State {
    step: i32,
    slots: Vec<Slot>,
}

impl State {
    fn new(inputs: &[Tensor<Scalar>]) -> Self {
        let slots = PARAMETERS
            .iter()
            .map(|&i| {
                let weight = inputs[i].clone();
                let count = weight.len();
                Slot {
                    weight,
                    first: vec![0.; count],
                    second: vec![0.; count],
                }
            })
            .collect();
        Self { step: 0, slots }
    }

    fn restore(&mut self, value: &Value) -> Result<(), NativeFailure> {
        let invalid = |message| RESTORE_SITE.fail(FailureClass::Precondition, message);
        let incompatible = || invalid("incompatible AdamW checkpoint".to_owned());
        let step = value
            .field("step")
            .and_then(unsigned)
            .and_then(|step| i32::try_from(step).ok())
            .ok_or_else(incompatible)?;
        let slots = value
            .field("slots")
            .and_then(Value::items)
            .ok_or_else(incompatible)?;
        if !matches!(value, Value::Object(fields) if fields.len() == 4)
            || value.field("version").and_then(unsigned) != Some(1)
            || !matches!(value.field("recipe"), Some(Value::String(recipe)) if recipe.as_ref() == RECIPE)
            || slots.len() != self.slots.len()
        {
            return Err(incompatible());
        }
        let slots = slots
            .iter()
            .zip(&self.slots)
            .enumerate()
            .map(|(i, (value, slot))| {
                let bad = || {
                    invalid(format!(
                        "invalid checkpoint payload at {}",
                        PARAMETER_NAMES[i]
                    ))
                };
                let dims = shape(value).ok_or_else(bad)?;
                if !matches!(value, Value::Object(fields) if fields.len() == 4)
                    || dims != slot.weight.shape
                {
                    return Err(bad());
                }
                let decode = |key| {
                    numbers(value.field(key), |value| {
                        Scalar::from_bits_checked(unsigned(value)?)
                    })
                    .filter(|values| values.len() == slot.weight.len())
                    .ok_or_else(bad)
                };
                let weight = decode("weight")?;
                let first = decode("first")?;
                let second = decode("second")?;
                if second.iter().any(|&x| x < 0.)
                    || (step == 0 && first.iter().chain(&second).any(|&x| x != 0.))
                {
                    return Err(bad());
                }
                Scalar::validate(&weight, RANGES[PARAMETERS[i]])
                    .map_err(|error| tensor_failure(error, RESTORE_SITE, None))?;
                let weight = Tensor::new(dims, weight)
                    .map_err(|error| tensor_failure(error, RESTORE_SITE, None))?;
                Ok(Slot {
                    weight,
                    first,
                    second,
                })
            })
            .collect::<Result<_, _>>()?;
        *self = Self { step, slots };
        Ok(())
    }

    fn update(&mut self, gradients: &[Tensor<Scalar>]) -> Result<(), NativeFailure> {
        let fail = |error| tensor_failure(error, ADAM_SITE, None);
        let step = self
            .step
            .checked_add(1)
            .ok_or_else(|| fail(TensorFailure::Overflow))?;
        let options = AdamWOptions::<Scalar>::default();
        let corrections = Scalar::corrections(&options, step);
        let slots = self
            .slots
            .iter()
            .zip(gradients)
            .enumerate()
            .map(|(i, (slot, gradient))| {
                if gradient.shape != slot.weight.shape {
                    return Err(fail(TensorFailure::precondition(format!(
                        "gradient shape mismatch at {}",
                        PARAMETER_NAMES[i]
                    ))));
                }
                let count = slot.weight.len();
                let (mut weight, mut first, mut second) = (
                    Vec::with_capacity(count),
                    Vec::with_capacity(count),
                    Vec::with_capacity(count),
                );
                for (j, (w, g)) in slot.weight.values().zip(gradient.values()).enumerate() {
                    let (w, m, v) = Scalar::update(
                        (w, slot.first[j], slot.second[j], g),
                        &options,
                        corrections,
                    )
                    .ok_or_else(|| {
                        fail(TensorFailure::arithmetic(format!(
                            "non-finite AdamW update at {} element {j}",
                            PARAMETER_NAMES[i]
                        )))
                    })?;
                    weight.push(w);
                    first.push(m);
                    second.push(v);
                }
                Scalar::validate(&weight, RANGES[PARAMETERS[i]]).map_err(fail)?;
                let weight = Tensor::new(gradient.shape.clone(), weight).map_err(fail)?;
                Ok(Slot {
                    weight,
                    first,
                    second,
                })
            })
            .collect::<Result<_, _>>()?;
        *self = Self { step, slots };
        Ok(())
    }

    fn checkpoint(&self, out: &mut String) {
        write!(
            out,
            "{{\"version\":1,\"recipe\":\"{RECIPE}\",\"step\":{},\"slots\":[",
            self.step
        )
        .unwrap();
        for (i, slot) in self.slots.iter().enumerate() {
            if i != 0 {
                out.push(',');
            }
            let shape = &slot.weight.shape;
            let weight = slot.weight.values().map(Scalar::bits).collect::<Vec<_>>();
            let first = slot
                .first
                .iter()
                .copied()
                .map(Scalar::bits)
                .collect::<Vec<_>>();
            let second = slot
                .second
                .iter()
                .copied()
                .map(Scalar::bits)
                .collect::<Vec<_>>();
            write!(out, "{{\"shape\":{shape:?},\"weight\":{weight:?},\"first\":{first:?},\"second\":{second:?}}}").unwrap();
        }
        out.push_str("]}");
    }
}

fn write_gradients(schema: &Schema, gradients: &[Tensor<Scalar>], out: &mut String) {
    match schema {
        Schema::Leaf(i) => {
            let slot = PARAMETERS
                .iter()
                .position(|j| j == i)
                .expect("checked gradient layout");
            let tensor = &gradients[slot];
            let values = tensor.values().collect::<Vec<_>>();
            write!(
                out,
                "{{\"shape\":{:?},\"values\":{values:?}}}",
                tensor.shape
            )
            .unwrap();
        }
        Schema::Record(fields) => {
            out.push('{');
            for (i, (name, child)) in fields.iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                write!(out, "{}:", super::json_string(name)).unwrap();
                write_gradients(child, gradients, out);
            }
            out.push('}');
        }
    }
}

pub(super) fn train(args: &[String]) -> Result<String, NativeFailure> {
    if !args.is_empty() {
        return Err(INPUT_SITE.fail(
            FailureClass::Diagnostic,
            "grouped training takes JSON from stdin",
        ));
    }
    let raw = native_stdin()?;
    let invalid = || {
        INPUT_SITE.fail(FailureClass::Precondition,
        "expected a training JSON object with initial, batches and optional checkpoint (unique fields)")
    };
    let request = json::parse(&raw, true).ok_or_else(invalid)?;
    let Value::Object(fields) = &request else {
        return Err(invalid());
    };
    if fields
        .keys()
        .any(|key| !matches!(key.as_ref(), "initial" | "batches" | "checkpoint"))
    {
        return Err(invalid());
    }
    let initial = request.field("initial").ok_or_else(invalid)?;
    let batches = request
        .field("batches")
        .and_then(Value::items)
        .ok_or_else(invalid)?;
    let (_, inputs) = admit(
        tensors(&INITIAL, initial)?
            .into_iter()
            .map(Option::unwrap)
            .collect(),
    )?;
    let mut state = State::new(&inputs);
    if let Some(saved) = request.field("checkpoint") {
        state.restore(saved)?;
    }
    let mut out = String::from("{\"steps\":[");
    for (i, batch) in batches.iter().enumerate() {
        let mut ordered = tensors(&BATCH, batch)?;
        for (&id, slot) in PARAMETERS.iter().zip(&state.slots) {
            ordered[id] = Some(slot.weight.clone());
        }
        for &id in SELECTED {
            ordered[id] = ordered[ROOTS[id]].clone();
        }
        let (loss, gradients) = evaluate(ordered.into_iter().map(Option::unwrap).collect())?;
        state.update(&gradients)?;
        if i != 0 {
            out.push(',');
        }
        write!(out, "{{\"loss\":{loss:?},\"gradients\":").unwrap();
        write_gradients(&GRADIENT, &gradients, &mut out);
        out.push('}');
    }
    out.push_str("],\"checkpoint\":");
    state.checkpoint(&mut out);
    out.push('}');
    Ok(out)
}
