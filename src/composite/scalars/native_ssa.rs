//! Lower from typed scalar slots, never from Tessera source text.
use super::{
    Binary, Block, Kind, Plan, Scalar, ScalarOp, Step, Unary, exact, repetition::Repetition,
    symbolic::NamedExtent,
};
use crate::composite::arrays::ArrayCall;
use crate::composite::native_entry::{invalid_ssa, unsupported};
use crate::composite::beyond::Beyond;
use crate::modules::{HostOp, Linked, ProcessOp, TIME_OVERFLOW, TimeOp};
use crate::native_ssa::{
    Compare, Constant, FailureSite, FunctionId, Math, Metadata, Module, Origin, Signature, SiteId,
    Type, branches, direct, merges,
    storage::{Contract, Contracts, Param, ResultMode, StorageProblem, cleanup},
};
use crate::products::Layout;
use crate::{ExecutionFailure, SourceSpan};

mod aggregate;
mod aggregate_calls;
mod aggregate_publish;
mod array_calls;
pub(crate) mod bench;
mod byte_values;
mod codecs;
mod comparisons;
mod concurrency;
pub(crate) mod effects;
mod elementwise;
mod extents;
mod flat_launcher;
mod layouts;
mod lower;
mod matrices;
pub(super) mod parts;
pub(super) mod readers;
mod recursive_calls;
mod rows;
mod rune_ids;
mod sequence;
mod shared;
mod sorting;
mod tables;
pub(crate) use sequence::Dynamic;
pub(in crate::composite) use sequence::failure as sequence_failure;
#[cfg(all(
    test,
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
mod codecs_tests;
#[cfg(all(
    test,
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
mod compiled_fixture;
#[cfg(all(
    test,
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
mod growth_tests;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod lengths_tests;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod retention_tests;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod structured_tests;
#[cfg(test)]
pub(super) mod tasks;
#[cfg(test)]
mod tests;
pub(in crate::composite) mod text;
mod uses;
mod values;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod values_tests;

/// Why a collection whose elements own collections or variants is refused.
const COLLECTIONS: &str = "native collections require admitted flat Int, Rune or String layouts; shared element owners are not modeled";

