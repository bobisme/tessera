//! Emit operations between String and Bytes, and on random keys. Results that
//! borrow are copied only where they leave the scope of their source.
use super::{Builder, Lowering, guard, guard_with_lane, one, sequences::guard_pair};
use crate::composite::scalars::{
    Kind,
    native_ssa::{
        aggregate::{Case, Emit},
        byte_values::Operation,
    },
    patterns::SumCase,
};
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Error, Metadata, Op, Terminator, Type, ValueId,
};

impl Lowering<'_> {
    pub(super) fn byte_value(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        op: Operation,
    ) -> Result<Vec<ValueId>, Error> {
        let metadata = self.steps[index].metadata.clone();
        let metadata = &metadata;
        let slot = self.plan.steps[index].src;
        let source = self.value(slot);
        let int = |builder: &mut Builder<'_>, block, value| {
            one(builder, block, Op::Const(Constant::I64(value)), metadata)
        };
        match op {
            Operation::Encode(callee) | Operation::Decode(callee) => {
                builder.emit(*block, Op::Call(callee, vec![source]), metadata.clone())
            }
            Operation::DecodeChunk {
                callee,
                carry,
                refused,
            } => {
                let call = Op::Call(callee, vec![source, self.value(carry)]);
                let mut values = builder.emit(*block, call, metadata.clone())?;
                let denied = values.pop().expect("chunk decoder signature");
                guard(builder, block, denied, refused, metadata)?;
                self.collection_owners
                    .extend([(Type::TEXT, values[1]), (Type::BYTES, values[2])]);
                Ok(values)
            }
            Operation::PushChunk {
                callee,
                chunk,
                refused,
            } => {
                let (stored, lane) = self.fragments(slot);
                let (bytes, chunk) = (self.value_at(slot, lane), self.value(chunk));
                let owner = match self.takes(builder, bytes, &[chunk], self.after(index)) {
                    Some(owner) => owner,
                    None => {
                        let copy = self.steps[index].join.expect("an append may copy");
                        let copied = copy.emit(builder, block, bytes, Type::BYTES, metadata)?;
                        self.collection_owners.push((Type::BYTES, copied));
                        self.collection_owners.len() - 1
                    }
                };
                let call = Op::Call(callee, vec![self.collection_owners[owner].1, chunk]);
                let grown = builder.emit(*block, call, metadata.clone())?;
                guard(builder, block, grown[1], refused, metadata)?;
                self.collection_owners[owner].1 = grown[0];
                Emit {
                    builder,
                    block: *block,
                    metadata,
                }
                .tagged(self.shape(slot), &stored, vec![grown[0]])
            }
            Operation::JoinChunks => {
                let (_, lane) = self.fragments(slot);
                Ok(vec![self.value_at(slot, lane)])
            }
            Operation::Read {
                callee,
                args,
                refused,
            } => {
                let mut operands = self.values(slot).to_vec();
                for arg in args.into_iter().flatten() {
                    operands.extend(self.values(arg));
                }
                let call = Op::Call(callee, operands);
                let mut values = builder.emit(*block, call, metadata.clone())?;
                if let Some(refused) = refused {
                    let denied = values.pop().expect("a flag comes last");
                    guard(builder, block, denied, refused, metadata)?;
                }
                let types = self.shape(index + 1).types();
                for (ty, &value) in types.into_iter().zip(&values) {
                    if matches!(ty, Type::TEXT | Type::BYTES) {
                        self.collection_owners.push((ty, value));
                    }
                }
                Ok(values)
            }
            Operation::Draw {
                callee,
                index: at,
                bounds,
                failures,
            } => {
                let at = self.value(at);
                let mut operands = vec![source, at];
                operands.extend(self.values(bounds));
                let drawn = builder.emit(*block, Op::Call(callee, operands), metadata.clone())?;
                for (code, site) in (1..).zip(failures) {
                    let code = int(builder, *block, code)?;
                    let failed = Op::Compare(Compare::Eq, drawn[1], code);
                    let failed = one(builder, *block, failed, metadata)?;
                    let lane = (site == failures[2]).then_some(at);
                    guard_with_lane(builder, block, failed, site, lane, metadata)?;
                }
                Ok(vec![drawn[0]])
            }
            Operation::WrapOk => Emit {
                builder,
                block: *block,
                metadata,
            }
            .tagged(self.shape(index + 1), &Case::Sum(SumCase::Ok), vec![source]),
            Operation::SeedKey { refused, failures } => {
                // The lanes of Result Key RandomError.
                let lanes = self.values(slot);
                let key = lanes[1];
                // Numbers from one say which failure it is.
                let (why, failures) = if let Some(refused) = refused {
                    let site = int(builder, *block, index as i64)?;
                    let call = Op::Call(refused, vec![self.context(), site, lanes[2]]);
                    (
                        builder.emit(*block, call, metadata.clone())?[1],
                        &failures[..],
                    )
                } else {
                    // The tag of an Err is one.
                    (lanes[0], &failures[1..])
                };
                for (code, &site) in (1..).zip(failures) {
                    let code = int(builder, *block, code)?;
                    let failed = Op::Compare(Compare::Eq, why, code);
                    let failed = one(builder, *block, failed, metadata)?;
                    guard(builder, block, failed, site, metadata)?;
                }
                Ok(vec![key])
            }
            Operation::Real {
                callee,
                first,
                failure,
            } => {
                let mut operands: Vec<_> = first.map(|slot| self.value(slot)).into_iter().collect();
                operands.push(source);
                let made = builder.emit(*block, Op::Call(callee, operands), metadata.clone())?;
                let none = int(builder, *block, 0)?;
                let failed = Op::Compare(Compare::Ne, made[2], none);
                let failed = one(builder, *block, failed, metadata)?;
                let text = [made[1], made[2]];
                guard_pair(builder, block, failed, failure, text, metadata)?;
                Ok(vec![made[0]])
            }
            Operation::Try {
                callee,
                args,
                failures,
            } => {
                let mut operands = vec![source];
                for arg in args.into_iter().flatten() {
                    operands.extend(self.values(arg));
                }
                let made = builder.emit(*block, Op::Call(callee, operands), metadata.clone())?;
                for (code, site) in (1..).zip(failures.into_iter().flatten()) {
                    let code = int(builder, *block, code)?;
                    let failed = Op::Compare(Compare::Eq, made[1], code);
                    let failed = one(builder, *block, failed, metadata)?;
                    guard(builder, block, failed, site, metadata)?;
                }
                let ty = self.shape(index + 1).types()[0];
                if ty != Type::F64 {
                    self.collection_owners.push((ty, made[0]));
                }
                Ok(vec![made[0]])
            }
            Operation::Length => Ok(vec![one(builder, *block, Op::Len(source), metadata)?]),
            Operation::Index {
                callee,
                offset,
                bounds,
            } => {
                let at = self.value(offset);
                let call = Op::Call(callee, vec![source, at]);
                let found = builder.emit(*block, call, metadata.clone())?;
                let no = one(builder, *block, Op::Const(Constant::Bool(false)), metadata)?;
                let absent = Op::Compare(Compare::Eq, found[1], no);
                let absent = one(builder, *block, absent, metadata)?;
                guard_with_lane(builder, block, absent, bounds, Some(at), metadata)?;
                Ok(vec![found[0]])
            }
            Operation::Slice {
                callee,
                range,
                bounds,
                invalid,
            } => {
                let [start, end] = range.map(|slot| self.value(slot));
                let zero = int(builder, *block, 0)?;
                for at in [start, end] {
                    let bad = Op::Compare(Compare::Lt, at, zero);
                    let bad = one(builder, *block, bad, metadata)?;
                    guard_with_lane(builder, block, bad, bounds, Some(at), metadata)?;
                }
                let mut args = vec![source, start, end];
                if invalid.is_some() {
                    // Offsets count characters.
                    args.push(zero);
                }
                let part = builder.emit(*block, Op::Call(callee, args), metadata.clone())?;
                let outside = if let Some(invalid) = invalid {
                    // Zero is a part, one a rejected range and two invalid UTF-8.
                    let two = int(builder, *block, 2)?;
                    let bad = Op::Compare(Compare::Eq, part[1], two);
                    let bad = one(builder, *block, bad, metadata)?;
                    guard(builder, block, bad, invalid, metadata)?;
                    one(
                        builder,
                        *block,
                        Op::Compare(Compare::Ne, part[1], zero),
                        metadata,
                    )?
                } else {
                    let no = one(builder, *block, Op::Const(Constant::Bool(false)), metadata)?;
                    one(
                        builder,
                        *block,
                        Op::Compare(Compare::Eq, part[1], no),
                        metadata,
                    )?
                };
                guard_pair(builder, block, outside, bounds, [start, end], metadata)?;
                Ok(vec![part[0]])
            }
            Operation::Or(fallback) => {
                let decoded = self.value_at(slot, 1);
                let fallback = self.value(fallback);
                let failed = self.failed(builder, *block, source, metadata)?;
                let copy = self.steps[index].join;
                let join = self.begin_join(builder, vec![Type::TEXT], copy, metadata)?;
                let [no, yes] = [
                    builder.block(&[], metadata.clone())?,
                    builder.block(&[], metadata.clone())?,
                ];
                builder.terminate(
                    *block,
                    Terminator::Branch(failed, Edge::new(no, []), Edge::new(yes, [])),
                    metadata.clone(),
                )?;
                let owners = self.collection_owners.clone();
                for (arm, value) in [(no, fallback), (yes, decoded)] {
                    self.enter_join(
                        builder,
                        arm,
                        &join,
                        vec![value],
                        self.after(index),
                        metadata,
                    )?;
                    self.restore_collection_owners(&owners);
                }
                *block = join.block;
                self.finish_join(builder, join)
            }
            Operation::ErrorOffset(site) => {
                let failed = self.failed(builder, *block, source, metadata)?;
                let no = one(builder, *block, Op::Const(Constant::Bool(false)), metadata)?;
                let decoded = Op::Compare(Compare::Eq, failed, no);
                let decoded = one(builder, *block, decoded, metadata)?;
                guard(builder, block, decoded, site, metadata)?;
                Ok(vec![self.value_at(slot, 2)])
            }
        }
    }

    /// The case of byte fragments that holds bytes, and their lane. The other
    /// case leaves that lane empty.
    fn fragments(&self, slot: usize) -> (Case, usize) {
        let Kind::Nominal(id) = &self.plan.slots[slot] else {
            unreachable!("checked byte fragments")
        };
        let stored = Case::Named(id.clone(), "StoredFragments".into());
        let (_, _, range) = self.shape(slot).alternative(&stored);
        (stored, range.start)
    }

    fn value_at(&self, slot: usize, lane: usize) -> ValueId {
        self.values(slot)[lane]
    }

    /// Whether the tag of a decode Result is Err.
    fn failed(
        &self,
        builder: &mut Builder<'_>,
        block: BlockId,
        tag: ValueId,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let zero = one(builder, block, Op::Const(Constant::I64(0)), metadata)?;
        one(
            builder,
            block,
            Op::Compare(Compare::Ne, tag, zero),
            metadata,
        )
    }
}
