use super::{Builder, Lowering, guard, guard_with_lane, one};
use crate::composite::scalars::native_ssa::{
    sequence::BUFFER,
    tables::{Call, Operation, Update},
};
use crate::native_ssa::{BlockId, Compare, Constant, Error, Math, Op, ValueId};

impl Lowering<'_> {
    pub(super) fn table(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        op: Operation,
    ) -> Result<Vec<ValueId>, Error> {
        let source = self.value(self.plan.steps[index].src);
        let metadata = &self.steps[index].metadata;
        let int = |builder: &mut Builder<'_>, block, value| {
            one(builder, block, Op::Const(Constant::I64(value)), metadata)
        };
        let absent = |builder: &mut Builder<'_>, block, flag| {
            let no = one(builder, block, Op::Const(Constant::Bool(false)), metadata)?;
            one(builder, block, Op::Compare(Compare::Eq, flag, no), metadata)
        };
        match op {
            Operation::Alias => Ok(vec![source]),
            Operation::Length { pairs } => {
                let len = one(builder, *block, Op::Len(source), metadata)?;
                if pairs {
                    let two = int(builder, *block, 2)?;
                    let len = one(builder, *block, Op::Checked(Math::Div, len, two), metadata)?;
                    Ok(vec![len])
                } else {
                    Ok(vec![len])
                }
            }
            Operation::Pair {
                callee,
                offset,
                failure,
            } => {
                let offset = self.value(offset);
                let result = builder.emit(
                    *block,
                    Op::Call(callee, vec![source, offset]),
                    metadata.clone(),
                )?;
                let bad = absent(builder, *block, result[2])?;
                guard_with_lane(builder, block, bad, failure, Some(offset), metadata)?;
                Ok(vec![result[0], result[1]])
            }
            Operation::Frequencies {
                callee,
                overflow,
                allocation,
            } => {
                let result =
                    builder.emit(*block, Op::Call(callee, vec![source]), metadata.clone())?;
                let overflow_status = int(builder, *block, 2)?;
                let overflowed = one(
                    builder,
                    *block,
                    Op::Compare(Compare::Eq, result[1], overflow_status),
                    metadata,
                )?;
                guard(builder, block, overflowed, overflow, metadata)?;
                let success = int(builder, *block, 0)?;
                let refused = one(
                    builder,
                    *block,
                    Op::Compare(Compare::Ne, result[1], success),
                    metadata,
                )?;
                guard(builder, block, refused, allocation, metadata)?;
                self.collection_owners.push((BUFFER, result[0]));
                Ok(vec![result[0]])
            }
            Operation::Call {
                callee,
                width,
                mode,
            } => {
                let width = int(builder, *block, width)?;
                let mut args = vec![source, width];
                let (storage, failure) = match mode {
                    Call::Build { storage, failure } => (storage, failure),
                    Call::Equal { rhs, negate } => {
                        args.push(self.value(rhs));
                        let equal = one(builder, *block, Op::Call(callee, args), metadata)?;
                        return Ok(vec![if negate {
                            absent(builder, *block, equal)?
                        } else {
                            equal
                        }]);
                    }
                    Call::Query { key, failure } => {
                        args.push(self.value(key));
                        let result =
                            builder.emit(*block, Op::Call(callee, args), metadata.clone())?;
                        if let Some(failure) = failure {
                            let bad = absent(builder, *block, result[1])?;
                            guard(builder, block, bad, failure, metadata)?;
                            return Ok(vec![result[0]]);
                        }
                        return Ok(vec![result[1]]);
                    }
                    Call::Change {
                        key,
                        update,
                        failure,
                    } => {
                        let (value, insert) = match update {
                            Update::Remove => (int(builder, *block, 0)?, int(builder, *block, 0)?),
                            Update::Insert(value) => {
                                let value = if let Some(slot) = value {
                                    self.value(slot)
                                } else {
                                    int(builder, *block, 0)?
                                };
                                (value, int(builder, *block, 1)?)
                            }
                            Update::Optional(slot) => {
                                let [tag, payload @ ..] = self.values(slot) else {
                                    unreachable!("typed Option layout")
                                };
                                let value = if let Some(&value) = payload.first() {
                                    value
                                } else {
                                    int(builder, *block, 0)?
                                };
                                (value, *tag)
                            }
                        };
                        args.extend([self.value(key), value, insert]);
                        (BUFFER, failure)
                    }
                };
                let owner = builder.emit(*block, Op::Call(callee, args), metadata.clone())?;
                guard(builder, block, owner[1], failure, metadata)?;
                self.collection_owners.push((storage, owner[0]));
                Ok(vec![owner[0]])
            }
        }
    }
}
