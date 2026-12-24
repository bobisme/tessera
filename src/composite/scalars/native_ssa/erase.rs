//! Native programs carry no witness of an origin: a branded value is stored as
//! its content. The type checker has already compared the brands, and a value
//! never leaves the scope that made its brand, so within one evaluation two
//! values of one brand have one witness.
use super::super::{
    Kind, Plan, ScalarOp, TextOp,
    origins::Op,
    runtime::BrandRole::{Mask, Rows},
};

impl Plan {
    /// Replace scopes and values of row origins by what they hold. Steps and
    /// slots keep their numbers. Other origins stay and are refused by name.
    pub(crate) fn erase_origins(&mut self) {
        let origin = |step: &super::Step| matches!(step.op, ScalarOp::Origin(_));
        if !self.steps.iter().any(origin) {
            return;
        }
        for (index, step) in self.steps.iter_mut().enumerate() {
            match &mut step.op {
                ScalarOp::Origin(op) => {
                    let same = match op {
                        // The body then runs as part of the steps around it.
                        Op::Scope {
                            intrinsic, body, ..
                        } if intrinsic.native_supported() => body.result,
                        Op::Mint(Rows, _) | Op::Payload(Rows) | Op::Derive(Rows | Mask, _) => {
                            step.src
                        }
                        &mut Op::Select(mask) => {
                            step.op = ScalarOp::Text(TextOp::Filter, [Some(mask), None]);
                            continue;
                        }
                        _ => continue,
                    };
                    step.src = same;
                    let array = matches!(self.slots[same], Kind::Dense(..));
                    step.op = if array && matches!(self.slots[index + 1], Kind::Branded(..)) {
                        ScalarOp::ToSeq
                    } else {
                        ScalarOp::Ascribe(String::new(), None)
                    };
                }
                ScalarOp::Construct(ctor, _) => ctor.checked_payload.iter_mut().for_each(erase),
                _ => {}
            }
        }
        self.slots.iter_mut().for_each(erase);
    }
}

fn erase(kind: &mut Kind) {
    if kind.contains_brand(None) {
        *kind = erased(kind);
    }
}

fn erased(kind: &Kind) -> Kind {
    let inner = |kind: &Kind| erased(kind).into();
    match kind {
        Kind::Branded(_, _, item) => erased(item),
        Kind::Seq(item) => Kind::Seq(inner(item)),
        Kind::Set(item) => Kind::Set(inner(item)),
        Kind::Dense(item, shape) => Kind::Dense(inner(item), shape.clone()),
        Kind::Option(item) => Kind::Option(inner(item)),
        Kind::Secret(item) => Kind::Secret(inner(item)),
        Kind::Task(item) => Kind::Task(inner(item)),
        Kind::Sender(item) => Kind::Sender(inner(item)),
        Kind::Receiver(item) => Kind::Receiver(inner(item)),
        Kind::Map(a, b) => Kind::Map(inner(a), inner(b)),
        Kind::Result(a, b) => Kind::Result(inner(a), inner(b)),
        Kind::Stream(a, b) => Kind::Stream(inner(a), inner(b)),
        Kind::Transition(a, b) => Kind::Transition(inner(a), inner(b)),
        Kind::Tuple(items) => Kind::Tuple(items.iter().map(erased).collect()),
        Kind::Applied(name, items) => {
            Kind::Applied(name.clone(), items.iter().map(erased).collect())
        }
        Kind::Record(fields) => Kind::Record(
            fields
                .iter()
                .map(|(name, kind)| (name.clone(), erased(kind)))
                .collect(),
        ),
        kind => kind.clone(),
    }
}
