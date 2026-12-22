//! Remap function-local identities without changing operations or metadata.
use super::*;

pub(super) fn remap(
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
        match &mut instruction.op {
            Op::Const(_)
            | Op::EmptyText
            | Op::EmptySpan
            | Op::EmptyRows
            | Op::EmptyBytes
            | Op::EmptyOwner(_)
            | Op::Text(_) => {}
            Op::I64ToF64(a)
            | Op::CheckedExp(a)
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
            Op::Call(_, args) => args.iter_mut().for_each(&value),
        }
    }
    if let Some(exit) = &mut block.exit {
        match &mut exit.term {
            Terminator::Jump(next) => edge(next),
            Terminator::Branch(cond, yes, no) => {
                value(cond);
                edge(yes);
                edge(no);
            }
            Terminator::TryCall { args, success, .. } => {
                args.iter_mut().for_each(&value);
                target(success);
            }
            Terminator::Return(results) => results.iter_mut().for_each(&value),
            Terminator::Fail { lane, .. } => lane.iter_mut().for_each(&value),
            Terminator::FailPair { lanes, .. } => lanes.iter_mut().for_each(&value),
            Terminator::Unwind { lanes, cleanup, .. } => {
                lanes.iter_mut().for_each(&value);
                edge(cleanup);
            }
            Terminator::Resume => {}
        }
    }
}
