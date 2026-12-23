//! Kernels whose private buffers and extents the launcher reads from metadata:
//! contraction, normalization and attention here, reverse passes in `reverse`.
//!
//! A kernel's storage contract comes from the role of each argument, never
//! from its body, so the storage verifier can reject a body that writes to a
//! loan or misses a bounds check.
use super::nest::{Axis, Cells};
use super::vector::Vector;
use super::*;
use crate::native_ssa::storage::{Contract, Contracts, Param, ResultMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Arg {
    /// A retained slot value: a read loan, or a scalar at rank zero.
    Primal(usize),
    /// The private adjoint buffer of a slot. It is never a scalar.
    Adjoint(usize),
    /// The private result of a forward operation.
    Output,
    Scratch(usize),
    Extent(usize, usize),
}

/// Ordered arguments with their storage modes.
pub(in super::super) type Roles = Vec<(Arg, Param)>;

/// How a retained slot value crosses the private ABI.
pub(in super::super) fn retained(slot: usize, ranks: &[usize]) -> (Arg, Param) {
    let mode = if ranks[slot] == 0 {
        Param::Scalar
    } else {
        Param::Read
    };
    (Arg::Primal(slot), mode)
}

/// Every extent of the given slots, in order.
pub(in super::super) fn extents(slots: &[usize], ranks: &[usize]) -> Roles {
    slots
        .iter()
        .flat_map(|&slot| (0..ranks[slot]).map(move |axis| Arg::Extent(slot, axis)))
        .map(|arg| (arg, Param::Scalar))
        .collect()
}

/// Slot types of a program whose 64-bit cells mix integers and reals.
#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct Mixed {
    pub(in super::super) slots: Vec<Scalar>,
    pub(in super::super) output: Scalar,
    /// The kernel returns how many rows of the output it filled.
    pub(in super::super) measured: bool,
}

pub(super) struct Frame<'a> {
    /// Ranks of every slot.
    ranks: &'a [usize],
    pub(super) element: Scalar,
    mixed: Option<&'a Mixed>,
    args: Vec<(Arg, ValueId)>,
}

impl Frame<'_> {
    /// The scalar type of a slot's cells.
    pub(super) fn slot(&self, slot: usize) -> Scalar {
        self.mixed.map_or(self.element, |mixed| mixed.slots[slot])
    }

    pub(super) fn value(&self, arg: Arg) -> ValueId {
        self.args
            .iter()
            .find(|(role, _)| *role == arg)
            .unwrap_or_else(|| panic!("undeclared kernel argument {arg:?}"))
            .1
    }

    pub(super) fn primal(&self, slot: usize) -> Cells {
        let value = self.value(Arg::Primal(slot));
        if self.ranks[slot] == 0 {
            Cells::Scalar(value)
        } else {
            Cells::Buffer(value)
        }
    }

    pub(super) fn extents(&self, slot: usize) -> Vec<ValueId> {
        (0..self.ranks[slot])
            .map(|axis| self.value(Arg::Extent(slot, axis)))
            .collect()
    }

    /// Every buffer this kernel holds with the shape of `slot`.
    pub(super) fn buffers(&self, slot: usize) -> Vec<ValueId> {
        self.args
            .iter()
            .filter(|(role, _)| match role {
                Arg::Primal(id) => *id == slot && self.ranks[slot] != 0,
                Arg::Adjoint(id) => *id == slot,
                _ => false,
            })
            .map(|&(_, value)| value)
            .collect()
    }
}

/// What a kernel takes and returns. Its signature, storage contract and
/// failure sites follow from this alone.
#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct Interface {
    pub(in super::super) operation: &'static str,
    pub(in super::super) element: Scalar,
    /// The rank of every slot.
    pub(in super::super) ranks: Vec<usize>,
    pub(in super::super) roles: Roles,
    pub(in super::super) mixed: Option<Mixed>,
    /// Whether the kernel reads token IDs that nothing has checked yet.
    pub(in super::super) tokens: bool,
}

