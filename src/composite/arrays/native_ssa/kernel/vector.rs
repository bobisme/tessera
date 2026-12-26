//! Kernels of integer-vector programs whose results the launcher describes as
//! `Layout` stages: maps, windows, scans, indexed sums, frequency tables and
//! bounded ordering. Slots hold integers or binary64 values in 64-bit cells.
//!
//! Each kernel follows the algorithm stock Rust uses, so none is slower by
//! more than a constant factor, and replays the reference order to fail.
use super::layout::{Arg, Frame};
use super::nest::Cells;
use super::order::Work;
use super::*;
use crate::indexed;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) enum Vector<'a> {
    Abs,
    Sign,
    Reverse,
    /// Integers as binary64.
    ToF64,
    /// Binary64 arithmetic with either operand an integer.
    Real(Math, [usize; 2]),
    /// The quotient of integers, and which of them are at most 2^53 in size.
    Quotient([usize; 2], [bool; 2]),
    Product,
    RealSum,
    Lag(i64),
    /// Checked sums of `width` cells, one every `step`.
    Windows {
        width: i64,
        step: i64,
    },
    Scan,
    Indexed(&'a indexed::Program),
    /// The same for `∑i,j (x[i] - x[j])²`, with the failures of
    /// `indexed::distance`.
    Distance(&'a indexed::Program),
    /// First-occurrence `(key, count)` rows, using one scratch table.
    Frequencies,
    /// The ascending sort. A bounded one keeps the first (or last) cells,
    /// still ascending, and sorts a long prefix in an extra scratch buffer.
    Sort {
        bounded: bool,
        last: bool,
    },
    /// Keys of a frequency table by count; ties keep their row order.
    KeysByCount {
        descending: bool,
        bounded: bool,
    },
}

/// Counts and row numbers share one ordering word, so each stays below this.
const HALF: i64 = 1 << 32;

/// The parts of the size of a window this wide cannot overflow.
const MAX_SIZED_WIDTH: i64 = 1 << 30;

impl Vector<'_> {
    /// The same operation, with its slots numbered anew.
    pub(super) fn renumber(self, number: impl Fn(usize) -> usize) -> Self {
        match self {
            Self::Real(math, operands) => Self::Real(math, operands.map(number)),
            Self::Quotient(operands, small) => Self::Quotient(operands.map(number), small),
            Self::Abs
            | Self::Sign
            | Self::Reverse
            | Self::ToF64
            | Self::Product
            | Self::RealSum
            | Self::Lag(_)
            | Self::Windows { width: _, step: _ }
            | Self::Scan
            | Self::Indexed(_)
            | Self::Distance(_)
            | Self::Frequencies
            | Self::Sort {
                bounded: _,
                last: _,
            }
            | Self::KeysByCount {
                descending: _,
                bounded: _,
            } => self,
        }
    }

    /// The sites of an indexed reduction, which come before the shared ones.
    pub(super) fn sites(
        self,
        module: &mut Module,
        operation: &str,
        origin: &Origin,
    ) -> Result<Vec<SiteId>, Error> {
        let count = match self {
            Self::Indexed(program) => program.reduction().operations.len() + 1,
            Self::Distance(_) => 3,
            _ => return Ok(vec![]),
        };
        let origin = module.add_origin(origin.clone());
        (0..count)
            .map(|_| {
                module.add_failure_site(FailureSite {
                    class: FailureClass::Arithmetic,
                    operation: operation.into(),
                    message: None,
                    origin: Some(origin),
                })
            })
            .collect()
    }
}

