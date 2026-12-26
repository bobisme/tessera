//! Keep source kinds at the packaged boundary: the verified word signature
//! alone cannot distinguish a sequence from interleaved map entries.
use super::super::{LinkedTypes, Nominal};
use super::{layouts::Boxes, *};
use crate::native_ssa::{
    Verified,
    launcher::{
        Launcher,
        flat::{Case, Container, Kind as WireKind, MAX_FIELDS, Output, RowField, Value},
        wire,
    },
};

/// The provider section of an entry with effects.
pub(super) struct Provided<'a> {
    pub(super) payload: &'a [u8],
    /// Slots of the typed plan, which number its steps.
    pub(super) slots: usize,
    /// The functions of spawned tasks, by number.
    pub(super) bodies: Vec<usize>,
    /// Whether the entry needs the task scheduler.
    pub(super) tasks: bool,
}

fn refuse(why: impl Into<String>) -> ExecutionFailure {
    unsupported("launcher", why.into())
}

fn unsupported_type(kind: &Kind) -> ExecutionFailure {
    refuse(format!(
        "unsupported packaged flat collection boundary type {kind}"
    ))
}

/// The layout has this number for an extent that is not known.
fn extent(extent: Option<usize>) -> Result<Value<'static>, ExecutionFailure> {
    match extent.map(|extent| extent as u64) {
        Some(u64::MAX) => Err(refuse(super::extents::REFUSED.to_owned())),
        extent => Ok(Value::Vector(extent)),
    }
}

/// Describes values whose lanes follow the aggregate layout of their kind.
#[derive(Clone, Copy)]
struct Layouts<'a> {
    types: &'a LinkedTypes,
    /// Which variants are boxed.
    boxes: &'a Boxes<'a>,
    /// Arguments name their source types and check refined bounds.
    argument: bool,
    /// Whether the program has effects. Without them no I/O error exists, and
    /// its type has no lanes.
    host: bool,
    /// Keep an array of rank one apart from a `Seq`, which prints alike.
    shapes: bool,
    /// The enclosing variants, from the innermost.
    variants: Option<&'a Enclosing<'a>>,
}

struct Enclosing<'a> {
    kind: &'a Kind,
    outer: Option<&'a Enclosing<'a>>,
}