impl Interface {
    /// The signature and storage contract that the roles imply.
    pub(in super::super) fn abi(&self) -> (Signature, Contract) {
        let Self {
            operation: _,
            element,
            ranks: _,
            roles,
            mixed,
            tokens: _,
        } = self;
        let cell = |arg: &Arg| match (mixed, arg) {
            (Some(mixed), Arg::Primal(slot)) => mixed.slots[*slot],
            (Some(mixed), Arg::Output) => mixed.output,
            _ => *element,
        };
        let params = roles
            .iter()
            .map(|(arg, mode)| match (arg, mode) {
                (Arg::Extent(..), _) => Type::I64,
                (_, Param::Scalar) => Type::Scalar(cell(arg)),
                _ => Type::Buffer(cell(arg)),
            })
            .collect();
        let results = usize::from(mixed.as_ref().is_some_and(|mixed| mixed.measured));
        let signature = Signature {
            params,
            results: vec![Type::I64; results],
            effects: [Effect::ReadMemory, Effect::WriteMemory].into(),
            can_fail: true,
        };
        let contract = Contract {
            params: roles.iter().map(|&(_, mode)| mode).collect(),
            results: vec![ResultMode::Scalar; results],
        };
        (signature, contract)
    }
}

pub(in super::super) struct Definition<'a> {
    pub(in super::super) name: String,
    pub(in super::super) origin: Origin,
    pub(in super::super) interface: &'a Interface,
}

/// Define a function and record the storage contract its roles imply. The
/// body returns the values of the function's results.
pub(super) fn define(
    module: &mut Module,
    contracts: &mut Contracts,
    definition: Definition<'_>,
    body: impl FnOnce(&mut LoopBuilder<'_, '_>, &Frame<'_>) -> Result<Vec<ValueId>, Error>,
) -> Result<(FunctionId, Sites), Error> {
    let Definition {
        name,
        origin,
        interface,
    } = definition;
    let &Interface {
        operation,
        element,
        ref ranks,
        ref roles,
        ref mixed,
        tokens,
    } = interface;
    let origin = module.add_origin(origin);
    let mut site = |class, message: Option<&str>| {
        module.add_failure_site(FailureSite {
            class,
            operation: operation.into(),
            message: message.map(Into::into),
            origin: Some(origin),
        })
    };
    let sites = Sites {
        arithmetic: Some(site(FailureClass::Arithmetic, None)?),
        accumulation: Some(site(FailureClass::Arithmetic, None)?),
        bounds: Some(site(
            FailureClass::Diagnostic,
            Some("invalid native array kernel extent or bounds"),
        )?),
        token: tokens
            .then(|| site(FailureClass::Bounds, None))
            .transpose()?,
    };
    let (signature, contract) = interface.abi();
    let function = module.declare(name, signature)?;
    contracts.insert(function, contract);
    let metadata = Metadata {
        origin: Some(origin),
        reason: None,
    };
    module.define(function, metadata.clone(), |b| {
        let current = b.entry();
        let args = roles
            .iter()
            .map(|&(arg, _)| arg)
            .zip(b.params(current)?.iter().copied())
            .collect();
        let mut builder = LoopBuilder {
            b,
            current,
            metadata,
            sites,
        };
        let frame = Frame {
            ranks,
            element,
            mixed: mixed.as_ref(),
            args,
        };
        let results = body(&mut builder, &frame)?;
        builder.end(Terminator::Return(results))
    })?;
    Ok((function, sites))
}

/// A forward operation over dense operands, writing `Arg::Output`.
#[derive(Clone, Debug, PartialEq)]
pub(in super::super) enum Forward<'a> {
    Contract {
        slots: Vec<usize>,
        labels: Vec<&'a str>,
        /// Output labels, then reduced labels in first-occurrence order.
        keys: Vec<u8>,
        kept: usize,
    },
    Normalize {
        source: usize,
        axis: usize,
        layer: bool,
    },
    /// Uses one scratch row with a cell per key.
    Attention([usize; 3]),
    Causal(usize),
    /// Scores by row and class, and a label per row.
    CrossEntropy(usize, usize),
    /// An operation of an integer-vector program on this slot.
    Vector(usize, Vector<'a>),
}

/// Everything that the lowering of a forward kernel reads. Slots are numbered
/// by their first use in the roles, so steps that differ only in their place
/// in the program have equal keys. An extent is an argument, never part of it.
#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct Key<'a> {
    interface: Interface,
    forward: Forward<'a>,
}

