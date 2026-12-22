use super::{Builder, Lowering, Point, Publication, ResultBoundary, sequence};
use crate::composite::scalars::{
    Block, Scalar, ScalarOp, Sum, TextOp,
    native_ssa::aggregate::{Case, Emit, Shape},
    patterns::{Match, Pattern, Projection, SumCase},
};
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Error, Metadata, Op, Terminator, ValueId,
};

impl<'a> Lowering<'a> {
    pub(super) fn aggregate(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
    ) -> Result<Vec<ValueId>, Error> {
        let step = &self.plan.steps[index];
        let source = step.src;
        let prepared = &self.steps[index];
        let metadata = &prepared.metadata;
        let shape = &prepared.shape;
        match &step.op {
            ScalarOp::Constant(Scalar::Unit, _) | ScalarOp::Sum(Sum::Discard) => Ok(vec![]),
            ScalarOp::Ascribe(..) => self.widen(builder, *block, source, shape, metadata),
            ScalarOp::Product(layout, _) => {
                let mut fields = Vec::new();
                let _: Result<_, std::convert::Infallible> = layout.try_map(&mut |id| {
                    fields.extend_from_slice(self.values(*id));
                    Ok(())
                });
                Ok(fields)
            }
            ScalarOp::Field(key) | ScalarOp::MatchProject(Projection::Field(key)) => {
                let (field, _) = self.plan.slots[source]
                    .field(key)
                    .expect("typed product field");
                let (_, range) = self.shape(source).field(field);
                Ok(self.values(source)[range].to_vec())
            }
            ScalarOp::RecordUpdate(updates) => {
                let mut fields = self.values(source).to_vec();
                for (key, slot) in updates {
                    let (index, _) = self.plan.slots[source].field(key).expect("typed update");
                    let (field, range) = shape.field(index);
                    let replacement = self.widen(builder, *block, *slot, field, metadata)?;
                    fields[range].copy_from_slice(&replacement);
                }
                Ok(fields)
            }
            ScalarOp::Construct(ctor, args) => {
                let case = Case::Named(ctor.nominal.clone(), ctor.case.clone());
                let (_, payload, _) = shape.alternative(&case);
                let mut fields = Vec::new();
                for (index, slot) in args.iter().enumerate() {
                    fields.extend(self.widen(
                        builder,
                        *block,
                        *slot,
                        payload.field(index).0,
                        metadata,
                    )?);
                }
                Emit {
                    builder,
                    block: *block,
                    metadata,
                }
                .tagged(shape, &case, fields)
            }
            ScalarOp::MatchProject(projection) => {
                let range = match projection {
                    Projection::Payload(ctor, index) => {
                        let case = Case::Named(ctor.nominal.clone(), ctor.case.clone());
                        let (_, payload, range) = self.shape(source).alternative(&case);
                        let (_, field) = payload.field(*index);
                        range.start + field.start..range.start + field.end
                    }
                    Projection::SumPayload(case) => {
                        self.shape(source).alternative(&Case::Sum(*case)).2
                    }
                    Projection::Field(_) => unreachable!("handled as a product field"),
                };
                Ok(self.values(source)[range].to_vec())
            }
            ScalarOp::Boundary(body) => {
                let Some(call) = self
                    .calls
                    .get(&index)
                    .filter(|call| call.environment_words.is_none())
                else {
                    let copy = prepared.join;
                    let at = self.region_end(index, 0);
                    return self.boundary(builder, block, body, shape, copy, at, metadata);
                };
                self.outlined_call(builder, block, index, call)
            }
            ScalarOp::Match(branch) => self.match_value(builder, block, index, branch),
            ScalarOp::Text(TextOp::IsOk, _) => {
                let (ok, ..) = self.shape(source).alternative(&Case::Sum(SumCase::Ok));
                let holds = Emit {
                    builder,
                    block: *block,
                    metadata,
                }
                .tag_test(self.value(source), ok)?;
                Ok(vec![holds])
            }
            ScalarOp::Sum(Sum::Propagate) => self.propagate(builder, block, index, metadata),
            ScalarOp::Sum(Sum::GetOr(fallback)) => {
                let (tag, payload, range) = self.shape(source).alternative(&self.present(source));
                if prepared.join.is_some() {
                    return self.fallback(builder, block, index, *fallback);
                }
                let mut emit = Emit {
                    builder,
                    block: *block,
                    metadata,
                };
                let selected = emit.tag_test(self.value(source), tag)?;
                let yes = emit.widen(payload, shape, &self.values(source)[range])?;
                let no = emit.widen(self.shape(*fallback), shape, self.values(*fallback))?;
                yes.into_iter()
                    .zip(no)
                    .map(|(yes, no)| emit.one(Op::Select(selected, yes, no)))
                    .collect()
            }
            ScalarOp::Sum(sum) => {
                let (case, fields) = match sum {
                    Sum::None => (SumCase::None, vec![]),
                    Sum::Some => (SumCase::Some, self.values(source).to_vec()),
                    Sum::Ok => (SumCase::Ok, self.values(source).to_vec()),
                    Sum::Err => (SumCase::Err, self.values(source).to_vec()),
                    _ => unreachable!("handled sum operation"),
                };
                Emit {
                    builder,
                    block: *block,
                    metadata,
                }
                .tagged(shape, &Case::Sum(case), fields)
            }
            _ => unreachable!("not an aggregate operation"),
        }
    }

