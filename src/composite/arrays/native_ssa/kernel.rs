use super::{Kernel, ssa::*};
use crate::FailureClass;
use crate::native_ssa::builder::Builder;

pub(super) mod fusion;
pub(super) mod layout;
mod nest;
pub(super) mod order;
pub(super) mod vector;

#[derive(Clone, Copy, Debug)]
pub(super) struct Sites {
    pub(super) arithmetic: Option<SiteId>,
    pub(super) accumulation: Option<SiteId>,
    pub(super) bounds: Option<SiteId>,
}

/// Everything that the lowering of a kernel without a storage contract reads.
/// Equal values give equal functions, except for names, origins and the
/// numbers of failure sites.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Plain {
    pub(super) kernel: Kernel,
    pub(super) element: Scalar,
    /// The operand of a sum is a scalar.
    pub(super) scalar_sum: bool,
    pub(super) operation: &'static str,
}

/// The arguments and results of a [`Plain`] kernel, and what it can do.
struct Abi {
    params: Vec<Type>,
    results: Vec<Type>,
    read: bool,
    write: bool,
    arithmetic: bool,
    bounds: bool,
}

impl Plain {
    pub(super) fn signature(&self) -> Signature {
        let Abi {
            params,
            results,
            read,
            write,
            arithmetic,
            bounds,
        } = self.abi();
        Signature {
            params,
            results,
            effects: [(read, Effect::ReadMemory), (write, Effect::WriteMemory)]
                .into_iter()
                .filter_map(|(enabled, effect)| enabled.then_some(effect))
                .collect(),
            can_fail: arithmetic || bounds,
        }
    }

    fn abi(&self) -> Abi {
        let Self {
            kernel,
            element,
            scalar_sum,
            operation: _,
        } = *self;
        abi(kernel, element, scalar_sum)
    }
}

fn abi(kernel: Kernel, element: Scalar, scalar_sum: bool) -> Abi {
    let ty = Type::Scalar(element);
    let buffer = Type::Buffer(element);
    let (params, results, read, write, arithmetic) = match kernel {
        Kernel::Literal(_) => (vec![], vec![ty], false, false, false),
        Kernel::Length if element == Scalar::F32 => (
            vec![buffer, Type::I64, Type::F32],
            vec![ty],
            false,
            false,
            false,
        ),
        Kernel::Length => (vec![buffer], vec![ty], false, false, false),
        Kernel::Sum if scalar_sum => (vec![ty], vec![ty], false, false, true),
        Kernel::Sum => (vec![buffer], vec![ty], true, false, true),
        Kernel::SumAxis { axis: _, places } => {
            let mut params = vec![buffer, buffer];
            params.extend(std::iter::repeat_n(Type::I64, 3 + places));
            (params, vec![], true, true, true)
        }
        Kernel::Positive => (vec![buffer, buffer], vec![Type::I64], true, true, false),
        Kernel::Matmul => (
            vec![
                buffer,
                buffer,
                buffer,
                Type::I64,
                Type::I64,
                Type::I64,
                Type::I64,
            ],
            vec![],
            true,
            true,
            true,
        ),
        Kernel::SwapAxes { axes: _, rank } => {
            let mut params = vec![buffer, buffer, Type::I64];
            params.extend(std::iter::repeat_n(Type::I64, 2 * rank));
            (params, vec![], true, true, false)
        }
        Kernel::Slice { rank, .. } => {
            let mut params = vec![buffer, buffer, Type::I64];
            params.extend(std::iter::repeat_n(Type::I64, 2 * rank + 1));
            (params, vec![], true, true, false)
        }
        Kernel::Binary {
            math: _,
            dense: _,
            rank: 0,
        } => (vec![ty, ty], vec![ty], false, false, true),
        Kernel::Exp { rank: 0 } | Kernel::Abs { rank: 0 } | Kernel::Sqrt { rank: 0 } => {
            (vec![ty], vec![ty], false, false, true)
        }
        Kernel::Exp { rank: _ } | Kernel::Abs { rank: _ } | Kernel::Sqrt { rank: _ } => {
            (vec![buffer, buffer, Type::I64], vec![], true, true, true)
        }
        Kernel::Sign => (vec![buffer, buffer, Type::I64], vec![], true, true, false),
        Kernel::Binary {
            math: _,
            dense,
            rank,
        } => {
            let mut params: Vec<_> = dense
                .map(|is_dense| if is_dense { buffer } else { ty })
                .into();
            params.push(buffer);
            params.extend(std::iter::repeat_n(Type::I64, 3 + 3 * rank));
            (params, vec![], true, true, true)
        }
    };
    let bounds = read || write || matches!(kernel, Kernel::Length) && element == Scalar::F32;
    Abi {
        params,
        results,
        read,
        write,
        arithmetic,
        bounds,
    }
}