impl<'a> Key<'a> {
    /// Number the slots of a step. Every slot that the lowering names must be
    /// an argument.
    pub(in super::super) fn new(interface: &Interface, forward: &Forward<'a>) -> Self {
        let Interface {
            operation,
            element,
            ranks,
            roles,
            mixed,
            tokens,
        } = interface;
        let mut slots = Vec::new();
        let roles = roles
            .iter()
            .map(|&(arg, mode)| {
                let mut number = |slot| match slots.iter().position(|&old| old == slot) {
                    Some(at) => at,
                    None => {
                        slots.push(slot);
                        slots.len() - 1
                    }
                };
                let arg = match arg {
                    Arg::Primal(slot) => Arg::Primal(number(slot)),
                    Arg::Adjoint(slot) => Arg::Adjoint(number(slot)),
                    Arg::Extent(slot, axis) => Arg::Extent(number(slot), axis),
                    Arg::Output => Arg::Output,
                    Arg::Scratch(at) => Arg::Scratch(at),
                };
                (arg, mode)
            })
            .collect();
        let mixed = mixed.as_ref().map(|mixed| {
            let Mixed {
                slots: cells,
                output,
                measured,
            } = mixed;
            Mixed {
                slots: slots.iter().map(|&slot| cells[slot]).collect(),
                output: *output,
                measured: *measured,
            }
        });
        let number = |slot: usize| {
            let at = slots.iter().position(|&old| old == slot);
            at.expect("a kernel reads its arguments only")
        };
        let forward = match forward {
            Forward::Contract {
                slots,
                labels,
                keys,
                kept,
            } => Forward::Contract {
                slots: slots.iter().copied().map(number).collect(),
                labels: labels.clone(),
                keys: keys.clone(),
                kept: *kept,
            },
            &Forward::Normalize {
                source,
                axis,
                layer,
            } => Forward::Normalize {
                source: number(source),
                axis,
                layer,
            },
            &Forward::Attention(slots) => Forward::Attention(slots.map(number)),
            &Forward::Causal(source) => Forward::Causal(number(source)),
            &Forward::CrossEntropy(source, labels) => {
                Forward::CrossEntropy(number(source), number(labels))
            }
            &Forward::Vector(source, vector) => {
                Forward::Vector(number(source), vector.renumber(number))
            }
        };
        Self {
            interface: Interface {
                operation,
                element: *element,
                ranks: slots.iter().map(|&slot| ranks[slot]).collect(),
                roles,
                mixed,
                tokens: *tokens,
            },
            forward,
        }
    }
}

/// A lowered forward kernel, as every step that uses it sees it.
#[derive(Clone, Debug)]
pub(in super::super) struct Compiled {
    pub(in super::super) function: FunctionId,
    pub(in super::super) sites: Sites,
    /// One site per operation of an indexed reduction, then its accumulation.
    pub(in super::super) steps: Vec<SiteId>,
}

pub(in super::super) fn compile(
    module: &mut Module,
    contracts: &mut Contracts,
    key: &Key<'_>,
    name: String,
    origin: Origin,
) -> Result<Compiled, Error> {
    let Key { interface, forward } = key;
    let steps = match forward {
        Forward::Vector(_, vector) => vector.sites(module, interface.operation, &origin)?,
        _ => vec![],
    };
    let definition = Definition {
        name,
        origin,
        interface,
    };
    let (function, sites) = define(module, contracts, definition, |b, frame| {
        match *forward {
            Forward::Contract {
                ref slots,
                ref labels,
                ref keys,
                kept,
            } => b.contract(frame, slots, labels, (keys, kept)),
            Forward::Normalize {
                source,
                axis,
                layer,
            } => b.normalize(frame, source, axis, layer),
            Forward::Attention(slots) => b.attention(frame, slots),
            Forward::Causal(source) => b.causal(frame, source),
            Forward::CrossEntropy(source, labels) => b.cross_entropy(frame, source, labels),
            Forward::Vector(source, vector) => {
                return b.vector(frame, source, vector, &steps);
            }
        }
        .map(|()| vec![])
    })?;
    Ok(Compiled {
        function,
        sites,
        steps,
    })
}

/// One loop per extent, stepping one offset per stride list.
pub(super) fn axes(extents: &[ValueId], steps: &[Vec<Option<ValueId>>]) -> Vec<Axis> {
    extents
        .iter()
        .enumerate()
        .map(|(axis, &extent)| Axis {
            extent,
            steps: steps.iter().map(|steps| steps[axis]).collect(),
        })
        .collect()
}

