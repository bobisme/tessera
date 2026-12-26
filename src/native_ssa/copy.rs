//! Remap function-local identities without changing operations or metadata.
use super::*;

pub(crate) fn remap(
    block: &mut Block,
    value: impl Fn(&mut ValueId),
    target: impl Fn(&mut BlockId),
) {
    let edge = |edge: &mut Edge| {
        target(&mut edge.target);
        edge.args.iter_mut().for_each(&value);
    };
    block.params.iter_mut().for_each(&value);
    for instruction in &mut block.instructions {
        instruction.results.iter_mut().for_each(&value);
        operands(&mut instruction.op, &value);
    }
    if let Some(exit) = &mut block.exit {
        reads(&mut exit.term, &value);
        edges(&mut exit.term, edge);
        if let Terminator::TryCall { success, .. } = &mut exit.term {
            target(success);
        }
    }
}

/// Every value that an operation reads.
pub(crate) fn operands(op: &mut Op, mut value: impl FnMut(&mut ValueId)) {
    match op {
        Op::Const(_)
        | Op::Padding(_)
        | Op::EmptyText
        | Op::EmptySpan
        | Op::EmptyRows
        | Op::EmptyBytes
        | Op::EmptyOwner(_)
        | Op::Text(_)
        | Op::Bytes(_) => {}
        Op::I64ToF64(a)
        | Op::I64ToF32(a)
        | Op::F32ToF64(a)
        | Op::CheckedF64ToF32(a)
        | Op::CheckedExp(a)
        | Op::CheckedLog(a)
        | Op::CheckedSqrt(a)
        | Op::SignBit(a)
        | Op::CheckedFloatToI64(a)
        | Op::Len(a) => value(a),
        Op::Checked(_, a, b)
        | Op::Compare(_, a, b)
        | Op::CheckedHypot(a, b)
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

/// Every value that a terminator reads itself, not for a block parameter.
pub(crate) fn reads(term: &mut Terminator, mut value: impl FnMut(&mut ValueId)) {
    match term {
        Terminator::Jump(_) | Terminator::Resume => {}
        Terminator::Branch(cond, ..) => value(cond),
        Terminator::TryCall { args, .. } => args.iter_mut().for_each(value),
        Terminator::Return(results) => results.iter_mut().for_each(value),
        Terminator::Fail { lane, .. } => lane.iter_mut().for_each(value),
        Terminator::FailLanes { lanes, .. } => lanes.iter_mut().for_each(value),
        Terminator::Unwind { lanes, .. } => lanes.iter_mut().for_each(value),
    }
}

pub(crate) fn edges(term: &mut Terminator, mut edge: impl FnMut(&mut Edge)) {
    match term {
        Terminator::Jump(next) => edge(next),
        Terminator::Branch(_, yes, no) => {
            edge(yes);
            edge(no);
        }
        Terminator::Unwind { cleanup, .. } => edge(cleanup),
        Terminator::TryCall { cleanup, .. } => cleanup.iter_mut().for_each(edge),
        Terminator::Return(_)
        | Terminator::Fail { .. }
        | Terminator::FailLanes { .. }
        | Terminator::Resume => {}
    }
}

/// Rename the functions that a body belongs to and calls.
pub(crate) fn rename(body: &mut Body, name: impl Fn(FunctionId) -> FunctionId) {
    for block in &mut body.blocks {
        remap(
            block,
            |value| value.0 = name(value.0),
            |target| target.0 = name(target.0),
        );
        for instruction in &mut block.instructions {
            if let Op::Call(callee, _) = &mut instruction.op {
                *callee = name(*callee);
            }
        }
        if let Some(exit) = &mut block.exit
            && let Terminator::TryCall { callee, .. } = &mut exit.term
        {
            *callee = name(*callee);
        }
    }
}
