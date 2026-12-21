//! Materialize only active text lanes at the private aggregate boundary.
//! Each return has a static set of owner transfers. The storage pass inserts
//! destruction for every owner left behind at that return or a failed copy.
use super::{
    aggregate::{Emit, Shape, result_types},
    text,
};
use crate::native_ssa::{
    BlockId, Constant, Edge, Error, Metadata, Op, Terminator, Type, ValueId, builder::Builder,
    storage::ResultMode,
};
use crate::products::Layout;
use std::collections::BTreeSet;

pub(super) struct Publication {
    lanes: Vec<usize>,
    alternatives: Vec<Alternative>,
}

#[derive(Clone, Default)]
struct Alternative {
    guards: Vec<(usize, usize)>,
    active: Vec<usize>,
}

impl Publication {
    pub(super) fn plan(layout: &Layout<(usize, Shape)>) -> Result<Self, &'static str> {
        let lanes = result_types(layout)
            .iter()
            .enumerate()
            .filter_map(|(lane, &ty)| (ty == Type::TEXT).then_some(lane))
            .collect();
        let mut alternatives = vec![Alternative::default()];
        let mut offset = 0;
        layout.try_map(&mut |(_, shape)| -> Result<(), &'static str> {
            expand(shape, offset, &mut alternatives)?;
            offset += shape.width();
            Ok(())
        })?;
        Ok(Self {
            lanes,
            alternatives,
        })
    }

    pub(super) fn result_modes(&self, value_count: usize) -> Vec<ResultMode> {
        let mut results = vec![ResultMode::Scalar; value_count + self.lanes.len()];
        for (flag, &lane) in self.lanes.iter().enumerate() {
            results[lane] = ResultMode::OptionalText {
                present: value_count + flag,
            };
        }
        results
    }

    pub(super) fn emit(
        &self,
        copy: text::Publication,
        builder: &mut Builder<'_>,
        mut block: BlockId,
        values: &[ValueId],
        taken: &BTreeSet<ValueId>,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        for (index, alternative) in self.alternatives.iter().enumerate() {
            let (mut selected, next) = if index + 1 == self.alternatives.len() {
                (block, None)
            } else {
                let selected = builder.block(&[], metadata.clone())?;
                let next = builder.block(&[], metadata.clone())?;
                let mut emit = Emit {
                    builder,
                    block,
                    metadata,
                };
                let mut matches = emit.one(Op::Const(Constant::Bool(true)))?;
                let no = emit.one(Op::Const(Constant::Bool(false)))?;
                for &(lane, tag) in &alternative.guards {
                    let test = emit.tag_test(values[lane], tag)?;
                    matches = emit.one(Op::Select(matches, test, no))?;
                }
                builder.terminate(
                    block,
                    Terminator::Branch(matches, Edge::new(selected, []), Edge::new(next, [])),
                    metadata.clone(),
                )?;
                (selected, Some(next))
            };
            let mut output = values.to_vec();
            let mut moved = BTreeSet::new();
            for &lane in &self.lanes {
                let active = alternative.active.contains(&lane);
                output[lane] = if active {
                    let value = values[lane];
                    if taken.contains(&value) && moved.insert(value) {
                        value
                    } else {
                        copy.emit(builder, &mut selected, value, metadata)?
                    }
                } else {
                    Emit {
                        builder,
                        block: selected,
                        metadata,
                    }
                    .one(Op::EmptyText)?
                };
                output.push(
                    Emit {
                        builder,
                        block: selected,
                        metadata,
                    }
                    .one(Op::Const(Constant::Bool(active)))?,
                );
            }
            builder.terminate(selected, Terminator::Return(output), metadata.clone())?;
            if let Some(next) = next {
                block = next;
            }
        }
        Ok(())
    }
}

fn expand(
    shape: &Shape,
    offset: usize,
    alternatives: &mut Vec<Alternative>,
) -> Result<(), &'static str> {
    match shape {
        Shape::Leaf(Type::TEXT) => {
            for alternative in alternatives {
                alternative.active.push(offset);
            }
        }
        Shape::Product(fields) => {
            let mut offset = offset;
            for field in fields {
                expand(field, offset, alternatives)?;
                offset += field.width();
            }
        }
        Shape::Tagged(cases) if shape.has_tagged_text() => {
            let previous = std::mem::take(alternatives);
            let mut payload_offset = offset + 1;
            for (tag, (_, payload)) in cases.iter().enumerate() {
                let mut selected = previous.clone();
                for alternative in &mut selected {
                    alternative.guards.push((offset, tag));
                }
                expand(payload, payload_offset, &mut selected)?;
                alternatives.extend(selected);
                if alternatives.len() > 64 {
                    return Err("owned aggregate has more than 64 publication paths");
                }
                payload_offset += payload.width();
            }
        }
        _ => (),
    }
    Ok(())
}