/// Loops over every axis but `axis`, stepping one offset.
pub(super) fn lanes(extents: &[ValueId], strides: &[ValueId], axis: usize) -> Vec<Axis> {
    let mut all = axes(extents, &[strides.iter().copied().map(Some).collect()]);
    all.remove(axis);
    all
}

/// The loops and tracked operands of a contraction. Offset zero belongs to
/// the result (or its adjoint); operand `i` uses offset `i + 1`.
pub(super) struct Contraction {
    pub(super) kept: Vec<Axis>,
    pub(super) reduced: Vec<Axis>,
}

impl LoopBuilder<'_, '_> {
    /// One loop per label. A repeated label adds its strides, which walks a
    /// diagonal. `result` has the shape of the kept labels.
    pub(super) fn contraction(
        &mut self,
        frame: &Frame<'_>,
        slots: &[usize],
        labels: &[&str],
        (keys, kept): (&[u8], usize),
        result: ValueId,
    ) -> Result<Contraction, Error> {
        let mut operands = Vec::with_capacity(slots.len());
        for (&slot, &names) in slots.iter().zip(labels) {
            let extents = frame.extents(slot);
            let strides = self.strides(&extents, frame.buffers(slot))?;
            operands.push((names.as_bytes(), extents, strides));
        }
        let mut loops = Vec::with_capacity(keys.len());
        for &key in keys {
            let mut extent = None;
            let mut steps = vec![None];
            for (names, extents, strides) in &operands {
                let mut step = None;
                for (axis, _) in names.iter().enumerate().filter(|(_, name)| **name == key) {
                    match extent {
                        Some(first) => self.same_extent(first, extents[axis])?,
                        None => extent = Some(extents[axis]),
                    }
                    step = Some(match step {
                        Some(sum) => self.one(Op::WrapAdd(sum, strides[axis]))?,
                        None => strides[axis],
                    });
                }
                steps.push(step);
            }
            loops.push(Axis {
                extent: extent.expect("typed contraction label"),
                steps,
            });
        }
        let shape: Vec<_> = loops[..kept].iter().map(|axis| axis.extent).collect();
        for (axis, stride) in loops.iter_mut().zip(self.strides(&shape, [result])?) {
            axis.steps[0] = Some(stride);
        }
        let reduced = loops.split_off(kept);
        Ok(Contraction {
            kept: loops,
            reduced,
        })
    }

    fn contract(
        &mut self,
        frame: &Frame<'_>,
        slots: &[usize],
        labels: &[&str],
        keys: (&[u8], usize),
    ) -> Result<(), Error> {
        let output = frame.value(Arg::Output);
        let Contraction { kept, reduced } = self.contraction(frame, slots, labels, keys, output)?;
        let operands: Vec<_> = slots.iter().map(|&slot| frame.primal(slot)).collect();
        let product = self.sites.arithmetic.unwrap();
        let sum = self.sites.accumulation.unwrap();
        let term = |b: &mut Self, at: &[ValueId]| {
            let left = b.read(operands[0], at[1])?;
            match operands.get(1) {
                Some(&right) => {
                    let right = b.read(right, at[2])?;
                    b.calc(Math::Mul, left, right, product)
                }
                None => Ok(left),
            }
        };
        let origin = self.int(0)?;
        let identity = self.zero(frame.element)?;
        let ty = Type::Scalar(frame.element);
        self.each(&kept, &vec![origin; slots.len() + 1], |b, at| {
            // Without reduced axes the reference stores the term itself, so
            // a negative zero survives.
            let value = if reduced.is_empty() {
                term(b, at)?
            } else {
                b.nest(&reduced, at, Some((ty, identity)), &mut |b, at, state| {
                    let value = term(b, at)?;
                    b.calc(Math::Add, state.unwrap(), value, sum).map(Some)
                })?
                .unwrap()
            };
            b.put(output, at[0], value)
        })
    }

