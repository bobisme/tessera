// Shared by the scalar interpreter and generated standalone CPU programs.
use super::runtime::Scalar;
#[allow(unused_imports)]
use crate::integer::prelude::*;
use crate::integer::{Integer, OutsideWord};
use crate::shared::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SchemaOp {
    WireVersion,
    Parse,
    Ingest,
    Print,
    SameLayout,
}

impl SchemaOp {
    pub(super) fn apply(self, input: &Scalar, mut args: impl Iterator<Item = Scalar>) -> Scalar {
        if matches!(self, Self::WireVersion) {
            return result(wire_version(text(input)).map(Scalar::int));
        }
        let arg = args.next().expect("checked schema primitive arity");
        let row = revision(input).1;
        if matches!(self, Self::SameLayout) {
            return Scalar::Bool(same_layout(row, revision(&arg).1));
        }
        // No wire format has a larger version.
        let version = match revision(input).0.word_or_error() {
            Ok(version) => version,
            Err(outside) => return result(Err(outside.into())),
        };
        let mut parts = Parts(Vec::new());
        result(match self {
            Self::Parse => parse(version, row, text(&arg), &mut parts).map(|()| parts.whole()),
            Self::Ingest => ingest(version, row, text(&arg), &mut parts).map(|()| parts.whole()),
            Self::Print => {
                let mut itself = Itself(Ok(()));
                let text = print(version, &arg, &mut itself);
                text.and_then(|text| {
                    itself.0?;
                    Ok(Scalar::String(text.into()))
                })
            }
            Self::WireVersion | Self::SameLayout => unreachable!(),
        })
    }
}

fn revision(value: &Scalar) -> (&Integer, &Scalar) {
    if let Scalar::Tuple(parts) = value
        && let [Scalar::Int(version), row @ Scalar::Record(_)] = parts.as_ref()
    {
        return (version, row);
    }
    unreachable!("checked schema revision descriptor");
}

fn text(value: &Scalar) -> &str {
    let Scalar::String(text) = value else {
        unreachable!("checked schema input type");
    };
    text
}

fn result(outcome: Result<Scalar, String>) -> Scalar {
    Scalar::Result(
        outcome
            .map(Arc::new)
            .map_err(|error| Arc::new(Scalar::String(error.into()))),
    )
}

/// A witness, or the value itself when it is printed.
impl Layout for Scalar {
    type Name = Arc<str>;

    fn shape(&self) -> Shape<'_, Self> {
        match self {
            Self::Int(_) => Shape::Int,
            Self::Real(_) => Shape::Real,
            Self::Bool(_) => Shape::Bool,
            Self::String(_) => Shape::String,
            Self::Unit => Shape::Unit,
            Self::Tuple(items) => Shape::Tuple(items),
            Self::Record(fields) => Shape::Record(fields),
            _ => unreachable!("checked schema field type"),
        }
    }
}

/// Values that are read and not yet part of a tuple or record.
struct Parts(Vec<Scalar>);

impl Parts {
    fn whole(mut self) -> Scalar {
        self.0.pop().expect("a value that was read")
    }

    fn last(&mut self, count: usize) -> std::vec::Drain<'_, Scalar> {
        self.0.drain(self.0.len() - count..)
    }
}

impl Sink<Scalar> for Parts {
    fn int(&mut self, n: i64) {
        self.0.push(Scalar::int(n));
    }

    fn real(&mut self, n: f64) {
        self.0.push(Scalar::Real(n));
    }

    fn bool(&mut self, b: bool) {
        self.0.push(Scalar::Bool(b));
    }

    fn string(&mut self, text: &Arc<str>) {
        self.0.push(Scalar::String(text.clone().into()));
    }

    fn unit(&mut self) {
        self.0.push(Scalar::Unit);
    }

    fn tuple(&mut self, items: &[Scalar]) {
        let items = self.last(items.len()).collect();
        self.0.push(Scalar::Tuple(items));
    }

    fn record(&mut self, fields: &[(Arc<str>, Scalar)]) {
        let values = self.last(fields.len());
        let fields = fields.iter().zip(values);
        let fields = fields
            .map(|((name, _), value)| (name.clone(), value))
            .collect();
        self.0.push(Scalar::Record(fields));
    }
}

/// A printed value is its own layout. A number that needs more than one word
/// is an error, which is here once the printing is done.
struct Itself(Result<(), OutsideWord>);

impl<'a> Source<'a, Scalar> for Itself {
    fn int(&mut self, at: &'a Scalar) -> i64 {
        let Scalar::Int(n) = at else { unreachable!() };
        n.word_or_error().unwrap_or_else(|outside| {
            self.0 = Err(outside);
            0
        })
    }

    fn real(&mut self, at: &'a Scalar) -> f64 {
        let Scalar::Real(n) = at else { unreachable!() };
        *n
    }

    fn bool(&mut self, at: &'a Scalar) -> bool {
        let Scalar::Bool(b) = at else { unreachable!() };
        *b
    }

    fn string(&mut self, at: &'a Scalar) -> &'a str {
        text(at)
    }
}