impl LoopBuilder<'_, '_> {
    /// `steps` are the sites of an indexed reduction.
    pub(super) fn vector(
        &mut self,
        frame: &Frame<'_>,
        source: usize,
        kernel: Vector<'_>,
        steps: &[SiteId],
    ) -> Result<Vec<ValueId>, Error> {
        let b = self;
        let output = frame.value(Arg::Output);
        let x = frame.value(Arg::Primal(source));
        let site = b.sites.arithmetic.unwrap();
        match kernel {
            Vector::Abs => b.map(x, output, |b, x| {
                let zero = b.int(0)?;
                let negated = b.calc(Math::Sub, zero, x, site)?;
                let positive = b.one(Op::Compare(Compare::Gt, x, zero))?;
                b.one(Op::Select(positive, x, negated))
            })?,
            Vector::Sign => b.map(x, output, |b, x| {
                let [low, zero, high] = [b.int(-1)?, b.int(0)?, b.int(1)?];
                let positive = b.one(Op::Compare(Compare::Gt, x, zero))?;
                let negative = b.one(Op::Compare(Compare::Lt, x, zero))?;
                let rest = b.one(Op::Select(negative, low, zero))?;
                b.one(Op::Select(positive, high, rest))
            })?,
            Vector::Reverse => {
                let n = b.one(Op::Len(x))?;
                b.exact_len(output, n)?;
                let one = b.int(1)?;
                let last = b.one(Op::WrapSub(n, one))?;
                b.repeat(n, |b, i| {
                    let from = b.one(Op::WrapSub(last, i))?;
                    let value = b.get(x, from)?;
                    b.put(output, i, value)
                })?;
            }
            Vector::ToF64 => {
                let n = b.one(Op::Len(output))?;
                let cells = frame.primal(source);
                if let Cells::Buffer(buffer) = cells {
                    b.exact_len(buffer, n)?;
                }
                b.repeat(n, |b, i| {
                    let value = b.read(cells, i)?;
                    let value = b.one(Op::I64ToF64(value))?;
                    b.put(output, i, value)
                })?;
            }
            Vector::Real(math, operands) => b.real(frame, math, operands, None, output)?,
            Vector::Quotient(operands, small) => {
                b.real(frame, Math::Div, operands, Some(small), output)?;
            }
            Vector::Product => {
                let one = b.int(1)?;
                let n = b.one(Op::Len(x))?;
                let result = b.total(n, Type::I64, one, |b, i, product| {
                    let value = b.get(x, i)?;
                    b.calc(Math::Mul, product, value, site)
                })?;
                b.scalar(output, result)?;
            }
            Vector::RealSum => {
                // The reference starts at -0, which an empty sum returns. A
                // partial sum that overflows can never become finite again.
                let start = b.number(Scalar::F64, -0.)?;
                let n = b.one(Op::Len(x))?;
                let result = b.total(n, Type::F64, start, |b, i, sum| {
                    let value = b.get(x, i)?;
                    b.calc(Math::Add, sum, value, site)
                })?;
                b.scalar(output, result)?;
            }
            Vector::Lag(lag) => {
                let count = b.windows(x, lag + 1, 1)?;
                b.exact_len(output, count)?;
                let lag = b.int(lag)?;
                b.repeat(count, |b, i| {
                    let old = b.get(x, i)?;
                    let at = b.one(Op::WrapAdd(i, lag))?;
                    let new = b.get(x, at)?;
                    let change = b.calc(Math::Sub, new, old, site)?;
                    b.put(output, i, change)
                })?;
            }
            Vector::Windows { width, step } => b.window_sums(x, output, width, step)?,
            Vector::Scan => {
                let n = b.one(Op::Len(x))?;
                b.exact_len(output, n)?;
                let zero = b.int(0)?;
                b.total(n, Type::I64, zero, |b, i, sum| {
                    let value = b.get(x, i)?;
                    let sum = b.calc(Math::Add, sum, value, site)?;
                    b.put(output, i, sum)?;
                    Ok(sum)
                })?;
            }
            Vector::Indexed(program) => {
                let result = b.indexed(program, x, steps, true)?;
                b.scalar(output, result)?;
            }
            Vector::Distance(program) => {
                let &[difference, energy, whole] = steps else {
                    unreachable!("three sites")
                };
                let n = b.one(Op::Len(x))?;
                let zero = b.int(0)?;
                // These come first, and their order depends on the items.
                b.total(n, Type::I64, zero, |b, i, sum| {
                    let [first, value] = [b.get(x, zero)?, b.get(x, i)?];
                    let apart = b.calc(Math::Sub, value, first, difference)?;
                    let square = b.calc(Math::Mul, apart, apart, energy)?;
                    b.calc(Math::Add, sum, square, energy)
                })?;
                // No term is negative, so a term or a part of the sum that
                // does not fit means that the whole does not.
                let sites = vec![whole; program.reduction().operations.len() + 1];
                let result = b.indexed(program, x, &sites, false)?;
                b.scalar(output, result)?;
            }
            Vector::Frequencies => {
                let table = frame.value(Arg::Scratch(0));
                return Ok(vec![b.frequencies(x, output, table)?]);
            }
            Vector::Sort { bounded: false, .. } => {
                let n = b.one(Op::Len(x))?;
                let work = [output, scratch(frame, 0), scratch(frame, 1)];
                b.radix(n, 0, &|b, i| b.get(x, i), work)?;
            }
            Vector::Sort { last, .. } => {
                let n = b.one(Op::Len(x))?;
                let m = b.one(Op::Len(output))?;
                let zero = b.int(0)?;
                let sparse = b.sparse(m, n)?;
                // `-1 - x` reverses the order of every integer.
                let flip = |b: &mut Self_, value| {
                    let low = b.int(-1)?;
                    b.one(Op::WrapSub(low, value))
                };
                let heap = |b: &mut Self_| {
                    b.smallest(output, n, |b, i| {
                        let value = b.get(x, i)?;
                        if last { flip(b, value) } else { Ok(value) }
                    })?;
                    if !last {
                        return Ok(zero);
                    }
                    let [one, two] = [b.int(1)?, b.int(2)?];
                    let bounds = b.sites.bounds.unwrap();
                    let end = b.one(Op::WrapSub(m, one))?;
                    let rounded = b.one(Op::WrapAdd(m, one))?;
                    let half = b.calc(Math::Div, rounded, two, bounds)?;
                    b.repeat(half, |b, i| {
                        let j = b.one(Op::WrapSub(end, i))?;
                        let [left, right] = [b.get(output, i)?, b.get(output, j)?];
                        let [left, right] = [flip(b, left)?, flip(b, right)?];
                        b.put(output, i, right)?;
                        b.put(output, j, left)
                    })?;
                    Ok(zero)
                };
                b.choose(sparse, Type::I64, heap, |b| {
                    let work = [0, 1, 2].map(|at| scratch(frame, at));
                    b.radix(n, 0, &|b, i| b.get(x, i), work)?;
                    let skipped = b.one(Op::WrapSub(n, m))?;
                    b.copy_range(work[0], if last { skipped } else { zero }, output)?;
                    Ok(zero)
                })?;
            }
            Vector::KeysByCount {
                descending,
                bounded,
            } => {
                let first = if bounded { scratch(frame, 2) } else { output };
                let work = [first, scratch(frame, 0), scratch(frame, 1)];
                b.keys_by_count(x, output, descending, bounded, work)?;
            }
        }
        Ok(vec![])
    }
}

fn scratch(frame: &Frame<'_>, at: usize) -> ValueId {
    frame.value(Arg::Scratch(at))
}

/// Least and greatest value, right only if `known`.
#[derive(Clone, Copy)]
struct Range {
    ends: [ValueId; 2],
    known: ValueId,
}

/// See `LoopBuilder::row_weights`. The rest is right only if `known`.
struct RowWeights {
    exact: Vec<ValueId>,
    /// For each power of the second value, the coefficients of the powers of the
    /// first, and the bounds of the partial sums.
    columns: BTreeMap<usize, (Vec<i64>, [ValueId; 2])>,
    known: ValueId,
}

/// Names the builder inside closures that cannot say `Self`.
type Self_<'a, 'b> = LoopBuilder<'a, 'b>;

impl LoopBuilder<'_, '_> {
    /// Run `body` for each index below `count`.
    pub(super) fn repeat(
        &mut self,
        count: ValueId,
        body: impl FnOnce(&mut Self, ValueId) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.fold(count, None, |b, i, _| body(b, i).map(|()| None))
            .map(drop)
    }

