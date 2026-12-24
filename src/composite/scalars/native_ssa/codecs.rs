//! The codecs of `std.schema`. The runtime reads a document into a row that
//! holds the whole Result, and prints a record from a copy in a row of its own.
//! The layout is a constant of the program; the revision is a value.
use super::{
    super::schema::{SchemaOp, revision_kind, same_layout},
    concurrency::{self, Message},
    layouts::Layouts,
    sequence::{self, REFUSED},
    *,
};
use crate::{
    FailureClass, composite::scalars::TextOp, native_ssa::launcher::flat::Value,
    native_ssa::rows::Helper,
};

#[derive(Clone)]
pub(super) enum Operation {
    Read {
        callee: FunctionId,
        /// As `runtime/native_cpu/schema_v1.rs` numbers them.
        mode: i64,
        text: usize,
        /// The slot of the revision, except for `wireVersion`.
        revision: Option<usize>,
        layout: String,
        result: Message,
    },
    Print {
        callee: FunctionId,
        value: usize,
        revision: usize,
        layout: String,
        row: Message,
    },
    /// Whether two revisions have one layout.
    Same(bool),
}

/// The layout of a value as a constant of the program, unless it has too many
/// parts for the runtime.
pub(super) fn constant(layout: &Value<'_>) -> Option<String> {
    let layout = layout.encode_text();
    let bytes = Value::text_bytes(&layout)?;
    Value::read(&bytes).is_some().then_some(layout)
}

pub(super) fn operation(
    plan: &Plan,
    step: &Step,
    index: usize,
    origin: &Origin,
    layouts: &Layouts<'_>,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Operation>, ExecutionFailure> {
    let &ScalarOp::Text(TextOp::Schema(op), [arg, _]) = &step.op else {
        return Ok(None);
    };
    let name = step.op.name();
    let refuse = |why: &str| {
        let message = format!("native SSA does not support scalar operation '{name}': {why}");
        let mut failure = unsupported(name, message);
        failure.declaration = origin.operation.clone().map(Box::new);
        failure.call = origin.inlined_at.first().cloned().map(Box::new);
        failure
    };
    // The bounds of an Int in the witness are not part of the layout.
    let row = |slot: usize| {
        revision_kind(&plan.slots[slot]).ok_or_else(|| refuse("the revision has no record"))
    };
    let layout = |slot| {
        let layout = super::flat_launcher::text_layout(&row(slot)?, layouts.types())?;
        constant(&layout).ok_or_else(|| refuse("the record has too many parts"))
    };
    let mut message = |kind: &Kind| {
        let item = concurrency::item(layouts, std::slice::from_ref(kind)).map_err(refuse)?;
        let mut site = |class, message| sequence::site(module, origin, class, name, Some(message));
        Ok::<_, ExecutionFailure>(Message {
            item,
            refused: site(FailureClass::HostAbort, REFUSED)?,
            invalid: site(FailureClass::Diagnostic, sequence::INVALID_CURSOR)?,
        })
    };
    let result = &plan.slots[index + 1];
    Ok(Some(match (op, arg) {
        (SchemaOp::SameLayout, Some(other)) => {
            Operation::Same(same_layout(&row(step.src)?, &row(other)?))
        }
        (SchemaOp::Print, Some(value)) => Operation::Print {
            layout: layout(step.src)?,
            row: message(&plan.slots[value])?,
            callee: super::rows::declare(Helper::SchemaPrint, module, contracts)?,
            value,
            revision: step.src,
        },
        (SchemaOp::Ingest | SchemaOp::Parse, Some(text)) => Operation::Read {
            layout: layout(step.src)?,
            result: message(result)?,
            callee: super::rows::declare(Helper::SchemaRead, module, contracts)?,
            mode: (op == SchemaOp::Parse).into(),
            text,
            revision: Some(step.src),
        },
        (SchemaOp::WireVersion, _) => Operation::Read {
            layout: String::new(),
            result: message(result)?,
            callee: super::rows::declare(Helper::SchemaRead, module, contracts)?,
            mode: 2,
            text: step.src,
            revision: None,
        },
        _ => return Err(refuse("the operand is missing")),
    }))
}