    fn normalize(
        &mut self,
        frame: &Frame<'_>,
        source: usize,
        axis: usize,
        layer: bool,
    ) -> Result<(), Error> {
        let output = frame.value(Arg::Output);
        let input = frame.primal(source);
        let extents = frame.extents(source);
        let strides = self.strides(&extents, frame.buffers(source).into_iter().chain([output]))?;
        let (count, step) = (extents[axis], strides[axis]);
        let origin = self.int(0)?;
        self.each(&lanes(&extents, &strides, axis), &[origin], |b, at| {
            let base = at[0];
            let read = |b: &mut Self, i| {
                let at = b.offset(base, i, step)?;
                b.read(input, at)
            };
            if layer && frame.element == Scalar::F32 {
                let statistics = b.sites.arithmetic.unwrap();
                b.layer_lane32(count, (output, base, step), statistics, read)
                    .map(drop)
            } else if layer {
                b.layer_lane(count, (output, base, step), read).map(drop)
            } else if frame.element == Scalar::F32 {
                b.softmax_lane32(count, (output, base, step), read)
            } else {
                b.softmax_lane(count, (output, base, step), read)
            }
        })
    }

    /// Visit the rows of square matrices as `(offset, visible cells)`: row
    /// `i` of each matrix shows its first `i + 1` cells.
    pub(super) fn causal_rows(
        &mut self,
        extents: &[ValueId],
        strides: &[ValueId],
        mut body: impl FnMut(&mut Self, ValueId, ValueId) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let h = extents.len() - 2;
        self.same_extent(extents[h], extents[h + 1])?;
        let steps: Vec<_> = strides[..h].iter().copied().map(Some).collect();
        let origin = self.int(0)?;
        let one = self.int(1)?;
        self.each(&axes(&extents[..h], &[steps]), &[origin], |b, at| {
            b.fold(extents[h], None, |b, row, _| {
                let base = b.offset(at[0], row, strides[h])?;
                let visible = b.one(Op::WrapAdd(row, one))?;
                body(b, base, visible).map(|()| None)
            })
            .map(drop)
        })
    }

    /// The buffer starts zeroed, so the hidden cells already hold +0.
    fn causal(&mut self, frame: &Frame<'_>, source: usize) -> Result<(), Error> {
        let output = frame.value(Arg::Output);
        let input = frame.primal(source);
        let extents = frame.extents(source);
        let strides = self.strides(&extents, frame.buffers(source).into_iter().chain([output]))?;
        let unit = self.int(1)?;
        self.causal_rows(&extents, &strides, |b, base, visible| {
            b.softmax_lane32(visible, (output, base, unit), |b, i| {
                let at = b.one(Op::WrapAdd(base, i))?;
                b.read(input, at)
            })
        })
    }

    fn cross_entropy(
        &mut self,
        frame: &Frame<'_>,
        source: usize,
        labels: usize,
    ) -> Result<(), Error> {
        let bounds = self.sites.bounds.unwrap();
        let site = self.sites.arithmetic.unwrap();
        let token = self.sites.token.unwrap();
        let output = frame.value(Arg::Output);
        let (input, ids) = (frame.primal(source), frame.primal(labels));
        let extents = frame.extents(source);
        let strides = self.strides(&extents, frame.buffers(source))?;
        self.strides(
            &extents[..1],
            frame.buffers(labels).into_iter().chain([output]),
        )?;
        let width = extents[1];
        let zero = self.number(Scalar::F32, 0.)?;
        self.fold(extents[0], None, |b, row, _| {
            let label = b.token(ids, row, width, token)?;
            let base = b.one(Op::WrapMul(row, strides[0]))?;
            let read = |b: &mut Self, i| {
                let at = b.one(Op::WrapAdd(base, i))?;
                b.read(input, at)
            };
            let max = b.largest(Scalar::F32, width, &read)?;
            let total = b.total(width, Type::F32, zero, |b, i, total| {
                let x = read(b, i)?;
                let weight = b.weight32(x, max)?;
                b.calc(Math::Add, total, weight, bounds)
            })?;
            // The total is at least 1, so its logarithm is finite.
            let log = b.flagged(Op::CheckedLog(total), bounds)?;
            let score = read(b, label)?;
            let gap = b.calc(Math::Sub, max, score, site)?;
            let loss = b.calc(Math::Add, gap, log, site)?;
            b.put(output, row, loss).map(|()| None)
        })
        .map(drop)
    }