    fn map(
        &mut self,
        source: ValueId,
        output: ValueId,
        body: impl FnOnce(&mut Self, ValueId) -> Result<ValueId, Error>,
    ) -> Result<(), Error> {
        let n = self.one(Op::Len(source))?;
        self.exact_len(output, n)?;
        self.repeat(n, |b, i| {
            let value = b.get(source, i)?;
            let value = body(b, value)?;
            b.put(output, i, value)
        })
    }

    /// Store the only cell of a rank-zero result.
    fn scalar(&mut self, output: ValueId, value: ValueId) -> Result<(), Error> {
        let zero = self.int(0)?;
        self.put(output, zero, value)
    }

    /// Checked arithmetic whose failure selects a path instead of stopping.
    fn attempt(
        &mut self,
        op: Math,
        lhs: ValueId,
        rhs: ValueId,
    ) -> Result<(ValueId, ValueId), Error> {
        let op = Op::Checked(op, lhs, rhs);
        let results = self.b.emit(self.current, op, self.metadata.clone())?;
        Ok((results[0], results[1]))
    }

    fn both(&mut self, left: ValueId, right: ValueId) -> Result<ValueId, Error> {
        let no = self.one(Op::Const(Constant::Bool(false)))?;
        self.one(Op::Select(left, right, no))
    }

    /// Whether the product of nonnegative `factors` is an `i64`.
    fn fits(&mut self, start: ValueId, factors: &[ValueId]) -> Result<ValueId, Error> {
        let mut product = self.int(1)?;
        let mut fits = start;
        let no = self.one(Op::Const(Constant::Bool(false)))?;
        for &factor in factors {
            let (next, failed) = self.attempt(Math::Mul, product, factor)?;
            fits = self.one(Op::Select(failed, no, fits))?;
            product = next;
        }
        Ok(fits)
    }

    /// Track the least and greatest value seen by a loop.
    pub(super) fn widen(
        &mut self,
        [lo, hi]: [ValueId; 2],
        x: ValueId,
    ) -> Result<[ValueId; 2], Error> {
        let below = self.one(Op::Compare(Compare::Lt, x, lo))?;
        let above = self.one(Op::Compare(Compare::Gt, x, hi))?;
        Ok([
            self.one(Op::Select(below, x, lo))?,
            self.one(Op::Select(above, x, hi))?,
        ])
    }

    /// `max(1, |lo|, |hi|)` for `lo <= 0 <= hi`, and whether it is an `i64`.
    fn magnitude(&mut self, [lo, hi]: [ValueId; 2]) -> Result<(ValueId, ValueId), Error> {
        let [zero, one] = [self.int(0)?, self.int(1)?];
        let (mut most, failed) = self.attempt(Math::Sub, zero, lo)?;
        for other in [hi, one] {
            let above = self.one(Op::Compare(Compare::Gt, other, most))?;
            most = self.one(Op::Select(above, other, most))?;
        }
        let [yes, no] = [true, false].map(|value| Op::Const(Constant::Bool(value)));
        let [yes, no] = [self.one(yes)?, self.one(no)?];
        Ok((most, self.one(Op::Select(failed, no, yes))?))
    }

    /// How many windows of `width` cells, `step` apart, fit in `source`.
    fn windows(&mut self, source: ValueId, width: i64, step: i64) -> Result<ValueId, Error> {
        let n = self.one(Op::Len(source))?;
        let [zero, one, width] = [self.int(0)?, self.int(1)?, self.int(width)?];
        let mut rest = self.one(Op::WrapSub(n, width))?;
        let none = self.one(Op::Compare(Compare::Lt, rest, zero))?;
        if step != 1 {
            let step = self.int(step)?;
            rest = self.calc(Math::Div, rest, step, self.sites.bounds.unwrap())?;
        }
        let count = self.one(Op::WrapAdd(rest, one))?;
        self.one(Op::Select(none, zero, count))
    }

    fn real(
        &mut self,
        frame: &Frame<'_>,
        math: Math,
        operands: [usize; 2],
        quotient: Option<[bool; 2]>,
        output: ValueId,
    ) -> Result<(), Error> {
        let zero_divisor = self.sites.arithmetic.unwrap();
        let overflow = self.sites.accumulation.unwrap();
        let n = self.one(Op::Len(output))?;
        let cells = operands.map(|slot| (frame.primal(slot), frame.slot(slot)));
        for (cells, _) in cells {
            if let Cells::Buffer(buffer) = cells {
                self.exact_len(buffer, n)?;
            }
        }
        self.repeat(n, |b, i| {
            let mut read = |(cells, scalar)| {
                let value = b.read(cells, i)?;
                if scalar == Scalar::I64 && quotient.is_none() {
                    b.one(Op::I64ToF64(value))
                } else {
                    Ok(value)
                }
            };
            let [left, right] = [read(cells[0])?, read(cells[1])?];
            if math == Math::Div {
                let zero = match quotient {
                    Some(_) => b.int(0)?,
                    None => b.number(Scalar::F64, 0.)?,
                };
                let bad = b.one(Op::Compare(Compare::Eq, right, zero))?;
                b.guard(bad, zero_divisor, Some(i))?;
            }
            let value = match quotient {
                Some(small) => {
                    let metadata = b.metadata.clone();
                    ratio::quotient(b.b, &mut b.current, [left, right], small, &metadata)?
                }
                None => b.calc(math, left, right, overflow)?,
            };
            b.put(output, i, value)
        })
    }

