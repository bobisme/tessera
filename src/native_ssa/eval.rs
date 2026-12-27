//! Test-only reference for the checked scalar and logical-memory core.
use super::*;
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Value {
    Scalar(Constant),
    Buffer(usize),
}

impl From<Constant> for Value {
    fn from(value: Constant) -> Self {
        Self::Scalar(value)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Buffer {
    pub(crate) element: Scalar,
    pub(crate) cells: Vec<Constant>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub(crate) steps: usize,
    pub(crate) memory_cells: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            steps: 10_000,
            memory_cells: 4_096,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EvalError {
    MissingFunction(FunctionId),
    ExternalFunction(FunctionId),
    ArgumentArity {
        expected: usize,
        actual: usize,
    },
    ArgumentType {
        index: usize,
        expected: Type,
    },
    InvalidBuffer(usize),
    MemoryLimit,
    StepLimit,
    CallDepthLimit,
    UnsupportedCall(FunctionId),
    Failed {
        site: SiteId,
        lane: Option<i64>,
    },
    /// More than one lane; at most [`FAILURE_LANES`].
    FailedLanes {
        site: SiteId,
        lanes: Vec<i64>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Execution {
    /// The blocks entered, including the block containing a failure or a
    /// dynamically encountered unsupported call.
    pub(crate) blocks: Vec<BlockId>,
    pub(crate) outcome: Result<Vec<Value>, EvalError>,
}

pub(crate) fn execute(
    module: Verified<'_>,
    function: FunctionId,
    args: &[Value],
    memory: &mut [Buffer],
    limits: Limits,
) -> Execution {
    let mut runner = Runner {
        module,
        memory,
        steps_left: limits.steps,
        blocks: Vec::new(),
    };
    let outcome = admit(module, function, args, runner.memory, limits.memory_cells)
        .and_then(|()| runner.run(function, args, 0));
    Execution {
        blocks: runner.blocks,
        outcome,
    }
}

fn admit(
    module: Verified<'_>,
    id: FunctionId,
    args: &[Value],
    memory: &[Buffer],
    mut memory_left: usize,
) -> Result<(), EvalError> {
    let function = module
        .functions
        .get(id.0)
        .ok_or(EvalError::MissingFunction(id))?;
    if function.body.is_none() {
        return Err(EvalError::ExternalFunction(id));
    }
    let params = &function.signature.params;
    if args.len() != params.len() {
        return Err(EvalError::ArgumentArity {
            expected: params.len(),
            actual: args.len(),
        });
    }

    for (index, buffer) in memory.iter().enumerate() {
        memory_left = memory_left
            .checked_sub(buffer.cells.len())
            .ok_or(EvalError::MemoryLimit)?;
        if i64::try_from(buffer.cells.len()).is_err()
            || buffer
                .cells
                .iter()
                .any(|cell| cell.ty() != Type::Scalar(buffer.element) || !finite(*cell))
        {
            return Err(EvalError::InvalidBuffer(index));
        }
    }
    for (index, (&value, &expected)) in args.iter().zip(params).enumerate() {
        let actual = match value {
            Value::Scalar(scalar) if finite(scalar) => Some(scalar.ty()),
            Value::Scalar(_) => None,
            Value::Buffer(index) => memory.get(index).map(|buffer| Type::Buffer(buffer.element)),
        };
        if actual != Some(expected) {
            return Err(EvalError::ArgumentType { index, expected });
        }
    }

    Ok(())
}

struct Runner<'a, 'm> {
    module: Verified<'a>,
    memory: &'m mut [Buffer],
    steps_left: usize,
    blocks: Vec<BlockId>,
}

impl Runner<'_, '_> {
    fn run(
        &mut self,
        id: FunctionId,
        args: &[Value],
        depth: usize,
    ) -> Result<Vec<Value>, EvalError> {
        // Bound evaluator stack use even for a deep acyclic module.
        if depth == 128 {
            return Err(EvalError::CallDepthLimit);
        }
        let module = self.module;
        let body = module.functions[id.0]
            .body
            .as_ref()
            .ok_or(EvalError::UnsupportedCall(id))?;
        let mut values = vec![None; body.value_types.len()];
        let mut current = BlockId(id, 0);
        let mut incoming = args.to_vec();
        let mut recorded = None;
        loop {
            // A terminator is always one step, even in an otherwise empty block.
            tick(&mut self.steps_left)?;
            let block = &body.blocks[current.1];
            self.blocks.push(current);
            for (parameter, value) in block.params.iter().zip(incoming.drain(..)) {
                values[parameter.1] = Some(value);
            }
            for instruction in &block.instructions {
                tick(&mut self.steps_left)?;
                if let Op::Call(callee, args) = &instruction.op {
                    let args: Vec<_> = args.iter().map(|&value| value_at(&values, value)).collect();
                    let results = self.run(*callee, &args, depth + 1)?;
                    for (&id, result) in instruction.results.iter().zip(results) {
                        values[id.1] = Some(result);
                    }
                    continue;
                }
                let result = evaluate(&instruction.op, &values, self.memory)?;
                match result {
                    Results::One(value) => {
                        values[instruction.results[0].1] = Some(value);
                    }
                    Results::Checked(value, failed) => {
                        values[instruction.results[0].1] = Some(value);
                        values[instruction.results[1].1] = Some(Constant::Bool(failed).into());
                    }
                }
            }
            let edge = match &block.exit.as_ref().expect("verified block").term {
                Terminator::Jump(edge) => edge,
                Terminator::Branch(cond, yes, no) => {
                    if boolean(value_at(&values, *cond)) {
                        yes
                    } else {
                        no
                    }
                }
                Terminator::TryCall {
                    callee,
                    args,
                    success,
                    cleanup,
                    sites,
                } => {
                    let args: Vec<_> = args.iter().map(|&value| value_at(&values, value)).collect();
                    let mut result = self.run(*callee, &args, depth + 1);
                    if let (
                        Some(sites),
                        Err(EvalError::Failed { site, .. } | EvalError::FailedLanes { site, .. }),
                    ) = (sites, &mut result)
                    {
                        *site = sites.apply(*site);
                    }
                    match (result, cleanup) {
                        (Ok(results), _) => {
                            incoming = results;
                            current = *success;
                            continue;
                        }
                        // Only a failure of the program is cleaned up after,
                        // not a limit of this evaluator.
                        (
                            Err(error @ (EvalError::Failed { .. } | EvalError::FailedLanes { .. })),
                            Some(cleanup),
                        ) => {
                            recorded = Some(error);
                            cleanup
                        }
                        (Err(error), _) => return Err(error),
                    }
                }
                Terminator::Return(results) => {
                    return Ok(results
                        .iter()
                        .map(|&value| value_at(&values, value))
                        .collect());
                }
                term @ (Terminator::Fail { .. }
                | Terminator::FailLanes { .. }
                | Terminator::Unwind { .. }) => {
                    let (site, lanes) = term.failure().expect("a failure");
                    let lane = |at: usize| integer(value_at(&values, lanes[at]));
                    let error = match lanes.len() {
                        0 => EvalError::Failed { site, lane: None },
                        1 => EvalError::Failed {
                            site,
                            lane: Some(lane(0)),
                        },
                        count => EvalError::FailedLanes {
                            site,
                            lanes: (0..count).map(lane).collect(),
                        },
                    };
                    let Terminator::Unwind { cleanup, .. } = term else {
                        return Err(error);
                    };
                    recorded = Some(error);
                    cleanup
                }
                Terminator::Resume => return Err(recorded.expect("verified cleanup")),
            };
            // Snapshot every argument before replacing any destination parameter.
            incoming.extend(edge.args.iter().map(|&value| value_at(&values, value)));
            current = edge.target;
        }
    }
}

fn tick(steps_left: &mut usize) -> Result<(), EvalError> {
    *steps_left = steps_left.checked_sub(1).ok_or(EvalError::StepLimit)?;
    Ok(())
}

fn value_at(values: &[Option<Value>], value: ValueId) -> Value {
    values[value.1].expect("verified definition dominates this use")
}

fn integer(value: Value) -> i64 {
    let Value::Scalar(Constant::I64(value)) = value else {
        unreachable!("verified i64")
    };
    value
}

fn boolean(value: Value) -> bool {
    let Value::Scalar(Constant::Bool(value)) = value else {
        unreachable!("verified bool")
    };
    value
}

fn buffer_id(value: Value) -> usize {
    let Value::Buffer(buffer) = value else {
        unreachable!("verified buffer")
    };
    buffer
}

fn finite(value: Constant) -> bool {
    match value {
        Constant::F32(bits) => f32::from_bits(bits).is_finite(),
        Constant::F64(bits) => f64::from_bits(bits).is_finite(),
        _ => true,
    }
}

fn zero(element: Scalar) -> Constant {
    match element {
        Scalar::I64 => Constant::I64(0),
        Scalar::F32 => Constant::F32(0),
        Scalar::F64 => Constant::F64(0),
        Scalar::Bool => Constant::Bool(false),
        Scalar::Utf8 | Scalar::Rows | Scalar::Byte => unreachable!("opaque storage"),
    }
}

enum Results {
    One(Value),
    Checked(Value, bool),
}

fn evaluate(
    op: &Op,
    values: &[Option<Value>],
    memory: &mut [Buffer],
) -> Result<Results, EvalError> {
    let get = |id| value_at(values, id);
    let index = |id| usize::try_from(integer(get(id))).ok();
    Ok(match op {
        Op::Const(value) => Results::One((*value).into()),
        Op::Padding(scalar) => Results::One(Constant::zero(*scalar).into()),
        // Opaque UTF-8 cannot be loaded or measured by a core instruction.
        Op::EmptyText
        | Op::EmptySpan
        | Op::EmptyRows
        | Op::EmptyBytes
        | Op::EmptyOwner(_)
        | Op::Text(_)
        | Op::Bytes(_) => Results::One(Value::Buffer(usize::MAX)),
        Op::Checked(op, lhs, rhs) => checked(*op, get(*lhs), get(*rhs)),
        Op::CheckedExp(value) => checked_float(get(*value), f32::exp, f64::exp),
        Op::CheckedSqrt(value) => checked_float(get(*value), f32::sqrt, f64::sqrt),
        Op::CheckedHypot(lhs, rhs) => checked_real(real(get(*lhs)).hypot(real(get(*rhs)))),
        Op::SignBit(value) => Results::One(
            Constant::Bool(match get(*value) {
                Value::Scalar(Constant::F32(bits)) => f32::from_bits(bits).is_sign_negative(),
                value => real(value).is_sign_negative(),
            })
            .into(),
        ),
        Op::CheckedFloatToI64(value) => {
            // Every binary32 value is also a binary64 value.
            let x = match get(*value) {
                Value::Scalar(Constant::F32(bits)) => f32::from_bits(bits).into(),
                value => real(value),
            };
            let exact = x >= i64::MIN as f64 && x < -(i64::MIN as f64) && x.trunc() == x;
            let result = if exact { x as i64 } else { 0 };
            Results::Checked(Constant::I64(result).into(), !exact)
        }
        Op::I64ToF64(value) => {
            Results::One(Constant::F64((integer(get(*value)) as f64).to_bits()).into())
        }
        Op::I64ToF32(value) => {
            Results::One(Constant::F32((integer(get(*value)) as f32).to_bits()).into())
        }
        Op::F32ToF64(value) => {
            Results::One(Constant::F64(f64::from(single(get(*value))).to_bits()).into())
        }
        Op::CheckedF64ToF32(value) => checked_single(real(get(*value)) as f32),
        Op::WrapAdd(lhs, rhs) => {
            Results::One(Constant::I64(integer(get(*lhs)).wrapping_add(integer(get(*rhs)))).into())
        }
        Op::WrapSub(lhs, rhs) => {
            Results::One(Constant::I64(integer(get(*lhs)).wrapping_sub(integer(get(*rhs)))).into())
        }
        Op::WrapMul(lhs, rhs) => {
            Results::One(Constant::I64(integer(get(*lhs)).wrapping_mul(integer(get(*rhs)))).into())
        }
        Op::BitAnd(lhs, rhs) => {
            Results::One(Constant::I64(integer(get(*lhs)) & integer(get(*rhs))).into())
        }
        Op::Compare(cmp, lhs, rhs) => {
            Results::One(Constant::Bool(compare(*cmp, get(*lhs), get(*rhs))).into())
        }
        Op::Select(cond, yes, no) => {
            Results::One(get(if boolean(get(*cond)) { *yes } else { *no }))
        }
        Op::Len(buffer) => {
            let len = memory[buffer_id(get(*buffer))].cells.len();
            Results::One(Constant::I64(i64::try_from(len).expect("admitted buffer length")).into())
        }
        Op::Load(buffer, offset) => {
            let buffer = &memory[buffer_id(get(*buffer))];
            let value = index(*offset)
                .and_then(|index| buffer.cells.get(index))
                .copied();
            Results::Checked(
                value.unwrap_or_else(|| zero(buffer.element)).into(),
                value.is_none(),
            )
        }
        Op::Store(buffer, offset, value) => {
            let buffer = &mut memory[buffer_id(get(*buffer))];
            let Value::Scalar(value) = get(*value) else {
                unreachable!("verified store value")
            };
            let cell = index(*offset).and_then(|index| buffer.cells.get_mut(index));
            let failed = cell.is_none();
            if let Some(cell) = cell {
                *cell = value;
            }
            Results::One(Constant::Bool(failed).into())
        }
        Op::Call(..) => unreachable!("calls are evaluated with a new frame"),
    })
}

fn real(value: Value) -> f64 {
    let Value::Scalar(Constant::F64(bits)) = value else {
        unreachable!("verified binary64 operand")
    };
    f64::from_bits(bits)
}

fn single(value: Value) -> f32 {
    let Value::Scalar(Constant::F32(bits)) = value else {
        unreachable!("verified binary32 operand")
    };
    f32::from_bits(bits)
}

fn checked_float(value: Value, single: fn(f32) -> f32, double: fn(f64) -> f64) -> Results {
    let Value::Scalar(Constant::F32(bits)) = value else {
        return checked_real(double(real(value)));
    };
    checked_single(single(f32::from_bits(bits)))
}

fn checked_single(result: f32) -> Results {
    let failed = !result.is_finite();
    let result = if failed { 0.0 } else { result };
    Results::Checked(Constant::F32(result.to_bits()).into(), failed)
}

fn checked_real(result: f64) -> Results {
    if result.is_finite() {
        Results::Checked(Constant::F64(result.to_bits()).into(), false)
    } else {
        Results::Checked(Constant::F64(0).into(), true)
    }
}

fn checked(op: Math, lhs: Value, rhs: Value) -> Results {
    use Constant::{F32, F64, I64};
    use Value::Scalar;

    let (value, failed) = match (lhs, rhs) {
        (Scalar(I64(lhs)), Scalar(I64(rhs))) => {
            let result = match op {
                Math::Add => lhs.checked_add(rhs),
                Math::Sub => lhs.checked_sub(rhs),
                Math::Mul => lhs.checked_mul(rhs),
                Math::Div => lhs.checked_div(rhs),
            };
            (I64(result.unwrap_or(0)), result.is_none())
        }
        (Scalar(F32(lhs)), Scalar(F32(rhs))) => {
            let (lhs, rhs) = (f32::from_bits(lhs), f32::from_bits(rhs));
            let result = float_math(op, lhs, rhs);
            if result.is_finite() {
                (F32(result.to_bits()), false)
            } else {
                (F32(0), true)
            }
        }
        (Scalar(F64(lhs)), Scalar(F64(rhs))) => {
            let (lhs, rhs) = (f64::from_bits(lhs), f64::from_bits(rhs));
            let result = float_math(op, lhs, rhs);
            if result.is_finite() {
                (F64(result.to_bits()), false)
            } else {
                (F64(0), true)
            }
        }
        _ => unreachable!("verified checked operands"),
    };
    Results::Checked(value.into(), failed)
}

fn float_math<T>(op: Math, lhs: T, rhs: T) -> T
where
    T: std::ops::Add<Output = T>
        + std::ops::Sub<Output = T>
        + std::ops::Mul<Output = T>
        + std::ops::Div<Output = T>,
{
    match op {
        Math::Add => lhs + rhs,
        Math::Sub => lhs - rhs,
        Math::Mul => lhs * rhs,
        Math::Div => lhs / rhs,
    }
}

fn compare(cmp: Compare, lhs: Value, rhs: Value) -> bool {
    use Constant::{Bool, F32, F64, I64};
    use Value::Scalar;

    let order = match (lhs, rhs) {
        (Scalar(I64(lhs)), Scalar(I64(rhs))) => lhs.cmp(&rhs),
        (Scalar(Bool(lhs)), Scalar(Bool(rhs))) => lhs.cmp(&rhs),
        (Scalar(F32(lhs)), Scalar(F32(rhs))) => f32::from_bits(lhs)
            .partial_cmp(&f32::from_bits(rhs))
            .expect("finite floats compare"),
        (Scalar(F64(lhs)), Scalar(F64(rhs))) => f64::from_bits(lhs)
            .partial_cmp(&f64::from_bits(rhs))
            .expect("finite floats compare"),
        _ => unreachable!("verified compare operands"),
    };
    match cmp {
        Compare::Eq => order == Ordering::Equal,
        Compare::Ne => order != Ordering::Equal,
        Compare::Lt => order == Ordering::Less,
        Compare::Le => order != Ordering::Greater,
        Compare::Gt => order == Ordering::Greater,
        Compare::Ge => order != Ordering::Less,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_ssa::tests::{end, nested_loops, one, plain};

    fn i(value: i64) -> Value {
        Constant::I64(value).into()
    }

    fn flag(value: bool) -> Value {
        Constant::Bool(value).into()
    }

    fn arithmetic(ty: Type, op: Math) -> (Module, FunctionId) {
        let mut module = Module::default();
        let id = module
            .declare(
                "arithmetic",
                Signature {
                    params: vec![ty, ty],
                    results: vec![ty, Type::BOOL],
                    ..Signature::default()
                },
            )
            .unwrap();
        module
            .define(id, plain(), |b| {
                let entry = b.entry();
                let [lhs, rhs] = *b.params(entry)? else {
                    unreachable!()
                };
                let results = b.emit(entry, Op::Checked(op, lhs, rhs), plain())?;
                end(b, entry, Terminator::Return(results))
            })
            .unwrap();
        (module, id)
    }

    #[test]
    fn integer_oracle_matches_widened_arithmetic() {
        let edges = [
            i64::MIN,
            i64::MIN + 1,
            -2,
            -1,
            0,
            1,
            2,
            i64::MAX - 1,
            i64::MAX,
        ];
        for op in [Math::Add, Math::Sub, Math::Mul, Math::Div] {
            let (module, id) = arithmetic(Type::I64, op);
            let verified = module.verify().unwrap();
            let boundary = edges
                .into_iter()
                .flat_map(|lhs| edges.into_iter().map(move |rhs| (lhs, rhs)));
            let mut seed = 0x6adf_0130_9a54_28c3_u64;
            let seeded = (0..256).map(|shift| {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                (seed as i64, (seed.rotate_left(29) as i64) >> (shift % 64))
            });
            for (lhs, rhs) in boundary.chain(seeded) {
                let (a, b) = (i128::from(lhs), i128::from(rhs));
                let expected = match op {
                    Math::Add => Some(a + b),
                    Math::Sub => Some(a - b),
                    Math::Mul => Some(a * b),
                    Math::Div if b != 0 => Some(a / b),
                    Math::Div => None,
                }
                .and_then(|value| i64::try_from(value).ok());
                let run = execute(verified, id, &[i(lhs), i(rhs)], &mut [], Limits::default());
                assert_eq!(
                    run.outcome,
                    Ok(vec![i(expected.unwrap_or(0)), flag(expected.is_none())]),
                    "{op:?} {lhs} {rhs}"
                );
            }
        }
    }

    #[test]
    fn float_oracle_preserves_rounding_and_signed_zero() {
        let f32v = |value: f32| Constant::F32(value.to_bits());
        let f64v = |value: f64| Constant::F64(value.to_bits());
        let cases = [
            (
                Math::Add,
                f32v(16_777_216.0),
                f32v(1.0),
                f32v(16_777_216.0),
                false,
            ),
            (
                Math::Add,
                f64v(16_777_216.0),
                f64v(1.0),
                f64v(16_777_217.0),
                false,
            ),
            (Math::Sub, f32v(-0.0), f32v(0.0), f32v(-0.0), false),
            (Math::Mul, f32v(f32::MAX), f32v(2.0), f32v(0.0), true),
            (Math::Mul, f64v(f64::MAX), f64v(2.0), f64v(0.0), true),
            (Math::Div, f64v(0.0), f64v(0.0), f64v(0.0), true),
            (Math::Div, f64v(-0.0), f64v(2.0), f64v(-0.0), false),
        ];
        for (op, lhs, rhs, value, failed) in cases {
            let (module, id) = arithmetic(lhs.ty(), op);
            let run = execute(
                module.verify().unwrap(),
                id,
                &[lhs.into(), rhs.into()],
                &mut [],
                Limits::default(),
            );
            assert_eq!(run.outcome, Ok(vec![value.into(), flag(failed)]));
        }
    }

    #[test]
    fn nested_loop_trace_catches_a_well_typed_control_flow_mutation() {
        let mut module = nested_loops();
        let id = FunctionId(0);
        let args = [i(2), i(2)];
        let baseline = execute(
            module.verify().unwrap(),
            id,
            &args,
            &mut [],
            Limits::default(),
        );
        assert_eq!(baseline.outcome, Ok(vec![i(4)]));
        assert_eq!(
            baseline
                .blocks
                .iter()
                .map(|block| block.1)
                .collect::<Vec<_>>(),
            [0, 1, 2, 3, 2, 3, 2, 4, 1, 2, 3, 2, 3, 2, 4, 1, 5]
        );

        let body = module.functions[0].body.as_mut().unwrap();
        let Terminator::Branch(_, yes, no) = &mut body.blocks[1].exit.as_mut().unwrap().term else {
            unreachable!()
        };
        std::mem::swap(yes, no);
        let mutated = execute(
            module.verify().unwrap(),
            id,
            &args,
            &mut [],
            Limits::default(),
        );
        assert_eq!(mutated.outcome, Ok(vec![i(0)]));
        assert_eq!(
            mutated.blocks,
            [BlockId(id, 0), BlockId(id, 1), BlockId(id, 5)]
        );
        assert_ne!(mutated, baseline);
    }

    #[test]
    fn a_backedge_assigns_block_parameters_in_parallel() {
        let mut module = Module::default();
        let id = module
            .declare(
                "swap",
                Signature {
                    params: vec![Type::I64, Type::I64],
                    results: vec![Type::I64, Type::I64],
                    ..Signature::default()
                },
            )
            .unwrap();
        module
            .define(id, plain(), |b| {
                let entry = b.entry();
                let [first, second] = *b.params(entry)? else {
                    unreachable!()
                };
                let yes = one(b, entry, Op::Const(Constant::Bool(true)))?;
                let no = one(b, entry, Op::Const(Constant::Bool(false)))?;
                let head = b.block(&[Type::I64, Type::I64, Type::BOOL], plain())?;
                let done = b.block(&[], plain())?;
                end(
                    b,
                    entry,
                    Terminator::Jump(Edge::new(head, [first, second, yes])),
                )?;
                let [first, second, again] = *b.params(head)? else {
                    unreachable!()
                };
                end(
                    b,
                    head,
                    Terminator::Branch(
                        again,
                        Edge::new(head, [second, first, no]),
                        Edge::new(done, []),
                    ),
                )?;
                end(b, done, Terminator::Return(vec![first, second]))
            })
            .unwrap();
        let run = execute(
            module.verify().unwrap(),
            id,
            &[i(3), i(7)],
            &mut [],
            Limits::default(),
        );
        assert_eq!(run.outcome, Ok(vec![i(7), i(3)]));
        assert_eq!(
            run.blocks.iter().map(|block| block.1).collect::<Vec<_>>(),
            [0, 1, 1, 2]
        );
    }

    #[test]
    fn checked_memory_reports_the_lane_without_writing_out_of_bounds() {
        let mut module = Module::default();
        let site = module
            .add_failure_site(FailureSite {
                class: crate::FailureClass::Bounds,
                operation: "index".into(),
                message: None,
                origin: None,
            })
            .unwrap();
        let id = module
            .declare(
                "memory",
                Signature {
                    params: vec![Type::Buffer(Scalar::I64), Type::I64, Type::I64],
                    results: vec![Type::I64, Type::I64, Type::BOOL],
                    effects: [Effect::ReadMemory, Effect::WriteMemory].into(),
                    can_fail: true,
                },
            )
            .unwrap();
        module
            .define(id, plain(), |b| {
                let entry = b.entry();
                let [buffer, index, value] = *b.params(entry)? else {
                    unreachable!()
                };
                let good = b.block(&[], plain())?;
                let bad = b.block(&[], plain())?;
                let failed = one(b, entry, Op::Store(buffer, index, value))?;
                end(
                    b,
                    entry,
                    Terminator::Branch(failed, Edge::new(bad, []), Edge::new(good, [])),
                )?;
                let len = one(b, good, Op::Len(buffer))?;
                let mut results = b.emit(good, Op::Load(buffer, index), plain())?;
                results.insert(0, len);
                end(b, good, Terminator::Return(results))?;
                end(
                    b,
                    bad,
                    Terminator::Fail {
                        site,
                        lane: Some(index),
                    },
                )
            })
            .unwrap();
        let verified = module.verify().unwrap();
        let mut memory = [Buffer {
            element: Scalar::I64,
            cells: vec![Constant::I64(7)],
        }];
        for index in [-1, 1, i64::MAX] {
            let failed = execute(
                verified,
                id,
                &[Value::Buffer(0), i(index), i(3)],
                &mut memory,
                Limits::default(),
            );
            assert_eq!(
                failed.outcome,
                Err(EvalError::Failed {
                    site,
                    lane: Some(index)
                })
            );
            assert_eq!(failed.blocks, [BlockId(id, 0), BlockId(id, 2)]);
            assert_eq!(memory[0].cells, [Constant::I64(7)]);
        }
        let limits = Limits {
            memory_cells: 0,
            ..Limits::default()
        };
        let limited = execute(
            verified,
            id,
            &[Value::Buffer(0), i(0), i(3)],
            &mut memory,
            limits,
        );
        assert_eq!(limited.outcome, Err(EvalError::MemoryLimit));
        assert_eq!(memory[0].cells, [Constant::I64(7)]);
        let passed = execute(
            verified,
            id,
            &[Value::Buffer(0), i(0), i(3)],
            &mut memory,
            Limits::default(),
        );
        assert_eq!(passed.outcome, Ok(vec![i(1), i(3), flag(false)]));
        assert_eq!(passed.blocks, [BlockId(id, 0), BlockId(id, 1)]);
        assert_eq!(memory[0].cells, [Constant::I64(3)]);
    }

    #[test]
    fn only_a_taken_call_is_rejected_and_empty_cycles_consume_steps() {
        let mut module = Module::default();
        let callback = module
            .declare(
                "callback",
                Signature {
                    effects: [Effect::Host].into(),
                    ..Signature::default()
                },
            )
            .unwrap();
        let id = module
            .declare(
                "branch",
                Signature {
                    params: vec![Type::BOOL],
                    effects: [Effect::Host].into(),
                    ..Signature::default()
                },
            )
            .unwrap();
        module
            .define(id, plain(), |b| {
                let entry = b.entry();
                let cond = b.params(entry)?[0];
                let call = b.block(&[], plain())?;
                let cycle = b.block(&[], plain())?;
                end(
                    b,
                    entry,
                    Terminator::Branch(cond, Edge::new(call, []), Edge::new(cycle, [])),
                )?;
                b.emit(call, Op::Call(callback, vec![]), plain())?;
                end(b, call, Terminator::Return(vec![]))?;
                end(b, cycle, Terminator::Jump(Edge::new(cycle, [])))
            })
            .unwrap();
        let verified = module.verify().unwrap();
        let called = execute(verified, id, &[flag(true)], &mut [], Limits::default());
        assert_eq!(called.outcome, Err(EvalError::UnsupportedCall(callback)));
        assert_eq!(called.blocks, [BlockId(id, 0), BlockId(id, 1)]);
        let limits = Limits {
            steps: 3,
            ..Limits::default()
        };
        let skipped = execute(verified, id, &[flag(false)], &mut [], limits);
        assert_eq!(skipped.outcome, Err(EvalError::StepLimit));
        assert_eq!(
            skipped.blocks,
            [BlockId(id, 0), BlockId(id, 2), BlockId(id, 2)]
        );
    }

    #[test]
    fn a_failed_call_runs_the_cleanup_of_its_caller() {
        let site = SiteId(0);
        // The caller's success and cleanup blocks, of a return and a resume.
        let module = |success: usize, cleanup: usize| {
            let mut module = Module::default();
            let signature = Signature {
                can_fail: true,
                ..Signature::default()
            };
            module
                .add_failure_site(FailureSite {
                    class: crate::FailureClass::Bounds,
                    operation: "callee".into(),
                    message: None,
                    origin: None,
                })
                .unwrap();
            let callee = module.declare("callee", signature.clone()).unwrap();
            let caller = module.declare("caller", signature).unwrap();
            module
                .define(callee, plain(), |b| {
                    end(b, b.entry(), Terminator::Fail { site, lane: None })
                })
                .unwrap();
            let defined = module.define(caller, plain(), |b| {
                let mut blocks = vec![b.entry()];
                for _ in 0..success.max(cleanup) {
                    blocks.push(b.block(&[], plain())?);
                }
                let term = Terminator::TryCall {
                    callee,
                    args: vec![],
                    success: blocks[success],
                    cleanup: Some(Edge::new(blocks[cleanup], [])),
                    sites: None,
                };
                end(b, blocks[0], term)?;
                end(b, blocks[cleanup], Terminator::Resume)?;
                if success != cleanup {
                    end(b, blocks[success], Terminator::Return(vec![]))?;
                }
                Ok(())
            });
            let verdict = defined.and_then(|_| module.verify().map(drop));
            (module, callee, caller, verdict.map_err(|error| error.kind))
        };
        let (valid, callee, caller, verdict) = module(1, 2);
        assert_eq!(verdict, Ok(()));
        let verified = valid.verify().unwrap();
        let run = execute(verified, caller, &[], &mut [], Limits::default());
        assert_eq!(run.outcome, Err(EvalError::Failed { site, lane: None }));
        let blocks = [(caller, 0), (callee, 0), (caller, 2)];
        assert_eq!(run.blocks, blocks.map(|(f, at)| BlockId(f, at)));
        // A limit of the evaluator is not a failure to clean up after.
        let limits = Limits {
            steps: 1,
            ..Limits::default()
        };
        let run = execute(verified, caller, &[], &mut [], limits);
        assert_eq!(run.outcome, Err(EvalError::StepLimit));
        assert_eq!(run.blocks.last(), Some(&BlockId(caller, 0)));
        // Success may not enter cleanup, even the cleanup of the same call.
        assert_eq!(module(1, 1).3, Err(Problem::InvalidCleanup));
    }
}
