//! Build an explicitly guarded private entry without trusting the caller's
//! proposed bounds. The failed guard takes the original function exactly once.

use super::Interval;
use crate::native_ssa::{builder::Builder, *};

#[derive(Clone, Copy, Debug)]
pub(crate) enum Guard {
    Integer {
        parameter: usize,
        low: i64,
        high: i64,
    },
    Length {
        parameter: usize,
        low: i64,
        high: i64,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum GuardError {
    UnsupportedEntry,
    InvalidGuard { index: usize },
    InvalidSsa(Error),
    OverBudget,
}

impl From<Error> for GuardError {
    fn from(error: Error) -> Self {
        Self::InvalidSsa(error)
    }
}

/// Add a separately callable guarded entry. Its verified true edge permits
/// ordinary interval analysis in the copied body. Its fallback propagates
/// the original result or failure record, without retrying any operation.
/// Writable/host entries and buffer results are outside this first slice.
pub(crate) fn add_entry(
    source: Verified<'_>,
    original: FunctionId,
    guards: &[Guard],
    mut work: usize,
) -> Result<(Module, FunctionId), GuardError> {
    let function = source
        .functions
        .get(original.0)
        .ok_or(GuardError::UnsupportedEntry)?;
    let body = function.body.as_ref().ok_or(GuardError::UnsupportedEntry)?;
    let signature = &function.signature;
    if signature
        .effects
        .iter()
        .any(|&effect| effect != Effect::ReadMemory)
        || signature
            .results
            .iter()
            .any(|ty| matches!(ty, Type::Buffer(_)))
    {
        return Err(GuardError::UnsupportedEntry);
    }
    if guards.is_empty() || guards.len() > 32 {
        return Err(GuardError::InvalidGuard {
            index: guards.len(),
        });
    }
    let mut conditions = Vec::with_capacity(guards.len());
    for (index, &guard) in guards.iter().enumerate() {
        let (parameter, low, high, length) = match guard {
            Guard::Integer {
                parameter,
                low,
                high,
            } => (parameter, low, high, false),
            Guard::Length {
                parameter,
                low,
                high,
            } => (parameter, low, high, true),
        };
        let valid_type = match signature.params.get(parameter).copied() {
            Some(Type::I64) => !length,
            Some(Type::Buffer(element)) => length && low >= 0 && element != Scalar::Utf8,
            _ => false,
        };
        if !valid_type || low > high {
            return Err(GuardError::InvalidGuard { index });
        }
        conditions.push((parameter, Interval { low, high }, length));
    }

    // Bound the work before cloning any SSA. Count variable-length call
    // arguments and edge operands along with the arena entries themselves.
    let mut charge = |n| super::analysis::spend(&mut work, n).ok_or(GuardError::OverBudget);
    charge(source.functions.len() + source.origins.len() + source.failure_sites.len())?;
    for function in &source.functions {
        charge(function.signature.params.len() + function.signature.results.len())?;
        if let Some(body) = &function.body {
            charge(body.blocks.len() + body.value_types.len())?;
            for block in &body.blocks {
                charge(block.instructions.len())?;
                for instruction in &block.instructions {
                    if let Op::Call(_, args) = &instruction.op {
                        charge(args.len())?;
                    }
                }
                let term = &block.exit.as_ref().expect("verified block").term;
                for edge in term.edges() {
                    charge(edge.args.len())?;
                }
                match term {
                    Terminator::TryCall { args, .. } | Terminator::Return(args) => {
                        charge(args.len())?
                    }
                    _ => {}
                }
            }
        }
    }

    let mut module = (*source).clone();
    let guarded = module.declare(
        format!("{}$bounds{}", function.name, module.functions.len()),
        signature.clone(),
    )?;
    let mut fast = None;
    module.define(guarded, usage("bounded entry"), |b| {
        let entry = b.entry();
        let args = b.params(entry)?.to_vec();
        let fallback = b.block(&[], usage("original checked path"))?;
        let mut current = entry;
        for &(parameter, interval, length) in &conditions {
            let mut value = args[parameter];
            if length {
                value = b.emit(current, Op::Len(value), usage("guard input extent"))?[0];
            }
            current = guard_edge(b, current, fallback, value, Compare::Lt, interval.low)?;
            current = guard_edge(b, current, fallback, value, Compare::Gt, interval.high)?;
        }
        fast = Some(current);
        b.terminate(
            current,
            Terminator::Jump(Edge::new(fallback, [])),
            Metadata::default(),
        )?;
        let exit = if signature.can_fail {
            let success = b.block(&signature.results, Metadata::default())?;
            b.terminate(
                success,
                Terminator::Return(b.params(success)?.to_vec()),
                Metadata::default(),
            )?;
            Terminator::TryCall {
                callee: original,
                args,
                success,
            }
        } else {
            let results = b.emit(fallback, Op::Call(original, args), Metadata::default())?;
            Terminator::Return(results)
        };
        b.terminate(fallback, exit, Metadata::default())
    })?;
    let target = module.functions[guarded.0]
        .body
        .as_mut()
        .expect("defined guard");
    install_copy(body, target, fast.expect("guarded block"), guarded);
    module.verify()?;
    Ok((module, guarded))
}

fn usage(reason: &str) -> Metadata {
    Metadata {
        reason: Some(reason.into()),
        ..Metadata::default()
    }
}

fn guard_edge(
    b: &mut Builder<'_>,
    current: BlockId,
    fallback: BlockId,
    value: ValueId,
    comparison: Compare,
    bound: i64,
) -> Result<BlockId, Error> {
    let bound = b.emit(
        current,
        Op::Const(Constant::I64(bound)),
        Metadata::default(),
    )?[0];
    let outside = b.emit(
        current,
        Op::Compare(comparison, value, bound),
        usage("check interval assumption"),
    )?[0];
    let inside = b.block(&[], Metadata::default())?;
    b.terminate(
        current,
        Terminator::Branch(outside, Edge::new(fallback, []), Edge::new(inside, [])),
        Metadata::default(),
    )?;
    Ok(inside)
}

fn install_copy(source: &Body, destination: &mut Body, fast: BlockId, function: FunctionId) {
    let block_offset = destination.blocks.len() - 1;
    let params = &source.blocks[0].params;
    let args = &destination.blocks[0].params;
    // Entry parameter IDs in verified SSA need not be sorted (or dense).
    let mut values = vec![None; source.value_types.len()];
    for (&param, &arg) in params.iter().zip(args) {
        values[param.1] = Some(arg);
    }
    // Reserve fresh IDs only for non-parameters, to keep the value arena
    // dense with exactly one definition per index.
    for (value, &ty) in values.iter_mut().zip(&source.value_types) {
        value.get_or_insert_with(|| {
            let id = ValueId(function, destination.value_types.len());
            destination.value_types.push(ty);
            id
        });
    }
    let value = |id: &mut ValueId| *id = values[id.1].expect("copied definition");
    let block = |id: &mut BlockId| {
        *id = if id.1 == 0 {
            fast
        } else {
            BlockId(function, block_offset + id.1)
        }
    };
    let edge = |edge: &mut Edge| {
        block(&mut edge.target);
        edge.args.iter_mut().for_each(value);
    };
    for (index, original) in source.blocks.iter().enumerate() {
        let mut copied = original.clone();
        if index == 0 {
            copied.params.clear();
        } else {
            copied.params.iter_mut().for_each(value);
        }
        for instruction in &mut copied.instructions {
            instruction.results.iter_mut().for_each(value);
            match &mut instruction.op {
                Op::Const(_) | Op::EmptyText => {}
                Op::I64ToF64(a) | Op::Len(a) => value(a),
                Op::Checked(_, a, b)
                | Op::Compare(_, a, b)
                | Op::Load(a, b)
                | Op::WrapAdd(a, b)
                | Op::WrapSub(a, b)
                | Op::WrapMul(a, b) => {
                    value(a);
                    value(b);
                }
                Op::Select(a, b, c) | Op::Store(a, b, c) => {
                    value(a);
                    value(b);
                    value(c);
                }
                Op::Call(_, args) => args.iter_mut().for_each(value),
            }
        }
        match &mut copied.exit.as_mut().expect("verified block").term {
            Terminator::Jump(target) => edge(target),
            Terminator::Branch(cond, yes, no) => {
                value(cond);
                edge(yes);
                edge(no);
            }
            Terminator::TryCall { args, success, .. } => {
                args.iter_mut().for_each(value);
                block(success);
            }
            Terminator::Return(results) => results.iter_mut().for_each(value),
            Terminator::Fail { lane, .. } => lane.iter_mut().for_each(value),
        }
        if index == 0 {
            destination.blocks[fast.1] = copied;
        } else {
            destination.blocks.push(copied);
        }
    }
}