    /// Each window's cells are added in order, which fails at the first partial
    /// sum that overflows. When none can, overlapping windows slide instead: if
    /// the largest cell shows it for all of them at once, and otherwise each
    /// window for which the sizes of its own cells show it.
    fn window_sums(
        &mut self,
        x: ValueId,
        output: ValueId,
        width: i64,
        step: i64,
    ) -> Result<(), Error> {
        let site = self.sites.arithmetic.unwrap();
        let count = self.windows(x, width, step)?;
        self.exact_len(output, count)?;
        let [zero, one] = [self.int(0)?, self.int(1)?];
        let [cells, stride] = [self.int(width)?, self.int(step)?];
        let window = |b: &mut Self, i| {
            let base = b.one(Op::WrapMul(i, stride))?;
            b.total(cells, Type::I64, zero, |b, j, sum| {
                let at = b.one(Op::WrapAdd(base, j))?;
                let value = b.get(x, at)?;
                b.calc(Math::Add, sum, value, site)
            })
        };
        if step != 1 || width == 1 || width > MAX_SIZED_WIDTH {
            return self.repeat(count, |b, i| {
                let sum = window(b, i)?;
                b.put(output, i, sum)
            });
        }
        let n = self.one(Op::Len(x))?;
        let start = [(Type::I64, zero); 2];
        let range = self.folds(n, &start, |b, i, range| {
            let value = b.get(x, i)?;
            b.widen([range[0], range[1]], value).map(Vec::from)
        })?;
        let (most, known) = self.magnitude([range[0], range[1]])?;
        let safe = self.fits(known, &[most, cells])?;
        self.choose(
            safe,
            Type::I64,
            |b| {
                let nonempty = b.one(Op::Compare(Compare::Gt, count, zero))?;
                let before = b.one(Op::WrapSub(cells, one))?;
                let head = b.one(Op::Select(nonempty, before, zero))?;
                let sum = b.total(head, Type::I64, zero, |b, i, sum| {
                    let value = b.get(x, i)?;
                    b.one(Op::WrapAdd(sum, value))
                })?;
                b.total(count, Type::I64, sum, |b, i, sum| {
                    let end = b.one(Op::WrapAdd(i, before))?;
                    let new = b.get(x, end)?;
                    let sum = b.one(Op::WrapAdd(sum, new))?;
                    b.put(output, i, sum)?;
                    let old = b.get(x, i)?;
                    b.one(Op::WrapSub(sum, old))
                })
            },
            |b| {
                b.sized_windows(x, output, cells, count, window)
                    .map(|()| zero)
            },
        )
        .map(drop)
    }

    /// Slide the sum and the size of the window's cells, the sum of their
    /// negated absolute values. If that fits, so does every partial sum, and
    /// the sum is right although it wraps. The size is kept in two parts that
    /// cannot overflow. `window` adds the cells of one window in order.
    fn sized_windows(
        &mut self,
        x: ValueId,
        output: ValueId,
        cells: ValueId,
        count: ValueId,
        window: impl FnOnce(&mut Self, ValueId) -> Result<ValueId, Error>,
    ) -> Result<(), Error> {
        let [zero, one] = [self.int(0)?, self.int(1)?];
        let nonempty = self.one(Op::Compare(Compare::Gt, count, zero))?;
        let before = self.one(Op::WrapSub(cells, one))?;
        let head = self.one(Op::Select(nonempty, before, zero))?;
        let start = [(Type::I64, zero); 3];
        // All cells but the last of the first window, then one more each time.
        let state = self.folds(head, &start, |b, i, state| {
            let value = b.get(x, i)?;
            b.slide(state, value, Op::WrapAdd)
        })?;
        let start: Vec<_> = state.into_iter().map(|value| (Type::I64, value)).collect();
        self.folds(count, &start, |b, i, state| {
            let end = b.one(Op::WrapAdd(i, before))?;
            let new = b.get(x, end)?;
            let state = b.slide(state, new, Op::WrapAdd)?;
            // The size is above -2^63 if its high part is above -2^31.
            let (carry, _) = b.halves(state[2])?;
            let high = b.one(Op::WrapAdd(state[1], carry))?;
            let limit = b.int(-1 << 31)?;
            let safe = b.one(Op::Compare(Compare::Gt, high, limit))?;
            let sum = b.choose(safe, Type::I64, |_| Ok(state[0]), |b| window(b, i))?;
            b.put(output, i, sum)?;
            let old = b.get(x, i)?;
            b.slide(&state, old, Op::WrapSub)
        })
        .map(drop)
    }

    /// Add a cell to a window's sum and to the two parts of its size, or take
    /// it away.
    fn slide(
        &mut self,
        state: &[ValueId],
        cell: ValueId,
        op: impl Fn(ValueId, ValueId) -> Op,
    ) -> Result<Vec<ValueId>, Error> {
        let zero = self.int(0)?;
        // The negated size of every `i64` is one.
        let negated = self.one(Op::WrapSub(zero, cell))?;
        let positive = self.one(Op::Compare(Compare::Gt, cell, zero))?;
        let size = self.one(Op::Select(positive, negated, cell))?;
        let (high, low) = self.halves(size)?;
        [cell, high, low]
            .into_iter()
            .zip(state)
            .map(|(part, &sum)| self.one(op(sum, part)))
            .collect()
    }

    /// `value` as `high * 2^32 + low`, both with its sign.
    fn halves(&mut self, value: ValueId) -> Result<(ValueId, ValueId), Error> {
        let half = self.int(HALF)?;
        let high = self.calc(Math::Div, value, half, self.sites.bounds.unwrap())?;
        let whole = self.one(Op::WrapMul(high, half))?;
        Ok((high, self.one(Op::WrapSub(value, whole))?))
    }

