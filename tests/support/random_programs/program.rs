//! A typed program as data. Nothing here knows how Tessera is written.
use serde_json::{Value, json};

/// The length of an array in a type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Len {
    Fixed(usize),
    /// A name in the signature. Equal names are equal lengths.
    Named(&'static str),
    Any,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ty {
    Int,
    F64,
    Bool,
    Text,
    /// An array whose type does not say how long it is, or its items are.
    Seq(Box<Ty>),
    /// An array of numbers or conditions with a length.
    Vec(Box<Ty>, Len),
    /// Rows of one length.
    Grid(Box<Ty>, Len, Len),
    Option(Box<Ty>),
    Result(Box<Ty>, Box<Ty>),
    Tuple(Vec<Ty>),
    Record(Vec<(&'static str, Ty)>),
    Map(Box<Ty>, Box<Ty>),
    /// The type with cases that every file declares: see [`CASES`].
    Shape,
    /// A type parameter of a helper.
    Param(&'static str),
    Unit,
    /// A child task that will have a value of this type.
    Ticket(Box<Ty>),
}

/// The cases of [`Ty::Shape`] and what they hold.
pub fn cases() -> Vec<(&'static str, Vec<Ty>)> {
    vec![
        ("Dot", vec![]),
        ("Circle", vec![Ty::Int]),
        ("Line", vec![vec_of(Ty::Int, Len::Fixed(2)), Ty::Text]),
        ("Points", vec![vec_of(Ty::F64, Len::Any)]),
        ("Group", vec![seq(Ty::Shape)]),
    ]
}

pub fn seq(item: Ty) -> Ty {
    Ty::Seq(item.into())
}

pub fn vec_of(item: Ty, len: Len) -> Ty {
    Ty::Vec(item.into(), len)
}

pub fn grid(item: Ty, rows: Len, columns: Len) -> Ty {
    Ty::Grid(item.into(), rows, columns)
}

pub fn option(item: Ty) -> Ty {
    Ty::Option(item.into())
}

impl Ty {
    pub fn number(&self) -> bool {
        matches!(self, Self::Int | Self::F64)
    }

    /// What indexing gives.
    pub fn item(&self) -> Option<Ty> {
        match self {
            Self::Seq(item) | Self::Vec(item, _) => Some((**item).clone()),
            Self::Grid(item, _, columns) => Some(Self::Vec(item.clone(), *columns)),
            _ => None,
        }
    }

    /// The types inside, one level down.
    pub fn parts(&self) -> Vec<&Ty> {
        match self {
            Self::Seq(a) | Self::Vec(a, _) | Self::Grid(a, ..) | Self::Option(a) => vec![a],
            Self::Result(a, b) | Self::Map(a, b) => vec![a, b],
            Self::Tuple(items) => items.iter().collect(),
            Self::Record(fields) => fields.iter().map(|(_, ty)| ty).collect(),
            _ => vec![],
        }
    }

    pub fn any(&self, test: &dyn Fn(&Ty) -> bool) -> bool {
        test(self) || self.parts().iter().any(|part| part.any(test))
    }

    /// The type without names of lengths, as a body has to write it (bn-j8f6m).
    pub fn unnamed(&self) -> Ty {
        self.with_lengths(&mut |len| {
            if matches!(len, Len::Named(_)) {
                Len::Any
            } else {
                len
            }
        })
    }

    /// The type with other lengths.
    pub fn with_lengths(&self, change: &mut dyn FnMut(Len) -> Len) -> Ty {
        match self {
            Self::Vec(item, n) => vec_of((**item).clone(), change(*n)),
            Self::Grid(item, m, n) => grid((**item).clone(), change(*m), change(*n)),
            Self::Seq(item) => seq(item.with_lengths(change)),
            Self::Option(item) => option(item.with_lengths(change)),
            Self::Result(a, b) => {
                Self::Result(a.with_lengths(change).into(), b.with_lengths(change).into())
            }
            Self::Map(a, b) => {
                Self::Map(a.with_lengths(change).into(), b.with_lengths(change).into())
            }
            Self::Tuple(items) => {
                Self::Tuple(items.iter().map(|ty| ty.with_lengths(change)).collect())
            }
            Self::Record(fields) => {
                let fields = fields.iter();
                Self::Record(
                    fields
                        .map(|(name, ty)| (*name, ty.with_lengths(change)))
                        .collect(),
                )
            }
            other => other.clone(),
        }
    }

    pub fn is_array(&self) -> bool {
        matches!(self, Self::Seq(_) | Self::Vec(..) | Self::Grid(..))
    }
}

/// What an expression does with its parts. The order of the parts is the order
/// in which they are listed here, whatever the notation makes of it.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Name(String),
    Int(i64),
    Float(f64),
    Flag(bool),
    Text(String),
    Add,
    Sub,
    Mul,
    Div,
    Quotient,
    BitAnd,
    BitOr,
    BitXor,
    /// Stops for a negative number.
    CountOnes,
    Equal,
    Unequal,
    Less,
    AtMost,
    And,
    Or,
    Not,
    Length,
    Sum,
    Product,
    /// Array, index.
    Index,
    /// Array, start, end.
    /// Also of a text.
    Slice,
    /// Whether each item equals the one beside it.
    EachEqual,
    /// Array, one condition for each item.
    Keep,
    /// Rows as one grid. Stops if they are not equally long.
    Stack,
    /// Array, body of the item: its key.
    SortBy,
    Upper,
    Trim,
    Words,
    Reverse,
    Sort,
    Distinct,
    Append,
    ToFloat,
    /// A text from the values of the parts.
    Show,
    /// A list. A part with `true` is itself a list that goes in whole.
    Items(Vec<bool>),
    /// A dictionary from pairs.
    Dict,
    /// Dictionary, key, value.
    Insert,
    /// Dictionary, key. Stops for a missing one.
    Lookup,
    /// Dictionary, key.
    Find,
    Entries,
    Some,
    None,
    Ok,
    Err,
    /// Option, other value.
    OrElse,
    /// The value of an Option or a Result, or a stop.
    Must,
    Tuple,
    Part(usize),
    Record,
    Field(&'static str),
    /// A record and the new value of one field.
    Update(&'static str),
    Case(&'static str),
    /// Condition, then, else.
    If,
    /// Array, body of the item.
    Map,
    Filter,
    /// Array, start, body of the state and the item.
    Fold,
    Scan,
    TryFold,
    /// Until a condition holds. The state is a value and a number. The parts are
    /// both at the start, and then what sees them: the size of the state, the
    /// condition, the result, and both in the next round.
    Shrinking,
    Call(String),
    /// Two expressions as tasks beside each other.
    Both,
    /// `map` with at most this many tasks at a time.
    MapTasks(usize),
    /// A call without its last argument, which is `()`: the body of a scope.
    Scope,
    Spawn,
    /// The value of a child, or none if it was canceled.
    Join,
    Cancel,
    Yield,
    MatrixProduct,
    /// As a call, or as a stage.
    Transpose(bool),
    SwapAxes,
    SumAxis(usize),
    /// The letters of the operands and of the result.
    Einsum(&'static str, &'static str),
    Softmax(usize),
    LayerNorm(usize),
    Exp,
    Root,
    Flatten,
    Compact,
    /// The new lengths, `None` for the one to infer. With brackets or without.
    Reshape(Vec<Option<usize>>, bool),
    /// Axis, start and end. With brackets or without.
    SliceAxis([usize; 3], bool),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    pub ty: Ty,
    pub op: Op,
    /// Names that the last part sees.
    pub vars: Vec<String>,
    pub parts: Vec<Expr>,
}

impl Expr {
    pub fn new(ty: Ty, op: Op, parts: Vec<Expr>) -> Self {
        let vars = vec![];
        Self {
            ty,
            op,
            vars,
            parts,
        }
    }

    pub fn bind(ty: Ty, op: Op, vars: &[&str], parts: Vec<Expr>) -> Self {
        let vars = vars.iter().map(ToString::to_string).collect();
        Self {
            ty,
            op,
            vars,
            parts,
        }
    }

    pub fn name(name: &str, ty: Ty) -> Self {
        Self::new(ty, Op::Name(name.into()), vec![])
    }

    /// Whether some length of this value comes from an array that is written out.
    pub fn written(&self) -> bool {
        match self.op {
            Op::Items(_) => self.ty.any(&Ty::is_array),
            _ => {
                let array = |part: &&Expr| part.ty.any(&Ty::is_array);
                self.parts.iter().filter(array).any(Expr::written)
            }
        }
    }

    pub fn visit(&self, see: &mut impl FnMut(&Expr)) {
        see(self);
        self.parts.iter().for_each(|part| part.visit(see));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pattern {
    Some(String),
    None,
    Ok(String),
    Err(String),
    Empty,
    /// The first item and the others.
    First(String, String),
    /// Exactly these items.
    Exactly(Vec<String>),
    Case(&'static str, Vec<String>),
    Any,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Plain(Expr),
    Match(Expr, Vec<(Pattern, Block)>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Let {
    pub name: String,
    /// The type, if the program says it.
    pub ty: Option<Ty>,
    pub value: Body,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub lets: Vec<Let>,
    pub value: Box<Body>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    pub name: String,
    pub params: Vec<(String, Ty)>,
    pub result: Ty,
    pub body: Block,
    /// A sentence of the contract: the first parameter is no longer than this.
    pub shorter: Option<usize>,
}

/// Helpers, the functions under test, and what `main` takes.
#[derive(Clone, Debug)]
pub struct Program {
    pub helpers: Vec<Function>,
    pub tests: Vec<Function>,
    pub pool: Vec<(&'static str, Ty)>,
    /// Pairs of tests that have to say the same.
    pub twins: Vec<(usize, usize)>,
}

impl Block {
    pub fn plain(value: Expr) -> Self {
        Self {
            lets: vec![],
            value: Body::Plain(value).into(),
        }
    }

    pub fn visit(&self, see: &mut impl FnMut(&Expr)) {
        self.lets.iter().for_each(|line| line.value.visit(see));
        self.value.visit(see);
    }
}

impl Body {
    pub fn visit(&self, see: &mut impl FnMut(&Expr)) {
        match self {
            Self::Plain(value) => value.visit(see),
            Self::Match(subject, arms) => {
                subject.visit(see);
                arms.iter().for_each(|(_, arm)| arm.visit(see));
            }
        }
    }
}

impl Function {
    pub fn names(&self, wanted: &str) -> bool {
        let mut found = false;
        self.body
            .visit(&mut |e| found |= matches!(&e.op, Op::Name(name) if name == wanted));
        found
    }

    /// Whether it starts tasks itself.
    pub fn has_tasks(&self) -> bool {
        let mut found = false;
        self.body.visit(&mut |e| {
            found |= matches!(e.op, Op::Both | Op::MapTasks(_) | Op::Scope | Op::Spawn);
        });
        found
    }

    pub fn calls(&self) -> Vec<String> {
        let mut found = vec![];
        self.body.visit(&mut |e| {
            if let Op::Call(name) = &e.op
                && !found.contains(name)
            {
                found.push(name.clone());
            }
        });
        found
    }
}

impl Program {
    /// The same program with only these tests and the helpers that they reach.
    pub fn only(&self, tests: Vec<Function>) -> Self {
        let mut wanted: Vec<String> = tests.iter().flat_map(Function::calls).collect();
        let mut at = 0;
        while let Some(name) = wanted.get(at).cloned() {
            let helper = self.helpers.iter().find(|helper| helper.name == name);
            for name in helper.map(Function::calls).unwrap_or_default() {
                if !wanted.contains(&name) {
                    wanted.push(name);
                }
            }
            at += 1;
        }
        let helpers = self
            .helpers
            .iter()
            .filter(|helper| wanted.contains(&helper.name));
        let used = |name: &str| {
            tests
                .iter()
                .any(|test| test.params.iter().any(|(p, _)| p == name))
        };
        Self {
            helpers: helpers.cloned().collect(),
            pool: self
                .pool
                .iter()
                .filter(|(name, _)| used(name))
                .cloned()
                .collect(),
            tests,
            twins: vec![],
        }
    }
}

/// A value for an input.
#[derive(Clone, Debug, PartialEq)]
pub enum Datum {
    Int(i64),
    Float(f64),
    Flag(bool),
    Text(String),
    List(Vec<Datum>),
    /// Tuples, and the pairs of a dictionary.
    Pair(Vec<Datum>),
    Record(Vec<(&'static str, Datum)>),
    Option(Option<Box<Datum>>),
}

impl Datum {
    /// As `tessera run` reads it.
    pub fn json(&self) -> Value {
        match self {
            Self::Int(n) => json!(n),
            Self::Float(x) => json!(x),
            Self::Flag(b) => json!(b),
            Self::Text(text) => json!(text),
            Self::List(items) | Self::Pair(items) => items.iter().map(Self::json).collect(),
            Self::Record(fields) => {
                let fields = fields.iter();
                Value::Object(
                    fields
                        .map(|(name, value)| ((*name).into(), value.json()))
                        .collect(),
                )
            }
            Self::Option(None) => Value::Null,
            Self::Option(Some(value)) => json!({ "some": value.json() }),
        }
    }
}