pub(super) fn compile(
    module: &mut Module,
    plain: &Plain,
    name: &str,
    origin: Origin,
) -> Result<(FunctionId, Sites), Error> {
    let Plain {
        kernel,
        element,
        scalar_sum,
        operation,
    } = *plain;
    let Abi {
        arithmetic, bounds, ..
    } = plain.abi();
    let origin = module.add_origin(origin);
    let arithmetic = arithmetic
        .then(|| {
            module.add_failure_site(FailureSite {
                class: FailureClass::Arithmetic,
                operation: operation.into(),
                message: None,
                origin: Some(origin),
            })
        })
        .transpose()?;
    let accumulation = matches!(kernel, Kernel::Matmul)
        .then(|| {
            module.add_failure_site(FailureSite {
                class: FailureClass::Arithmetic,
                operation: operation.into(),
                message: None,
                origin: Some(origin),
            })
        })
        .transpose()?;
    let bounds = bounds
        .then(|| {
            module.add_failure_site(FailureSite {
                class: FailureClass::Diagnostic,
                operation: operation.into(),
                message: Some("invalid native array kernel extent or bounds".into()),
                origin: Some(origin),
            })
        })
        .transpose()?;
    let function = module.declare(name, plain.signature())?;
    let sites = Sites {
        arithmetic,
        accumulation,
        bounds,
    };
    let metadata = Metadata {
        origin: Some(origin),
        reason: None,
    };
    module.define(function, metadata.clone(), |b| {
        let current = b.entry();
        let args = b.params(current)?.to_vec();
        let mut builder = LoopBuilder {
            b,
            current,
            metadata,
            sites,
        };
        let results = match kernel {
            Kernel::Literal(value) => vec![builder.one(Op::Const(value))?],
            Kernel::Length if element == Scalar::F32 => {
                builder.exact_len(args[0], args[1])?;
                vec![args[2]]
            }
            Kernel::Length => {
                let len = builder.one(Op::Len(args[0]))?;
                vec![if element == Scalar::F64 {
                    builder.one(Op::I64ToF64(len))?
                } else {
                    len
                }]
            }
            Kernel::Sum => vec![builder.sum(args[0], element, scalar_sum)?],
            Kernel::SumAxis { axis: _, places: _ } => {
                builder.sum_axis(&args, element)?;
                vec![]
            }
            Kernel::Positive => vec![builder.positive(args[0], args[1])?],
            Kernel::Matmul => {
                builder.matmul(&args, element)?;
                vec![]
            }
            Kernel::SwapAxes { axes: _, rank: _ } => {
                builder.exact_len(args[0], args[2])?;
                builder.permute(&args, None)?;
                vec![]
            }
            Kernel::Slice { .. } => {
                let (&start, args) = args.split_last().expect("slice kernel signature");
                builder.permute(args, Some(start))?;
                vec![]
            }
            Kernel::Binary {
                math,
                dense: _,
                rank: 0,
            } => {
                let lane = builder.int(0)?;
                vec![builder.checked(math, args[0], args[1], sites.arithmetic.unwrap(), lane)?]
            }
            Kernel::Binary {
                math,
                dense,
                rank: _,
            } => {
                builder.binary(&args, math, dense)?;
                vec![]
            }
            Kernel::Exp { rank: 0 } => {
                let lane = builder.int(0)?;
                vec![builder.exp(args[0], sites.arithmetic.unwrap(), lane)?]
            }
            Kernel::Exp { rank: _ } => {
                let site = sites.arithmetic.unwrap();
                builder.map_all(&args, |b, value, lane| b.exp(value, site, lane))?;
                vec![]
            }
            Kernel::Abs { rank: 0 } => {
                let lane = builder.int(0)?;
                vec![builder.abs(args[0], element, sites.arithmetic.unwrap(), lane)?]
            }
            Kernel::Abs { rank: _ } => {
                let site = sites.arithmetic.unwrap();
                builder.map_all(&args, |b, value, lane| b.abs(value, element, site, lane))?;
                vec![]
            }
            Kernel::Sign => {
                builder.map_all(&args, |b, value, _| b.sign(value, element))?;
                vec![]
            }
            Kernel::Sqrt { rank: 0 } => {
                let lane = builder.int(0)?;
                vec![builder.sqrt(args[0], sites.arithmetic.unwrap(), lane)?]
            }
            Kernel::Sqrt { rank: _ } => {
                let site = sites.arithmetic.unwrap();
                builder.map_all(&args, |b, value, lane| b.sqrt(value, site, lane))?;
                vec![]
            }
        };
        builder.end(Terminator::Return(results))
    })?;
    Ok((function, sites))
}

struct LoopBuilder<'a, 'module> {
    b: &'a mut Builder<'module>,
    current: BlockId,
    metadata: Metadata,
    sites: Sites,
}

impl LoopBuilder<'_, '_> {
    fn one(&mut self, op: Op) -> Result<ValueId, Error> {
        Ok(self.b.emit(self.current, op, self.metadata.clone())?[0])
    }