    /// Sum the expression over every index tuple, failing where the reference
    /// loops do. If the least and greatest value show that no operation of a
    /// term overflows, the work is linear in the input:
    ///
    /// - If no partial sum can leave `i64` either, power sums give the result.
    /// - Otherwise they give the sum of each row, the terms of one first index.
    ///   Only a row in which a partial sum may leave `i64` is added term by
    ///   term, which finds the first failure.
    ///
    /// All of that arithmetic wraps, which does not matter for a result that
    /// is known to fit.
    fn indexed(
        &mut self,
        program: &indexed::Program,
        x: ValueId,
        sites: &[SiteId],
        // Whether a failure says at which indices.
        places: bool,
    ) -> Result<ValueId, Error> {
        let reduction = program.reduction();
        let n = self.one(Op::Len(x))?;
        let zero = self.int(0)?;
        let term = |b: &mut Self, sum, cells: [ValueId; 2], at: [ValueId; 2]| {
            let mut values = Vec::with_capacity(reduction.operations.len());
            let checked = |b: &mut Self, math, left, right, site| {
                let (value, failed) = b.attempt(math, left, right)?;
                if places {
                    b.guard_pair(failed, site, at)?;
                } else {
                    b.guard(failed, site, None)?;
                }
                Ok::<_, Error>(value)
            };
            for (operation, &site) in reduction.operations.iter().zip(sites) {
                let (math, left, right) = match *operation {
                    indexed::Op::Read(axis) => {
                        values.push(cells[axis]);
                        continue;
                    }
                    indexed::Op::Add(l, r) => (Math::Add, l, r),
                    indexed::Op::Sub(l, r) => (Math::Sub, l, r),
                    indexed::Op::Mul(l, r) => (Math::Mul, l, r),
                };
                let value = checked(b, math, values[left], values[right], site)?;
                values.push(value);
            }
            let last = *values.last().expect("nonempty indexed expression");
            checked(b, Math::Add, sum, last, *sites.last().unwrap())
        };
        // Add the terms of one first index in order.
        let row = |b: &mut Self, i, sum| {
            let left = b.get(x, i)?;
            if reduction.axes == 1 {
                return term(b, sum, [left; 2], [i, zero]);
            }
            b.total(n, Type::I64, sum, |b, j, sum| {
                let right = b.get(x, j)?;
                term(b, sum, [left, right], [i, j])
            })
        };
        let direct = |b: &mut Self| b.total(n, Type::I64, zero, |b, i, sum| row(b, i, sum));
        let Some(plan) = program.plan() else {
            return direct(self);
        };
        let field = &plan.fields[0];
        // A row needs powers that cancel in the sum of all rows.
        let powers = field.pointwise.keys().map(|&(_, j)| j).max();
        let powers = plan.max_power.max(powers.unwrap_or(0));
        // Least and greatest value, then wrapping sums of each power.
        let mut start = vec![
            (Type::I64, self.int(i64::MAX)?),
            (Type::I64, self.int(i64::MIN)?),
        ];
        start.resize(2 + powers, (Type::I64, zero));
        let state = self.folds(n, &start, |b, i, state| {
            let value = b.get(x, i)?;
            let mut next = b.widen([state[0], state[1]], value)?.to_vec();
            let mut power = value;
            for (at, &sum) in state[2..].iter().enumerate() {
                if at != 0 {
                    power = b.one(Op::WrapMul(power, value))?;
                }
                next.push(b.one(Op::WrapAdd(sum, power))?);
            }
            Ok(next)
        })?;
        let sums: Vec<_> = [n].into_iter().chain(state[2..].iter().copied()).collect();
        let term_range = self.term_range(reduction.operations, [state[0], state[1]])?;
        let row_range = self.repeated(term_range, n)?;
        let power_sums = |b: &mut Self| {
            let mut total = zero;
            for (&(left, right), &coefficient) in &field.terms {
                let coefficient = b.int(coefficient)?;
                let mut value = b.one(Op::WrapMul(coefficient, sums[left]))?;
                if field.axes == 2 {
                    value = b.one(Op::WrapMul(value, sums[right]))?;
                }
                total = b.one(Op::WrapAdd(total, value))?;
            }
            Ok(total)
        };
        if field.axes == 1 {
            return self.choose(row_range.known, Type::I64, power_sums, direct);
        }
        let whole = self.repeated(row_range, n)?;
        self.choose(whole.known, Type::I64, power_sums, |b| {
            b.choose(
                term_range.known,
                Type::I64,
                |b| {
                    let partial = b.partial_powers(x, n, powers)?;
                    let weights = b.row_weights(&field.pointwise, &sums, &partial)?;
                    b.total(n, Type::I64, zero, |b, i, sum| {
                        let value = b.get(x, i)?;
                        let next = b.whole_row(value, sum, &weights)?;
                        let safe = b.stays(sum, next, term_range, row_range)?;
                        let near = |b: &mut Self| {
                            let partial = b.partial_row(value, &weights)?;
                            let safe = b.stays(sum, next, term_range, partial)?;
                            b.choose(safe, Type::I64, |_| Ok(next.0), |b| row(b, i, sum))
                        };
                        b.choose(safe, Type::I64, |_| Ok(next.0), near)
                    })
                },
                direct,
            )
        })
    }

    /// Bounds of a term for values between `ends`, known if every operation
    /// that the reference evaluates stays in `i64`. Follows
    /// `Reduction::interval`.
    fn term_range(
        &mut self,
        operations: &[indexed::Op],
        ends: [ValueId; 2],
    ) -> Result<Range, Error> {
        let zero = self.int(0)?;
        let mut known = self.one(Op::Const(Constant::Bool(true)))?;
        let mut ranges: Vec<[ValueId; 2]> = Vec::with_capacity(operations.len());
        let same = |a: usize, b: usize| {
            a == b
                || matches!((operations[a], operations[b]),
                    (indexed::Op::Read(a), indexed::Op::Read(b)) if a == b)
        };
        for &operation in operations {
            let mut checked = |b: &mut Self, math, left, right| {
                let (value, failed) = b.attempt(math, left, right)?;
                known = b.unless(failed, known)?;
                Ok::<_, Error>(value)
            };
            let range = match operation {
                indexed::Op::Read(_) => ends,
                indexed::Op::Sub(l, r) if same(l, r) => [zero; 2],
                indexed::Op::Add(l, r) => {
                    let ([a, b], [c, d]) = (ranges[l], ranges[r]);
                    [
                        checked(self, Math::Add, a, c)?,
                        checked(self, Math::Add, b, d)?,
                    ]
                }
                indexed::Op::Sub(l, r) => {
                    let ([a, b], [c, d]) = (ranges[l], ranges[r]);
                    [
                        checked(self, Math::Sub, a, d)?,
                        checked(self, Math::Sub, b, c)?,
                    ]
                }
                indexed::Op::Mul(l, r) => {
                    let ([a, b], [c, d]) = (ranges[l], ranges[r]);
                    let mut corners = vec![];
                    for (left, right) in [(a, c), (a, d), (b, c), (b, d)] {
                        corners.push(checked(self, Math::Mul, left, right)?);
                    }
                    if same(l, r) {
                        // A square: its least value is 0 if the range has 0.
                        let [low, high] = self.widen([corners[0]; 2], corners[3])?;
                        let below = self.one(Op::Compare(Compare::Le, a, zero))?;
                        let above = self.one(Op::Compare(Compare::Ge, b, zero))?;
                        let crosses = self.both(below, above)?;
                        [self.one(Op::Select(crosses, zero, low))?, high]
                    } else {
                        let mut range = [corners[0]; 2];
                        for &corner in &corners[1..] {
                            range = self.widen(range, corner)?;
                        }
                        range
                    }
                }
            };
            ranges.push(range);
        }
        let ends = *ranges.last().expect("nonempty indexed expression");
        Ok(Range { ends, known })
    }

