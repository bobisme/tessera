//! Recognize a complete ordered map of `std.text.find(line, literal) ≠ None()`
//! or a lazy OR of two or three such predicates.
mod scan;
use super::super::{
    Binary, Block, Kind, Layout, Plan, Scalar, ScalarOp, Step, Sum, TextOp,
    bytes::ByteOp,
    patterns::{Pattern, Projection, SumCase},
};
pub use scan::Markers;

pub(super) fn recognize(plan: &Plan, item: usize, body: &Block) -> Option<Markers> {
    let mut base = body.steps.start;
    // Each predicate expands to 34 steps. The first has a MapItem;
    // each subsequent predicate has a lazy OR instead.
    if !matches!(body.steps.len(), 35 | 70 | 105)
        || item != base + 1
        || body.result != body.steps.end
        || !matches!(plan.steps[base].op, ScalarOp::MapItem)
        || !matches!(plan.slots[item], Kind::String)
    {
        return None;
    }
    base += 1;
    let mut literals = [""; 3];
    literals[0] = predicate(&plan.steps, base, item)?;
    let mut count = 1;
    base += 34;
    while base < body.steps.end {
        let or = &plan.steps[base + 34];
        let ScalarOp::Logical { rhs, and: false } = &or.op else {
            return None;
        };
        if or.src != base || rhs.steps != (base..base + 34) || rhs.result != base + 34 {
            return None;
        }
        literals[count] = predicate(&plan.steps, base, item)?;
        count += 1;
        base += 35;
    }
    Some(Markers::new(&literals[..count]))
}

// Relative slots 1..34 are local to one predicate. Check the complete
// expansion, including both matches: a guard, changed projection or extra
// checked operation must fall back to the source interpreter.
fn predicate(steps: &[Step], base: usize, item: usize) -> Option<&str> {
    let at = |n: usize| &steps[base + n - 1];
    let op = |n| &at(n).op;
    let src = |n| at(n).src;
    let ScalarOp::Constant(Scalar::String(literal), _) = op(1) else {
        return None;
    };
    let cast = |n, from| src(n) == from && matches!(op(n), ScalarOp::Ascribe(_, None));
    if !cast(2, item)
        || ![
            (3, 1),
            (6, 5),
            (9, 6),
            (10, 7),
            (11, 8),
            (13, 12),
            (15, 14),
            (16, 15),
            (17, 16),
            (18, 4),
            (19, 17),
            (22, 21),
            (24, 23),
            (32, 31),
        ]
        .iter()
        .all(|&(n, s)| cast(n, base + s))
    {
        return None;
    }
    let record = |n, fields: &[(&str, usize)]| {
        matches!(op(n),ScalarOp::Product(Layout::Record(layout),_)
        if layout.len()==fields.len() && layout.iter().zip(fields).all(|((name,id),(key,s))|
            name==key && matches!(id,Layout::Leaf(i) if *i==base+s)))
    };
    if !matches!(op(4), ScalarOp::Text(TextOp::Encode, _))
        || src(4) != base + 3
        || !matches!(op(5), ScalarOp::Text(TextOp::Encode, _))
        || src(5) != base + 2
        || !matches!(op(7), ScalarOp::Constant(Scalar::Int(0), _))
        || !matches!(op(8), ScalarOp::Text(TextOp::Length, _))
        || src(8) != base + 6
        || !record(12, &[("source", 9), ("at", 10), ("end", 11)])
    {
        return None;
    }
    let ScalarOp::Construct(view, args) = op(14) else {
        return None;
    };
    let ScalarOp::Match(unpack) = op(21) else {
        return None;
    };
    let [arm] = unpack.arms.as_slice() else {
        return None;
    };
    let blocks = |blocks: &[Block], expected: &[(usize, usize, usize)]| {
        blocks.len() == expected.len()
            && blocks
                .iter()
                .zip(expected)
                .all(|(b, &(lo, hi, r))| b.steps == (base + lo..base + hi) && b.result == base + r)
    };
    if args.as_slice() != [base + 13]
        || src(20) != base + 19
        || src(21) != base + 19
        || !matches!(op(20),ScalarOp::MatchProject(Projection::Payload(c,0)) if c.case==view.case && c.nominal==view.nominal)
        || arm.guarded
        || !matches!(&arm.pattern,Pattern::Case(c,p) if c.case==view.case && c.nominal==view.nominal && matches!(p.as_slice(),[Pattern::Any]))
        || !blocks(&unpack.blocks, &[(19, 20, 19), (20, 20, 20)])
        || !matches!(op(23),ScalarOp::Text(TextOp::ByteStorage(ByteOp::Find),[Some(arg),None]) if *arg==base+18)
        || src(23) != base + 22
    {
        return None;
    }
    // For a successful byteFind, offset + needle length <= line byte
    // length, which fits Int on supported Rust targets.
    let ScalarOp::Match(span) = op(31) else {
        return None;
    };
    let [none, some] = span.arms.as_slice() else {
        return None;
    };
    if none.guarded
        || some.guarded
        || !matches!(&none.pattern,Pattern::Sum(SumCase::None,p) if p.is_empty())
        || !matches!(&some.pattern,Pattern::Sum(SumCase::Some,p) if matches!(p.as_slice(),[Pattern::Any]))
        || !blocks(
            &span.blocks,
            &[(24, 24, 24), (24, 25, 25), (25, 26, 24), (26, 30, 30)],
        )
        || src(31) != base + 24
        || !matches!(op(25), ScalarOp::Sum(Sum::None))
        || !matches!(
            op(26),
            ScalarOp::MatchProject(Projection::SumPayload(SumCase::Some))
        )
        || src(26) != base + 24
        || !matches!(op(27), ScalarOp::Text(TextOp::Length, _))
        || src(27) != base + 4
        || !matches!(op(28),ScalarOp::Binary(Binary::Add,r) if *r==base+27)
        || src(28) != base + 26
        || !record(29, &[("start", 26), ("end", 28)])
        || !matches!(op(30), ScalarOp::Sum(Sum::Some))
        || src(30) != base + 29
        || !matches!(op(33), ScalarOp::Sum(Sum::None))
        || !matches!(op(34),ScalarOp::Binary(Binary::Unequal,r) if *r==base+33)
        || src(34) != base + 32
    {
        return None;
    }
    Some(literal)
}