impl Layouts<'_> {
    fn value(self, kind: &Kind, depth: usize) -> Result<Value<'static>, ExecutionFailure> {
        // The aggregate layout has already refused anything deeper.
        if depth > 32 {
            return Err(unsupported_type(kind));
        }
        if matches!(kind, Kind::IoError | Kind::RandomSeedError) && !self.host && !self.argument {
            return Ok(Value::Unit);
        }
        if let Ok(leaf) = self::kind(kind)
            && leaf.is_leaf()
        {
            return Ok(Value::Leaf(leaf));
        }
        let child = |kind: &Kind| self.value(kind, depth + 1);
        let value = match kind {
            Kind::Unit | Kind::Bottom => Value::Unit,
            Kind::Int(Some((min, max))) if self.argument => Value::Range(*min, *max),
            Kind::U8 if self.argument => Value::Range(0, 255),
            Kind::Int(Some(_)) | Kind::U8 => Value::Leaf(WireKind::Scalar(wire::Kind::I64)),
            Kind::Dense(_, shape) if sequence::is_vector(kind) => extent(shape[0])?,
            Kind::Tuple(items) => Value::Tuple(items.iter().map(child).collect::<Result<_, _>>()?),
            Kind::Record(fields) => Value::Record(
                fields
                    .iter()
                    .map(|(name, kind)| Ok((name.to_string().into(), child(kind)?)))
                    .collect::<Result<_, ExecutionFailure>>()?,
            ),
            Kind::Option(item) => Value::Option(child(item)?.into()),
            Kind::Result(ok, error) => Value::Result([child(ok)?, child(error)?].into()),
            Kind::Transition(state, stop) if !self.argument => Value::Variant(
                [("Continue", state), ("Stop", stop)]
                    .into_iter()
                    .map(|(name, kind)| {
                        Ok(Case {
                            name: name.into(),
                            opaque: false,
                            fields: vec![child(kind)?],
                        })
                    })
                    .collect::<Result<_, ExecutionFailure>>()?,
            ),
            Kind::Nominal(id) | Kind::Applied(id, _) => {
                let variant = self.variant(kind, std::slice::from_ref(id), depth)?;
                if self.boxes.is_boxed(kind) {
                    Value::Boxed(variant.into())
                } else {
                    variant
                }
            }
            Kind::ErrorSet(ids) => self.variant(kind, ids, depth)?,
            Kind::Seq(item) => Value::Collection(Container::Sequence, child(item)?.into()),
            // Any other array has the storage of a `Seq` of its element.
            Kind::Dense(item, shape) => {
                let storage = match item.as_ref() {
                    // The launcher compares each item with the bounds.
                    Kind::Int(Some(_)) | Kind::U8 if self.argument => child(item)?,
                    element => {
                        let element = match element {
                            Kind::Int(_) | Kind::I64 | Kind::U8 => Kind::INT,
                            element => element.clone(),
                        };
                        let plain = Self {
                            argument: false,
                            ..self
                        };
                        plain.value(&Kind::seq(element), depth + 1)?
                    }
                };
                if !self.argument && !self.shapes && shape.len() == 1 {
                    return Ok(storage);
                }
                // The program compares the extents of a result.
                let declared = |known: &Option<usize>| extent(known.filter(|_| self.argument));
                let extents = shape.iter().map(declared).collect::<Result<_, _>>()?;
                Value::Array(extents, storage.into())
            }
            Kind::Map(key, value) => {
                let entry = Value::Tuple(vec![child(key)?, child(value)?]);
                Value::Collection(Container::Map, entry.into())
            }
            Kind::Set(key) => Value::Collection(Container::Set, child(key)?.into()),
            _ => return Err(unsupported_type(kind)),
        };
        Ok(if self.argument {
            Value::Typed(kind.to_string().into(), value.into())
        } else {
            value
        })
    }

    fn variant(
        self,
        instance: &Kind,
        ids: &[Nominal],
        depth: usize,
    ) -> Result<Value<'static>, ExecutionFailure> {
        let enclosing = |kind: &Option<&Enclosing<'_>>| kind.is_some_and(|e| e.kind == instance);
        let chain = std::iter::successors(self.variants, |e| e.outer);
        if let Some(up) = chain.map(Some).position(|e| enclosing(&e)) {
            return Ok(Value::Recursive(up));
        }
        let here = Enclosing {
            kind: instance,
            outer: self.variants,
        };
        // A variant argument is refused before its payload is read.
        let payload = Layouts {
            argument: false,
            host: self.host,
            shapes: self.shapes,
            variants: Some(&here),
            ..self
        };
        let mut cases = Vec::new();
        for id in ids {
            let member = Kind::Nominal(id.clone());
            if member != *instance && self.boxes.is_boxed(&member) {
                // The box of a member of an error set has the text of its own.
                cases.push(Case {
                    name: "".into(),
                    opaque: false,
                    fields: vec![payload.value(&member, depth + 1)?],
                });
                continue;
            }
            for ctor in self.types.cases.get(id).into_iter().flatten() {
                let fields = ctor
                    .payload_kinds(instance, &self.types.names)
                    .map_err(|_| unsupported_type(instance))?
                    .iter()
                    .map(|kind| payload.value(kind, depth + 1))
                    .collect::<Result<_, _>>()?;
                let name = if id.opaque { &id.name } else { &ctor.case };
                cases.push(Case {
                    name: name.clone().into(),
                    opaque: id.opaque,
                    fields,
                });
            }
        }
        Ok(Value::Variant(cases))
    }

    /// A field that is itself evaluated as separate leaves.
    fn field(self, layout: &Layout<&Kind>) -> Result<Value<'static>, ExecutionFailure> {
        Ok(match layout {
            Layout::Leaf(kind) => self.value(kind, 0)?,
            Layout::Tuple(items) => Value::Tuple(
                items
                    .iter()
                    .map(|item| self.field(item))
                    .collect::<Result<_, _>>()?,
            ),
            Layout::Record(fields) => Value::Record(
                fields
                    .iter()
                    .map(|(name, item)| Ok((name.to_string().into(), self.field(item)?)))
                    .collect::<Result<_, ExecutionFailure>>()?,
            ),
        })
    }
}

/// How the runtime writes the text of a value of this kind.
pub(super) fn text_layout(
    kind: &Kind,
    layouts: &super::layouts::Layouts<'_>,
) -> Result<Value<'static>, ExecutionFailure> {
    let layouts = Layouts {
        types: layouts.types(),
        boxes: &layouts.boxes,
        argument: false,
        host: layouts.host(),
        shapes: false,
        variants: None,
    };
    layouts.value(kind, 0)
}

/// How the runtime writes the sorted JSON of a value of this kind, if it can.
pub(super) fn sorted_layout(
    kind: &Kind,
    layouts: &super::layouts::Layouts<'_>,
) -> Option<Value<'static>> {
    let layouts = Layouts {
        types: layouts.types(),
        argument: false,
        host: layouts.host(),
        boxes: &layouts.boxes,
        shapes: true,
        variants: None,
    };
    let layout = layouts.value(kind, 0).ok()?;
    layout.has_sorted_json().then_some(layout)
}

