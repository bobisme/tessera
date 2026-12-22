//! Keep source kinds at the packaged boundary: the verified word signature
//! alone cannot distinguish a sequence from interleaved map entries.
use super::*;
use crate::native_ssa::{
    Verified,
    launcher::{
        Launcher,
        flat::{Container, Kind as WireKind, MAX_FIELDS, Output, RowField, Value},
    },
};

fn refuse(why: impl Into<String>) -> ExecutionFailure {
    unsupported("launcher", why.into())
}

fn leaf(leaf: &Kind) -> Result<WireKind, ExecutionFailure> {
    kind(leaf)
        .ok()
        .filter(|kind| kind.is_leaf())
        .ok_or_else(|| {
            refuse(format!(
                "unsupported packaged flat collection boundary type {leaf}"
            ))
        })
}

fn tuple(leaves: Vec<WireKind>) -> Result<Value, ExecutionFailure> {
    if !(1..=MAX_FIELDS).contains(&leaves.len()) {
        return Err(refuse(format!(
            "the flat launcher publishes tuples of 1 to {MAX_FIELDS} leaves"
        )));
    }
    Ok(Value::Tuple(leaves))
}

fn value(value: &Kind) -> Result<Value, ExecutionFailure> {
    Ok(match value {
        Kind::Option(payload) => Value::Option(leaf(payload)?),
        Kind::Tuple(items) => tuple(items.iter().map(leaf).collect::<Result<_, _>>()?)?,
        value => Value::Leaf(leaf(value)?),
    })
}

/// A field that is itself evaluated as separate leaves.
fn field(layout: &Layout<&Kind>) -> Result<Value, ExecutionFailure> {
    match layout {
        Layout::Leaf(kind) => value(kind),
        Layout::Tuple(items) => tuple(
            items
                .iter()
                .map(|item| {
                    leaf(item.leaf().ok_or_else(|| {
                        refuse("the flat launcher does not publish products nested in a tuple")
                    })?)
                })
                .collect::<Result<_, _>>()?,
        ),
        Layout::Record(_) => Err(refuse(
            "the flat launcher does not publish nested named records",
        )),
    }
}

fn row_field(field: rows::Field) -> RowField {
    match field {
        rows::Field::Int => RowField::Int,
        rows::Field::Rune => RowField::Rune,
        rows::Field::String => RowField::String,
    }
}

fn kind(kind: &Kind) -> Result<WireKind, ExecutionFailure> {
    if let Some(row) = rows::row(kind) {
        let container = match kind {
            Kind::Map(..) => Container::Map,
            Kind::Set(_) => Container::Set,
            _ => Container::Sequence,
        };
        return Ok(WireKind::Rows(
            container,
            row_field(row.key),
            row.value.map(row_field),
        ));
    }
    Ok(match kind {
        Kind::Rune => WireKind::Rune,
        Kind::Seq(_) if sequence::is_sequence(kind) => WireKind::Sequence,
        Kind::Seq(_) if tables::is_pairs(kind) => WireKind::Pairs,
        Kind::String => WireKind::STRING,
        kind => WireKind::Scalar(crate::native_ssa::launcher::tag(
            plain_type(kind).ok_or_else(|| {
                unsupported(
                    "launcher",
                    format!("unsupported packaged flat collection boundary type {kind}"),
                )
            })?,
        )?),
    })
}

impl Plan {
    /// Whether the entry needs the flat profile. A program that only counts
    /// split pieces keeps the text profile, which stores no collection.
    pub(in crate::composite) fn has_native_flat_collections(&self, linked: &Linked) -> bool {
        self.slots
            .iter()
            .any(|kind| sequence::is_sequence(kind) || sequence::holds_pairs(kind))
            || self.slots.iter().any(rows::held) && self.lower_native_text(Some(linked)).is_err()
    }

    /// Describe the published words in rendering order.
    fn flat_output(&self) -> Result<Output<'_>, ExecutionFailure> {
        let mut kinds = self.output_kinds.iter();
        let mut slots = Vec::new();
        let layout = self.result_layout.try_map(&mut |&slot| {
            slots.push(slot);
            Ok::<_, ExecutionFailure>(kinds.next().expect("typed result layout leaf"))
        })?;
        let record = |fields: Vec<_>| {
            if fields.len() > MAX_FIELDS {
                return Err(refuse(format!(
                    "the flat launcher publishes at most {MAX_FIELDS} named fields"
                )));
            }
            Ok(Output::Record(fields))
        };
        if !self.structured {
            if !slots.iter().eq(self.outputs.iter().map(|(_, slot)| slot)) {
                return Err(refuse("the result fields are not in publication order"));
            }
            if !matches!(self.outputs.as_slice(), [(name, _)] if name == "result") {
                let fields = self.outputs.iter().zip(&self.output_kinds);
                return record(
                    fields
                        .map(|((name, _), kind)| Ok((name.as_str(), value(kind)?)))
                        .collect::<Result<_, ExecutionFailure>>()?,
                );
            }
        }
        Ok(match (&layout, &self.result_layout) {
            (Layout::Record(fields), Layout::Record(names)) => {
                return record(
                    names
                        .iter()
                        .zip(fields)
                        .map(|((name, _), (_, layout))| Ok((name.as_str(), field(layout)?)))
                        .collect::<Result<_, ExecutionFailure>>()?,
                );
            }
            (Layout::Leaf(Kind::Option(payload)), _) if **payload == Kind::INT => {
                Output::Single(WireKind::OptionalInt)
            }
            (Layout::Leaf(kind @ (Kind::Option(_) | Kind::Tuple(_))), _) => {
                Output::Unnamed(value(kind)?)
            }
            (Layout::Leaf(result), _) => Output::Single(kind(result)?),
            (layout, _) => Output::Unnamed(field(layout)?),
        })
    }

    pub(in crate::composite) fn with_flat_launcher<T>(
        &self,
        linked: &Linked,
        consume: impl FnOnce(Verified<'_>, FunctionId, Launcher) -> T,
    ) -> Result<T, ExecutionFailure> {
        let result = self.flat_output()?;
        let (admission, _) = self.launcher_admission(linked)?;
        let params = self
            .inputs
            .iter()
            .map(kind)
            .collect::<Result<Vec<_>, _>>()?;
        let (module, entry, contracts) = if self
            .slots
            .iter()
            .any(|kind| sequence::holds_pairs(kind) || rows::held(kind))
        {
            self.lower_native_tables(linked)?
        } else {
            self.lower_native_sequence(linked)?
        };
        let verified = module
            .verify()
            .map_err(invalid_ssa)?
            .verify_storage(&contracts)
            .map_err(text::invalid_storage)?;
        let memory_refusal = self
            .check_execution_limits(crate::ExecutionLimits {
                memory: Some(0),
                ..Default::default()
            })
            .err()
            .map(|failure| linked.execution_failure(failure));
        let launcher = Launcher::flat(
            verified,
            entry,
            linked,
            &params,
            &result,
            admission,
            memory_refusal,
        )?;
        Ok(consume(verified.ssa(), entry, launcher))
    }
}