    pub(super) fn result_boundary(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        body: &Block,
        shape: &'a Shape,
        copy: Option<sequence::Publication>,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        self.boundary(builder, block, body, shape, copy, None, metadata)
    }

    /// Evaluate a region that may leave early with Err. `at` is its end.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn boundary(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        body: &Block,
        shape: &'a Shape,
        copy: Option<sequence::Publication>,
        at: Option<Point>,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let join = self.begin_join(builder, shape.types(), copy, metadata)?;
        let outer = self
            .boundary
            .replace(ResultBoundary::Join(join.clone(), shape));
        let end = self.region_steps(builder, *block, body.steps.clone())?;
        self.boundary = outer;
        let normal = self.widen(builder, end, body.result, shape, metadata)?;
        self.enter_join(builder, end, &join, normal, at, metadata)?;
        *block = join.block;
        self.finish_join(builder, join)
    }

    /// The case of an Option or Result whose payload `getOr` returns.
    fn present(&self, source: usize) -> Case {
        Case::Sum(match self.plan.slots[source] {
            super::super::super::Kind::Result(..) => SumCase::Ok,
            _ => SumCase::Some,
        })
    }

    /// Select a payload or its evaluated fallback when either owns storage.
    fn fallback(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        fallback: usize,
    ) -> Result<Vec<ValueId>, Error> {
        let source = self.plan.steps[index].src;
        let metadata = &self.steps[index].metadata;
        let shape = &self.steps[index].shape;
        let (tag, payload, range) = self.shape(source).alternative(&self.present(source));
        let join = self.begin_join(builder, shape.types(), self.steps[index].join, metadata)?;
        let selected = Emit {
            builder,
            block: *block,
            metadata,
        }
        .tag_test(self.value(source), tag)?;
        let yes = builder.block(&[], metadata.clone())?;
        let no = builder.block(&[], metadata.clone())?;
        builder.terminate(
            *block,
            Terminator::Branch(selected, Edge::new(yes, []), Edge::new(no, [])),
            metadata.clone(),
        )?;
        let owners = self.collection_owners.clone();
        let kept = Emit {
            builder,
            block: yes,
            metadata,
        }
        .widen(payload, shape, &self.values(source)[range])?;
        let at = self.after(index);
        self.enter_join(builder, yes, &join, kept, at, metadata)?;
        self.collection_owners = owners;
        let other = self.widen(builder, no, fallback, shape, metadata)?;
        self.enter_join(builder, no, &join, other, at, metadata)?;
        *block = join.block;
        self.finish_join(builder, join)
    }

    fn propagate(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let source = self.plan.steps[index].src;
        let boundary = self
            .boundary
            .clone()
            .expect("typed result propagation has a boundary");
        let target = match &boundary {
            ResultBoundary::Join(_, target) | ResultBoundary::Publish(_, target) => *target,
        };
        let shape = self.shape(source);
        let values = self.values(source).to_vec();
        let (ok, _, success) = shape.alternative(&Case::Sum(SumCase::Ok));
        let condition = Emit {
            builder,
            block: *block,
            metadata,
        }
        .tag_test(values[0], ok)?;
        let next = builder.block(&[], metadata.clone())?;
        let early = builder.block(&[], metadata.clone())?;
        builder.terminate(
            *block,
            Terminator::Branch(condition, Edge::new(next, []), Edge::new(early, [])),
            metadata.clone(),
        )?;
        let error = Case::Sum(SumCase::Err);
        let (_, actual, range) = shape.alternative(&error);
        let (_, expected, _) = target.alternative(&error);
        let mut emit = Emit {
            builder,
            block: early,
            metadata,
        };
        let payload = emit.widen(actual, expected, &values[range])?;
        let result = emit.tagged(target, &error, payload)?;
        match boundary {
            ResultBoundary::Join(join, _) => {
                let owners = self.collection_owners.clone();
                let at = self.after(index);
                self.enter_join(builder, early, &join, result, at, metadata)?;
                self.collection_owners = owners;
            }
            ResultBoundary::Publish(Publication::Sequence(copy, types), _) => {
                self.publish_spans(builder, early, result, copy, types, metadata)?
            }
            ResultBoundary::Publish(publication, _) => {
                publication.emit(builder, early, result, metadata)?
            }
        }
        *block = next;
        Ok(values[success].to_vec())
    }

    fn match_value(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        branch: &Match,
    ) -> Result<Vec<ValueId>, Error> {
        let metadata = &self.steps[index].metadata;
        let shape = &self.steps[index].shape;
        let join = self.begin_join(builder, shape.types(), self.steps[index].join, metadata)?;
        self.match_arms(
            builder,
            *block,
            index,
            branch,
            |lowering, builder, end, slot, at| {
                let result = lowering.widen(builder, end, slot, shape, metadata)?;
                lowering.enter_join(builder, end, &join, result, at, metadata)
            },
        )?;
        *block = join.block;
        self.finish_join(builder, join)
    }

    pub(super) fn match_arms(
        &mut self,
        builder: &mut Builder<'_>,
        mut current: BlockId,
        index: usize,
        branch: &Match,
        mut finish: impl FnMut(
            &mut Self,
            &mut Builder<'_>,
            BlockId,
            usize,
            Option<Point>,
        ) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let source = self.plan.steps[index].src;
        let metadata = &self.steps[index].metadata;
        let mut owners = self.collection_owners.clone();
        for (which, (arm, [bindings, body])) in branch
            .arms
            .iter()
            .zip(branch.blocks.as_chunks::<2>().0)
            .enumerate()
        {
            // The frontend proved exhaustiveness, so an unguarded last arm
            // matches if all preceding arms failed.
            let last = which + 1 == branch.arms.len();
            let always = if arm.guarded {
                irrefutable(&arm.pattern)
            } else {
                last
            };
            let (entry, mut miss) = if always {
                (current, None)
            } else {
                let miss = builder.block(&[], metadata.clone())?;
                let mut emit = Emit {
                    builder,
                    block: current,
                    metadata,
                };
                emit.pattern(&arm.pattern, self.shape(source), self.values(source), miss)?;
                (emit.block, Some(miss))
            };
            // A rejected guard passes the owners on as they were.
            let floor = self.hold(owners.len());
            let bound = self.region_steps(builder, entry, bindings.steps.clone())?;
            self.unhold(floor);
            // Bindings project the subject, so only guard temporaries end here.
            self.end_scope(bound, owners.len(), &[]);
            let selected = if arm.guarded {
                let selected = builder.block(&[], metadata.clone())?;
                // A loop in the guard moves the live owners, so the next arm
                // takes them as parameters from both ways of missing.
                let (next, args) = if let Some(missed) = miss
                    && owners.is_empty()
                {
                    (missed, vec![])
                } else {
                    let types: Vec<_> = owners.iter().map(|&(ty, _)| ty).collect();
                    let next = builder.block(&types, metadata.clone())?;
                    if let Some(missed) = miss {
                        let before: Vec<_> = owners.iter().map(|&(_, owner)| owner).collect();
                        builder.terminate(
                            missed,
                            Terminator::Jump(Edge::new(next, before)),
                            metadata.clone(),
                        )?;
                    }
                    let after = self.collection_owners.iter().map(|&(_, owner)| owner);
                    (next, after.collect())
                };
                builder.terminate(
                    bound,
                    Terminator::Branch(
                        self.value(bindings.result),
                        Edge::new(selected, []),
                        Edge::new(next, args),
                    ),
                    metadata.clone(),
                )?;
                miss = Some(next);
                selected
            } else {
                bound
            };
            let end = self.region_steps(builder, selected, body.steps.clone())?;
            let at = self.region_end(index, 2 * which + 1);
            finish(self, builder, end, body.result, at)?;
            self.restore_collection_owners(&owners);
            if let Some(miss) = miss {
                current = miss;
                let params = builder.params(miss)?.to_vec();
                if !params.is_empty() {
                    for (owner, param) in owners.iter_mut().zip(params) {
                        self.rename(owner.1, param);
                        owner.1 = param;
                    }
                    self.restore_collection_owners(&owners);
                }
            }
        }
        Ok(())
    }
}