/// The extent of this axis of the array that these product fields lead to.
fn extent_at<'a, 'b>(value: &'a mut Value<'b>, path: &[usize], axis: usize) -> &'a mut Value<'b> {
    match (value, path) {
        (Value::Typed(_, value), _) => extent_at(value, path, axis),
        (Value::Tuple(items), [field, path @ ..]) => extent_at(&mut items[*field], path, axis),
        (Value::Record(fields), [field, path @ ..]) => extent_at(&mut fields[*field].1, path, axis),
        (Value::Array(extents, _), []) => &mut extents[axis],
        (value @ Value::Vector(None), []) => value,
        (value, path) => unreachable!("no array at {path:?} of {value:?}"),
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
    // The launcher would show the text form of a native string or a path.
    if rows::holds_native_name(kind) {
        return Err(unsupported_type(kind));
    }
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
        Kind::Seq(item) if **item == Kind::Bool => WireKind::Mask,
        Kind::String => WireKind::STRING,
        Kind::Bytes => WireKind::Bytes,
        Kind::RandomKey => WireKind::Key,
        // The provider knows which of them a word is.
        Kind::IoError | Kind::RandomSeedError => WireKind::IoError,
        Kind::Utf8Error => WireKind::Utf8Error,
        Kind::Timestamp => WireKind::Timestamp,
        Kind::Duration => WireKind::Duration,
        Kind::Instant => WireKind::Instant,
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
    fn flat_output(
        &self,
        types: &LinkedTypes,
        boxes: &Boxes<'_>,
        host: bool,
    ) -> Result<Output<'_>, ExecutionFailure> {
        let layouts = Layouts {
            types,
            boxes,
            argument: false,
            host,
            shapes: false,
            variants: None,
        };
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
                        .map(|((name, _), kind)| Ok((name.as_str(), layouts.value(kind, 0)?)))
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
                        .map(|((name, _), (_, layout))| Ok((name.as_str(), layouts.field(layout)?)))
                        .collect::<Result<_, ExecutionFailure>>()?,
                );
            }
            (Layout::Leaf(Kind::Option(payload)), _) if payload.unbounded() => {
                Output::Single(WireKind::OptionalInt)
            }
            (Layout::Leaf(result), _) => match layouts.value(result, 0)? {
                Value::Leaf(kind) => Output::Single(kind),
                Value::Option(item) if *item == Value::Leaf(WireKind::Scalar(wire::Kind::I64)) => {
                    Output::Single(WireKind::OptionalInt)
                }
                value @ Value::Result(_) => Output::Main(value),
                value => Output::Unnamed(value),
            },
            (layout, _) => Output::Unnamed(layouts.field(layout)?),
        })
    }

    /// Name the extents of the inputs. The launcher compares those that share a
    /// name, and reports the others as the interpreter does.
    fn name_extents(&self, params: &mut [Value<'_>]) {
        let Some(signature) = &self.extent_signature else {
            return;
        };
        for (param, names) in params.iter_mut().zip(signature.input_names()) {
            for extent in names {
                *extent_at(param, &extent.path, extent.axis) = Value::Named(extent.name.into());
            }
        }
    }

    pub(in crate::composite) fn with_flat_launcher<T>(
        &self,
        linked: &Linked,
        general: bool,
        consume: impl FnOnce(Verified<'_>, FunctionId, Launcher) -> T,
    ) -> Result<T, ExecutionFailure> {
        let (module, entry, contracts) = if general {
            self.lower_native_values(linked)?
        } else if self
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
        let launcher = self.flat_launcher(linked, verified, entry, None)?;
        Ok(consume(verified.ssa(), entry, launcher))
    }

    /// Describe the entry of a lowered module. The lowering has bounded every
    /// layout and named what it refuses.
    pub(super) fn flat_launcher(
        &self,
        linked: &Linked,
        verified: crate::native_ssa::storage::StorageVerified<'_>,
        entry: FunctionId,
        provided: Option<Provided<'_>>,
    ) -> Result<Launcher, ExecutionFailure> {
        let empty = LinkedTypes::default();
        let types = linked.linked_types.as_ref().unwrap_or(&empty);
        let admission = self.launcher_admission(linked);
        let host = provided.is_some();
        let boxes = Boxes::new(types);
        let result = self.flat_output(types, &boxes, host)?;
        let layouts = Layouts {
            types,
            boxes: &boxes,
            argument: true,
            host,
            shapes: false,
            variants: None,
        };
        let mut params = self
            .inputs
            .iter()
            .map(|kind| layouts.value(kind, 0))
            .collect::<Result<Vec<_>, _>>()?;
        self.name_extents(&mut params);
        let memory_refusal = self
            .check_execution_limits(crate::ExecutionLimits {
                memory: Some(0),
                ..Default::default()
            })
            .err()
            .map(|failure| linked.execution_failure(failure));
        let tasks = provided.as_ref().filter(|provided| provided.tasks);
        let tasks = tasks.map(|provided| provided.bodies.clone());
        let launcher = Launcher::flat(
            verified,
            entry,
            linked,
            &params,
            &result,
            admission,
            memory_refusal,
            provided.map(|provided| (provided.payload, provided.slots)),
        )?;
        let launcher = launcher.with_tasks(tasks);
        Ok(if self.handles_stop() {
            launcher.with_signals()
        } else {
            launcher
        })
    }
}
