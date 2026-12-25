//! Emit the codecs of `std.schema` as calls of the runtime.
use super::{Builder, Lowering, effects::integer, one};
use crate::composite::scalars::{
    native_ssa::{aggregate::Case, codecs::Operation},
    patterns::SumCase,
};
use crate::native_ssa::{BlockId, Constant, Error, Metadata, Op, Type, ValueId};

impl<'a> Lowering<'a> {
    pub(super) fn codec(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        op: &Operation,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let shape = &self.steps[index].shape;
        let constant = |builder: &mut Builder<'_>, block, layout: &str| {
            let op = match layout {
                "" => Op::EmptyText,
                layout => Op::Text(layout.into()),
            };
            one(builder, block, op, metadata)
        };
        match op {
            Operation::Same(same) => {
                let same = Op::Const(Constant::Bool(*same));
                Ok(vec![one(builder, *block, same, metadata)?])
            }
            Operation::Sorted {
                callee,
                table,
                layout,
                refused,
            } => {
                let layout = constant(builder, *block, layout)?;
                let call = Op::Call(*callee, vec![self.value(*table), layout]);
                self.build(builder, block, call, Type::TEXT, *refused, metadata)
            }
            Operation::Read {
                callee,
                mode,
                text,
                revision,
                layout,
                result,
            } => {
                let version = match revision {
                    Some(slot) => self.values(*slot)[0],
                    None => integer(builder, *block, 0, metadata)?,
                };
                let layout = constant(builder, *block, layout)?;
                let mode = Op::Const(Constant::I64(*mode));
                let mode = one(builder, *block, mode, metadata)?;
                let mut args = vec![self.value(*text), layout, version, mode];
                args.extend(self.schema(builder, *block, result.item, metadata)?);
                let call = Op::Call(*callee, args);
                let row = self.build(builder, block, call, Type::ROWS, result.refused, metadata)?;
                self.row(builder, block, row[0], *result, shape.width(), metadata)
            }
            Operation::Print {
                callee,
                value,
                revision,
                layout,
                row,
            } => {
                let version = self.values(*revision)[0];
                let values = self.values(*value).to_vec();
                let owner = self.message(builder, block, *row, &values, metadata)?;
                let layout = constant(builder, *block, layout)?;
                let args = vec![self.collection_owners[owner].1, layout, version];
                let printed = builder.emit(*block, Op::Call(*callee, args), metadata.clone())?;
                let mut lanes = vec![printed[2]; shape.width()];
                for (case, tag, text) in
                    [(SumCase::Ok, 0, printed[0]), (SumCase::Err, 1, printed[1])]
                {
                    let (number, _, range) = shape.alternative(&Case::Sum(case));
                    // The runtime returns the tag.
                    assert_eq!((number, range.len()), (tag, 1));
                    lanes[range.start] = text;
                    self.collection_owners.push((Type::TEXT, text));
                }
                Ok(lanes)
            }
        }
    }
}