    /// Scaled scores of one query against every key, normalized in `row`.
    pub(super) fn attention_row(
        &mut self,
        shape: &AttentionShape,
        (query, from): (Cells, ValueId),
        (key, base): (Cells, ValueId),
        row: ValueId,
    ) -> Result<(), Error> {
        let site = self.sites.arithmetic.unwrap();
        let zero = self.number(Scalar::F64, 0.)?;
        let origin = self.int(0)?;
        let unit = self.int(1)?;
        self.fold(shape.keys, None, |b, j, _| {
            let start = b.offset(base, j, shape.depth)?;
            let dot = b.total(shape.depth, Type::F64, zero, |b, t, sum| {
                let at = b.one(Op::WrapAdd(from, t))?;
                let x = b.read(query, at)?;
                let at = b.one(Op::WrapAdd(start, t))?;
                let y = b.read(key, at)?;
                let term = b.calc(Math::Mul, x, y, site)?;
                b.calc(Math::Add, sum, term, site)
            })?;
            let score = b.calc(Math::Div, dot, shape.scale, site)?;
            b.put(row, j, score).map(|()| None)
        })?;
        self.softmax_lane(shape.keys, (row, origin, unit), |b, j| b.get(row, j))
    }

    /// Check that query, key and value agree, and that `rows` (the result or
    /// its adjoint) has one cell per batch, query and value column.
    pub(super) fn attention_shape(
        &mut self,
        frame: &Frame<'_>,
        slots: [usize; 3],
        rows: ValueId,
    ) -> Result<AttentionShape, Error> {
        let bounds = self.sites.bounds.unwrap();
        let [q, k, v] = slots.map(|slot| frame.extents(slot));
        let h = q.len() - 2;
        self.same_extent(q[h + 1], k[h + 1])?;
        self.same_extent(k[h], v[h])?;
        for axis in 0..h {
            self.same_extent(q[axis], k[axis])?;
            self.same_extent(q[axis], v[axis])?;
        }
        let mut result = q.clone();
        result[h + 1] = v[h + 1];
        let steps = [
            self.strides(&q, frame.buffers(slots[0]))?,
            self.strides(&k, frame.buffers(slots[1]))?,
            self.strides(&v, frame.buffers(slots[2]))?,
            self.strides(&result, [rows])?,
        ];
        // The offsets are the query's row, the batch's first key and first
        // value, and the result row. Only the first and last step per query.
        let queries = (0..=h)
            .map(|axis| Axis {
                extent: q[axis],
                steps: std::array::from_fn::<_, 4, _>(|i| {
                    (axis < h || i == 0 || i == 3).then(|| steps[i][axis])
                })
                .to_vec(),
            })
            .collect();
        let depth = self.one(Op::I64ToF64(q[h + 1]))?;
        Ok(AttentionShape {
            queries,
            depth: q[h + 1],
            keys: k[h],
            width: v[h + 1],
            scale: self.flagged(Op::CheckedSqrt(depth), bounds)?,
        })
    }

    fn attention(&mut self, frame: &Frame<'_>, slots: [usize; 3]) -> Result<(), Error> {
        let output = frame.value(Arg::Output);
        let row = frame.value(Arg::Scratch(0));
        let shape = self.attention_shape(frame, slots, output)?;
        self.exact_len(row, shape.keys)?;
        let [query, key, value] = slots.map(|slot| frame.primal(slot));
        let site = self.sites.arithmetic.unwrap();
        let zero = self.number(Scalar::F64, 0.)?;
        let origin = self.int(0)?;
        self.each(&shape.queries, &[origin; 4], |b, at| {
            let [q, k, v, o] = *at else { unreachable!() };
            b.attention_row(&shape, (query, q), (key, k), row)?;
            b.fold(shape.width, None, |b, h, _| {
                let at = b.one(Op::WrapAdd(o, h))?;
                b.put(output, at, zero).map(|()| None)
            })?;
            b.fold(shape.keys, None, |b, j, _| {
                let p = b.get(row, j)?;
                let from = b.offset(v, j, shape.width)?;
                b.fold(shape.width, None, |b, h, _| {
                    let at = b.one(Op::WrapAdd(from, h))?;
                    let y = b.read(value, at)?;
                    let term = b.calc(Math::Mul, p, y, site)?;
                    let at = b.one(Op::WrapAdd(o, h))?;
                    let old = b.get(output, at)?;
                    let new = b.calc(Math::Add, old, term, site)?;
                    b.put(output, at, new).map(|()| None)
                })
            })
            .map(drop)
        })
    }
}

pub(super) struct AttentionShape {
    /// Loops over batches, then queries.
    pub(super) queries: Vec<Axis>,
    pub(super) depth: ValueId,
    pub(super) keys: ValueId,
    pub(super) width: ValueId,
    /// The square root of the depth.
    pub(super) scale: ValueId,
}