    fn int(&mut self, value: i64) -> Result<ValueId, Error> {
        self.one(Op::Const(Constant::I64(value)))
    }

    fn zero(&mut self, element: Scalar) -> Result<ValueId, Error> {
        self.one(Op::Const(match element {
            Scalar::I64 => Constant::I64(0),
            Scalar::F32 => Constant::F32(0),
            Scalar::F64 => Constant::F64(0),
            Scalar::Bool | Scalar::Utf8 | Scalar::Rows | Scalar::Byte => {
                unreachable!("numeric array kernel")
            }
        }))
    }

    fn block(&mut self, types: &[Type]) -> Result<BlockId, Error> {
        self.b.block(types, self.metadata.clone())
    }

    fn end(&mut self, term: Terminator) -> Result<(), Error> {
        self.b.terminate(self.current, term, self.metadata.clone())
    }

    fn guard(&mut self, failed: ValueId, site: SiteId, lane: Option<ValueId>) -> Result<(), Error> {
        let bad = self.block(&[])?;
        let next = self.block(&[])?;
        self.end(Terminator::Branch(
            failed,
            Edge::new(bad, []),
            Edge::new(next, []),
        ))?;
        self.current = bad;
        self.end(Terminator::Fail { site, lane })?;
        self.current = next;
        Ok(())
    }

