//! Calls of an entry with values from outside: plain text for `run --text`, and
//! the JSON of an example for `test --examples`.
use super::{Evaluation, EvaluationMode, Input, Kind, Plan, Scalar, product_value, tables, text};
use crate::{ExecutionFailure, FailureClass, modules::EffectBindings};
use serde_json::{Value, json};
use std::cell::RefCell;

/// Whether an example can give a value of this type. It is what [`text::input`]
/// reads, without the types that say little in JSON.
fn readable(kind: &Kind) -> bool {
    match kind {
        Kind::Int(_)
        | Kind::I64
        | Kind::U8
        | Kind::Real
        | Kind::F32
        | Kind::Bool
        | Kind::Unit
        | Kind::Rune
        | Kind::String
        | Kind::Bytes
        | Kind::RandomKey
        | Kind::Duration
        | Kind::Timestamp => true,
        Kind::Seq(item) | Kind::Set(item) | Kind::Option(item) | Kind::Dense(item, _) => {
            readable(item)
        }
        Kind::Map(a, b) | Kind::Result(a, b) => readable(a) && readable(b),
        Kind::Tuple(items) => items.iter().all(readable),
        Kind::Record(fields) => fields.iter().all(|(_, kind)| readable(kind)),
        _ => false,
    }
}

/// The JSON of a readable value, in the form that `run` reads as an argument.
pub(crate) fn written(value: &Scalar) -> Value {
    fn nested(shape: &[usize], cells: &[Scalar]) -> Value {
        match shape {
            [] => cells.first().map_or(Value::Null, written),
            [length, rest @ ..] => {
                let size: usize = rest.iter().product();
                (0..*length)
                    .map(|i| nested(rest, &cells[i * size..(i + 1) * size]))
                    .collect()
            }
        }
    }
    match value {
        Scalar::Dense { shape, cells } => nested(shape, cells),
        Scalar::Seq(items) => items.iter().map(written).collect(),
        Scalar::Tuple(items) => items.iter().map(written).collect(),
        Scalar::Record(fields) => Value::Object(
            fields
                .iter()
                .map(|(name, value)| (name.to_string(), written(value)))
                .collect(),
        ),
        Scalar::Option(Some(value)) => json!({"some": written(value)}),
        Scalar::Result(Ok(value)) => json!({"ok": written(value)}),
        Scalar::Result(Err(value)) => json!({"err": written(value)}),
        value => tables::sorted_json(value),
    }
}

/// How the result of a call differs from the one that an example gives.
pub(crate) enum Mismatch {
    Text {
        expected: String,
        got: String,
    },
    Value {
        expected: Value,
        got: Value,
    },
    /// The function returned an `Err` that the example does not expect.
    Returned(String),
    /// The example cannot be a value of the result's type.
    Example(String),
}

impl Plan {
    /// Whether the entry takes one String and returns a String, or a Result of one.
    pub(crate) fn takes_and_gives_text(&self) -> bool {
        matches!(self.inputs.as_slice(), [Kind::String])
            && match self.result_kind() {
                Kind::String => true,
                Kind::Result(ok, _) => *ok == Kind::String,
                _ => false,
            }
    }

    /// The types of the entry, for a message.
    pub(crate) fn entry_type(&self) -> String {
        let inputs: Vec<_> = self.inputs.iter().map(ToString::to_string).collect();
        format!("({}) → {}", inputs.join(", "), self.result_kind())
    }

    fn result_kind(&self) -> Kind {
        // The kinds are listed in the order of the leaves.
        let kinds = RefCell::new(self.output_kinds.iter());
        Kind::from_layout(&self.result_layout, |_| kinds.borrow_mut().next().cloned())
            .expect("a kind for every part of the result")
    }