    /// Bounds of every partial sum of `count` values in `range`, so with 0.
    fn repeated(&mut self, range: Range, count: ValueId) -> Result<Range, Error> {
        let zero = self.int(0)?;
        let mut known = range.known;
        let [low, high] = self.widen([zero; 2], range.ends[0])?;
        let [low, high] = self.widen([low, high], range.ends[1])?;
        let mut ends = [low, high];
        for end in &mut ends {
            let (value, failed) = self.attempt(Math::Mul, *end, count)?;
            known = self.unless(failed, known)?;
            *end = value;
        }
        Ok(Range { ends, known })
    }

    /// Bounds of the partial sums of each power from 0, and whether all of
    /// them fit.
    fn partial_powers(
        &mut self,
        x: ValueId,
        n: ValueId,
        powers: usize,
    ) -> Result<(Vec<[ValueId; 2]>, ValueId), Error> {
        let zero = self.int(0)?;
        let yes = self.one(Op::Const(Constant::Bool(true)))?;
        // The sum of each power, and the least and the greatest one so far.
        let mut start = vec![(Type::BOOL, yes)];
        start.resize(1 + 3 * powers, (Type::I64, zero));
        let state = self.folds(n, &start, |b, i, state| {
            let value = b.get(x, i)?;
            let mut known = state[0];
            let mut power = value;
            let mut next = vec![];
            for (at, sums) in state[1..].chunks_exact(3).enumerate() {
                if at != 0 {
                    let (product, failed) = b.attempt(Math::Mul, power, value)?;
                    known = b.unless(failed, known)?;
                    power = product;
                }
                let (sum, failed) = b.attempt(Math::Add, sums[0], power)?;
                known = b.unless(failed, known)?;
                next.push(sum);
                next.extend(b.widen([sums[1], sums[2]], sum)?);
            }
            Ok([known].into_iter().chain(next).collect())
        })?;
        let ends = state[1..].chunks_exact(3).map(|sums| [sums[1], sums[2]]);
        Ok(([[zero, n]].into_iter().chain(ends).collect(), state[0]))
    }

    /// A row's sum is a polynomial of its value. Its coefficients from power 0,
    /// wrapped, and what bounds its partial sums.
    fn row_weights(
        &mut self,
        pointwise: &indexed::plan::Terms,
        sums: &[ValueId],
        (partial, known): &(Vec<[ValueId; 2]>, ValueId),
    ) -> Result<RowWeights, Error> {
        let zero = self.int(0)?;
        let degree = pointwise.keys().map(|&(i, _)| i).max().unwrap_or(0);
        let mut weights = RowWeights {
            exact: vec![zero; degree + 1],
            columns: BTreeMap::new(),
            known: *known,
        };
        for (&(i, j), &coefficient) in pointwise {
            let factor = self.int(coefficient)?;
            let part = self.one(Op::WrapMul(factor, sums[j]))?;
            weights.exact[i] = self.one(Op::WrapAdd(weights.exact[i], part))?;
            let column = weights.columns.entry(j);
            let (coefficients, _) = column.or_insert_with(|| (vec![], partial[j]));
            coefficients.resize(i + 1, 0);
            coefficients[i] = coefficient;
        }
        Ok(weights)
    }

    /// Bounds of the partial sums of the row of `value`. Each is a sum of
    /// partial sums of powers, times what the first value makes of each power.
    fn partial_row(&mut self, value: ValueId, weights: &RowWeights) -> Result<Range, Error> {
        let zero = self.int(0)?;
        let mut known = weights.known;
        let mut ends = [zero; 2];
        for (coefficients, partial) in weights.columns.values() {
            let mut checked = |b: &mut Self, math, left, right| {
                let (value, failed) = b.attempt(math, left, right)?;
                known = b.unless(failed, known)?;
                Ok::<_, Error>(value)
            };
            let (&last, rest) = coefficients.split_last().expect("a coefficient");
            let mut factor = self.int(last)?;
            for &coefficient in rest.iter().rev() {
                factor = checked(self, Math::Mul, factor, value)?;
                if coefficient != 0 {
                    let coefficient = self.int(coefficient)?;
                    factor = checked(self, Math::Add, factor, coefficient)?;
                }
            }
            let [one, other] = [
                checked(self, Math::Mul, factor, partial[0])?,
                checked(self, Math::Mul, factor, partial[1])?,
            ];
            let [low, high] = self.widen([one; 2], other)?;
            ends = [
                checked(self, Math::Add, ends[0], low)?,
                checked(self, Math::Add, ends[1], high)?,
            ];
        }
        Ok(Range { ends, known })
    }

    /// `sum` with the whole row of `value`, and whether that overflows. Right
    /// only if the row's own sum fits.
    fn whole_row(
        &mut self,
        value: ValueId,
        sum: ValueId,
        weights: &RowWeights,
    ) -> Result<(ValueId, ValueId), Error> {
        let mut exact = self.int(0)?;
        for &weight in weights.exact.iter().rev() {
            exact = self.one(Op::WrapMul(exact, value))?;
            exact = self.one(Op::WrapAdd(exact, weight))?;
        }
        self.attempt(Math::Add, sum, exact)
    }

