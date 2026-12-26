// structured conflict at src/composite/arrays/native_ssa/vector.rs
// base blob: 0a8b4cbd60950c840fb22e36a9517dae33244901
// side epoch blob: 5b2763c36ec0e793e00b5711c9f1d336ff61bdad
// side large-ints blob: eaf7c12985040732ca8fc19dad69ac2281fe5dc1

//! Lower integer-vector operations to `Layout` stages. One launcher action
//! runs them all; the metadata gives each result's shape and cell kind.
use super::gradient::LayoutStage;
use super::*;
use crate::composite::stages::Stage as Pipeline;
use crate::native_ssa::launcher::array_wire::{Cells, DETAIL};
use crate::native_ssa::storage::Param;
use kernel::layout::{Arg, Compiled, Forward, Interface, Mixed, Roles, retained};
use kernel::order::BUCKETS;
use kernel::vector::Vector;

/// How much of an ordered result its only consumer reads.
#[derive(Clone, Copy)]
struct Demand {
    count: usize,
    last: bool,
}

/// `take k` as the only consumer needs `k` leading rows, and through
/// `reverse` `k` trailing rows. The take still checks the length, which is
/// the source's own whenever that is below `k`. Stock plans the same prefix.
fn demand(graph: &Graph, uses: &[usize], slot: usize) -> Option<Demand> {
    let consumer = |slot: usize| {
        (uses[slot] == 1)
            .then(|| graph.nodes.iter().position(|node| node.source == slot))
            .flatten()
    };
    let next = consumer(slot)?;
    match graph.nodes[next].op {
        Op::Take(count) => Some(Demand { count, last: false }),
        Op::Reverse => match graph.nodes[consumer(next + 1)?].op {
            Op::Take(count) => Some(Demand { count, last: true }),
            _ => None,
        },
        _ => None,
    }
}