    fn call<T>(
        &self,
        input: Input<'_>,
        provider: Option<&mut EffectBindings<'_>>,
        limits: crate::ExecutionLimits,
        finish: impl FnOnce(Scalar, &Evaluation<'_, '_, '_>) -> Result<T, ExecutionFailure>,
    ) -> Result<(T, Vec<String>), ExecutionFailure> {
        let mode = EvaluationMode {
            limits,
            ..Default::default()
        };
        self.run_evaluation::<false, _>(
            input,
            false,
            provider,
            mode,
            |_| {},
            |run| {
                let value = product_value(
                    &self.result_layout,
                    &|id| Some(run.values[*id].clone()),
                    |items| Scalar::Tuple(items.into()),
                    |fields| {
                        let fields = fields.into_iter();
                        Scalar::Record(fields.map(|(name, v)| (name.into(), v)).collect())
                    },
                )
                .expect("a value for every part of the result");
                Ok((finish(value, &run)?, run.warnings))
            },
        )
    }

    /// Call an entry that [takes and gives text](Self::takes_and_gives_text).
    /// A returned `Err` is a failure, as in [`Self::run_ordered`].
    pub(crate) fn run_text(
        &self,
        raw: &str,
        provider: Option<&mut EffectBindings<'_>>,
        limits: crate::ExecutionLimits,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        let input = [Scalar::String(raw.into())];
        self.call(Input::Machine(&input), provider, limits, |value, run| {
            self.check_entry_result(&run.values)?;
            let value = match value {
                Scalar::Result(Ok(value)) => value.as_ref().clone(),
                value => value,
            };
            match value {
                Scalar::String(text) => Ok(text.to_string()),
                _ => Err(ExecutionFailure::new(
                    FailureClass::Diagnostic,
                    "result",
                    "expected a text result",
                )),
            }
        })
    }

    /// The first type of the entry that an example cannot give.
    pub(crate) fn unreadable(&self) -> Option<String> {
        let result = match self.result_kind() {
            // An Err of any type is shown if it comes back unexpectedly.
            Kind::Result(ok, _) => ok.as_ref().clone(),
            kind => kind,
        };
        let mut kinds = self.inputs.iter().chain([&result]);
        kinds.find(|kind| !readable(kind)).map(ToString::to_string)
    }

    pub(crate) fn parameter_count(&self) -> usize {
        self.inputs.len()
    }

    /// The arguments of an example as values, if they have the right types.
    pub(crate) fn example_inputs(&self, args: &[Value]) -> Option<Vec<Scalar>> {
        let (inputs, _) = self.read_json_inputs(args, &Default::default()).ok()?;
        Some(inputs)
    }

    /// Call the entry with JSON arguments and compare the result with `output`.
    pub(crate) fn run_example(
        &self,
        args: &[Value],
        output: &Value,
        provider: Option<&mut EffectBindings<'_>>,
    ) -> Result<(Option<Mismatch>, Vec<String>), ExecutionFailure> {
        self.call(
            Input::Simulation(args),
            provider,
            Default::default(),
            |got, _| Ok(mismatch(&self.result_kind(), output, got)),
        )
    }
}

fn mismatch(kind: &Kind, output: &Value, got: Scalar) -> Option<Mismatch> {
    let expected = match kind {
        Kind::Result(ok, err) => {
            // `{"ok": …}` and `{"err": …}` name the case. Anything else is the
            // value in Ok, as `run --text` prints it.
            let tag = output.as_object().filter(|fields| fields.len() == 1);
            match tag.and_then(|fields| fields.iter().next()) {
                Some((tag, _)) if tag == "err" && !readable(err) => {
                    let why = format!("an example cannot give an error of type {err}");
                    return Some(Mismatch::Example(why));
                }
                Some((tag, _)) if tag == "ok" || tag == "err" => text::input(kind, output),
                _ => text::input(ok, output).map(Scalar::ok),
            }
        }
        kind => text::input(kind, output),
    };
    let expected = match expected {
        Ok(expected) => expected,
        Err(why) => return Some(Mismatch::Example(why)),
    };
    if expected == got {
        return None;
    }
    let (expected, got) = match (expected, got) {
        (Scalar::Result(Ok(_)), Scalar::Result(Err(error))) => {
            return Some(Mismatch::Returned(format!("returned Err({error})")));
        }
        (Scalar::Result(Ok(expected)), Scalar::Result(Ok(got))) => {
            (expected.as_ref().clone(), got.as_ref().clone())
        }
        other => other,
    };
    Some(match (&expected, &got) {
        (Scalar::String(expected), Scalar::String(got)) => Mismatch::Text {
            expected: expected.to_string(),
            got: got.to_string(),
        },
        _ => Mismatch::Value {
            expected: written(&expected),
            got: written(&got),
        },
    })
}