    /// Whether no partial sum leaves `i64` on the way from `sum` to `next`, if
    /// those of the row alone are in `row`.
    fn stays(
        &mut self,
        sum: ValueId,
        (_, failed): (ValueId, ValueId),
        term: Range,
        row: Range,
    ) -> Result<ValueId, Error> {
        let zero = self.int(0)?;
        let mut inside = row.known;
        for end in row.ends {
            let (_, failed) = self.attempt(Math::Add, sum, end)?;
            inside = self.unless(failed, inside)?;
        }
        // Partial sums of terms with one sign lie between `sum` and `next`.
        let above = self.one(Op::Compare(Compare::Ge, term.ends[0], zero))?;
        let below = self.one(Op::Compare(Compare::Le, term.ends[1], zero))?;
        let one_sign = self.one(Op::Select(above, above, below))?;
        let reached = self.unless(failed, row.known)?;
        self.one(Op::Select(one_sign, reached, inside))
    }

    /// `value`, but false if `failed`.
    fn unless(&mut self, failed: ValueId, value: ValueId) -> Result<ValueId, Error> {
        let no = self.one(Op::Const(Constant::Bool(false)))?;
        self.one(Op::Select(failed, no, value))
    }

    fn guard_pair(
        &mut self,
        failed: ValueId,
        site: SiteId,
        lanes: [ValueId; 2],
    ) -> Result<(), Error> {
        let [bad, next] = [self.block(&[])?, self.block(&[])?];
        self.end(Terminator::Branch(
            failed,
            Edge::new(bad, []),
            Edge::new(next, []),
        ))?;
        self.current = bad;
        let lanes = lanes.into();
        self.end(Terminator::FailLanes { site, lanes })?;
        self.current = next;
        Ok(())
    }

    /// Count keys into rows ordered by first occurrence. `table` maps a
    /// bucket to one more than its row. Values that span fewer integers than
    /// the table has buckets index it directly, as stock does; others hash
    /// with linear probing. If probing exceeds its budget, the table is
    /// rebuilt with another multiplier and twice the budget, so patterned
    /// keys cannot make this quadratic by accident and it always ends.
    fn frequencies(&mut self, x: ValueId, rows: ValueId, table: ValueId) -> Result<ValueId, Error> {
        let bounds = self.sites.bounds.unwrap();
        let n = self.one(Op::Len(x))?;
        let [low, zero, one, two] = [self.int(-1)?, self.int(0)?, self.int(1)?, self.int(2)?];
        let buckets = self.calc(Math::Mul, n, two, bounds)?;
        self.exact_len(table, buckets)?;
        self.exact_len(rows, buckets)?;
        let [least, most] = [self.int(i64::MIN)?, self.int(i64::MAX)?];
        let start = [(Type::I64, most), (Type::I64, least)];
        let range = self.folds(n, &start, |b, i, range| {
            let value = b.get(x, i)?;
            b.widen([range[0], range[1]], value).map(Vec::from)
        })?;
        let (span, wide) = self.attempt(Math::Sub, range[1], range[0])?;
        let near = self.one(Op::Compare(Compare::Lt, span, buckets))?;
        let no = self.one(Op::Const(Constant::Bool(false)))?;
        let direct = self.one(Op::Select(wide, no, near))?;
        // Hashes are nonnegative; dividing by this puts them in a bucket.
        let empty = self.one(Op::Compare(Compare::Eq, buckets, zero))?;
        let divisor = self.one(Op::Select(empty, one, buckets))?;
        let share = self.calc(Math::Div, most, divisor, bounds)?;
        let share = self.one(Op::WrapAdd(share, one))?;
        let multiplier = self.int(0x9e37_79b9_7f4a_7c15u64 as i64)?;
        let [allowance, base] = [self.int(16)?, self.int(64)?];
        let budget = self.one(Op::WrapMul(n, allowance))?;
        let budget = self.one(Op::WrapAdd(budget, base))?;

        let attempt = self.block(&[Type::I64; 2])?;
        let head = self.block(&[Type::I64; 3])?;
        let work = self.block(&[])?;
        let done = self.block(&[])?;
        let probe = self.block(&[Type::I64; 2])?;
        let advance = self.block(&[Type::I64; 2])?;
        self.end(Terminator::Jump(Edge::new(attempt, [multiplier, budget])))?;
        self.current = attempt;
        let &[multiplier, budget] = self.b.params(attempt)? else {
            unreachable!()
        };
        self.end(Terminator::Jump(Edge::new(head, [zero, zero, zero])))?;

        self.current = head;
        let &[i, distinct, spent] = self.b.params(head)? else {
            unreachable!()
        };
        let more = self.one(Op::Compare(Compare::Lt, i, n))?;
        self.end(Terminator::Branch(
            more,
            Edge::new(work, []),
            Edge::new(done, []),
        ))?;
        self.current = work;
        let key = self.get(x, i)?;
        let bucket = self.choose(
            direct,
            Type::I64,
            |b| b.one(Op::WrapSub(key, range[0])),
            |b| {
                let hash = b.one(Op::WrapMul(key, multiplier))?;
                let flipped = b.one(Op::WrapSub(low, hash))?;
                let negative = b.one(Op::Compare(Compare::Lt, hash, zero))?;
                let hash = b.one(Op::Select(negative, flipped, hash))?;
                b.calc(Math::Div, hash, share, bounds)
            },
        )?;
        self.end(Terminator::Jump(Edge::new(probe, [bucket, spent])))?;

        self.current = probe;
        let &[bucket, spent] = self.b.params(probe)? else {
            unreachable!()
        };
        let [fresh, taken, hit, miss] = [
            self.block(&[])?,
            self.block(&[])?,
            self.block(&[])?,
            self.block(&[])?,
        ];
        let entry = self.get(table, bucket)?;
        let vacant = self.one(Op::Compare(Compare::Eq, entry, zero))?;
        self.end(Terminator::Branch(
            vacant,
            Edge::new(fresh, []),
            Edge::new(taken, []),
        ))?;
        self.current = fresh;
        let row = self.one(Op::WrapMul(distinct, two))?;
        let count = self.one(Op::WrapAdd(row, one))?;
        let next = self.one(Op::WrapAdd(distinct, one))?;
        self.put(rows, row, key)?;
        self.put(rows, count, one)?;
        self.put(table, bucket, next)?;
        self.end(Terminator::Jump(Edge::new(advance, [next, spent])))?;

        self.current = taken;
        let row = self.one(Op::WrapSub(entry, one))?;
        let row = self.one(Op::WrapMul(row, two))?;
        let other = self.get(rows, row)?;
        let same = self.one(Op::Compare(Compare::Eq, other, key))?;
        self.end(Terminator::Branch(
            same,
            Edge::new(hit, []),
            Edge::new(miss, []),
        ))?;
        self.current = hit;
        let count = self.one(Op::WrapAdd(row, one))?;
        let old = self.get(rows, count)?;
        let new = self.one(Op::WrapAdd(old, one))?;
        self.put(rows, count, new)?;
        self.end(Terminator::Jump(Edge::new(advance, [distinct, spent])))?;

        self.current = miss;
        let retry = self.block(&[])?;
        let next = self.one(Op::WrapAdd(bucket, one))?;
        let wrap = self.one(Op::Compare(Compare::Eq, next, buckets))?;
        let next = self.one(Op::Select(wrap, zero, next))?;
        let spent = self.one(Op::WrapAdd(spent, one))?;
        let over = self.one(Op::Compare(Compare::Gt, spent, budget))?;
        self.end(Terminator::Branch(
            over,
            Edge::new(retry, []),
            Edge::new(probe, [next, spent]),
        ))?;
        self.current = retry;
        self.repeat(buckets, |b, i| b.put(table, i, zero))?;
        let factor = self.int(0x5851_f42d_4c95_7f2d)?;
        let mixed = self.one(Op::WrapMul(multiplier, factor))?;
        let mixed = self.one(Op::WrapMul(mixed, two))?;
        let mixed = self.one(Op::WrapAdd(mixed, one))?;
        let budget = self.one(Op::WrapMul(budget, two))?;
        self.end(Terminator::Jump(Edge::new(attempt, [mixed, budget])))?;

        self.current = advance;
        let &[distinct_now, spent] = self.b.params(advance)? else {
            unreachable!()
        };
        let next = self.one(Op::WrapAdd(i, one))?;
        self.end(Terminator::Jump(Edge::new(
            head,
            [next, distinct_now, spent],
        )))?;
        self.current = done;
        Ok(distinct)
    }

