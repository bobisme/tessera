use super::{Kernel, ssa::*};
use crate::FailureClass;
use crate::native_ssa::builder::Builder;

#[derive(Clone, Copy)]
pub(super) struct Sites {
    pub(super) arithmetic: Option<SiteId>,
    pub(super) bounds: Option<SiteId>,
}

pub(super) fn compile(
    module: &mut Module,
    kernel: Kernel,
    element: Scalar,
    scalar_sum: bool,
    slot: usize,
    operation: &str,
    origin: Origin,
) -> Result<(FunctionId, Sites), Error> {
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
        Kernel::Positive => (vec![buffer, buffer], vec![Type::I64], true, true, false),
        Kernel::Binary { rank: 0, .. } => (vec![ty, ty], vec![ty], false, false, true),
        Kernel::Binary { dense, rank, .. } => {
            let mut params: Vec<_> = dense
                .map(|is_dense| if is_dense { buffer } else { ty })
                .into();
            params.push(buffer);
            params.extend(std::iter::repeat_n(Type::I64, 3 + 3 * rank));
            (params, vec![], true, true, true)
        }
    };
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
    let bounds = (read || write || matches!(kernel, Kernel::Length) && element == Scalar::F32)
        .then(|| {
            module.add_failure_site(FailureSite {
                class: FailureClass::Diagnostic,
                operation: operation.into(),
                message: Some("invalid native array kernel extent or bounds".into()),
                origin: Some(origin),
            })
        })
        .transpose()?;
    let function = module.declare(
        format!("slot{slot}_{operation}"),
        Signature {
            params,
            results,
            effects: [(read, Effect::ReadMemory), (write, Effect::WriteMemory)]
                .into_iter()
                .filter_map(|(enabled, effect)| enabled.then_some(effect))
                .collect(),
            can_fail: arithmetic.is_some() || bounds.is_some(),
        },
    )?;
    let sites = Sites { arithmetic, bounds };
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
            Kernel::Positive => vec![builder.positive(args[0], args[1])?],
            Kernel::Binary { math, rank: 0, .. } => {
                let lane = builder.int(0)?;
                vec![builder.checked(math, args[0], args[1], sites.arithmetic.unwrap(), lane)?]
            }
            Kernel::Binary { math, dense, .. } => {
                builder.binary(&args, math, dense)?;
                vec![]
            }
        };
        builder.end(Terminator::Return(results))
    })?;
    Ok((function, sites))
}

/// Future matrix products use the same ordered fold and checked element
/// access. Carry the row-major cell lane separately from its depth cursor.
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

    fn load(&mut self, buffer: ValueId, index: ValueId, lane: ValueId) -> Result<ValueId, Error> {
        let results = self
            .b
            .emit(self.current, Op::Load(buffer, index), self.metadata.clone())?;
        self.guard(results[1], self.sites.bounds.unwrap(), Some(lane))?;
        Ok(results[0])
    }

    fn store(
        &mut self,
        buffer: ValueId,
        index: ValueId,
        value: ValueId,
        lane: ValueId,
    ) -> Result<(), Error> {
        let bad = self.one(Op::Store(buffer, index, value))?;
        self.guard(bad, self.sites.bounds.unwrap(), Some(lane))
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
        let zero = self.int(0)?;
        let one = self.int(1)?;
        let types: Vec<_> = [Type::I64]
            .into_iter()
            .chain(state.map(|(ty, _)| ty))
            .collect();
        let head = self.block(&types)?;
        let work = self.block(&[])?;
        let done = self.block(&[])?;
        let incoming: Vec<_> = [zero]
            .into_iter()
            .chain(state.map(|(_, value)| value))
            .collect();
        self.end(Terminator::Jump(Edge::new(head, incoming)))?;

        self.current = head;
        let params = self.b.params(head)?;
        let i = params[0];
        let carry = params.get(1).copied();
        let condition = self.one(Op::Compare(Compare::Lt, i, limit))?;
        self.end(Terminator::Branch(
            condition,
            Edge::new(work, []),
            Edge::new(done, []),
        ))?;
        self.current = work;
        let result = body(self, i, carry)?;
        let next = self.one(Op::WrapAdd(i, one))?;
        let incoming: Vec<_> = [next].into_iter().chain(result).collect();
        self.end(Terminator::Jump(Edge::new(head, incoming)))?;
        self.current = done;
        Ok(carry)
    }

    fn sum(&mut self, source: ValueId, element: Scalar, scalar: bool) -> Result<ValueId, Error> {
        let zero = self.one(Op::Const(match element {
            Scalar::I64 => Constant::I64(0),
            Scalar::F32 => Constant::F32(0),
            Scalar::F64 => Constant::F64(0),
            Scalar::Bool => unreachable!("numeric sum"),
        }))?;
        let site = self.sites.arithmetic.unwrap();
        if scalar {
            let lane = self.int(0)?;
            return self.checked(Math::Add, zero, source, site, lane);
        }
        let n = self.one(Op::Len(source))?;
        let result = self.fold(n, Some((Type::Scalar(element), zero)), |b, i, acc| {
            let x = b.load(source, i, i)?;
            b.checked(Math::Add, acc.unwrap(), x, site, i).map(Some)
        })?;
        Ok(result.unwrap())
    }

    fn positive(&mut self, source: ValueId, dest: ValueId) -> Result<ValueId, Error> {
        let n = self.one(Op::Len(source))?;
        self.exact_len(dest, n)?;
        let zero = self.int(0)?;
        let one = self.int(1)?;
        let result = self.fold(n, Some((Type::I64, zero)), |b, i, count| {
            let count = count.unwrap();
            let x = b.load(source, i, i)?;
            let keep = b.one(Op::Compare(Compare::Gt, x, zero))?;
            let yes = b.block(&[])?;
            let join = b.block(&[Type::I64])?;
            b.end(Terminator::Branch(
                keep,
                Edge::new(yes, []),
                Edge::new(join, [count]),
            ))?;
            b.current = yes;
            b.store(dest, count, x, i)?;
            let next = b.one(Op::WrapAdd(count, one))?;
            b.end(Terminator::Jump(Edge::new(join, [next])))?;
            b.current = join;
            Ok(Some(b.b.params(join)?[0]))
        })?;
        Ok(result.unwrap())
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
                // No zero extent reaches a loop body under checked shape
                // binding. Retain checks even if a private caller is wrong.
                let quotient = b.checked(Math::Div, rest, extent, bounds, lane)?;
                let consumed = b.checked(Math::Mul, quotient, extent, bounds, lane)?;
                let coordinate = b.checked(Math::Sub, rest, consumed, bounds, lane)?;
                rest = quotient;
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