impl<'a> NativeArray<'a> {
    pub(super) fn vector_layout(
        &mut self,
        graph: &'a Graph,
        index: usize,
    ) -> Result<(), ExecutionFailure> {
        let node = &graph.nodes[index];
        let source = node.source;
        let slots = graph.nodes.len() + 1;
        let real = |ty| matches!(ty, Ty::Real | Ty::Reals);
        let ranks: Vec<_> = (0..slots)
            .map(|slot| match graph.ty(slot) {
                Ty::Vector | Ty::Reals => 1,
                Ty::Counts => 2,
                _ => 0,
            })
            .collect();
        let scalars: Vec<_> = (0..slots)
            .map(|slot| {
                if real(graph.ty(slot)) {
                    ssa::Scalar::F64
                } else {
                    ssa::Scalar::I64
                }
            })
            .collect();
        let width = |k: usize| {
            i64::try_from(k)
                .ok()
                .filter(|&k| k < i64::MAX)
                .ok_or_else(|| self.refuse(index, "the width is too large"))
        };
        let same = vec![Extent::Axis(source, 0)];
        let windows = |width, step| {
            vec![Extent::Windows {
                slot: source,
                width,
                step,
            }]
        };
        // Reasons follow the kernel's arithmetic and accumulation sites.
        let mut reasons: Vec<(u8, String)> = vec![];
        let mut operands = vec![source];
        let mut checks = vec![];
        let mut buffers = vec![];
        let mut plain = |reason: &str| reasons.push((0, reason.into()));
        let uses = graph.use_counts();
        let (kernel, shape) = match &node.op {
            Op::Abs => {
                plain(self.beyond_says(index, "absolute value overflow"));
                (Vector::Abs, same)
            }
            Op::Sign => (Vector::Sign, same),
            Op::Reverse => (Vector::Reverse, same),
<<<<<<< epoch (current)
            Op::ToF64 => (
                Vector::ToF64,
                if ranks[source] == 0 { vec![] } else { same },
            ),
||||||| base
=======
            Op::ToF64 => (Vector::ToF64, if ranks[source] == 0 { vec![] } else { same }),
>>>>>>> large-ints (workspace changes)
            Op::Product => {
                plain(self.beyond_says(index, "product overflow (i64)"));
                (Vector::Product, vec![])
            }
            Op::Sum if node.ty == Ty::Real => {
                plain("non-finite F64 result");
                (Vector::RealSum, vec![])
            }
            Op::Stage(stage) => {
                let overflow = format!("{} overflow (i64)", stage.label());
                let instead = self.beyond(index).and_then(Beyond::instead);
                plain(instead.map_or(&overflow, |(_, words)| words));
                match *stage {
                    Pipeline::Lag(k) => (Vector::Lag(width(k)?), windows(k + 1, 1)),
                    Pipeline::Window(k) | Pipeline::Row(k) if k != 0 => {
                        let step = if matches!(stage, Pipeline::Row(_)) {
                            k
                        } else {
                            1
                        };
                        let kernel = Vector::Windows {
                            width: width(k)?,
                            step: width(step)?,
                        };
                        (kernel, windows(k, step))
                    }
                    Pipeline::Scan => (Vector::Scan, same),
                    _ => return Err(self.refuse(index, "outside the native vector subset")),
                }
            }
            Op::Indexed(program) => {
                // Such entries would run the interpreter's graph evaluator,
                // whose linear distance reports different overflow messages.
                // Today the parser rejects contracts beside `∑`, and nested
                // results are refused earlier, so this guards future support.
                if program.is_distance()
                    && (graph.output_layout.is_some() || !graph.contracts.is_empty())
                {
                    return Err(self.refuse(
                        index,
                        "a pair distance with contracts or nested results has its own diagnostics",
                    ));
                }
                let reduction = program.reduction();
                let steps = reduction.operations.len();
                for at in 0..steps {
                    let words = self.beyond_says(index, "integer overflow");
                    let reason = format!("{words} at %{at} ({DETAIL})");
                    reasons.push((2, format!("{}: {reason}", reduction.name)));
                }
                let words = self.beyond_says(index, "sum overflow");
                let reason = format!("{words} at ({DETAIL})");
                reasons.push((2, format!("{}: {reason}", reduction.name)));
                (Vector::Indexed(program), vec![])
            }
            Op::Frequencies => {
                buffers.push(vec![Extent::Axis(source, 0), Extent::Fixed(2)]);
                let rows = vec![Extent::Axis(source, 0), Extent::Fixed(2)];
                (Vector::Frequencies, rows)
            }
            Op::Sort | Op::KeysByCount { .. } => {
                let demand = demand(graph, &uses, index + 1);
                let mut last = demand.is_some_and(|demand| demand.last);
                let mut shape = same.clone();
                // Only the leading rows of a frequency table are bounded.
                if let Some(Demand { count, .. }) =
                    demand.filter(|demand| node.op == Op::Sort || !demand.last)
                {
                    shape = vec![Extent::AtMost {
                        slot: source,
                        limit: count,
                    }];
                } else {
                    last = false;
                }
                // The radix sort's spare buffer and buckets, then a place for
                // the whole order when the result holds only part of it.
                let bounded = shape != same;
                let whole = |count| vec![same.clone(); count];
                let buckets = vec![Extent::Fixed(BUCKETS as usize)];
                let kernel = match node.op {
                    Op::KeysByCount { descending } => {
                        buffers.extend(whole(1));
                        buffers.push(buckets);
                        buffers.extend(whole(usize::from(bounded)));
                        Vector::KeysByCount {
                            descending,
                            bounded,
                        }
                    }
                    _ => {
                        buffers.extend(whole(1 + usize::from(bounded)));
                        buffers.push(buckets);
                        Vector::Sort { bounded, last }
                    }
                };
                (kernel, shape)
            }
            &Op::Binary(op, right) => {
                let math = match op {
                    crate::Binary::Add => ssa::Math::Add,
                    crate::Binary::Sub => ssa::Math::Sub,
                    crate::Binary::Mul => ssa::Math::Mul,
                    crate::Binary::Div => ssa::Math::Div,
                };
                reasons = vec![
                    (1, format!("division by zero at index {}", usize::MAX)),
                    (0, "non-finite F64 result".into()),
                ];
                let dense = [source, right].map(|slot| ranks[slot] != 0);
                if source != right {
                    operands.push(right);
                    if dense == [true; 2] {
                        checks.push(Check::Equal(source, right));
                    }
                }
                let shape = match dense {
                    [true, _] => same,
                    [_, true] => vec![Extent::Axis(right, 0)],
                    _ => vec![],
                };
                let small = |slot: usize| {
                    let slot = slot.checked_sub(1);
                    slot.is_some_and(|at| graph.nodes[at].op == Op::Length)
                };
                let kernel = if [source, right].iter().any(|&slot| real(graph.ty(slot))) {
                    Vector::Real(math, [source, right])
                } else {
                    Vector::Quotient([source, right], [source, right].map(small))
                };
                (kernel, shape)
            }
            _ => return Err(self.refuse(index, "outside the native vector subset")),
        };
        buffers.insert(0, shape);
        let mut roles: Roles = operands.iter().map(|&s| retained(s, &ranks)).collect();
        roles.push((Arg::Output, Param::Write));
        roles.extend((1..buffers.len()).map(|i| (Arg::Scratch(i - 1), Param::Write)));
        let operation = self.site(index).0;
        let measured = node.op == Op::Frequencies;
        let interface = Interface {
            operation,
            element: self.element,
            ranks,
            roles,
            mixed: Some(Mixed {
                output: scalars[index + 1],
                slots: scalars,
                measured,
            }),
            tokens: false,
        };
        let forward = Forward::Vector(source, kernel);
        let Compiled {
            function,
            sites,
            steps,
        } = self.layout_kernel(index, &interface, &forward)?;
        let sites_in_order = if steps.is_empty() {
            [sites.arithmetic, sites.accumulation]
                .into_iter()
                .flatten()
                .collect()
        } else {
            steps
        };
        let lanes = reasons.iter().map(|(lanes, _)| *lanes).collect();
        let failures = sites_in_order
            .into_iter()
            .zip(reasons)
            .map(|(site, (_, reason))| {
                let failure = self.vector_failure(index, node.op.arithmetic_failure(reason));
                (site, self.beyond_class(index, failure))
            })
            .collect();
        self.steps.push(StepAction::Layout(LayoutStage {
            function,
            operands,
            layout: Layout {
                checks,
                buffers,
                results: 1,
                extents: vec![],
                cells: match node.ty {
                    Ty::Real | Ty::Reals => Cells::Real,
                    Ty::Counts => Cells::Counts,
                    _ => Cells::Element,
                },
                measured,
                lanes,
            },
            failures,
            bounds: sites.bounds.into_iter().collect(),
            own: Some(interface.abi()),
        }));
        Ok(())
    }
}