    /// `guard` for a failure with any number of lanes.
    fn guard_lanes(
        &mut self,
        failed: ValueId,
        site: SiteId,
        lanes: &[ValueId],
    ) -> Result<(), Error> {
        if let [] | [_] = lanes {
            return self.guard(failed, site, lanes.first().copied());
        }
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

    fn checked(
        &mut self,
        op: Math,
        lhs: ValueId,
        rhs: ValueId,
        site: SiteId,
        lane: ValueId,
    ) -> Result<ValueId, Error> {
        let results = self.b.emit(
            self.current,
            Op::Checked(op, lhs, rhs),
            self.metadata.clone(),
        )?;
        self.guard(results[1], site, Some(lane))?;
        Ok(results[0])
    }

    fn exp(&mut self, value: ValueId, site: SiteId, lane: ValueId) -> Result<ValueId, Error> {
        let results = self
            .b
            .emit(self.current, Op::CheckedExp(value), self.metadata.clone())?;
        self.guard(results[1], site, Some(lane))?;
        Ok(results[0])
    }

    fn sqrt(&mut self, value: ValueId, site: SiteId, lane: ValueId) -> Result<ValueId, Error> {
        let results = self
            .b
            .emit(self.current, Op::CheckedSqrt(value), self.metadata.clone())?;
        self.guard(results[1], site, Some(lane))?;
        Ok(results[0])
    }

    /// Negate with a check, then keep positive values. The integer minimum
    /// is the only failing input, and either signed zero becomes +0.
    fn abs(
        &mut self,
        value: ValueId,
        element: Scalar,
        site: SiteId,
        lane: ValueId,
    ) -> Result<ValueId, Error> {
        let zero = self.zero(element)?;
        let negated = self.checked(Math::Sub, zero, value, site, lane)?;
        let positive = self.one(Op::Compare(Compare::Gt, value, zero))?;
        self.one(Op::Select(positive, value, negated))
    }

    /// One, zero or minus one. Either signed zero becomes +0.
    fn sign(&mut self, value: ValueId, element: Scalar) -> Result<ValueId, Error> {
        let zero = self.zero(element)?;
        let [up, down] = [1, -1].map(|unit: i64| match element {
            Scalar::F64 => Constant::F64((unit as f64).to_bits()),
            Scalar::F32 => Constant::F32((unit as f32).to_bits()),
            _ => Constant::I64(unit),
        });
        let [up, down] = [self.one(Op::Const(up))?, self.one(Op::Const(down))?];
        let positive = self.one(Op::Compare(Compare::Gt, value, zero))?;
        let negative = self.one(Op::Compare(Compare::Lt, value, zero))?;
        let rest = self.one(Op::Select(negative, down, zero))?;
        self.one(Op::Select(positive, up, rest))
    }

    /// Canonical dense input and private output share the logical lane, so
    /// the first failing lane is the reference's first failing element.
    fn map_all(
        &mut self,
        args: &[ValueId],
        operation: impl Fn(&mut Self, ValueId, ValueId) -> Result<ValueId, Error>,
    ) -> Result<(), Error> {
        let [source, dest, count] = *args else {
            unreachable!("elementwise kernel signature")
        };
        self.exact_len(source, count)?;
        self.exact_len(dest, count)?;
        self.fold(count, None, |b, lane, _| {
            let value = b.load(source, lane, lane)?;
            let result = operation(b, value, lane)?;
            b.store(dest, lane, result, lane)?;
            Ok(None)
        })?;
        Ok(())
    }

    /// Guards that let the storage verifier admit an access at `index`.
    fn inside(&mut self, buffer: ValueId, index: ValueId, lane: ValueId) -> Result<(), Error> {
        let bounds = self.sites.bounds.unwrap();
        let zero = self.int(0)?;
        let negative = self.one(Op::Compare(Compare::Lt, index, zero))?;
        self.guard(negative, bounds, Some(lane))?;
        let len = self.one(Op::Len(buffer))?;
        let outside = self.one(Op::Compare(Compare::Ge, index, len))?;
        self.guard(outside, bounds, Some(lane))
    }

    fn load(&mut self, buffer: ValueId, index: ValueId, lane: ValueId) -> Result<ValueId, Error> {
        self.inside(buffer, index, lane)?;
        // The guards already cover the load's own failure flag.
        self.one(Op::Load(buffer, index))
    }

    fn store(
        &mut self,
        buffer: ValueId,
        index: ValueId,
        value: ValueId,
        lane: ValueId,
    ) -> Result<(), Error> {
        self.inside(buffer, index, lane)?;
        self.one(Op::Store(buffer, index, value)).map(drop)
    }

    fn exact_len(&mut self, buffer: ValueId, expected: ValueId) -> Result<(), Error> {
        let actual = self.one(Op::Len(buffer))?;
        let bad = self.one(Op::Compare(Compare::Ne, actual, expected))?;
        self.guard(bad, self.sites.bounds.unwrap(), None)
    }

    fn fold(
        &mut self,
        limit: ValueId,
        state: Option<(Type, ValueId)>,
        body: impl FnOnce(&mut Self, ValueId, Option<ValueId>) -> Result<Option<ValueId>, Error>,
    ) -> Result<Option<ValueId>, Error> {
        let result = self.folds(limit, state.as_slice(), |b, i, carry| {
            let next = body(b, i, carry.first().copied())?;
            Ok(next.into_iter().collect())
        })?;
        Ok(result.first().copied())
    }

    /// `fold` with any number of states, returned in order.
    fn folds(
        &mut self,
        limit: ValueId,
        state: &[(Type, ValueId)],
        body: impl FnOnce(&mut Self, ValueId, &[ValueId]) -> Result<Vec<ValueId>, Error>,
    ) -> Result<Vec<ValueId>, Error> {
        let zero = self.int(0)?;
        let one = self.int(1)?;
        let types: Vec<_> = [Type::I64]
            .into_iter()
            .chain(state.iter().map(|&(ty, _)| ty))
            .collect();
        let head = self.block(&types)?;
        let work = self.block(&[])?;
        let done = self.block(&[])?;
        let incoming: Vec<_> = [zero]
            .into_iter()
            .chain(state.iter().map(|&(_, value)| value))
            .collect();
        self.end(Terminator::Jump(Edge::new(head, incoming)))?;

        self.current = head;
        let params = self.b.params(head)?;
        let i = params[0];
        let carry = params[1..].to_vec();
        let condition = self.one(Op::Compare(Compare::Lt, i, limit))?;
        self.end(Terminator::Branch(
            condition,
            Edge::new(work, []),
            Edge::new(done, []),
        ))?;
        self.current = work;
        let result = body(self, i, &carry)?;
        let next = self.one(Op::WrapAdd(i, one))?;
        let incoming: Vec<_> = [next].into_iter().chain(result).collect();
        self.end(Terminator::Jump(Edge::new(head, incoming)))?;
        self.current = done;
        Ok(carry)
    }

    fn sum(&mut self, source: ValueId, element: Scalar, scalar: bool) -> Result<ValueId, Error> {
        let zero = self.zero(element)?;
        let site = self.sites.arithmetic.unwrap();
        if scalar {
            let lane = self.int(0)?;
            return self.checked(Math::Add, zero, source, site, lane);
        }
        let n = self.one(Op::Len(source))?;
        if element == Scalar::I64 {
            let lane = self.int(0)?;
            return self.whole_total(
                n,
                Math::Add,
                site,
                |_| Ok(vec![lane]),
                |b, i| b.item(source, i),
            );
        }
        let result = self.fold(n, Some((Type::Scalar(element), zero)), |b, i, acc| {
            // The loop head proves i < len. Record the lower bound on the
            // success edge as well for the storage verifier.
            let lower = b.int(0)?;
            let negative = b.one(Op::Compare(Compare::Lt, i, lower))?;
            b.guard(negative, b.sites.bounds.unwrap(), Some(i))?;
            let x = b.load(source, i, i)?;
            b.checked(Math::Add, acc.unwrap(), x, site, i).map(Some)
        })?;
        Ok(result.unwrap())
    }

    /// The sum or product of `n` whole numbers, which stops only if the result
    /// does not fit. Only then are the lanes of the failure needed.
    fn whole_total(
        &mut self,
        n: ValueId,
        op: Math,
        site: SiteId,
        lanes: impl FnOnce(&mut Self) -> Result<Vec<ValueId>, Error>,
        mut item: impl FnMut(&mut Self, ValueId) -> Result<ValueId, Error>,
    ) -> Result<ValueId, Error> {
        let again = self.block(&[])?;
        let done = self.block(&[Type::I64])?;
        let start = self.int(i64::from(op == Math::Mul))?;
        let quick = self.fold(n, Some((Type::I64, start)), |b, i, total| {
            let x = item(b, i)?;
            b.step(op, total.unwrap(), x, again).map(Some)
        })?;
        self.end(Terminator::Jump(Edge::new(done, [quick.unwrap()])))?;
        self.current = again;
        let lanes = lanes(self)?;
        let exact = self.exact_total(n, op, (site, &lanes), item)?;
        self.end(Terminator::Jump(Edge::new(done, [exact])))?;
        self.current = done;
        Ok(self.b.params(done)?[0])
    }

    /// A step of a total. If it does not fit, `again` starts anew.
    fn step(
        &mut self,
        op: Math,
        total: ValueId,
        x: ValueId,
        again: BlockId,
    ) -> Result<ValueId, Error> {
        let next = Op::Checked(op, total, x);
        let next = self.b.emit(self.current, next, self.metadata.clone())?;
        let fits = self.block(&[])?;
        self.end(Terminator::Branch(
            next[1],
            Edge::new(again, []),
            Edge::new(fits, []),
        ))?;
        self.current = fits;
        Ok(next[0])
    }

    /// Add to a sum that wraps around. The second state counts how often: up
    /// less down. The sum fits if that ends at 0.
    fn wrapping_step(&mut self, state: &[ValueId], x: ValueId) -> Result<Vec<ValueId>, Error> {
        let [zero, one, minus] = [self.int(0)?, self.int(1)?, self.int(-1)?];
        let checked = Op::Checked(Math::Add, state[0], x);
        let wrapped = self.b.emit(self.current, checked, self.metadata.clone())?[1];
        let sum = self.one(Op::WrapAdd(state[0], x))?;
        let down = self.one(Op::Compare(Compare::Lt, x, zero))?;
        let way = self.one(Op::Select(down, minus, one))?;
        let way = self.one(Op::Select(wrapped, way, zero))?;
        Ok(vec![sum, self.one(Op::WrapAdd(state[1], way))?])
    }

    /// The sum that `wrapping_step` made.
    fn fitting(
        &mut self,
        state: &[ValueId],
        site: SiteId,
        lanes: &[ValueId],
    ) -> Result<ValueId, Error> {
        let zero = self.int(0)?;
        let bad = self.one(Op::Compare(Compare::Ne, state[1], zero))?;
        self.guard_lanes(bad, site, lanes)?;
        Ok(state[0])
    }

    /// The item at a loop index, which the loop head proves is below the length.
    fn item(&mut self, source: ValueId, index: ValueId) -> Result<ValueId, Error> {
        let zero = self.int(0)?;
        let negative = self.one(Op::Compare(Compare::Lt, index, zero))?;
        self.guard(negative, self.sites.bounds.unwrap(), Some(index))?;
        self.load(source, index, index)
    }

    /// The total of `count` items for inputs where a step does not fit. The
    /// launcher expects a lane from some kernels, though no message names it.
    fn exact_total(
        &mut self,
        count: ValueId,
        op: Math,
        (site, lanes): (SiteId, &[ValueId]),
        mut item: impl FnMut(&mut Self, ValueId) -> Result<ValueId, Error>,
    ) -> Result<ValueId, Error> {
        let [zero, one, minus] = [self.int(0)?, self.int(1)?, self.int(-1)?];
        let number = |value| (Type::I64, value);
        if op == Math::Add {
            let state = [number(zero), number(zero)];
            let state = self.folds(count, &state, |b, i, state| {
                let x = item(b, i)?;
                b.wrapping_step(state, x)
            })?;
            return self.fitting(&state, site, lanes);
        }
        // Without a 0 the size never shrinks. So the product of the sizes, kept
        // below zero to have room for -2^63, has to fit at each step.
        let zeros = self.fold(count, Some(number(zero)), |b, i, zeros| {
            let x = item(b, i)?;
            let is = b.one(Op::Compare(Compare::Eq, x, zero))?;
            b.one(Op::Select(is, one, zeros.unwrap())).map(Some)
        })?;
        let any = self.one(Op::Compare(Compare::Ne, zeros.unwrap(), zero))?;
        let count = self.one(Op::Select(any, zero, count))?;
        let state = [number(minus), number(minus)];
        let state = self.folds(count, &state, |b, i, state| {
            let x = item(b, i)?;
            let negative = b.one(Op::Compare(Compare::Lt, x, zero))?;
            let opposite = b.one(Op::WrapSub(zero, x))?;
            let below = b.one(Op::Select(negative, x, opposite))?;
            let size = b.one(Op::WrapSub(zero, below))?;
            let next = Op::Checked(Math::Mul, state[0], size);
            let next = b.b.emit(b.current, next, b.metadata.clone())?;
            // -2^63 has no opposite, and fits only as the first size above 1.
            let first = b.one(Op::Compare(Compare::Eq, state[0], minus))?;
            let no = b.one(Op::Const(Constant::Bool(false)))?;
            let bad = b.one(Op::Select(first, no, next[1]))?;
            b.guard_lanes(bad, site, lanes)?;
            let total = b.one(Op::Select(first, below, next[0]))?;
            let other = b.one(Op::WrapSub(zero, state[1]))?;
            Ok(vec![total, b.one(Op::Select(negative, other, state[1]))?])
        })?;
        // The sign starts at -1, as the size does.
        let positive = self.one(Op::Compare(Compare::Lt, state[1], zero))?;
        let opposite = Op::Checked(Math::Sub, zero, state[0]);
        let opposite = self.b.emit(self.current, opposite, self.metadata.clone())?;
        let no = self.one(Op::Const(Constant::Bool(false)))?;
        let bad = self.one(Op::Select(positive, opposite[1], no))?;
        let bad = self.one(Op::Select(any, no, bad))?;
        self.guard_lanes(bad, site, lanes)?;
        let total = self.one(Op::Select(positive, opposite[0], state[0]))?;
        self.one(Op::Select(any, zero, total))
    }

    fn sum_axis(&mut self, args: &[ValueId], element: Scalar) -> Result<(), Error> {
        // The extents of the result, if a failure names an index for each axis.
        let [source, dest, count, depth, inner, ref places @ ..] = *args else {
            unreachable!("axis reduction signature")
        };
        let bounds = self.sites.bounds.unwrap();
        let arithmetic = self.sites.arithmetic.unwrap();
        let zero = self.int(0)?;
        for extent in [count, depth, inner] {
            let negative = self.one(Op::Compare(Compare::Lt, extent, zero))?;
            self.guard(negative, bounds, None)?;
        }
        let input_len = self.checked(Math::Mul, count, depth, bounds, zero)?;
        self.exact_len(source, input_len)?;
        self.exact_len(dest, count)?;
        let identity = self.zero(element)?;
        self.fold(count, None, |b, output, _| {
            let group = b.checked(Math::Div, output, inner, bounds, output)?;
            let consumed = b.checked(Math::Mul, group, inner, bounds, output)?;
            let column = b.checked(Math::Sub, output, consumed, bounds, output)?;
            let block = b.checked(Math::Mul, group, depth, bounds, output)?;
            let item = |b: &mut Self, j| {
                let row = b.checked(Math::Add, block, j, bounds, output)?;
                let offset = b.checked(Math::Mul, row, inner, bounds, output)?;
                let lane = b.checked(Math::Add, offset, column, bounds, output)?;
                Ok::<_, Error>((b.load(source, lane, lane)?, lane))
            };
            let total = if element == Scalar::I64 {
                let lanes = |b: &mut Self| {
                    if places.is_empty() {
                        return Ok(vec![output]);
                    }
                    let mut rest = output;
                    let indices = places.iter().rev();
                    let mut lanes = indices
                        .map(|&extent| b.coordinate(&mut rest, extent, output))
                        .collect::<Result<Vec<_>, _>>()?;
                    lanes.reverse();
                    Ok(lanes)
                };
                b.whole_total(depth, Math::Add, arithmetic, lanes, |b, j| {
                    item(b, j).map(|(value, _)| value)
                })?
            } else {
                let ty = Type::Scalar(element);
                let total = b.fold(depth, Some((ty, identity)), |b, j, acc| {
                    let (value, lane) = item(b, j)?;
                    b.checked(Math::Add, acc.unwrap(), value, arithmetic, lane)
                        .map(Some)
                })?;
                total.unwrap()
            };
            b.store(dest, output, total, output)?;
            Ok(None)
        })?;
        Ok(())
    }

    fn matmul(&mut self, args: &[ValueId], element: Scalar) -> Result<(), Error> {
        let [left, right, dest, batches, rows, depth, columns] = *args else {
            unreachable!("matrix kernel signature")
        };
        let bounds = self.sites.bounds.unwrap();
        let product = self.sites.arithmetic.unwrap();
        let accumulation = self.sites.accumulation.unwrap();
        let zero = self.int(0)?;
        for extent in [batches, rows, depth, columns] {
            let negative = self.one(Op::Compare(Compare::Lt, extent, zero))?;
            self.guard(negative, bounds, None)?;
        }
        let row_count = self.checked(Math::Mul, batches, rows, bounds, zero)?;
        let left_len = self.checked(Math::Mul, row_count, depth, bounds, zero)?;
        let right_batch = self.checked(Math::Mul, depth, columns, bounds, zero)?;
        let right_len = self.checked(Math::Mul, batches, right_batch, bounds, zero)?;
        let dest_len = self.checked(Math::Mul, row_count, columns, bounds, zero)?;
        self.exact_len(left, left_len)?;
        self.exact_len(right, right_len)?;
        self.exact_len(dest, dest_len)?;

        // Flatten batch and row, but keep columns and depth ordered inside
        // each row. Empty results never enter the row loop.
        let empty = self.one(Op::Compare(Compare::Eq, dest_len, zero))?;
        let row_limit = self.one(Op::Select(empty, zero, row_count))?;
        let identity = self.zero(element)?;
        self.fold(row_limit, None, |b, row, _| {
            let lane_base = b.checked(Math::Mul, row, columns, bounds, zero)?;
            let left_base = b.checked(Math::Mul, row, depth, bounds, lane_base)?;
            let batch = b.checked(Math::Div, row, rows, bounds, lane_base)?;
            let right_base = b.checked(Math::Mul, batch, right_batch, bounds, lane_base)?;
            b.fold(columns, None, |b, col, _| {
                let lane = b.checked(Math::Add, lane_base, col, bounds, lane_base)?;
                let right_column = b.checked(Math::Add, right_base, col, bounds, lane)?;
                let total = b.fold(
                    depth,
                    Some((Type::Scalar(element), identity)),
                    |b, t, acc| {
                        let lhs = b.checked(Math::Add, left_base, t, bounds, lane)?;
                        let right_row = b.checked(Math::Mul, t, columns, bounds, lane)?;
                        let rhs = b.checked(Math::Add, right_column, right_row, bounds, lane)?;
                        let lhs = b.load(left, lhs, lane)?;
                        let rhs = b.load(right, rhs, lane)?;
                        let term = b.checked(Math::Mul, lhs, rhs, product, lane)?;
                        b.checked(Math::Add, acc.unwrap(), term, accumulation, lane)
                            .map(Some)
                    },
                )?;
                b.store(dest, lane, total.unwrap(), lane)?;
                Ok(None)
            })?;
            Ok(None)
        })?;
        Ok(())
    }

    fn coordinate(
        &mut self,
        rest: &mut ValueId,
        extent: ValueId,
        lane: ValueId,
    ) -> Result<ValueId, Error> {
        // A zero extent never reaches a bound loop body. Keep the checked
        // division to reject a malformed private binding.
        let bounds = self.sites.bounds.unwrap();
        let quotient = self.checked(Math::Div, *rest, extent, bounds, lane)?;
        let consumed = self.checked(Math::Mul, quotient, extent, bounds, lane)?;
        let coordinate = self.checked(Math::Sub, *rest, consumed, bounds, lane)?;
        *rest = quotient;
        Ok(coordinate)
    }

    fn permute(&mut self, args: &[ValueId], start: Option<ValueId>) -> Result<(), Error> {
        let [source, dest, count, ref axes @ ..] = *args else {
            unreachable!("axis swap kernel signature");
        };
        self.exact_len(dest, count)?;
        let bounds = self.sites.bounds.unwrap();
        let start = match start {
            Some(start) => start,
            None => self.int(0)?,
        };
        self.fold(count, None, |b, lane, _| {
            let mut rest = lane;
            let mut source_index = start;
            for &[extent, stride] in axes.as_chunks::<2>().0.iter().rev() {
                let coordinate = b.coordinate(&mut rest, extent, lane)?;
                let displacement = b.checked(Math::Mul, coordinate, stride, bounds, lane)?;
                source_index = b.checked(Math::Add, source_index, displacement, bounds, lane)?;
            }
            let value = b.load(source, source_index, lane)?;
            b.store(dest, lane, value, lane)?;
            Ok(None)
        })?;
        Ok(())
    }

    /// Store every element and keep the position only for the positive ones,
    /// so that no branch depends on their signs. The position never passes the
    /// element's own, so the store stays inside `dest`.
    fn positive(&mut self, source: ValueId, dest: ValueId) -> Result<ValueId, Error> {
        let n = self.one(Op::Len(source))?;
        self.exact_len(dest, n)?;
        let zero = self.int(0)?;
        let one = self.int(1)?;
        let result = self.fold(n, Some((Type::I64, zero)), |b, i, count| {
            let count = count.unwrap();
            let x = b.load(source, i, i)?;
            let keep = b.one(Op::Compare(Compare::Gt, x, zero))?;
            b.store(dest, count, x, i)?;
            let next = b.one(Op::WrapAdd(count, one))?;
            b.one(Op::Select(keep, next, count)).map(Some)
        })?;
        Ok(result.unwrap())
    }

    /// Order `dest[..n]` as a max-heap.
    fn heapify(&mut self, dest: ValueId, n: ValueId) -> Result<(), Error> {
        let zero = self.int(0)?;
        let one = self.int(1)?;
        let two = self.int(2)?;
        let bounds = self.sites.bounds.unwrap();
        // Build a max-heap by sifting each parent, from the last to the root.
        let parents = self.checked(Math::Div, n, two, bounds, zero)?;
        self.fold(parents, None, |b, i, _| {
            let remaining = b.one(Op::WrapSub(parents, i))?;
            let root = b.one(Op::WrapSub(remaining, one))?;
            b.sift(dest, root, n)?;
            Ok(None)
        })
        .map(drop)
    }

    /// Sort the max-heap `dest[..n]` ascending.
    fn drain_heap(&mut self, dest: ValueId, n: ValueId) -> Result<(), Error> {
        let zero = self.int(0)?;
        let one = self.int(1)?;
        // Move the maximum behind the shrinking heap. With n = 0 the limit
        // is -1 and the loop does not run.
        let last = self.one(Op::WrapSub(n, one))?;
        self.fold(last, None, |b, i, _| {
            let end = b.one(Op::WrapSub(last, i))?;
            let top = b.get(dest, zero)?;
            let tail = b.get(dest, end)?;
            b.put(dest, zero, tail)?;
            b.put(dest, end, top)?;
            b.sift(dest, zero, end)?;
            Ok(None)
        })?;
        Ok(())
    }

    /// Restore the max-heap property below `root` within `heap[..end]`.
    fn sift(&mut self, heap: ValueId, root: ValueId, end: ValueId) -> Result<(), Error> {
        let bounds = self.sites.bounds.unwrap();
        let one = self.int(1)?;
        let two = self.int(2)?;
        let head = self.block(&[Type::I64])?;
        let done = self.block(&[])?;
        self.end(Terminator::Jump(Edge::new(head, [root])))?;
        self.current = head;
        let at = self.b.params(head)?[0];
        let doubled = self.checked(Math::Mul, at, two, bounds, at)?;
        let left_index = self.checked(Math::Add, doubled, one, bounds, at)?;
        let has_left = self.one(Op::Compare(Compare::Lt, left_index, end))?;
        let children = self.block(&[])?;
        self.end(Terminator::Branch(
            has_left,
            Edge::new(children, []),
            Edge::new(done, []),
        ))?;
        self.current = children;
        let left = self.get(heap, left_index)?;
        // left_index < end, so the successor index cannot overflow.
        let right_index = self.one(Op::WrapAdd(left_index, one))?;
        let has_right = self.one(Op::Compare(Compare::Lt, right_index, end))?;
        let pick = self.block(&[Type::I64, Type::I64])?;
        let right_child = self.block(&[])?;
        self.end(Terminator::Branch(
            has_right,
            Edge::new(right_child, []),
            Edge::new(pick, [left_index, left]),
        ))?;
        self.current = right_child;
        let right = self.get(heap, right_index)?;
        let larger = self.one(Op::Compare(Compare::Gt, right, left))?;
        let index = self.one(Op::Select(larger, right_index, left_index))?;
        let value = self.one(Op::Select(larger, right, left))?;
        self.end(Terminator::Jump(Edge::new(pick, [index, value])))?;
        self.current = pick;
        let picked = self.b.params(pick)?.to_vec();
        let top = self.get(heap, at)?;
        let smaller = self.one(Op::Compare(Compare::Lt, top, picked[1]))?;
        let exchange = self.block(&[])?;
        self.end(Terminator::Branch(
            smaller,
            Edge::new(exchange, []),
            Edge::new(done, []),
        ))?;
        self.current = exchange;
        self.put(heap, at, picked[1])?;
        self.put(heap, picked[0], top)?;
        self.end(Terminator::Jump(Edge::new(head, [picked[0]])))?;
        self.current = done;
        Ok(())
    }

    fn binary(&mut self, args: &[ValueId], math: Math, dense: [bool; 2]) -> Result<(), Error> {
        let [left, right, dest, count, left_len, right_len, ref axes @ ..] = *args else {
            unreachable!("binary kernel signature")
        };
        self.exact_len(dest, count)?;
        for ((buffer, len), dense) in [(left, left_len), (right, right_len)]
            .into_iter()
            .zip(dense)
        {
            if dense {
                self.exact_len(buffer, len)?;
            }
        }
        let zero = self.int(0)?;
        let bounds = self.sites.bounds.unwrap();
        let arithmetic = self.sites.arithmetic.unwrap();
        self.fold(count, None, |b, lane, _| {
            let mut rest = lane;
            let mut offsets = [zero; 2];
            for &[extent, left_stride, right_stride] in axes.as_chunks::<3>().0.iter().rev() {
                let coordinate = b.coordinate(&mut rest, extent, lane)?;
                for ((offset, stride), used) in offsets
                    .iter_mut()
                    .zip([left_stride, right_stride])
                    .zip(dense)
                {
                    if used {
                        let displacement =
                            b.checked(Math::Mul, coordinate, stride, bounds, lane)?;
                        *offset = b.checked(Math::Add, *offset, displacement, bounds, lane)?;
                    }
                }
            }
            let mut data = [left, right];
            for ((value, index), is_dense) in data.iter_mut().zip(offsets).zip(dense) {
                if is_dense {
                    *value = b.load(*value, index, lane)?;
                }
            }
            let result = b.checked(math, data[0], data[1], arithmetic, lane)?;
            b.store(dest, lane, result, lane)?;
            Ok(None)
        })?;
        Ok(())
    }
}
