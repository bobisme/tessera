//! Ownership across conditional regions. A join carries every live owner as a
//! block parameter, because a loop inside one arm rebinds them. Owners that an
//! arm acquired either leave as a result lane or end with the arm.
use super::{Builder, Lowering, sequence};
use crate::native_ssa::{BlockId, Edge, Error, Metadata, Terminator, Type, ValueId};

#[derive(Clone)]
pub(super) struct Join {
    pub(super) block: BlockId,
    /// Owners that were live before the conditional.
    pub(super) owners: usize,
    types: Vec<Type>,
    /// Present when a result lane is a span: every arm then supplies an
    /// independent owner, copying a borrowed value.
    copy: Option<sequence::Publication>,
}

impl Lowering<'_> {
    pub(in crate::composite::scalars::native_ssa) fn scope_ends(
        &mut self,
    ) -> crate::native_ssa::storage::cleanup::ScopeEnds {
        std::mem::take(&mut self.scope_ends)
    }

    pub(super) fn begin_join(
        &self,
        builder: &mut Builder<'_>,
        types: Vec<Type>,
        copy: Option<sequence::Publication>,
        metadata: &Metadata,
    ) -> Result<Join, Error> {
        let mut params: Vec<_> = self.collection_owners.iter().map(|&(ty, _)| ty).collect();
        params.extend(&types);
        Ok(Join {
            block: builder.block(&params, metadata.clone())?,
            owners: self.collection_owners.len(),
            types,
            copy,
        })
    }

    pub(super) fn join_edge(&self, join: &Join, values: Vec<ValueId>) -> Edge {
        let mut args: Vec<_> = self.collection_owners[..join.owners]
            .iter()
            .map(|&(_, owner)| owner)
            .collect();
        args.extend(values);
        Edge::new(join.block, args)
    }

    /// Release owners acquired after the first `keep` at the end of `block`,
    /// except those that `moved` transfers onward.
    pub(super) fn end_scope(&mut self, block: BlockId, keep: usize, moved: &[ValueId]) {
        let ended: Vec<_> = self
            .collection_owners
            .drain(keep..)
            .map(|(_, owner)| owner)
            .filter(|owner| !moved.contains(owner))
            .collect();
        if !ended.is_empty() {
            self.scope_ends.entry(block).or_default().extend(ended);
        }
    }

    pub(super) fn enter_join(
        &mut self,
        builder: &mut Builder<'_>,
        mut end: BlockId,
        join: &Join,
        mut values: Vec<ValueId>,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        if let Some(copy) = join.copy {
            // Arms must agree on destruction order, so an owner may move only
            // if it was acquired after the owner in the previous lane.
            let mut last = join.owners.checked_sub(1);
            for (value, ty) in span_lanes(&mut values, &join.types, copy) {
                let owner = self
                    .collection_owners
                    .iter()
                    .position(|&(_, owner)| owner == *value);
                if owner > last {
                    last = owner;
                } else {
                    *value = copy.emit(builder, &mut end, *value, *ty, metadata)?;
                    last = Some(usize::MAX);
                }
            }
        }
        self.end_scope(end, join.owners, &values);
        let edge = self.join_edge(join, values);
        builder.terminate(end, Terminator::Jump(edge), metadata.clone())
    }

    /// Continue after a join whose arms have all restored the prior owners.
    pub(super) fn finish_join(
        &mut self,
        builder: &Builder<'_>,
        join: Join,
    ) -> Result<Vec<ValueId>, Error> {
        let (carried, values) = builder.params(join.block)?.split_at(join.owners);
        self.rebind_collection_owners(carried.iter().copied());
        if let Some(copy) = join.copy {
            self.collection_owners.extend(
                values
                    .iter()
                    .zip(&join.types)
                    .filter(|(_, ty)| copy.copies(**ty))
                    .map(|(&value, &ty)| (ty, value)),
            );
        }
        Ok(values.to_vec())
    }

    /// Return the result with one independent owner per span lane. Copy a
    /// loan, and an owner that an earlier lane already transferred. Cleanup
    /// releases the remaining owners here and at a refused copy.
    pub(super) fn publish_spans(
        &self,
        builder: &mut Builder<'_>,
        mut block: BlockId,
        mut values: Vec<ValueId>,
        copy: sequence::Publication,
        types: &[Type],
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let mut moved = Vec::new();
        for (value, ty) in span_lanes(&mut values, types, copy) {
            let owned = self
                .collection_owners
                .iter()
                .any(|&(_, owner)| owner == *value);
            if owned && !moved.contains(value) {
                moved.push(*value);
            } else {
                *value = copy.emit(builder, &mut block, *value, *ty, metadata)?;
            }
        }
        builder.terminate(block, Terminator::Return(values), metadata.clone())
    }
}

fn span_lanes<'a>(
    values: &'a mut [ValueId],
    types: &'a [Type],
    copy: sequence::Publication,
) -> impl Iterator<Item = (&'a mut ValueId, &'a Type)> {
    values
        .iter_mut()
        .zip(types)
        .filter(move |(_, ty)| copy.copies(**ty))
}