    /// Fill `heap` with the smallest of `n` keys, ascending.
    fn smallest(
        &mut self,
        heap: ValueId,
        n: ValueId,
        key: impl Fn(&mut Self, ValueId) -> Result<ValueId, Error>,
    ) -> Result<(), Error> {
        let zero = self.int(0)?;
        let m = self.one(Op::Len(heap))?;
        self.repeat(m, |b, i| {
            let value = key(b, i)?;
            b.put(heap, i, value)
        })?;
        self.heapify(heap, m)?;
        let rest = self.one(Op::WrapSub(n, m))?;
        let empty = self.one(Op::Compare(Compare::Eq, m, zero))?;
        let rest = self.one(Op::Select(empty, zero, rest))?;
        self.repeat(rest, |b, i| {
            let at = b.one(Op::WrapAdd(m, i))?;
            let value = key(b, at)?;
            let top = b.get(heap, zero)?;
            let smaller = b.one(Op::Compare(Compare::Lt, value, top))?;
            let [replace, next] = [b.block(&[])?, b.block(&[])?];
            b.end(Terminator::Branch(
                smaller,
                Edge::new(replace, []),
                Edge::new(next, []),
            ))?;
            b.current = replace;
            b.put(heap, zero, value)?;
            b.sift(heap, zero, m)?;
            b.end(Terminator::Jump(Edge::new(next, [])))?;
            b.current = next;
            Ok(())
        })?;
        self.drain_heap(heap, m)
    }

    /// Order rows by one word, count first and then row number, so that ties
    /// keep their order; then replace each word by its row's key. The words
    /// start in row order, so the radix sort can skip the row bits.
    fn keys_by_count(
        &mut self,
        table: ValueId,
        output: ValueId,
        descending: bool,
        bounded: bool,
        work: Work,
    ) -> Result<(), Error> {
        let bounds = self.sites.bounds.unwrap();
        let [one, two, half] = [self.int(1)?, self.int(2)?, self.int(HALF)?];
        let limit = self.int(HALF / 2)?;
        let cells = self.one(Op::Len(table))?;
        let rows = self.calc(Math::Div, cells, two, bounds)?;
        let large = self.one(Op::Compare(Compare::Ge, rows, limit))?;
        self.guard(large, bounds, None)?;
        let word = |b: &mut Self_, row| {
            let at = b.one(Op::WrapMul(row, two))?;
            let at = b.one(Op::WrapAdd(at, one))?;
            let count = b.get(table, at)?;
            let large = b.one(Op::Compare(Compare::Ge, count, limit))?;
            b.guard(large, bounds, None)?;
            let rank = if descending {
                b.one(Op::WrapSub(limit, count))?
            } else {
                count
            };
            let word = b.one(Op::WrapMul(rank, half))?;
            b.one(Op::WrapAdd(word, row))
        };
        let shift = HALF.trailing_zeros();
        let m = self.one(Op::Len(output))?;
        if bounded {
            let zero = self.int(0)?;
            let sparse = self.sparse(m, rows)?;
            self.choose(
                sparse,
                Type::I64,
                |b| b.smallest(output, rows, word).map(|()| zero),
                |b| {
                    b.radix(rows, shift, &word, work)?;
                    b.copy_range(work[0], zero, output)?;
                    Ok(zero)
                },
            )?;
        } else {
            self.radix(rows, shift, &word, work)?;
        }
        self.repeat(m, |b, i| {
            let word = b.get(output, i)?;
            let rank = b.calc(Math::Div, word, half, bounds)?;
            let high = b.one(Op::WrapMul(rank, half))?;
            let row = b.one(Op::WrapSub(word, high))?;
            let at = b.one(Op::WrapMul(row, two))?;
            let key = b.get(table, at)?;
            b.put(output, i, key)
        })
    }
}