#[derive(Clone)]
enum Operation<'a> {
    Argument(usize),
    Constant(Constant),
    Alias,
    I64ToF64,
    I64ToF32,
    F32ToF64,
    /// The nearest F32, or a failure beyond the largest one.
    F64ToF32,
    /// An exact Int, or a failure.
    FloatToI64,
    Sqrt,
    Negate(Type, Beyond),
    Not,
    Binary {
        rhs: usize,
        op: BinaryOp,
    },
    /// Checked arithmetic on nanoseconds, with a slot or with a unit.
    Nanoseconds(Math, Nanoseconds),
    Select {
        arms: &'a [Block; 2],
    },
    ShortCircuit {
        parts: &'a [Block],
        continue_on: bool,
    },
    Aggregate,
    Text(text::Operation<'a>),
    Effect(effects::Action),
    Task(concurrency::Operation<'a>),
    Contract {
        predicate: &'a Block,
        postcondition: bool,
    },
    Sequence(sequence::Operation<'a>),
    Table(tables::Operation),
    Rows(rows::Operation<'a>),
    Value(values::Operation<'a>),
    Literal(&'a str),
    BytesLiteral(&'a [u8]),
    ArrayCall(array_calls::Call<'a>),
    Recurse(recursive_calls::Call<'a>),
}

#[derive(Clone, Copy)]
enum Nanoseconds {
    Slot(usize),
    Unit(i64),
}

#[derive(Clone, Copy)]
enum BinaryOp {
    Compare(Compare),
    Math {
        op: Math,
        ty: Type,
        promote: [bool; 2],
        /// Whether the result has to be a U8.
        narrow: bool,
        beyond: Beyond,
    },
    /// `÷` of two whole numbers. An operand is `small` if it is at most 2^53
    /// in size in every run.
    Quotient { small: [bool; 2] },
    /// The bits that are set in both whole numbers.
    BitAnd,
}

struct Prepared<'a> {
    op: Operation<'a>,
    meter: Option<(FunctionId, SiteId)>,
    shape: aggregate::Shape,
    /// Copies borrowed spans that leave a conditional region of this step.
    join: Option<sequence::Publication>,
    metadata: Metadata,
    /// The failure sites that were added for the step.
    sites: std::ops::Range<usize>,
    /// Declared extents that are compared before the step.
    checks: Vec<extents::Check>,
    failure: Option<SiteId>,
    divide_by_zero: Option<SiteId>,
    /// Report a refused box, and one without a row, if the step makes or reads
    /// a box.
    boxed: Option<[SiteId; 2]>,
}

#[derive(Clone, Copy)]
// Select a single entry ABI. Only general values combine with a provider
// context, and nothing combines with snapshot collectors.
enum Profile<'host, 'plan> {
    Primitive,
    Text,
    Aggregates,
    Sequence,
    Tables,
    /// Tables, with owned lanes inside variants and across every join. A host
    /// adds ordered effects and the values they make.
    Values(Option<&'host effects::EffectPlan<'plan>>),
    Snapshots,
}

impl Plan {
    #[allow(dead_code)] // Used by the precompiled launcher metadata path.
    pub(in crate::composite) fn launcher_admission(
        &self,
        linked: &Linked,
    ) -> crate::native_ssa::launcher::Admission {
        let warning = |lint: &String| linked.diagnostic(lint.replacen(':', ": warning:", 1));
        crate::native_ssa::launcher::Admission {
            input: linked.execution_failure(self.input_failure(String::new())),
            slots: self.slots.len(),
            warnings: self.lints().iter().map(warning).collect(),
        }
    }

    pub(in crate::composite) fn lower_native_ssa(
        &self,
        linked: Option<&Linked>,
    ) -> Result<(Module, FunctionId), ExecutionFailure> {
        let (module, entry, _) = self.lower_native(linked, Profile::Primitive, None)?;
        Ok((module, entry))
    }

    pub(in crate::composite) fn lower_native_aggregates(
        &self,
        linked: &Linked,
        owned_cases: Option<&[(usize, usize)]>,
    ) -> Result<(Module, FunctionId, Contracts), ExecutionFailure> {
        self.lower_native(Some(linked), Profile::Aggregates, owned_cases)
    }

    /// Already-admitted immutable UTF-8 arguments. The caller links only
    /// `native_ssa::text::admitted` and releases any returned owned text.
    pub(crate) fn lower_native_text(
        &self,
        linked: Option<&Linked>,
    ) -> Result<(Module, FunctionId, Contracts), ExecutionFailure> {
        self.lower_native(linked, Profile::Text, None)
    }

    pub(in crate::composite) fn lower_native_sequence(
        &self,
        linked: &Linked,
    ) -> Result<(Module, FunctionId, Contracts), ExecutionFailure> {
        self.lower_native(Some(linked), Profile::Sequence, None)
    }

    pub(in crate::composite) fn lower_native_tables(
        &self,
        linked: &Linked,
    ) -> Result<(Module, FunctionId, Contracts), ExecutionFailure> {
        self.lower_native(Some(linked), Profile::Tables, None)
    }

    pub(in crate::composite) fn lower_native_values(
        &self,
        linked: &Linked,
    ) -> Result<(Module, FunctionId, Contracts), ExecutionFailure> {
        self.lower_native(Some(linked), Profile::Values(None), None)
    }

    pub(in crate::composite) fn lower_native_snapshots(
        &self,
        linked: &Linked,
    ) -> Result<(Module, FunctionId), ExecutionFailure> {
        let (module, entry, _) = self.lower_native(Some(linked), Profile::Snapshots, None)?;
        Ok((module, entry))
    }

    pub(in crate::composite) fn has_native_text_signature(&self) -> bool {
        self.inputs
            .iter()
            .chain(&self.output_kinds)
            .any(|kind| *kind == Kind::String)
    }

    fn lower_native(
        &self,
        linked: Option<&Linked>,
        profile: Profile<'_, '_>,
        owned_cases: Option<&[(usize, usize)]>,
    ) -> Result<(Module, FunctionId, Contracts), ExecutionFailure> {
        self.lower_as(linked, profile, owned_cases, None)
    }

    /// With `own`, the plan belongs to a function that calls itself or that is
    /// compiled once. The entry of the first takes the depth after its arguments.
    /// Whatever module it joins inserts the releases.
    fn lower_as(
        &self,
        linked: Option<&Linked>,
        profile: Profile<'_, '_>,
        owned_cases: Option<&[(usize, usize)]>,
        own: Option<(recursive_calls::Own<'_>, &mut recursive_calls::Open)>,
    ) -> Result<(Module, FunctionId, Contracts), ExecutionFailure> {
        use aggregate::Shape;

        let snapshots = matches!(profile, Profile::Snapshots);
        self.check_disclosure(snapshots)?;
        let with_text = matches!(profile, Profile::Text);
        let with_values = matches!(profile, Profile::Values(_));
        let with_tables = with_values || matches!(profile, Profile::Tables);
        let with_sequence = with_tables || matches!(profile, Profile::Sequence);
        let with_rows = with_values || with_tables && self.slots.iter().any(rows::held);
        let host = match profile {
            Profile::Values(host) => host,
            _ => None,
        };
        let aggregates = matches!(profile, Profile::Aggregates) || with_sequence;
        let scalar_or_text = |kind: &Kind| {
            plain_type(kind).or_else(|| {
                if with_text && *kind == Kind::String {
                    Some(Type::TEXT)
                } else {
                    None
                }
            })
        };
        let signature_error = |message: String| {
            let mut failure = unsupported("entry", message);
            failure.declaration = self.signature.clone().map(Box::new);
            remap(linked, failure)
        };
        if snapshots
            && self
                .slots
                .iter()
                .skip(1)
                .any(|kind| scalar_type(kind).is_none())
        {
            return Err(signature_error(
                "native snapshots require primitive scalar slots (Int, Bool, F32 or F64)".into(),
            ));
        }
        let empty = super::LinkedTypes::default();
        let types = linked
            .and_then(|linked| linked.linked_types.as_ref())
            .unwrap_or(&empty);
        let leaves = if with_sequence {
            aggregate::Leaves::Spans {
                tables: with_tables,
                rows: with_rows,
                values: with_values,
                host: host.is_some(),
            }
        } else {
            aggregate::Leaves::Plain
        };
        let layouts = layouts::Layouts::new(self, types, leaves);
        let shape_of = |kind: &Kind| {
            if with_sequence && sequence::is_span(kind, with_tables) {
                Ok(Shape::Leaf(sequence::BUFFER))
            } else {
                if with_sequence
                    && !with_rows
                    && matches!(kind, Kind::Seq(_) | Kind::Map(..) | Kind::Set(_))
                {
                    return Err(COLLECTIONS);
                }
                let shape = layouts.shape(kind)?;
                if matches!(profile, Profile::Sequence) && shape.types().contains(&Type::TEXT) {
                    return Err("native Seq Int lowering does not admit String values");
                }
                Ok(shape)
            }
        };
        // Masks are private words; they never cross the entry boundary.
        let boundary_shape = |kind: &Kind| {
            if with_sequence && !with_values && sequence::holds_mask(kind) {
                return Err(
                    "native collections require admitted flat Int layouts; Seq Bool masks are private to one kernel",
                );
            }
            shape_of(kind)
        };
        let mut input_shapes = self
            .inputs
            .iter()
            .map(|kind| {
                if aggregates {
                    return boundary_shape(kind).map_err(|why| {
                        signature_error(format!("native SSA input type {kind}: {why}"))
                    });
                }
                scalar_or_text(kind)
                    .map(Shape::Leaf)
                    .ok_or_else(|| {
                        signature_error(format!("native SSA does not support input type {kind}"))
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        if host.is_some() {
            input_shapes.push(effects::EffectPlan::hidden_input());
        }
        let (own, open) = own.unzip();
        let recursive = own.is_some_and(|own| own.function.recursive);
        if recursive {
            input_shapes.push(Shape::Leaf(Type::I64));
        }
        let mut outputs = self.output_kinds.iter();
        let results = if aggregates {
            self.result_layout
                .try_map(&mut |slot| -> Result<_, ExecutionFailure> {
                    let kind = outputs.next().expect("typed result layout leaf");
                    Ok((
                        *slot,
                        boundary_shape(kind).map_err(|why| {
                            signature_error(format!("native SSA result type {kind}: {why}"))
                        })?,
                    ))
                })?
        } else {
            let (Layout::Leaf(result), [output]) =
                (&self.result_layout, self.output_kinds.as_slice())
            else {
                return Err(signature_error(
                    "native SSA requires one scalar result".into(),
                ));
            };
            let ty = scalar_or_text(output).ok_or_else(|| {
                signature_error(format!("native SSA does not support result type {output}"))
            })?;
            Layout::Leaf((*result, Shape::Leaf(ty)))
        };
        let params: Vec<_> = input_shapes.iter().flat_map(Shape::types).collect();
        let input_modes = if let Some(own) = own {
            let mode = |(lane, ty): (usize, &Type)| match ty {
                Type::Buffer(_) if own.lent.contains(&lane) => Param::Read,
                Type::Buffer(_) => Param::Take(crate::native_ssa::storage::Owner::Unique),
                Type::Scalar(_) => Param::Scalar,
            };
            params.iter().enumerate().map(mode).collect()
        } else if let Some(cases) = owned_cases {
            aggregate::owned_parameters(&input_shapes, cases)
                .map_err(|why| signature_error(why.into()))?
        } else {
            params
                .iter()
                .map(|ty| {
                    if matches!(ty, Type::Buffer(_)) {
                        Param::Read
                    } else {
                        Param::Scalar
                    }
                })
                .collect()
        };
        let mut result_types = aggregate::result_types(&results);
        let publishes_sequence = with_sequence
            && result_types
                .iter()
                .any(|&ty| ty == sequence::BUFFER || with_rows && matches!(ty, Type::Buffer(_)));
        let span_results = publishes_sequence.then(|| result_types.clone());
        let aggregate_publication =
            if aggregates && !with_tables && result_types.contains(&Type::TEXT) {
                Some(
                    aggregate_publish::Publication::plan(&results)
                        .map_err(|why| signature_error(why.into()))?,
                )
            } else {
                None
            };
        if with_tables
            && !with_rows
            && result_types.contains(&Type::TEXT)
            && result_types != [Type::TEXT]
        {
            return Err(signature_error(
                "native table text publication requires one String result".into(),
            ));
        }
        let result_modes = if let Some(publication) = &aggregate_publication {
            publication.result_modes(result_types.len())
        } else {
            result_types
                .iter()
                .map(|&ty| {
                    if ty == Type::TEXT {
                        crate::native_ssa::text::OWNED_TEXT
                    } else if with_sequence && ty == sequence::BUFFER {
                        sequence::OWNED
                    } else if ty == Type::ROWS {
                        rows::OWNED
                    } else if ty == Type::BYTES {
                        crate::native_ssa::bytes::OWNED
                    } else {
                        ResultMode::Scalar
                    }
                })
                .collect()
        };
        result_types.resize(result_modes.len(), Type::BOOL);

        let mut module = Module {
            // Only the flat launcher runs general values.
            wide_failures: with_values,
            ..Module::default()
        };
        let name = linked
            .and_then(|source| source.entry_name.as_deref())
            .unwrap_or("entry");
        // Reserve the entry before any private runtime declarations.
        let reserved_entry = (with_text
            || with_sequence
            || snapshots
            || host.is_some()
            || !self.closures.is_empty())
        .then(|| module.declare(name, Signature::default()))
        .transpose()
        .map_err(invalid_ssa)?;
        let mut contracts = Contracts::new();
        let mut effects = std::collections::BTreeSet::new();
        let mut can_fail = false;
        let text = matches!(
            profile,
            Profile::Text | Profile::Aggregates | Profile::Tables
        )
        .then(|| text::Plan::new(self))
        .or_else(|| with_values.then(|| text::Plan::direct(self)));
        let entry_metadata = Metadata {
            origin: Some(module.add_origin(mapped_origin(
                linked,
                (!params.is_empty()).then_some(0),
                self.signature.clone(),
                vec![],
            ))),
            reason: None,
        };
        // No step holds the bytes lane of `None` as an `Option Bytes` result.
        let with_bytes = host.is_some()
            || with_values
                && (result_types.contains(&Type::BYTES)
                    || self.slots.iter().any(|kind| {
                        shape_of(kind).is_ok_and(|shape| shape.types().contains(&Type::BYTES))
                    }));
        let access = with_rows
            .then(|| {
                rows::Access::new(
                    &mut module,
                    &mut contracts,
                    &entry_metadata,
                    with_values,
                    with_bytes,
                )
            })
            .transpose()?;
        let result_checks = self
            .result_checks(
                &results,
                &input_shapes,
                &layouts,
                &entry_metadata,
                &mut module,
            )
            .map_err(|(why, internal)| {
                let mut failure = signature_error(why);
                if internal {
                    failure.class = crate::FailureClass::Diagnostic;
                }
                failure
            })?;
        // Inner clauses precede outer ones.
        let clauses: Vec<_> = self
            .steps
            .iter()
            .filter_map(|step| match &step.op {
                ScalarOp::Contract { predicate, .. } => Some((predicate.steps.clone(), step)),
                _ => None,
            })
            .collect();
        let joined = if with_values {
            let rows = |kind: &Kind| matches!(layouts.cell(kind), Some(sequence::Cell::Row(_)));
            parts::Joined::new(self, &layouts.readers, rows)
        } else {
            parts::Joined::default()
        };
        module.common_sites = module.failure_sites.len();
        // Only arithmetic on arrays of unknown lengths needs it.
        let lengths = elementwise::Lazy {
            plan: self,
            linked,
            table: std::cell::OnceCell::new(),
        };
        let mut helpers = if with_values {
            let inside = |index| clauses.iter().any(|(steps, _)| steps.contains(&index));
            array_calls::Helpers::compile(self, inside, &mut module, &mut contracts)
        } else {
            array_calls::Helpers::default()
        };
        if let (Some(_), Some(entry)) = (own, reserved_entry) {
            let signature = &mut module.functions[entry.0].signature;
            signature.params.clone_from(&params);
            signature.results.clone_from(&result_types);
        }
        let mut functions = if with_values {
            recursive_calls::Functions::compile(
                self,
                linked,
                own.zip(reserved_entry),
                &mut module,
                &mut contracts,
            )?
        } else {
            recursive_calls::Functions::default()
        };
        // Prepare every typed step, even in lazy regions unreachable at run time.
        let steps = self
            .steps
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let origin = mapped_origin(
                    linked,
                    Some(index + 1),
                    step.origin.clone(),
                    step.call.iter().cloned().collect(),
                );
                let first_site = module.failure_sites.len();
                let enclosing: Vec<_> = clauses
                    .iter()
                    .filter(|(predicate, _)| predicate.contains(&index))
                    .map(|(_, clause)| *clause)
                    .collect();
                let refuse = |why: &str| {
                    let mut failure = unsupported(
                        step.op.name(),
                        format!(
                            "native SSA does not support scalar operation '{}': {why}",
                            step.op.name()
                        ),
                    );
                    failure.declaration = step.origin.clone().map(Box::new);
                    failure.call = step.call.clone().map(Box::new);
                    remap(linked, failure)
                };
                if matches!(step.op, ScalarOp::Sum(super::Sum::Must)) && !with_values {
                    return Err(refuse("an error can be any value"));
                }
                if self.array_reads.contains(&index)
                    && !(with_values && matrices::lists_rows(self, step, index, &layouts))
                    && super::joined_operands(step, index, &self.slots)
                        .any(|(kind, id)| !values::shares_cells(&kind, &self.slots[id]))
                {
                    return Err(refuse(
                        "only a one-dimensional array can be read as a Seq here; a function that takes a Seq can get the rows of a matrix (bn-3qtj5)",
                    ));
                }
                // Outside the value profile, a nested value must be flattened.
                let nested = with_sequence
                    && sequence::is_nested(&self.slots[index + 1])
                    && (!with_values || sequence::flattens(self, index, &layouts));
                let concat = joined.parts.get(&index).cloned();
                let shape = if nested {
                    // Admitted below only as an eagerly flattened span.
                    Shape::Leaf(sequence::BUFFER)
                } else if let Some(parts) = &concat {
                    shape_of(parts.kind).map_err(refuse)?
                } else if with_values && super::counted::counted(self, &layouts.readers, index + 1) {
                    Shape::Leaf(Type::I64)
                } else if aggregates {
                    shape_of(&self.slots[index + 1]).map_err(refuse)?
                } else {
                    scalar_type(&self.slots[index + 1])
                        .or_else(|| scalar_or_text(&self.slots[index + 1]))
                        .map_or(Shape::Empty, Shape::Leaf)
                };
                // A literal of parts is stored as their concatenation instead.
                let rows_op = if with_rows && concat.is_none() {
                    rows::operation(
                        self,
                        step,
                        index,
                        &origin,
                        with_values,
                        &layouts,
                        joined.replaced.get(&index).copied(),
                        &mut module,
                        &mut contracts,
                    )?
                } else {
                    None
                };
                let table_op = if with_tables {
                    tables::operation(self, step, &origin, &mut module, &mut contracts)?
                } else {
                    None
                };
                // Loops over scalar state keep their narrower lowering.
                let general = |module: &mut Module, contracts: &mut Contracts| {
                    if !with_values {
                        return Ok(None);
                    }
                    if host.is_some_and(|host| host.is_given(index)) {
                        return Ok(Some(values::Operation::Given));
                    }
                    values::operation(
                        self, step, index, &origin, &shape_of, &layouts, &lengths, concat, module,
                        contracts,
                    )
                };
                let narrow_loop = matches!(&step.op, ScalarOp::Repeat(repeat)
                    if matches!(repeat.kind, Repetition::Fold | Repetition::Scan)
                        && repeat.state.is_some_and(|slot| self.slots[slot].unbounded()))
                    && !matrices::is_matrix(&self.slots[step.src])
                    && !sequence::arguments_inside_step(self, step);
                let value_op = if rows_op.is_none() && table_op.is_none() && !narrow_loop {
                    general(&mut module, &mut contracts)?
                } else {
                    None
                };
                let seq_op = if with_sequence
                    && table_op.is_none()
                    && rows_op.is_none()
                    && value_op.is_none()
                {
                    sequence::operation(
                        self,
                        step,
                        index,
                        &origin,
                        with_rows,
                        &layouts,
                        &mut module,
                        &mut contracts,
                    )?
                } else {
                    None
                };
                let value_nested = matches!(value_op, Some(values::Operation::Concat(_)));
                if nested
                    && !value_nested
                    && !matches!(
                        seq_op,
                        Some(sequence::Operation::Flatten(_) | sequence::Operation::Alias)
                    )
                {
                    return Err(refuse(sequence::NESTED));
                }
                let mut join = None;
                if with_sequence {
                    let owned = |shape: &Shape| {
                        shape.has_span() || with_rows && rows::owned(shape)
                    };
                    let conditional =
                        matches!(step.op, ScalarOp::Select { .. } | ScalarOp::Match(_))
                            || with_values && values::joins(&step.op);
                    let state = match &value_op {
                        Some(values::Operation::Repeat(repeat)) => repeat.state,
                        _ => None,
                    };
                    let owned_state = state
                        .map(|(slot, _)| shape_of(&self.slots[slot]))
                        .transpose()
                        .map_err(refuse)?
                        .is_some_and(|shape| owned(&shape));
                    let copies = with_values
                        && (matches!(rows_op, Some(rows::Operation::Change { .. }))
                            || matches!(
                                value_op,
                                Some(
                                    values::Operation::Concat(_)
                                        | values::Operation::Bytes(
                                            byte_values::Operation::PushChunk { .. }
                                        )
                                )
                            ));
                    if copies || conditional && (owned(&shape) || owned_state) {
                        join = Some(sequence::Publication::new(
                            &mut module,
                            &mut contracts,
                            step.op.name(),
                            origin.clone(),
                            access,
                        )?);
                    }
                    let exits = match &step.op {
                        _ if with_values => false,
                        ScalarOp::Boundary(_) => owned(&shape),
                        ScalarOp::Sum(super::Sum::Propagate | super::Sum::GetOr(_)) => {
                            publishes_sequence
                                || owned(&shape)
                                || owned(&shape_of(&self.slots[step.src]).map_err(refuse)?)
                        }
                        _ => false,
                    };
                    if exits {
                        return Err(refuse(
                            "native collection owners cannot cross an early Result exit or a fallback selection",
                        ));
                    }
                }
                let op = if joined.unused.contains(&index) {
                    Operation::Text(text::Operation::Elided)
                } else if let Some(op) = rows_op {
                    Operation::Rows(op)
                } else if let Some(op) = value_op {
                    Operation::Value(op)
                } else if let Some(op) = table_op {
                    Operation::Table(op)
                } else if let Some(op) = seq_op {
                    Operation::Sequence(op)
                } else if let Some(op) = host
                    .map(|_| {
                        concurrency::operation(
                            self, step, index, &origin, &layouts, access, &mut module,
                            &mut contracts,
                        )
                    })
                    .transpose()?
                    .flatten()
                {
                    if !enclosing.is_empty() {
                        return Err(refuse("a contract predicate must be pure"));
                    }
                    Operation::Task(op.map_err(refuse)?)
                } else if let Some(op) = host
                    .map(|host| host.operation(index, &origin, &mut module, &mut contracts))
                    .transpose()?
                    .flatten()
                {
                    if !enclosing.is_empty() && !op.is_pure() {
                        return Err(refuse("a contract predicate must be pure"));
                    }
                    Operation::Effect(op)
                } else if let ScalarOp::Contract { predicate, result } = &step.op {
                    Operation::Contract {
                        predicate,
                        postcondition: result.is_some(),
                    }
                } else if let Some(op) = text
                    .as_ref()
                    .filter(|_| !aggregates || matches!(step.op, ScalarOp::Text(..)))
                    .map(|text| text.operation(index, step, &origin, &mut module, &mut contracts))
                    .transpose()?
                    .flatten()
                {
                    if aggregates && !matches!(op, text::Operation::Call(call) if !call.tagged) {
                        return Err(refuse(
                            "aggregate UTF-8 requires a scalar or borrowed String operation",
                        ));
                    }
                    Operation::Text(op)
                } else if let ScalarOp::ArrayCall(callee, args) = &step.op {
                    let argument = &self.slots[args[0]];
                    if !with_values {
                        return Err(refuse("this kind of native build has no calls of array helpers"));
                    }
                    let known = helpers.get(callee).filter(|_| enclosing.is_empty());
                    let helper = match known {
                        Some(helper) => helper?,
                        None => helpers.body(argument, callee, &mut module, &mut contracts)?,
                    };
                    let call = array_calls::Call::new(
                        &helper,
                        callee,
                        argument,
                        &layouts,
                        linked,
                        step,
                        args,
                        &mut module,
                    )?;
                    Operation::ArrayCall(call)
                } else if let ScalarOp::Recurse(callee, _) = &step.op && with_values {
                    if !enclosing.is_empty() {
                        return Err(refuse(if callee.function().recursive {
                            "native builds cannot call a recursive function in a contract yet (bn-592ew)"
                        } else {
                            "native builds cannot call a function in a contract yet that is compiled once because the program is too large with every call expanded (bn-19tya)"
                        }));
                    }
                    if host.is_some_and(|host| host.metered) {
                        return Err(refuse("native builds cannot count the steps of a recursive function"));
                    }
                    let call = functions.call(
                        self,
                        step,
                        index,
                        recursive,
                        &layouts,
                        linked,
                        &origin,
                        access,
                        &mut module,
                        &mut contracts,
                    );
                    let call = call.map_err(|mut failure| {
                        // A refusal inside the function has a place there.
                        if failure.declaration.is_none() {
                            failure.declaration = step.origin.clone().map(Box::new);
                            failure.call = step.call.clone().map(Box::new);
                            failure = remap(linked, failure);
                        }
                        failure
                    })?;
                    Operation::Recurse(call)
                } else {
                    self.native_step(index, step, with_text, aggregates, with_rows)
                        .map_err(refuse)?
                };
                // The callers of a recursive function compare its result.
                let returned = recursive && index == self.return_step();
                let op = match op {
                    Operation::Value(values::Operation::Checked(_)) if returned => {
                        Operation::Value(values::Operation::Checked(vec![]))
                    }
                    op => op,
                };
                let checks = self
                    .step_checks(index, &op, &origin, &shape_of, &layouts, &mut module)
                    .map(|checks| if returned { vec![] } else { checks })
                    .map_err(|why| {
                        let mut failure = refuse(why);
                        if with_values && extents::internal(why) {
                            failure.class = crate::FailureClass::Diagnostic;
                        }
                        failure
                    })?;
                let boxes = match &step.op {
                    ScalarOp::Construct(..) => matches!(shape, Shape::Boxed(_)),
                    ScalarOp::Match(_) | ScalarOp::MatchProject(_) if with_values => {
                        shape_of(&self.slots[step.src])
                            .is_ok_and(|shape| shape.boxes().contains(&true))
                    }
                    _ => false,
                };
                let boxed = if boxes {
                    let mut site = |class, message| {
                        let name = step.op.name();
                        sequence::site(&mut module, &origin, class, name, Some(message))
                    };
                    Some([
                        site(crate::FailureClass::HostAbort, sequence::REFUSED)?,
                        site(crate::FailureClass::Diagnostic, sequence::INVALID_CURSOR)?,
                    ])
                } else {
                    None
                };
                let origin = module.add_origin(origin);
                let meter = host
                    .filter(|host| host.metered)
                    .map(|_| effects::EffectPlan::meter(&mut module, &mut contracts, origin))
                    .transpose()?;
                let mut site = |message: &str| {
                    module
                        .add_failure_site(FailureSite {
                            class: step.op.failure_class(),
                            operation: step.op.name().into(),
                            message: Some(message.into()),
                            origin: Some(origin),
                        })
                        .map_err(invalid_ssa)
                };
                let (failure, divide_by_zero) = op.failures();
                can_fail |= failure.is_some() || divide_by_zero.is_some();
                let failure = failure.map(&mut site).transpose()?;
                let divide_by_zero = divide_by_zero.map(&mut site).transpose()?;
                if let (Some(site), Some(beyond)) = (failure, op.beyond()) {
                    let class = &mut module.failure_sites[site.0].class;
                    *class = beyond.class(*class);
                }
                if let (Some(site), &Operation::Contract { postcondition, .. }) = (failure, &op) {
                    module.failure_sites[site.0].class = if postcondition {
                        crate::FailureClass::Postcondition
                    } else {
                        crate::FailureClass::Precondition
                    };
                }
                if !enclosing.is_empty() {
                    classify_predicate_sites(linked, &enclosing, first_site, &mut module);
                }
                Ok(Prepared {
                    op,
                    meter,
                    shape,
                    join,
                    metadata: Metadata {
                        origin: Some(origin),
                        reason: None,
                    },
                    sites: first_site..module.failure_sites.len(),
                    checks,
                    failure,
                    divide_by_zero,
                    boxed,
                })
            })
            .collect::<Result<Vec<_>, ExecutionFailure>>()?;
        module.boxed_members = layouts.members.get();
        let layouts = layouts
            .finish()
            .ok_or_else(|| signature_error("a row layout exceeds the descriptor limits".into()))?;
        module.shared_rows = layouts.shared;
        let uses_text = params.contains(&Type::TEXT)
            || result_types.contains(&Type::TEXT)
            || steps
                .iter()
                .any(|step| matches!(step.op, Operation::Text(_)));
        // Sequence profiles lower closures inline, where captured loans and
        // owners stay ordinary SSA values carried by each ordered loop.
        if !with_sequence {
            aggregate_calls::check_environments(self, &steps, &input_shapes)
                .map_err(|failure| remap(linked, failure))?;
        }
        // Keep instrumented bodies expanded for snapshots and source-step metering.
        let calls = if !uses_text && !with_sequence && !snapshots && host.is_none()
        {
            aggregate_calls::outline(
                self,
                &steps,
                &input_shapes,
                &mut module,
                &mut contracts,
                aggregates,
            )
            .map_err(|failure| remap(linked, failure))?
        } else {
            Default::default()
        };
        let publication = (aggregate_publication.is_some()
            || !with_rows && result_types == [Type::TEXT])
        .then(|| text::Publication::new(&mut module, &mut contracts, &entry_metadata))
        .transpose()?;
        let sequence_publication = publishes_sequence
            .then(|| {
                let origin = entry_metadata.origin.expect("entry origin");
                let origin = module.origins[origin.0].clone();
                sequence::Publication::new(
                    &mut module,
                    &mut contracts,
                    "sequence result",
                    origin,
                    access,
                )
            })
            .transpose()?;
        let fills_span = steps
            .iter()
            .any(|step| matches!(step.op, Operation::Sequence(op) if op.fills_span()));
        let has_sequence_allocation =
            publishes_sequence || fills_span || steps.iter().any(|step| step.join.is_some());
        let has_taken = input_modes
            .iter()
            .any(|mode| matches!(mode, Param::Take(_)));
        let has_owned_text_operation = steps.iter().any(|step| {
            matches!(step.op, Operation::Text(text::Operation::Call(call)) if call.allocation.is_some())
        });
        let mut releases: Vec<_> = publication.iter().map(|copy| copy.release).collect();
        if let Some(access) = access {
            releases.extend(access.releases(&mut module, &mut contracts)?);
            releases.extend(&helpers.releases);
            for &release in &functions.open.releases {
                if !releases.contains(&release) {
                    releases.push(release);
                }
            }
        } else if has_sequence_allocation {
            releases.push(sequence::declare(
                sequence::Helper::Release,
                &mut module,
                &mut contracts,
            )?);
        }
        if (has_taken || has_owned_text_operation) && publication.is_none() && !with_rows {
            releases.push(
                crate::native_ssa::text::Helper::Release
                    .declare(&mut module, &mut contracts)
                    .map_err(invalid_ssa)?,
            );
        }
        let owned_tags = owned_cases.unwrap_or_default();
        let tag_failure = if owned_tags.is_empty() {
            None
        } else {
            Some(
                module
                    .add_failure_site(FailureSite {
                        class: crate::FailureClass::Precondition,
                        operation: "aggregate input".into(),
                        message: Some(
                            "owned aggregate input tag does not match its specialization".into(),
                        ),
                        origin: entry_metadata.origin,
                    })
                    .map_err(invalid_ssa)?,
            )
        };
        let collectors = snapshots
            .then(|| {
                crate::native_ssa::snapshot::Collectors::declare(
                    &mut module,
                    params
                        .first()
                        .copied()
                        .into_iter()
                        .chain(self.slots.iter().skip(1).filter_map(scalar_type)),
                )
            })
            .transpose()
            .map_err(invalid_ssa)?;
        if collectors.is_some() {
            effects.insert(crate::native_ssa::Effect::Host);
        }
        if with_text || uses_text || with_sequence || host.is_some() {
            effects.extend(
                module
                    .functions
                    .iter()
                    .flat_map(|f| f.signature.effects.iter().copied()),
            );
            can_fail |= !module.failure_sites.is_empty();
        }
        if fills_span {
            effects.insert(crate::native_ssa::Effect::WriteMemory);
        }
        if steps.iter().any(|step| {
            matches!(
                step.op,
                Operation::Sequence(op) if op.reads_span()
            )
        }) {
            effects.insert(crate::native_ssa::Effect::ReadMemory);
        }
        if own.is_some() {
            // Those that call each other have to have the same.
            effects.extend(recursive_calls::EFFECTS);
        }
        let signature = Signature {
            params,
            results: result_types,
            effects,
            can_fail: can_fail || !calls.is_empty(),
        };
        let entry = if let Some(id) = reserved_entry {
            module.functions[id.0].signature = signature;
            id
        } else {
            module.declare(name, signature).map_err(invalid_ssa)?
        };
        let uses = with_values.then(|| {
            let shape = |slot| match slot {
                // A program without parameters has no argument.
                0 if input_shapes.is_empty() => &Shape::Empty,
                slot => lower::Lowering::slot_shape(&input_shapes, &steps, slot),
            };
            let mut slots = Vec::new();
            let _: Result<_, std::convert::Infallible> = self.result_layout.try_map(&mut |&slot| {
                slots.push(slot);
                Ok(())
            });
            uses::Uses::new(self, &shape, &slots, joined.items())
        });
        // Snapshots and metering follow each source step.
        let entry_effects = module.functions[entry.0].signature.effects.clone();
        let sharing = match (&uses, access) {
            // The sites of a recursive function all belong to it (bn-592ew).
            (Some(uses), Some(access))
                if !snapshots && !host.is_some_and(|host| host.metered) && own.is_none() =>
            {
                Some(shared::Context {
                    plan: self,
                    steps: &steps,
                    inputs: &input_shapes,
                    uses,
                    joined: &joined,
                    access,
                    layouts: &layouts,
                    effects: &entry_effects,
                    types: linked.and_then(|linked| linked.linked_types.as_ref()),
                })
            }
            _ => None,
        };
        let mut shared = match &sharing {
            Some(context) => context.share(&mut module, &mut contracts),
            None => Ok(Default::default()),
        }
        .map_err(invalid_ssa)?;
        let mut scope_ends = cleanup::ScopeEnds::new();
        let mut written = Default::default();
        let mut passed = Default::default();
        module
            .define(entry, entry_metadata.clone(), |builder| {
                let start = builder.entry();
                let taken = builder
                    .params(start)?
                    .iter()
                    .zip(&input_modes)
                    .filter_map(|(&value, mode)| matches!(mode, Param::Take(_)).then_some(value))
                    .collect::<std::collections::BTreeSet<_>>();
                let mut lowering = lower::Lowering::new(
                    self,
                    &steps,
                    &input_shapes,
                    &calls,
                    builder.params(start)?,
                );
                if let Some(access) = access {
                    lowering.enable_rows(access, &layouts, &contracts, uses.as_ref());
                }
                lowering.enable_shared(&shared.calls);
                if own.is_some() {
                    lowering.take_arguments(builder, &taken);
                }
                lowering.check_results(&result_checks);
                if let Some(collectors) = &collectors {
                    lowering.enable_snapshots(builder, start, collectors, &entry_metadata)?;
                }
                let start = if let Some(site) = tag_failure {
                    lower::check_input_tags(builder, start, owned_tags, site, &entry_metadata)?
                } else {
                    start
                };
                let metadata = results
                    .leaf()
                    .and_then(|(id, _)| id.checked_sub(1))
                    .map_or_else(
                        || entry_metadata.clone(),
                        |index| steps[index].metadata.clone(),
                    );
                lowering.function(
                    builder,
                    start,
                    0..steps.len(),
                    &results,
                    metadata,
                    aggregates,
                    sequence_publication
                        .zip(span_results.as_deref())
                        .map(|(copy, types)| lower::Publication::Sequence(copy, types))
                        .or_else(|| {
                            publication.map(|copy| match &aggregate_publication {
                                Some(plan) => lower::Publication::Aggregate(copy, plan, &taken),
                                None => lower::Publication::Text(copy),
                            })
                        }),
                )?;
                scope_ends = lowering.scope_ends();
                passed = lowering.passed();
                written = lowering.written();
                Ok(())
            })
            .map_err(invalid_ssa)?;
        let tasks = steps.iter().flat_map(|step| {
            let bodies = match &step.op {
                Operation::Task(op) => op.bodies(),
                _ => &[],
            };
            bodies.iter().map(move |body| (step, body))
        });
        for (_, body) in tasks.clone() {
            let lanes = |slot| lower::Lowering::slot_shape(&input_shapes, &steps, slot).types();
            if let Some(why) = concurrency::mismatch(body, &layouts, lanes) {
                return Err(signature_error(why.into()));
            }
            let (signature, contract) =
                concurrency::signature(&module.functions[entry.0].signature.effects);
            module.functions[body.function.0].signature = signature;
            contracts.insert(body.function, contract);
        }
        for (step, body) in tasks {
            module
                .define(body.function, step.metadata.clone(), |builder| {
                    let context = builder.params(builder.entry())?[0];
                    let mut lowering =
                        lower::Lowering::task(self, &steps, &input_shapes, &calls, context);
                    if let Some(access) = access {
                        lowering.enable_rows(access, &layouts, &contracts, uses.as_ref());
                    }
                    lowering.enable_shared(&shared.calls);
                    lowering.task_body(builder, body, &step.metadata)?;
                    scope_ends.append(&mut lowering.scope_ends());
                    written.1.append(&mut lowering.written().1);
                    Ok(())
                })
                .map_err(invalid_ssa)?;
        }
        written.1.append(&mut shared.checked);
        scope_ends.append(&mut shared.scope_ends);
        scope_ends.append(&mut helpers.ends);
        scope_ends.append(&mut functions.open.ends);
        shared.prune(&mut module, &mut contracts, &mut scope_ends);
        if !functions.named.is_empty() {
            let named = |site: SiteId| functions.named.iter().any(|named| named.contains(&site.0));
            crate::native_ssa::join::name_sites(&mut module, named);
        }
        let body = module.functions[entry.0].body.as_ref();
        // Nothing above may have skipped a comparison that a step or the entry
        // needs.
        let (compared, checked) = &written;
        let returns = body.map_or(0, |body| {
            let terms = body.blocks.iter().filter_map(|block| block.exit.as_ref());
            terms
                .filter(|exit| matches!(exit.term, crate::native_ssa::Terminator::Return(_)))
                .count()
        });
        if !result_checks.is_empty() && *compared != returns
            || (0..steps.len()).any(|at| !steps[at].checks.is_empty() && !checked.contains(&at))
        {
            let mut failure = signature_error(extents::forgotten().into());
            failure.class = crate::FailureClass::Diagnostic;
            return Err(failure);
        }
        let mut bodies = module.functions.iter().filter_map(|f| f.body.as_ref());
        if let Some(refusal) = bodies.find_map(|body| cleanup::too_large(body.blocks.len())) {
            return Err(signature_error(refusal));
        }
        if let Some(open) = open {
            let contract = Contract {
                params: input_modes,
                results: result_modes,
            };
            contracts.insert(entry, contract);
            *open = recursive_calls::Open::new(releases, scope_ends, passed);
            return Ok((module, entry, contracts));
        }
        if aggregates || with_text || !calls.is_empty() {
            contracts.insert(
                entry,
                Contract {
                    params: input_modes,
                    results: result_modes,
                },
            );
            if !releases.is_empty() {
                module = cleanup::insert(
                    module.verify().map_err(invalid_ssa)?,
                    &contracts,
                    &releases,
                    &scope_ends,
                )
                .map_err(|error| match error {
                    cleanup::LowerError::Storage(error)
                        if error.kind == StorageProblem::TooManyLiveOwners =>
                    {
                        signature_error(cleanup::TOO_MANY_LIVE.into())
                    }
                    // The verifier decides which owner flows are admitted.
                    cleanup::LowerError::Storage(error) if with_sequence => {
                        signature_error(format!(
                            "native collection ownership is outside the admitted storage profile: {error}"
                        ))
                    }
                    error => text::storage_failure(error),
                })?;
            } else {
                module
                    .verify()
                    .map_err(invalid_ssa)?
                    .verify_storage(&contracts)
                    .map_err(text::invalid_storage)?;
            }
        }
        branches::simplify(&mut module);
        direct::simplify(&mut module, &mut contracts).map_err(invalid_ssa)?;
        merges::simplify(&mut module).map_err(invalid_ssa)?;
        if crate::native_ssa::groups::settle(&mut module).is_some() {
            let mut failure = unsupported("recursive call", recursive_calls::STRAY);
            failure.declaration = self.signature.clone().map(Box::new);
            return Err(remap(linked, failure));
        }
        Ok((module, entry, contracts))
    }

    /// The lanes of the arguments and of the result, if this is the plan of a
    /// recursive function. Its lowering has to find the same.
    fn recursive_lanes(
        &self,
        linked: Option<&Linked>,
    ) -> Result<[Vec<Type>; 2], &'static str> {
        let empty = super::LinkedTypes::default();
        let types = linked.and_then(|linked| linked.linked_types.as_ref());
        let leaves = aggregate::Leaves::Spans {
            tables: true,
            rows: true,
            values: true,
            host: false,
        };
        let layouts = layouts::Layouts::new(self, types.unwrap_or(&empty), leaves);
        let lanes = |kinds: &[Kind]| {
            let mut lanes = Vec::new();
            for kind in kinds {
                if sequence::is_span(kind, true) {
                    lanes.push(sequence::BUFFER);
                } else {
                    lanes.extend(layouts.shape(kind)?.types());
                }
            }
            Ok::<_, &'static str>(lanes)
        };
        Ok([lanes(&self.inputs)?, lanes(&self.output_kinds)?])
    }

    /// What the entry compares after its body: every extent that its declared
    /// result fixes or names, output by output.
    fn result_checks(
        &self,
        results: &Layout<(usize, aggregate::Shape)>,
        inputs: &[aggregate::Shape],
        layouts: &layouts::Layouts<'_>,
        metadata: &Metadata,
        module: &mut Module,
    ) -> Result<Vec<extents::Check>, (String, bool)> {
        let refuse = |why: &str| (why.to_owned(), extents::internal(why));
        let (named, names) = self.named_extents(inputs).map_err(|why| (why, false))?;
        let mut outputs = Vec::new();
        let _: Result<_, std::convert::Infallible> = results.try_map(&mut |(slot, shape)| {
            outputs.push((*slot, shape.clone()));
            Ok(())
        });
        let mut checks = Vec::new();
        let mut first = 0;
        for (at, (slot, shape)) in outputs.iter().enumerate() {
            let (name, published) = &self.outputs[at];
            let mut parts = extents::settle(
                layouts,
                &self.output_kinds[at],
                &self.slots[*slot],
                shape,
                named.get(at).unwrap_or(&names),
            )
            .map_err(refuse)?;
            if !parts.is_empty() {
                if published != slot {
                    return Err(refuse(extents::REFUSED));
                }
                for part in &mut parts {
                    part.lane += first;
                    part.when.iter_mut().for_each(|(tag, _)| *tag += first);
                }
                let mut site = |class, operation: &str, message: String| {
                    module
                        .add_failure_site(FailureSite {
                            class,
                            operation: operation.into(),
                            message: Some(message),
                            origin: metadata.origin,
                        })
                        .map_err(|error| (error.to_string(), true))
                };
                extents::add_sites(&mut parts, &mut |message| {
                    let class = crate::FailureClass::Postcondition;
                    site(class, "result", format!("{name}: {message}"))
                })?;
                checks.push(extents::Check {
                    slot: None,
                    stop: false,
                    parts,
                    mismatch: site(
                        crate::FailureClass::Postcondition,
                        "result",
                        format!("{name}: {}", extents::SHAPE),
                    )?,
                    invalid: site(
                        crate::FailureClass::Diagnostic,
                        "result",
                        sequence::INVALID_CURSOR.into(),
                    )?,
                });
            }
            first += shape.width();
        }
        Ok(checks)
    }

    /// The named extents of each output, bound to the lengths of the inputs,
    /// and no names.
    fn named_extents(
        &self,
        inputs: &[aggregate::Shape],
    ) -> Result<(Vec<extents::Names>, extents::Names), String> {
        let none = extents::Names::new();
        let Some(signature) = &self.extent_signature else {
            return Ok((vec![], none));
        };
        let mut bound = std::collections::BTreeMap::new();
        for (argument, names) in signature.input_names().into_iter().enumerate() {
            for NamedExtent {
                path,
                axis,
                rank,
                name,
            } in names
            {
                let mut shape = &inputs[argument];
                let mut lane = 0;
                for field in path {
                    let (inner, range) = shape.field(field);
                    lane += range.start;
                    shape = inner;
                }
                let extent = if rank == 1 {
                    extents::Extent::Input { argument, lane }
                } else {
                    // The words follow the cells.
                    let lane = lane + 1 + axis;
                    extents::Extent::Word { argument, lane }
                };
                // The launcher has compared the others with the first.
                bound.entry(name).or_insert(extent);
            }
        }
        let outputs = signature
            .result_names(&self.result_layout)
            .into_iter()
            .map(|names| {
                names
                    .into_iter()
                    .map(
                        |NamedExtent {
                             path, axis, name, ..
                         }| {
                            let extent = bound.get(&name).copied();
                            let extent = extent.ok_or_else(|| extents::REFUSED.to_owned())?;
                            Ok(((path, axis), extent))
                        },
                    )
                    .collect::<Result<_, String>>()
            })
            .collect::<Result<_, _>>()?;
        Ok((outputs, none))
    }

    /// What a step compares before its own work, or a loop after each run of
    /// its body. An operation with a check of its own has to cover every
    /// extent, and any other must have none left.
    fn step_checks(
        &self,
        index: usize,
        op: &Operation<'_>,
        origin: &Origin,
        shape_of: &dyn Fn(&Kind) -> Result<aggregate::Shape, &'static str>,
        layouts: &layouts::Layouts<'_>,
        module: &mut Module,
    ) -> Result<Vec<extents::Check>, &'static str> {
        let step = &self.steps[index];
        if extents::overclaims(self, index) {
            return Err(extents::UNCOMPARED);
        }
        let none = extents::Names::new();
        let mut checks = Vec::new();
        let repeats = matches!(op, Operation::Value(values::Operation::Repeat(_)));
        for demand in extents::demands(self, index) {
            if !demand.expected.has_shape() {
                continue;
            }
            // A loop compares its next state in the lanes of its state.
            let shape = shape_of(if repeats {
                &demand.expected
            } else {
                demand.actual
            })?;
            let parts = extents::settle(layouts, &demand.expected, demand.actual, &shape, &none)?;
            if !parts.is_empty() {
                checks.push((demand, parts));
            }
        }
        let before = matches!(
            step.op,
            ScalarOp::ToSeq
                | ScalarOp::Collection(_)
                | ScalarOp::Text(super::TextOp::Table(_), _)
                | ScalarOp::Channel(crate::modules::ChannelOp::Send, _)
        );
        match op {
            Operation::Value(values::Operation::Checked(own)) if own.len() == checks.len() => {
                return Ok(vec![]);
            }
            _ if checks.is_empty() => return Ok(vec![]),
            // A list without its own checks leaves all of them to these.
            Operation::Value(values::Operation::Checked(own)) if own.is_empty() => {}
            _ if before || repeats => {}
            _ => return Err(extents::forgotten()),
        }
        let name = step.op.name();
        let mut site = |class, message: &str| {
            sequence::site(module, origin, class, name, Some(message))
                .map_err(|_| extents::forgotten())
        };
        let class = match step.op {
            ScalarOp::Repeat(_) | ScalarOp::Channel(..) => crate::FailureClass::Precondition,
            ScalarOp::TryFold { .. } => crate::FailureClass::Postcondition,
            _ => step.op.failure_class(),
        };
        let mut mismatches = Vec::new();
        for (demand, parts) in &mut checks {
            extents::add_sites(parts, &mut |message| match demand.field {
                None => site(class, &message),
                Some(field) => site(class, &format!("field {field}: {message}")),
            })?;
            let known = mismatches.last().copied();
            mismatches.push(match (demand.field, known) {
                (None, Some(known)) => known,
                (None, None) => site(class, extents::SHAPE)?,
                (Some(field), _) => site(class, &format!("field {field}: {}", extents::SHAPE))?,
            });
        }
        let invalid = site(crate::FailureClass::Diagnostic, sequence::INVALID_CURSOR)?;
        Ok(checks
            .into_iter()
            .zip(mismatches)
            .map(|((demand, parts), mismatch)| extents::Check {
                slot: Some(demand.slot),
                stop: demand.stop,
                parts,
                mismatch,
                invalid,
            })
            .collect())
    }

    fn native_step<'a>(
        &self,
        index: usize,
        step: &'a Step,
        with_text: bool,
        aggregates: bool,
        with_rows: bool,
    ) -> Result<Operation<'a>, &'static str> {
        let source = &self.slots[step.src];
        let kind = &self.slots[index + 1];
        let result = || scalar_type(kind).ok_or("result is not a native scalar");
        Ok(match &step.op {
            ScalarOp::Match(branch)
                if aggregates && branch.arms.last().is_some_and(|arm| arm.guarded) =>
            {
                return Err("native aggregate match requires an unguarded final arm");
            }
            ScalarOp::Argument(index) => Operation::Argument(*index),
            ScalarOp::Constant(Scalar::Int(value), _) => {
                let value = value.word_or_error();
                Operation::Constant(Constant::I64(
                    value.map_err(|_| crate::composite::beyond::INT_LIMIT)?,
                ))
            }
            ScalarOp::Constant(Scalar::String(text), _) if with_rows => Operation::Literal(text),
            ScalarOp::Constant(Scalar::Bytes(bytes), _) if with_rows => {
                Operation::BytesLiteral(bytes)
            }
            ScalarOp::Constant(Scalar::Rune(rune), _) if with_rows => {
                Operation::Constant(Constant::I64(u32::from(*rune).into()))
            }
            ScalarOp::Constant(Scalar::Bool(value), _) => {
                Operation::Constant(Constant::Bool(*value))
            }
            ScalarOp::Constant(Scalar::Real(value), _) => {
                Operation::Constant(Constant::F64(value.to_bits()))
            }
            ScalarOp::Constant(Scalar::F32(value), _) => {
                Operation::Constant(Constant::F32(value.to_bits()))
            }
            ScalarOp::Constant(Scalar::Unit, _)
            | ScalarOp::Product(..)
            | ScalarOp::Field(_)
            | ScalarOp::MatchProject(_)
            | ScalarOp::Construct(..)
            | ScalarOp::RecordUpdate(_)
            | ScalarOp::Sum(_)
            | ScalarOp::Boundary(_)
            | ScalarOp::Match(_)
                if aggregates =>
            {
                Operation::Aggregate
            }
            ScalarOp::Ascribe(..) if aggregates && kind.accepts(source) => Operation::Aggregate,
            ScalarOp::ToSeq if aggregates => Operation::Aggregate,
            ScalarOp::ToSeq => Operation::Alias,
            ScalarOp::Text(super::TextOp::IsOk, _) if aggregates => Operation::Aggregate,
            ScalarOp::Ascribe(..)
                if (plain_type(kind).is_some() && scalar_type(source) == plain_type(kind))
                    || (with_text && *kind == Kind::String && *source == Kind::String) =>
            {
                Operation::Alias
            }
            ScalarOp::Unary(Unary::Neg) => Operation::Negate(result()?, kind.beyond()),
            ScalarOp::Unary(Unary::Not) => Operation::Not,
            ScalarOp::Unary(Unary::ToReal) if source.whole() => Operation::I64ToF64,
            ScalarOp::Unary(Unary::ToReal) if *source == Kind::Real => Operation::Alias,
            ScalarOp::Unary(Unary::ToReal) if *source == Kind::F32 => Operation::F32ToF64,
            ScalarOp::Unary(Unary::ToF32) if source.whole() => Operation::I64ToF32,
            ScalarOp::Unary(Unary::ToF32) if *source == Kind::F32 => Operation::Alias,
            ScalarOp::Unary(Unary::ToF32) if *source == Kind::Real => Operation::F64ToF32,
            ScalarOp::Unary(Unary::ToInt | Unary::ToI64) if source.whole() => Operation::Alias,
            ScalarOp::Host(HostOp::Time(op), args) if aggregates => {
                let second = Nanoseconds::Slot(args[0].unwrap_or_default());
                match op {
                    // Every time is stored as its nanoseconds.
                    TimeOp::FromUnixNanoseconds
                    | TimeOp::UnixNanoseconds
                    | TimeOp::Nanoseconds
                    | TimeOp::AsNanoseconds => Operation::Alias,
                    TimeOp::Milliseconds => {
                        Operation::Nanoseconds(Math::Mul, Nanoseconds::Unit(1_000_000))
                    }
                    TimeOp::Seconds => {
                        Operation::Nanoseconds(Math::Mul, Nanoseconds::Unit(1_000_000_000))
                    }
                    TimeOp::AddDuration | TimeOp::After => {
                        Operation::Nanoseconds(Math::Add, second)
                    }
                    TimeOp::SubtractDuration | TimeOp::Since => {
                        Operation::Nanoseconds(Math::Sub, second)
                    }
                    // A packaged program has one monotonic clock, so two
                    // instants always belong to the same one.
                    TimeOp::Reached => Operation::Binary {
                        rhs: args[0].expect("a deadline"),
                        op: BinaryOp::Compare(Compare::Ge),
                    },
                    TimeOp::FormatTimestamp
                    | TimeOp::MonotonicNow
                    | TimeOp::WallNow
                    | TimeOp::Sleep
                    | TimeOp::SleepUntil => {
                        return Err("operation is outside the native scalar subset");
                    }
                }
            }
            // Both kinds of name have the same text form.
            ScalarOp::Host(HostOp::Process(ProcessOp::PathFromNative), _) if aggregates => {
                Operation::Alias
            }
            ScalarOp::Unary(Unary::ToInt | Unary::ToI64)
                if matches!(source, Kind::Real | Kind::F32) =>
            {
                Operation::FloatToI64
            }
            ScalarOp::Unary(Unary::Sqrt) if matches!(source, Kind::Real | Kind::F32) => {
                Operation::Sqrt
            }
            ScalarOp::Binary(op, rhs) => {
                let types = [source, &self.slots[*rhs]].map(|kind| match kind {
                    Kind::Rune | Kind::Timestamp | Kind::Duration | Kind::Instant
                        if with_rows && *source == self.slots[*rhs] =>
                    {
                        Some(Type::I64)
                    }
                    kind => scalar_type(kind),
                });
                if let Some(cmp) = comparison(*op) {
                    if types[0].is_none() || types[0] != types[1] {
                        return Err("comparison needs two native scalars of the same type");
                    }
                    Operation::Binary {
                        rhs: *rhs,
                        op: BinaryOp::Compare(cmp),
                    }
                } else {
                    let math = match op {
                        Binary::Add => Math::Add,
                        Binary::Sub => Math::Sub,
                        Binary::Mul => Math::Mul,
                        Binary::Div | Binary::Quotient => Math::Div,
                        _ => return Err("operation is outside the native scalar subset"),
                    };
                    let ty = result()?;
                    let promote =
                        types.map(|operand| ty != Type::I64 && operand == Some(Type::I64));
                    let op = if ty == Type::F64 && types == [Some(Type::I64); 2] {
                        BinaryOp::Quotient {
                            small: [step.src, *rhs].map(|slot| self.small(slot)),
                        }
                    } else {
                        BinaryOp::Math {
                            op: math,
                            ty,
                            promote,
                            narrow: *kind == Kind::U8 && math != Math::Div,
                            beyond: kind.beyond(),
                        }
                    };
                    Operation::Binary { rhs: *rhs, op }
                }
            }
            // Both are words, or the slots do not have these types.
            ScalarOp::Text(super::TextOp::IntAnd, [Some(rhs), _])
                if [source, &self.slots[*rhs], kind].map(scalar_type) == [Some(Type::I64); 3] =>
            {
                Operation::Binary {
                    rhs: *rhs,
                    op: BinaryOp::BitAnd,
                }
            }
            ScalarOp::Select { arms } => {
                if !(aggregates || with_text && *kind == Kind::String) {
                    result()?;
                }
                Operation::Select { arms }
            }
            ScalarOp::Logical { rhs, and } => Operation::ShortCircuit {
                parts: std::slice::from_ref(rhs),
                continue_on: *and,
            },
            ScalarOp::Chain(parts) => Operation::ShortCircuit {
                parts,
                continue_on: true,
            },
            _ => return Err("operation is outside the native scalar subset"),
        })
    }

    /// Whether a whole number is at most 2^53 in size in every run.
    fn small(&self, slot: usize) -> bool {
        exact::converts_exactly(slot, &self.steps, &self.slots)
    }
}

impl Kind {
    /// Which number leaves 64 bits where arithmetic with this result stops.
    fn beyond(&self) -> Beyond {
        Beyond::sized(!self.cell().integer())
    }
}

impl Operation<'_> {
    /// Which number can leave 64 bits here, if it is arithmetic on words.
    fn beyond(&self) -> Option<Beyond> {
        match *self {
            Self::Negate(Type::I64, beyond) => Some(beyond),
            Self::Binary {
                op: BinaryOp::Math { ty: Type::I64, beyond, .. },
                ..
            } => Some(beyond),
            _ => None,
        }
    }

    fn failures(&self) -> (Option<&'static str>, Option<&'static str>) {
        match *self {
            Self::Negate(Type::I64, beyond) => (Some(beyond.says("integer overflow")), None),
            Self::Nanoseconds(..) => (Some(TIME_OVERFLOW), None),
            Self::F64ToF32 => (Some("non-finite F32 value"), None),
            Self::FloatToI64 => (Some(super::runtime::NOT_INTEGRAL), None),
            Self::Sqrt => (Some(super::runtime::NEGATIVE_ROOT), None),
            Self::Contract { postcondition, .. } => (
                Some(if postcondition {
                    "postcondition was false"
                } else {
                    "precondition was false"
                }),
                None,
            ),
            Self::Binary {
                op: BinaryOp::Quotient { .. },
                ..
            } => (None, Some("division by zero")),
            Self::Binary {
                op:
                    BinaryOp::Math {
                        op,
                        ty,
                        narrow,
                        beyond,
                        ..
                    },
                ..
            } => {
                let message = match ty {
                    _ if narrow => u8_overflow(op),
                    Type::I64 => beyond.says("integer overflow"),
                    Type::F32 => "non-finite F32 value",
                    Type::F64 => "non-finite F64 value",
                    _ => unreachable!("typed arithmetic result"),
                };
                (
                    Some(message),
                    (op == Math::Div).then_some("division by zero"),
                )
            }
            _ => (None, None),
        }
    }
}

fn u8_overflow(op: Math) -> &'static str {
    match op {
        Math::Sub => Binary::Sub,
        Math::Mul => Binary::Mul,
        _ => Binary::Add,
    }
    .u8_overflow()
}

fn comparison(op: Binary) -> Option<Compare> {
    Some(match op {
        Binary::Equal => Compare::Eq,
        Binary::Unequal => Compare::Ne,
        Binary::Less => Compare::Lt,
        Binary::LessEqual => Compare::Le,
        Binary::Greater => Compare::Gt,
        Binary::GreaterEqual => Compare::Ge,
        _ => return None,
    })
}

fn plain_type(kind: &Kind) -> Option<Type> {
    if matches!(kind, Kind::Int(Some(_)) | Kind::U8) {
        return None;
    }
    scalar_type(kind)
}

fn scalar_type(kind: &Kind) -> Option<Type> {
    match kind {
        Kind::Int(_) | Kind::I64 | Kind::U8 => Some(Type::I64),
        Kind::Bool => Some(Type::BOOL),
        Kind::Real => Some(Type::F64),
        Kind::F32 => Some(Type::F32),
        _ => None,
    }
}


/// A checked failure inside a predicate names each enclosing clause. Host
/// aborts and exhausted resources keep their own class.
fn classify_predicate_sites(
    linked: Option<&Linked>,
    enclosing: &[&Step],
    first: usize,
    module: &mut Module,
) {
    let clauses: Vec<_> = enclosing
        .iter()
        .filter_map(|step| mapped_origin(linked, None, step.origin.clone(), vec![]).operation)
        .collect();
    for (id, site) in module.failure_sites.iter_mut().enumerate().skip(first) {
        if !matches!(
            site.class,
            crate::FailureClass::HostAbort | crate::FailureClass::ResourceLimit
        ) {
            site.class = crate::FailureClass::PredicateEvaluation;
            module.clauses.insert(SiteId(id), clauses.clone());
        }
    }
}

fn remap(linked: Option<&Linked>, failure: ExecutionFailure) -> ExecutionFailure {
    match linked {
        Some(linked) => linked.execution_failure(failure),
        None => failure,
    }
}

fn mapped_origin(
    linked: Option<&Linked>,
    graph_slot: Option<usize>,
    operation: Option<SourceSpan>,
    inlined_at: Vec<SourceSpan>,
) -> Origin {
    match linked {
        Some(linked) => Origin::from_linked(linked, graph_slot, operation, inlined_at),
        None => Origin {
            graph_slot,
            operation,
            inlined_at,
        },
    }
}