/// Whether matching emits no test, so that only a guard can reject the arm.
fn irrefutable(pattern: &Pattern) -> bool {
    match pattern {
        Pattern::Any | Pattern::Unit => true,
        Pattern::Tuple(fields) => fields.iter().all(irrefutable),
        Pattern::Record(fields) => fields.iter().all(|(_, pattern)| irrefutable(pattern)),
        _ => false,
    }
}

impl Emit<'_, '_> {
    fn pattern(
        &mut self,
        pattern: &Pattern,
        shape: &Shape,
        values: &[ValueId],
        miss: BlockId,
    ) -> Result<(), Error> {
        match pattern {
            Pattern::Any | Pattern::Unit => Ok(()),
            Pattern::Bool(value) => {
                let expected = self.one(Op::Const(Constant::Bool(*value)))?;
                let matches = self.one(Op::Compare(Compare::Eq, values[0], expected))?;
                self.require_pattern(matches, miss)
            }
            Pattern::Int(lo, hi) => {
                let lower = self.one(Op::Const(Constant::I64(*lo)))?;
                if lo == hi {
                    let matches = self.one(Op::Compare(Compare::Eq, values[0], lower))?;
                    return self.require_pattern(matches, miss);
                }
                let lo = self.one(Op::Compare(Compare::Ge, values[0], lower))?;
                self.require_pattern(lo, miss)?;
                let upper = self.one(Op::Const(Constant::I64(*hi)))?;
                let hi = self.one(Op::Compare(Compare::Le, values[0], upper))?;
                self.require_pattern(hi, miss)
            }
            Pattern::Tuple(fields) => self.pattern_fields(fields.iter(), shape, values, miss),
            Pattern::Record(fields) => {
                self.pattern_fields(fields.iter().map(|(_, p)| p), shape, values, miss)
            }
            Pattern::Case(ctor, fields) => {
                let case = Case::Named(ctor.nominal.clone(), ctor.case.clone());
                let (tag, payload, range) = shape.alternative(&case);
                let matched = self.tag_test(values[0], tag)?;
                self.require_pattern(matched, miss)?;
                self.pattern_fields(fields.iter(), payload, &values[range], miss)
            }
            Pattern::Sum(case, fields) => {
                let (tag, payload, range) = shape.alternative(&Case::Sum(*case));
                let matched = self.tag_test(values[0], tag)?;
                self.require_pattern(matched, miss)?;
                if let Some(pattern) = fields.first() {
                    self.pattern(pattern, payload, &values[range], miss)
                } else {
                    Ok(())
                }
            }
        }
    }

    fn pattern_fields<'a>(
        &mut self,
        fields: impl Iterator<Item = &'a Pattern>,
        shape: &Shape,
        values: &[ValueId],
        miss: BlockId,
    ) -> Result<(), Error> {
        for (index, pattern) in fields.enumerate() {
            let (field, range) = shape.field(index);
            self.pattern(pattern, field, &values[range], miss)?;
        }
        Ok(())
    }

    fn require_pattern(&mut self, matched: ValueId, miss: BlockId) -> Result<(), Error> {
        let success = self.builder.block(&[], self.metadata.clone())?;
        self.builder.terminate(
            self.block,
            Terminator::Branch(matched, Edge::new(success, []), Edge::new(miss, [])),
            self.metadata.clone(),
        )?;
        self.block = success;
        Ok(())
    }
}
