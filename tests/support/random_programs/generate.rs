//! Random programs, from the wanted type down to names and literals.
use super::program::*;

/// SplitMix64, so that a seed means the same program everywhere.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, count: usize) -> usize {
        (self.next() % count as u64) as usize
    }

    /// Whether something happens that does so in `percent` of a hundred cases.
    pub fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

const N: Len = Len::Named("n");
const R: Len = Len::Named("r");
const TEXTS: [&str; 7] = [
    "",
    "a",
    "b",
    "é",
    "a longer text of words",
    "line\nline",
    "\"q\" \\",
];
const INTS: [i64; 10] = [
    0,
    1,
    2,
    3,
    -1,
    7,
    100,
    3_000_000_000,
    i64::MAX,
    i64::MIN + 1,
];
const FLOATS: [f64; 9] = [0.0, 1.0, 0.5, -0.0, 0.1, -2.5, 1e16, 1e-300, 1e200];

/// What `main` takes. A name in a length is the same for all.
fn pool() -> Vec<(&'static str, Ty)> {
    let ints = |len| vec_of(Ty::Int, len);
    vec![
        ("k", Ty::Int),
        ("j", Ty::Int),
        ("x", Ty::F64),
        ("flag", Ty::Bool),
        ("t", Ty::Text),
        ("u", ints(N)),
        ("v", ints(N)),
        ("q", ints(Len::Any)),
        ("w", ints(Len::Fixed(3))),
        ("fa", vec_of(Ty::F64, N)),
        ("fb", vec_of(Ty::F64, Len::Any)),
        ("fs", seq(Ty::F64)),
        ("s", seq(Ty::Int)),
        ("g", grid(Ty::Int, R, N)),
        ("e", grid(Ty::Int, R, Len::Fixed(3))),
        ("g2", grid(Ty::Int, Len::Fixed(2), Len::Fixed(2))),
        // Without a row, only a name says how wide it is.
        ("h", grid(Ty::F64, N, R)),
        ("rows", seq(seq(Ty::Int))),
        ("vs", seq(vec_of(Ty::Int, Len::Any))),
        ("pairs", seq(vec_of(Ty::Int, Len::Fixed(2)))),
        ("words", seq(Ty::Text)),
        (
            "rec",
            Ty::Record(vec![
                ("a", ints(Len::Fixed(2))),
                ("b", ints(Len::Any)),
                ("n", Ty::Int),
                ("t", Ty::Text),
            ]),
        ),
        ("opt", option(ints(Len::Any))),
        ("two", option(Ty::Tuple(vec![Ty::Int, ints(Len::Fixed(2))]))),
        ("ages", Ty::Map(Ty::Text.into(), Ty::Int.into())),
        ("lists", Ty::Map(Ty::Int.into(), ints(Len::Fixed(2)).into())),
    ]
}

/// Inputs that `main` accepts. The first is ordinary, the next ones have empty
/// arrays, single items and numbers near the ends.
pub fn input(random: &mut Random, pool: &[(&'static str, Ty)], which: usize) -> Vec<Datum> {
    let lengths: &[usize] = match which {
        0 => &[2, 2, 2, 3],
        1 => &[0],
        2 => &[1],
        _ => &[0, 1, 2, 2, 2, 2, 3, 5],
    };
    // Rows that are not empty, although there are none.
    let columns = if which == 1 && random.chance(50) {
        2
    } else {
        *random.pick(lengths)
    };
    let named = [columns, *random.pick(lengths)];
    let edges = which >= 3 && random.chance(40);
    pool.iter()
        .map(|(_, ty)| datum(random, ty, lengths, named, edges))
        .collect()
}

fn datum(random: &mut Random, ty: &Ty, lengths: &[usize], named: [usize; 2], edges: bool) -> Datum {
    let count = |random: &mut Random, len: &Len| match len {
        Len::Fixed(n) => *n,
        Len::Named("n") => named[0],
        Len::Named(_) => named[1],
        Len::Any => *random.pick(lengths),
    };
    let one = |random: &mut Random, ty: &Ty| datum(random, ty, lengths, named, edges);
    match ty {
        Ty::Int if edges && random.chance(25) => Datum::Int(*random.pick(&[
            i64::MAX,
            i64::MIN,
            i64::MAX - 1,
            1 << 53,
            (1 << 53) + 1,
            1 << 62,
        ])),
        Ty::Int => Datum::Int(random.below(9) as i64 - 2),
        Ty::F64 if edges && random.chance(30) => {
            Datum::Float(*random.pick(&[1e308, -1e308, 5e-324, 1e16, -0.0]))
        }
        Ty::F64 => Datum::Float(*random.pick(&[0.0, 1.0, 0.1, 0.2, 0.3, -1.5, 3.0, 2.5])),
        Ty::Bool => Datum::Flag(random.chance(50)),
        Ty::Text => Datum::Text((*random.pick(&TEXTS)).into()),
        Ty::Seq(item) => {
            let n = *random.pick(lengths);
            Datum::List((0..n).map(|_| one(random, item)).collect())
        }
        Ty::Vec(item, len) => {
            let n = count(random, len);
            Datum::List((0..n).map(|_| one(random, item)).collect())
        }
        Ty::Grid(item, rows, columns) => {
            // Without a row nobody would know an unnamed width.
            let (m, n) = (count(random, rows), count(random, columns));
            let row =
                |random: &mut Random| Datum::List((0..n).map(|_| one(random, item)).collect());
            Datum::List((0..m).map(|_| row(random)).collect())
        }
        Ty::Option(item) => Datum::Option(random.chance(75).then(|| one(random, item).into())),
        Ty::Tuple(items) => Datum::Pair(items.iter().map(|ty| one(random, ty)).collect()),
        Ty::Record(fields) => Datum::Record(
            fields
                .iter()
                .map(|(name, ty)| (*name, one(random, ty)))
                .collect(),
        ),
        Ty::Map(key, value) => {
            let mut entries: Vec<(Datum, Datum)> = vec![];
            for _ in 0..*random.pick(lengths) {
                let key = match one(random, key) {
                    // A few keys, so that some are found.
                    Datum::Int(n) => Datum::Int(n.rem_euclid(3)),
                    key => key,
                };
                if entries.iter().all(|(other, _)| *other != key) {
                    entries.push((key, one(random, value)));
                }
            }
            Datum::List(
                entries
                    .into_iter()
                    .map(|(key, value)| Datum::Pair(vec![key, value]))
                    .collect(),
            )
        }
        Ty::Result(..) | Ty::Shape | Ty::Param(_) | Ty::Unit | Ty::Ticket(_) => {
            unreachable!("not in the pool")
        }
    }
}

pub fn program(seed: u64, tests: usize) -> Program {
    let mut maker = Maker {
        random: Random::new(seed),
        scope: vec![],
        helpers: helpers(),
        names: 0,
        dense: false,
        exact: false,
        // One task makes the whole file a program with effects.
        tasks: seed.is_multiple_of(3),
        recursion: None,
    };
    for at in 0..5 {
        let helper = maker.helper(at);
        maker.helpers.push(helper);
    }
    for at in 0..3 {
        let helper = maker.kernel(at);
        maker.helpers.push(helper);
    }
    for at in 0..4 {
        let helpers = maker.recursive(at);
        maker.helpers.extend(helpers);
    }
    if maker.tasks {
        for at in 0..3 {
            let helpers = maker.scoped(at);
            maker.helpers.extend(helpers);
        }
    }
    let pool = pool();
    let mut tests: Vec<_> = (0..tests).map(|at| maker.test(at, &pool)).collect();
    tests.extend(maker.direct(&pool));
    let mut twins = vec![];
    for at in 0..tests.len().div_ceil(15) {
        twins.push((tests.len(), tests.len() + 1));
        tests.extend(maker.twins(at));
    }
    let all = Program {
        helpers: maker.helpers,
        tests: vec![],
        pool: pool.clone(),
        twins: vec![],
    };
    // Without the helpers that nothing calls.
    let used = all.only(tests);
    Program {
        pool,
        twins,
        ..used
    }
}

/// Helpers that every program has: with type parameters, over arrays only, and a
/// reader of [`Ty::Shape`].
fn helpers() -> Vec<Function> {
    let t = || Ty::Param("t");
    let function = |name: &str, params: &[(&str, Ty)], result: Ty, value: Expr| Function {
        name: name.into(),
        params: params
            .iter()
            .map(|(name, ty)| ((*name).into(), ty.clone()))
            .collect(),
        result,
        body: Block::plain(value),
        shorter: None,
    };
    let name = Expr::name;
    let ints = |len| vec_of(Ty::Int, len);
    let (i, j) = (Len::Named("i"), Len::Named("j"));
    let shape = Body::Match(
        name("shape", Ty::Shape),
        vec![
            (
                Pattern::Case("Dot", vec![]),
                Block::plain(Expr::new(Ty::Int, Op::Int(0), vec![])),
            ),
            (
                Pattern::Case("Circle", vec!["a".into()]),
                Block::plain(name("a", Ty::Int)),
            ),
            (
                Pattern::Case("Line", vec!["a".into(), "b".into()]),
                Block::plain(Expr::new(
                    Ty::Int,
                    Op::Sum,
                    vec![name("a", ints(Len::Fixed(2)))],
                )),
            ),
            (
                Pattern::Case("Points", vec!["a".into()]),
                Block::plain(Expr::new(
                    Ty::Int,
                    Op::Length,
                    vec![name("a", vec_of(Ty::F64, Len::Any))],
                )),
            ),
            (
                Pattern::Case("Group", vec!["a".into()]),
                Block::plain(Expr::new(
                    Ty::Int,
                    Op::Length,
                    vec![name("a", seq(Ty::Shape))],
                )),
            ),
        ],
    );
    vec![
        function(
            "same",
            &[("a", t()), ("b", t())],
            Ty::Bool,
            Expr::new(Ty::Bool, Op::Equal, vec![name("a", t()), name("b", t())]),
        ),
        function(
            "pick",
            &[("a", t()), ("b", t()), ("first", Ty::Bool)],
            t(),
            Expr::new(
                t(),
                Op::If,
                vec![name("first", Ty::Bool), name("a", t()), name("b", t())],
            ),
        ),
        function(
            "twice",
            &[("a", t())],
            seq(t()),
            Expr::new(
                seq(t()),
                Op::Items(vec![false, false]),
                vec![name("a", t()), name("a", t())],
            ),
        ),
        function(
            "wrap",
            &[("a", t())],
            option(t()),
            Expr::new(option(t()), Op::Some, vec![name("a", t())]),
        ),
        Function {
            body: Block {
                lets: vec![],
                value: shape.into(),
            },
            ..function("size", &[("shape", Ty::Shape)], Ty::Int, name("", Ty::Int))
        },
        function(
            "dot",
            &[("a", ints(N)), ("b", ints(N))],
            Ty::Int,
            Expr::new(
                Ty::Int,
                Op::Sum,
                vec![Expr::new(
                    ints(N),
                    Op::Mul,
                    vec![name("a", ints(N)), name("b", ints(N))],
                )],
            ),
        ),
        function(
            "matrixProduct",
            &[("a", grid(Ty::Int, R, i)), ("b", grid(Ty::Int, i, j))],
            grid(Ty::Int, R, j),
            Expr::new(
                grid(Ty::Int, R, j),
                Op::MatrixProduct,
                vec![
                    name("a", grid(Ty::Int, R, i)),
                    name("b", grid(Ty::Int, i, j)),
                ],
            ),
        ),
        function(
            "turned",
            &[("a", grid(Ty::Int, i, j))],
            grid(Ty::Int, j, i),
            Expr::new(
                grid(Ty::Int, j, i),
                Op::Transpose(false),
                vec![name("a", grid(Ty::Int, i, j))],
            ),
        ),
        function(
            "columns",
            &[("a", grid(Ty::F64, i, j))],
            vec_of(Ty::F64, j),
            Expr::new(
                vec_of(Ty::F64, j),
                Op::SumAxis(0),
                vec![name("a", grid(Ty::F64, i, j))],
            ),
        ),
    ]
}

/// Whether an array has at least two items by its type.
fn long(ty: &Ty) -> bool {
    matches!(ty, Ty::Vec(_, Len::Fixed(n)) | Ty::Grid(_, Len::Fixed(n), _) if *n > 1)
}

impl Ty {
    /// Whether a literal of this type has exactly this type.
    fn plain(&self) -> bool {
        matches!(
            self,
            Self::Int | Self::F64 | Self::Bool | Self::Text | Self::Shape
        )
    }
}

struct Maker {
    random: Random,
    scope: Vec<(String, Ty)>,
    helpers: Vec<Function>,
    names: usize,
    /// Only what a function over numeric arrays can have.
    dense: bool,
    /// The next expression needs exactly its type, not one that can be read as it.
    exact: bool,
    /// Whether expressions may start tasks.
    tasks: bool,
    /// The function that the body being made can call.
    recursion: Option<Recursion>,
}

/// A recursive function while its body is made.
#[derive(Clone)]
struct Recursion {
    /// The function to call: the same one, or its partner.
    name: String,
    params: Vec<Ty>,
    result: Ty,
    /// The smaller part that a call gets.
    smaller: String,
    /// Calls that may still be written. Each can double the work of a level.
    left: usize,
}

/// What stands for the names in the signature of a helper.
#[derive(Default)]
struct Meaning {
    types: Vec<(&'static str, Ty)>,
    lengths: Vec<(&'static str, Len)>,
}

impl Meaning {
    /// Whether a value of type `pattern` can stand where `wanted` is.
    fn meets(&mut self, pattern: &Ty, wanted: &Ty) -> bool {
        match (pattern, wanted) {
            (Ty::Param(name), wanted) => match self.types.iter().find(|(other, _)| other == name) {
                Some((_, known)) => known == wanted,
                None => {
                    self.types.push((*name, wanted.clone()));
                    true
                }
            },
            (Ty::Vec(a, m), Ty::Vec(b, n)) => self.meets(a, b) && self.long(*m, *n),
            (Ty::Grid(a, m, n), Ty::Grid(b, o, p)) => {
                self.meets(a, b) && self.long(*m, *o) && self.long(*n, *p)
            }
            (Ty::Seq(a), Ty::Seq(b)) | (Ty::Option(a), Ty::Option(b)) => self.meets(a, b),
            (Ty::Result(a, b), Ty::Result(c, d)) | (Ty::Map(a, b), Ty::Map(c, d)) => {
                self.meets(a, c) && self.meets(b, d)
            }
            (Ty::Tuple(a), Ty::Tuple(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| self.meets(a, b))
            }
            _ => pattern == wanted,
        }
    }

    fn long(&mut self, pattern: Len, wanted: Len) -> bool {
        match (pattern, wanted) {
            (_, Len::Any) => true,
            (Len::Named(name), wanted) => {
                match self.lengths.iter().find(|(other, _)| *other == name) {
                    Some((_, known)) => *known == wanted,
                    None => {
                        self.lengths.push((name, wanted));
                        true
                    }
                }
            }
            _ => pattern == wanted,
        }
    }

    fn len(&mut self, len: Len, maker: &mut Maker) -> Len {
        let Len::Named(name) = len else {
            return len;
        };
        if let Some((_, known)) = self.lengths.iter().find(|(other, _)| *other == name) {
            return *known;
        }
        let known = maker.length();
        self.lengths.push((name, known));
        known
    }

    fn ty(&mut self, ty: &Ty, maker: &mut Maker) -> Ty {
        match ty {
            Ty::Param(name) => {
                if let Some((_, known)) = self.types.iter().find(|(other, _)| other == name) {
                    return known.clone();
                }
                let have: Vec<_> = maker.scope.iter().map(|(_, ty)| ty.clone()).collect();
                let known = match have.as_slice() {
                    [] => Ty::Int,
                    have if maker.random.chance(70) => maker.random.pick(have).clone(),
                    _ => maker
                        .random
                        .pick(&[Ty::Int, Ty::F64, Ty::Text, Ty::Shape])
                        .clone(),
                };
                self.types.push((*name, known.clone()));
                known
            }
            Ty::Vec(item, len) => vec_of((**item).clone(), self.len(*len, maker)),
            Ty::Grid(item, m, n) => {
                grid((**item).clone(), self.len(*m, maker), self.len(*n, maker))
            }
            Ty::Seq(item) => seq(self.ty(item, maker)),
            Ty::Option(item) => option(self.ty(item, maker)),
            other => other.clone(),
        }
    }
}

impl Maker {
    fn fresh(&mut self, stem: &str) -> String {
        self.names += 1;
        format!("{stem}{}", self.names)
    }

    /// A length that something in scope has, or a short fixed one.
    fn length(&mut self) -> Len {
        let mut known = vec![Len::Fixed(2), Len::Fixed(3)];
        for (_, ty) in &self.scope {
            match ty {
                Ty::Vec(_, len) if *len != Len::Any => known.push(*len),
                Ty::Grid(_, m, n) => {
                    known.extend([*m, *n].into_iter().filter(|len| *len != Len::Any))
                }
                _ => {}
            }
        }
        *self.random.pick(&known)
    }

    fn len(&mut self) -> Len {
        if self.random.chance(35) {
            Len::Any
        } else {
            self.length()
        }
    }

    /// Often a type that something in scope has, so that programs use what they
    /// are given.
    fn ty(&mut self, depth: usize) -> Ty {
        if depth > 0 && !self.scope.is_empty() && self.random.chance(45) {
            let at = self.random.below(self.scope.len());
            return self.scope[at].1.clone();
        }
        let number = if self.random.chance(70) {
            Ty::Int
        } else {
            Ty::F64
        };
        match self.random.below(if depth == 0 { 8 } else { 22 }) {
            0..=3 => number,
            4 => Ty::Bool,
            5 | 6 => Ty::Text,
            7 => Ty::Shape,
            8 if self.random.chance(35) => vec_of(Ty::Bool, self.len()),
            8..=11 => vec_of(number, self.len()),
            12 | 13 => grid(number, self.len(), self.len()),
            14 | 15 => seq(self.ty(depth - 1)),
            16 => option(self.ty(depth - 1)),
            17 if self.random.chance(50) => {
                let array = vec_of(Ty::Int, self.len());
                Ty::Tuple(vec![seq(Ty::Int), array])
            }
            17 => Ty::Tuple(vec![self.ty(depth - 1), self.ty(0)]),
            18 => Ty::Record(vec![("a", self.ty(depth - 1)), ("n", self.ty(0))]),
            19 if self.random.chance(50) => {
                let state = vec_of(number, Len::Fixed(2));
                Ty::Result(state.into(), Ty::Text.into())
            }
            19 => Ty::Result(self.ty(depth - 1).into(), Ty::Text.into()),
            20 => Ty::Map(
                (*self.random.pick(&[Ty::Text, Ty::Int])).clone().into(),
                self.ty(depth - 1).into(),
            ),
            _ => seq(number),
        }
    }

    /// The type with a length where nobody knows one. The program compares it
    /// when it runs.
    fn narrower(&mut self, ty: &Ty) -> Ty {
        ty.with_lengths(&mut |len| {
            if !matches!(len, Len::Fixed(_)) && self.random.chance(70) {
                Len::Fixed(2)
            } else {
                len
            }
        })
    }

    /// How a function declares a value that it is given as `ty`.
    fn declared(&mut self, ty: &Ty) -> Ty {
        if self.random.chance(12) {
            return self.narrower(ty);
        }
        match ty {
            Ty::Vec(item, len) => match self.random.below(10) {
                0 => seq((**item).clone()),
                1 | 2 => vec_of((**item).clone(), Len::Any),
                // The call compares this one.
                3 if *len == Len::Any => vec_of((**item).clone(), Len::Fixed(2)),
                _ => ty.clone(),
            },
            Ty::Grid(item, m, n) => match self.random.below(10) {
                0 => seq(seq((**item).clone())),
                1 => seq(vec_of((**item).clone(), Len::Any)),
                2 | 3 => grid((**item).clone(), Len::Any, *n),
                4 => grid((**item).clone(), *m, Len::Any),
                _ => ty.clone(),
            },
            _ => ty.clone(),
        }
    }

    fn test(&mut self, at: usize, pool: &[(&'static str, Ty)]) -> Function {
        let mut given: Vec<_> = pool.iter().collect();
        while given.len() > 5 {
            // Drop what is not an array more often.
            let at = self.random.below(given.len());
            if !given[at].1.is_array() || self.random.chance(60) {
                given.remove(at);
            }
        }
        let params: Vec<_> = given
            .iter()
            .map(|(name, ty)| ((*name).to_owned(), self.declared(ty)))
            .collect();
        self.function(format!("f{at}"), params)
    }

    /// A test for each function that calls itself or opens a scope, which does
    /// nothing else. In a larger test, a failure beside the call often hides it.
    fn direct(&mut self, pool: &[(&'static str, Ty)]) -> Vec<Function> {
        let special = |name: &str| {
            name.starts_with("rec") && !name.ends_with("back") || name.starts_with("scoped")
        };
        let helpers = self.helpers.iter();
        let helpers: Vec<_> = helpers.filter(|it| special(&it.name)).cloned().collect();
        let given = |(name, ty): &(&str, Ty)| ((*name).to_owned(), ty.clone());
        let params: Vec<_> = pool.iter().map(given).collect();
        let mut out = vec![];
        for (at, helper) in helpers.into_iter().enumerate() {
            self.scope.clone_from(&params);
            let args = helper.params.iter();
            let args = args.map(|(_, ty)| self.expr(ty, 1)).collect();
            self.scope.clear();
            let value = Expr::new(helper.result.clone(), Op::Call(helper.name), args);
            let mut used = vec![];
            value.visit(&mut |e| {
                if let Op::Name(name) = &e.op {
                    used.push(name.clone());
                }
            });
            let params = params.iter().filter(|(name, _)| used.contains(name));
            out.push(Function {
                name: format!("direct{at}"),
                params: params.cloned().collect(),
                result: helper.result,
                body: Block::plain(value),
                shorter: None,
            });
        }
        out
    }

    fn helper(&mut self, at: usize) -> Function {
        self.scope.clear();
        let count = 1 + self.random.below(3);
        let mut params = vec![];
        for index in 0..count {
            let ty = match self.random.below(6) {
                0 | 1 => vec_of(Ty::Int, N),
                2 => grid(Ty::Int, R, N),
                3 => vec_of(Ty::F64, Len::Any),
                _ => self.ty(1),
            };
            params.push((format!("p{index}"), ty));
        }
        self.function(format!("help{at}"), params)
    }

    /// A function that calls itself, or two that call each other. The first
    /// parameter gets smaller: a list by its rest, a [`Ty::Shape`] by the items of a
    /// group. The other parameters can grow.
    fn recursive(&mut self, at: usize) -> Vec<Function> {
        let tasks = std::mem::take(&mut self.tasks);
        self.scope.clear();
        let tree = self.random.chance(35);
        let first = if tree {
            Ty::Shape
        } else {
            let items = [
                Ty::Int,
                Ty::Int,
                Ty::Text,
                seq(Ty::Int),
                vec_of(Ty::Int, Len::Any),
            ];
            seq(self.random.pick(&items).clone())
        };
        // No name of a length is allowed here.
        let mut params = vec![first];
        for _ in 0..1 + self.random.below(2) {
            // A number shows what became of each level.
            let number = self.random.chance(35);
            params.push(if number {
                Ty::Int
            } else {
                self.ty(1).unnamed()
            });
        }
        let result = if self.random.chance(55) {
            params[1].clone()
        } else {
            self.ty(1).unnamed()
        };
        let names = if self.random.chance(25) {
            vec![format!("rec{at}"), format!("rec{at}back")]
        } else {
            vec![format!("rec{at}")]
        };
        let count = names.len();
        let mut out = vec![];
        for (which, name) in names.iter().enumerate() {
            let params: Vec<_> = params
                .iter()
                .enumerate()
                .map(|(at, ty)| (format!("p{at}"), ty.clone()))
                .collect();
            self.scope.clone_from(&params);
            let target = Recursion {
                name: names[(which + 1) % count].clone(),
                params: params.iter().map(|(_, ty)| ty.clone()).collect(),
                result: result.clone(),
                smaller: String::new(),
                left: 2,
            };
            let body = if tree {
                self.over_tree(&target)
            } else {
                self.over_list(&target)
            };
            self.recursion = None;
            self.scope.clear();
            out.push(Function {
                name: name.clone(),
                params,
                result: result.clone(),
                body: Block {
                    lets: vec![],
                    value: body.into(),
                },
                shorter: None,
            });
        }
        self.tasks = tasks;
        out
    }

    fn over_list(&mut self, target: &Recursion) -> Body {
        let list = target.params[0].clone();
        let item = list.item().expect("a list");
        let end = self.block(&target.result, 0, 2);
        let (first, rest) = (self.fresh("m"), self.fresh("m"));
        self.scope.push((first.clone(), item));
        self.scope.push((rest.clone(), list.clone()));
        self.recursion = Some(Recursion {
            smaller: rest.clone(),
            ..target.clone()
        });
        // One call for certain, and perhaps another one somewhere in the rest.
        let call = self.again(2).expect("a call is left");
        let mut block = self.after(call, &target.result);
        if self.random.chance(30) {
            // A tail call.
            let call = self.again(2);
            block = Block::plain(call.unwrap_or_else(|| self.expr(&target.result, 1)));
        }
        Body::Match(
            Expr::name("p0", list),
            vec![(Pattern::Empty, end), (Pattern::First(first, rest), block)],
        )
    }

    fn over_tree(&mut self, target: &Recursion) -> Body {
        let outside = self.scope.len();
        let mut arms = vec![];
        for (case, holds) in cases() {
            let names: Vec<_> = holds.iter().map(|_| self.fresh("m")).collect();
            self.scope
                .extend(names.iter().cloned().zip(holds.iter().cloned()));
            let block = if case == "Group" {
                let items = Expr::name(&names[0], seq(Ty::Shape));
                let item = self.fresh("i");
                self.scope.push((item.clone(), Ty::Shape));
                self.recursion = Some(Recursion {
                    smaller: item.clone(),
                    ..target.clone()
                });
                let state = target.params[1] == target.result && self.random.chance(40);
                let value = if state {
                    // The state goes through the group.
                    let so_far = self.fresh("z");
                    self.scope.push((so_far.clone(), target.result.clone()));
                    let mut call = self.again(1).expect("a call is left");
                    call.parts[1] = Expr::name(&so_far, target.result.clone());
                    self.scope.truncate(self.scope.len() - 2);
                    let start = Expr::name("p1", target.result.clone());
                    let parts = vec![items, start, call];
                    Expr::bind(target.result.clone(), Op::Fold, &[&so_far, &item], parts)
                } else {
                    let call = self.again(1).expect("a call is left");
                    self.scope.pop();
                    let all = seq(target.result.clone());
                    Expr::bind(all, Op::Map, &[&item], vec![items, call])
                };
                self.recursion = None;
                self.after(value, &target.result)
            } else {
                self.block(&target.result, 0, 2)
            };
            self.scope.truncate(outside);
            arms.push((Pattern::Case(case, names), block));
        }
        Body::Match(Expr::name("p0", Ty::Shape), arms)
    }

    /// A block that has this value in its first line.
    fn after(&mut self, value: Expr, result: &Ty) -> Block {
        let name = self.fresh("a");
        self.scope.push((name.clone(), value.ty.clone()));
        let mut block = self.block(result, 1, 2);
        self.scope.pop();
        block.lets.insert(
            0,
            Let {
                name,
                ty: None,
                value: Body::Plain(value),
            },
        );
        block
    }

    /// A call of the function whose body this is, with a smaller first argument.
    fn again(&mut self, depth: usize) -> Option<Expr> {
        let mut target = self.recursion.take()?;
        let seen = self.scope.iter().any(|(name, _)| *name == target.smaller);
        if target.left == 0 || !seen {
            self.recursion = Some(target);
            return None;
        }
        target.left -= 1;
        let mut parts = vec![Expr::name(&target.smaller, target.params[0].clone())];
        // Its arguments call nothing again.
        for ty in &target.params[1..] {
            parts.push(self.expr(ty, depth.saturating_sub(1)));
        }
        let call = Expr::new(target.result.clone(), Op::Call(target.name.clone()), parts);
        self.recursion = Some(target);
        Some(call)
    }

    /// A function that starts children, gives way, cancels some and joins them in
    /// some order, and one that opens a scope for it.
    fn scoped(&mut self, at: usize) -> Vec<Function> {
        self.scope.clear();
        let mut params: Vec<_> = (0..1 + self.random.below(3))
            .map(|at| (format!("p{at}"), self.ty(1).unnamed()))
            .collect();
        self.scope.clone_from(&params);
        let mut lets = vec![];
        let mut line = |name: String, ty: Ty, op: Op, parts: Vec<Expr>| {
            lets.push(Let {
                name,
                ty: None,
                value: Body::Plain(Expr::new(ty, op, parts)),
            });
        };
        let mut children: Vec<(String, Ty)> = vec![];
        for _ in 0..2 + self.random.below(2) {
            let ty = self.ty(1).unnamed();
            // One child that fails hides what the others do.
            let depth = self.random.below(3);
            let value = self.expr(&ty, depth);
            let name = self.fresh("c");
            line(
                name.clone(),
                Ty::Ticket(ty.clone().into()),
                Op::Spawn,
                vec![value],
            );
            children.push((name, ty));
            // A cancel shows whether the child has run by then.
            let gives_way = self.random.chance(45);
            if gives_way {
                line("_".into(), Ty::Unit, Op::Yield, vec![]);
            }
            if self.random.chance(if gives_way { 55 } else { 25 }) {
                let (name, ty) = self.random.pick(&children).clone();
                let child = Expr::name(&name, Ty::Ticket(ty.into()));
                line("_".into(), Ty::Unit, Op::Cancel, vec![child]);
            }
        }
        // Each child once, in some order. One may be left to the end of the scope.
        let mut parts = vec![];
        while !children.is_empty() {
            let (name, ty) = children.remove(self.random.below(children.len()));
            if parts.is_empty() || self.random.chance(90) {
                let child = Expr::name(&name, Ty::Ticket(ty.clone().into()));
                parts.push(Expr::new(option(ty), Op::Join, vec![child]));
            }
        }
        let own = self.ty(1).unnamed();
        parts.push(self.expr(&own, 1));
        let result = Ty::Tuple(parts.iter().map(|part| part.ty.clone()).collect());
        self.scope.clear();
        let call = Expr::new(
            result.clone(),
            Op::Call(format!("work{at}")),
            params
                .iter()
                .map(|(name, ty)| Expr::name(name, ty.clone()))
                .collect(),
        );
        let open = Function {
            name: format!("scoped{at}"),
            params: params.clone(),
            result: result.clone(),
            body: Block::plain(Expr::new(result.clone(), Op::Scope, vec![call])),
            shorter: None,
        };
        params.push(("unit".into(), Ty::Unit));
        let value = Body::Plain(Expr::new(result.clone(), Op::Tuple, parts)).into();
        let work = Function {
            name: format!("work{at}"),
            params,
            result,
            body: Block { lets, value },
            shorter: None,
        };
        vec![work, open]
    }

    /// A call of a function that calls itself or opens a scope. Their results have
    /// types that expressions seldom ask for.
    fn special(&mut self, depth: usize) -> Option<Expr> {
        let wanted =
            |name: &str| name.starts_with("rec") || self.tasks && name.starts_with("scoped");
        let all = self.helpers.iter().filter(|helper| wanted(&helper.name));
        let all: Vec<_> = all.cloned().collect();
        if all.is_empty() {
            return None;
        }
        let helper = self.random.pick(&all).clone();
        let args = helper.params.iter();
        let args = args.map(|(_, ty)| self.expr(ty, depth.min(2))).collect();
        Some(Expr::new(helper.result, Op::Call(helper.name), args))
    }

    /// The same body as a function of arrays only, and beside a text, which
    /// selects the other evaluator. They have to agree (bn-5v1vl).
    fn twins(&mut self, at: usize) -> [Function; 2] {
        let whole = self.random.chance(50);
        let names = if whole {
            ["u", "v", "g"]
        } else {
            ["fa", "fa", "h"]
        };
        let number = if whole { Ty::Int } else { Ty::F64 };
        let array = vec_of(number.clone(), N);
        let mut params = vec![(names[0].to_owned(), array.clone())];
        if whole {
            params.push((names[1].to_owned(), array.clone()));
        }
        self.scope.clone_from(&params);
        self.dense = true;
        if self.random.chance(70) {
            let axes = if whole { [R, N] } else { [N, R] };
            let wide = grid(number.clone(), axes[0], axes[1]);
            params.push((names[2].to_owned(), wide));
            self.scope.clone_from(&params);
        }
        let result = match self.random.below(10) {
            0..=2 => number,
            3..=5
                if params
                    .last()
                    .is_some_and(|(_, ty)| matches!(ty, Ty::Grid(..))) =>
            {
                let axes = [N, R];
                grid(number, *self.random.pick(&axes), *self.random.pick(&axes))
            }
            _ => array,
        };
        let value = self.expr(&result, 4);
        self.dense = false;
        self.scope.clear();
        let one = Function {
            name: format!("f{at}a"),
            params,
            result,
            body: Block::plain(value),
            shorter: None,
        };
        let mut other = Function {
            name: format!("f{at}b"),
            ..one.clone()
        };
        other.params.push(("t".into(), Ty::Text));
        [one, other]
    }

    /// A helper of numbers in arrays, for the evaluator that has only those.
    fn kernel(&mut self, at: usize) -> Function {
        let number = if self.random.chance(60) {
            Ty::Int
        } else {
            Ty::F64
        };
        let array = |maker: &mut Self| match maker.random.below(3) {
            0 => grid(number.clone(), R, N),
            _ => vec_of(number.clone(), N),
        };
        let params = vec![
            ("p0".to_owned(), array(self)),
            ("p1".to_owned(), array(self)),
        ];
        self.scope.clone_from(&params);
        self.dense = true;
        let result = if self.random.chance(30) {
            number
        } else {
            params[self.random.below(2)].1.clone()
        };
        let value = self.expr(&result, 3);
        self.dense = false;
        Function {
            name: format!("kernel{at}"),
            params,
            result,
            body: Block::plain(value),
            shorter: None,
        }
    }

    fn function(&mut self, name: String, params: Vec<(String, Ty)>) -> Function {
        self.scope.clone_from(&params);
        let mut result = self.ty(2);
        // A name says that the result has the length of an argument.
        // Nothing compares one inside an Option or a list.
        if !matches!(result, Ty::Vec(..) | Ty::Grid(..)) || self.random.chance(70) {
            result = result.unnamed();
        }
        let body = self.block(&result, 2, 3);
        self.scope.clear();
        Function {
            name,
            params,
            result,
            body,
            shorter: None,
        }
    }

    fn block(&mut self, result: &Ty, lets: usize, depth: usize) -> Block {
        let outside = self.scope.len();
        let mut lines = vec![];
        for _ in 0..self.random.below(lets + 1) {
            if lets == 2
                && self.random.chance(18)
                && let Some(value) = self.special(depth)
            {
                let name = self.fresh("a");
                self.scope.push((name.clone(), value.ty.clone()));
                lines.push(Let {
                    name,
                    ty: None,
                    value: Body::Plain(value),
                });
                continue;
            }
            let mut ty = self.ty(1);
            let said = self.random.chance(35);
            if said {
                ty = ty.unnamed();
            }
            let value = self.body(&ty, depth);
            let name = self.fresh("a");
            let ty_said = said.then(|| ty.clone());
            // Without its type, a list of numbers has the length that it has.
            self.scope.push((name.clone(), ty));
            lines.push(Let {
                name,
                ty: ty_said,
                value,
            });
        }
        let vector = matches!(result, Ty::Vec(_, Len::Named(_) | Len::Any));
        let last = lets == 2 && vector && self.random.chance(30);
        let value = if last {
            Body::Plain(self.mapped(result, 2))
        } else {
            self.body(result, depth)
        }
        .into();
        self.scope.truncate(outside);
        Block { lets: lines, value }
    }

    fn body(&mut self, ty: &Ty, depth: usize) -> Body {
        if depth >= 2 && self.random.chance(25) {
            let subjects: Vec<_> = (self.scope.iter())
                .filter(|(_, ty)| {
                    matches!(ty, Ty::Option(_) | Ty::Result(..) | Ty::Shape | Ty::Seq(_))
                })
                .cloned()
                .collect();
            let subject = if subjects.is_empty() || self.random.chance(30) {
                let of = match self.random.below(4) {
                    0 | 1 => Ty::Shape,
                    2 => Ty::Result(self.ty(1).into(), Ty::Text.into()),
                    _ => option(self.ty(1)),
                };
                self.expr(&of, 2)
            } else {
                let (name, ty) = self.random.pick(&subjects).clone();
                Expr::name(&name, ty)
            };
            return self.matching(subject, ty, depth - 1);
        }
        Body::Plain(self.expr(ty, depth))
    }

    fn matching(&mut self, subject: Expr, ty: &Ty, depth: usize) -> Body {
        let outside = self.scope.len();
        let mut arms = vec![];
        let mut arm = |maker: &mut Self, make: &dyn Fn(Vec<String>) -> Pattern, holds: &[Ty]| {
            let names: Vec<_> = holds.iter().map(|_| maker.fresh("m")).collect();
            maker
                .scope
                .extend(names.iter().cloned().zip(holds.iter().cloned()));
            let block = maker.block(ty, 1, depth);
            maker.scope.truncate(outside);
            arms.push((make(names), block));
        };
        match subject.ty.clone() {
            Ty::Option(item) => {
                arm(self, &|names| Pattern::Some(names[0].clone()), &[*item]);
                arm(self, &|_| Pattern::None, &[]);
            }
            Ty::Result(ok, error) => {
                arm(self, &|names| Pattern::Ok(names[0].clone()), &[*ok]);
                arm(self, &|names| Pattern::Err(names[0].clone()), &[*error]);
            }
            Ty::Shape => {
                for (name, holds) in cases() {
                    arm(self, &|names| Pattern::Case(name, names), &holds);
                }
            }
            Ty::Seq(item) => {
                // The type of a written list has its length, and no `..rest` (bn-4ca2).
                let name = matches!(subject.op, Op::Name(_));
                if !name || self.random.chance(40) {
                    arm(self, &Pattern::Exactly, &[(*item).clone(), (*item).clone()]);
                }
                if name {
                    arm(
                        self,
                        &|names| Pattern::First(names[0].clone(), names[1].clone()),
                        &[(*item).clone(), subject.ty.clone()],
                    );
                }
                arm(self, &|_| Pattern::Any, &[]);
            }
            // A `..rest` of an array with a length is refused (bn-4ca2).
            Ty::Vec(item, _) => {
                // `subject` picks none of a fixed length.
                arm(self, &Pattern::Exactly, &[(*item).clone(), *item]);
                arm(self, &|_| Pattern::Any, &[]);
            }
            _ => unreachable!("a subject of match"),
        }
        Body::Match(subject, arms)
    }

    /// Names whose value can stand where `ty` is wanted.
    fn known(&self, ty: &Ty, exact: bool) -> Vec<(String, Ty)> {
        let fits = |have: &Ty| match (have, ty) {
            (have, wanted) if have == wanted => true,
            _ if exact => false,
            // An array may be read as one of unknown length, and as a list.
            (Ty::Vec(a, _), Ty::Vec(b, Len::Any)) => a == b,
            (Ty::Vec(a, _), Ty::Seq(b)) => !self.dense && a == b,
            (Ty::Grid(a, _, n), Ty::Grid(b, Len::Any, o)) => a == b && (n == o || *o == Len::Any),
            (Ty::Grid(a, m, _), Ty::Grid(b, o, Len::Any)) => a == b && m == o,
            _ => false,
        };
        self.scope
            .iter()
            .filter(|(_, have)| fits(have))
            .cloned()
            .collect()
    }

    fn named(&mut self, ty: &Ty) -> Option<Expr> {
        self.found(ty, false)
    }

    fn found(&mut self, ty: &Ty, exact: bool) -> Option<Expr> {
        let known = self.known(ty, exact);
        if known.is_empty() {
            return None;
        }
        let (name, ty) = self.random.pick(&known);
        Some(Expr::name(name, ty.clone()))
    }

    /// An expression whose type is not one that can only be read as `ty`.
    fn same(&mut self, ty: &Ty, depth: usize) -> Expr {
        self.exact = true;
        self.expr(ty, depth)
    }

    fn expr(&mut self, ty: &Ty, depth: usize) -> Expr {
        let exact = std::mem::take(&mut self.exact);
        if (depth == 0 || self.random.chance(25))
            && let Some(name) = self.found(ty, exact)
        {
            return name;
        }
        if depth == 0 {
            // A part of something in scope before a literal.
            if !self.dense
                && self.random.chance(70)
                && let Some(part) = self.taken(ty, 0)
            {
                return part;
            }
            if self.dense
                && let Some(end) = self.shaped(ty)
            {
                return end;
            }
            return self.literal(ty);
        }
        if self.random.chance(if self.dense { 40 } else { 14 })
            && let Some(step) = self.array_step(ty, depth)
        {
            return step;
        }
        if !self.dense {
            let fits = |target: &Recursion| target.result == *ty && target.left > 0;
            if self.recursion.as_ref().is_some_and(fits)
                && self.random.chance(35)
                && let Some(call) = self.again(depth)
            {
                return call;
            }
            if self.random.chance(12) {
                let condition = self.expr(&Ty::Bool, depth - 1);
                self.exact = exact;
                let yes = self.expr(ty, depth - 1);
                self.exact = exact;
                let parts = vec![condition, yes, self.expr(ty, depth - 1)];
                return Expr::new(ty.clone(), Op::If, parts);
            }
            if self.random.chance(25)
                && let Some(call) = self.call(ty, depth)
            {
                return call;
            }
            if self.random.chance(15)
                && let Some(part) = self.taken(ty, depth)
            {
                return part;
            }
        }
        self.made(ty, depth)
    }

    /// An array of this shape from the grid in scope, in a function of arrays.
    fn shaped(&mut self, ty: &Ty) -> Option<Expr> {
        let grids = self.scope.iter().filter_map(|(name, have)| match have {
            Ty::Grid(item, m, n) => Some((name.clone(), item.clone(), *m, *n)),
            _ => None,
        });
        let (name, item, m, n) = grids.last()?;
        let whole = Expr::name(&name, grid((*item).clone(), m, n));
        let turned = Expr::new(
            grid((*item).clone(), n, m),
            Op::Transpose(false),
            vec![whole.clone()],
        );
        let new = |op, parts| Some(Expr::new(ty.clone(), op, parts));
        match ty {
            Ty::Grid(_, a, b) if (*a, *b) == (m, n) => Some(whole),
            Ty::Grid(_, a, b) if (*a, *b) == (n, m) => Some(turned),
            Ty::Grid(_, a, b) if a == b && *a == m => new(Op::MatrixProduct, vec![whole, turned]),
            Ty::Grid(_, a, b) if a == b && *a == n => new(Op::MatrixProduct, vec![turned, whole]),
            Ty::Vec(_, a) if *a == n => new(Op::SumAxis(0), vec![whole]),
            Ty::Vec(_, a) if *a == m => new(Op::SumAxis(1), vec![whole]),
            _ => None,
        }
    }

    /// An operation on whole arrays, as a step of any function (bn-1xn3u).
    fn array_step(&mut self, ty: &Ty, depth: usize) -> Option<Expr> {
        let less = depth - 1;
        let inner = if self.dense {
            let grid = |(_, ty): &(String, Ty)| matches!(ty, Ty::Grid(..));
            if !self.scope.iter().any(grid) {
                return None;
            }
            *self.random.pick(&[N, R])
        } else if self.random.chance(12) {
            Len::Any
        } else {
            self.length()
        };
        let way = self.random.below(9);
        let call = self.random.chance(50);
        if self.random.chance(35)
            && let Some((op, part)) = self.layout(ty, inner, call)
        {
            let part = self.expr(&part, less);
            return Some(Expr::new(ty.clone(), op, vec![part]));
        }
        let (op, parts) = match ty {
            Ty::Grid(item, m, n) if item.number() => {
                let of = |m: Len, n: Len| grid((**item).clone(), m, n);
                match way {
                    5 | 6 if **item == Ty::F64 => (Op::Softmax(way - 5), vec![ty.clone()]),
                    7 if **item == Ty::F64 && call => (Op::LayerNorm(1), vec![ty.clone()]),
                    7 if **item == Ty::F64 => (Op::Exp, vec![ty.clone()]),
                    8 if **item == Ty::F64 => (Op::Root, vec![ty.clone()]),
                    3 | 5 => (Op::Transpose(call), vec![of(*n, *m)]),
                    4 if call => (Op::SwapAxes, vec![of(*n, *m)]),
                    4 | 6 => {
                        let parts = vec![of(*m, inner), of(*n, inner)];
                        (Op::Einsum("ij,kj", "ik"), parts)
                    }
                    _ => (Op::MatrixProduct, vec![of(*m, inner), of(inner, *n)]),
                }
            }
            Ty::Vec(item, len) if item.number() => {
                let of = |m: Len, n: Len| grid((**item).clone(), m, n);
                match way {
                    0..=2 => (Op::SumAxis(0), vec![of(inner, *len)]),
                    3 | 4 => (Op::SumAxis(1), vec![of(*len, inner)]),
                    5 if **item == Ty::F64 => (Op::Exp, vec![ty.clone()]),
                    6 if **item == Ty::F64 => (Op::Root, vec![ty.clone()]),
                    _ => {
                        let parts = vec![of(*len, inner), vec_of((**item).clone(), inner)];
                        (Op::Einsum("ij,j", "i"), parts)
                    }
                }
            }
            number if number.number() => match way {
                0..=2 => (Op::SumAxis(0), vec![vec_of(ty.clone(), inner)]),
                3 | 4 => (Op::Einsum("ii", ""), vec![grid(ty.clone(), inner, inner)]),
                _ => {
                    let part = vec_of(ty.clone(), inner);
                    (Op::Einsum("i,i", ""), vec![part.clone(), part])
                }
            },
            _ => return None,
        };
        let known = self.length();
        let mut values: Vec<_> = parts.iter().map(|ty| self.expr(ty, less)).collect();
        if inner == Len::Any && values.iter().any(Expr::written) {
            // Written ones would each have a length of their own.
            let fixed =
                |ty: &Ty| ty.with_lengths(&mut |len| if len == inner { known } else { len });
            values = parts.iter().map(|ty| self.expr(&fixed(ty), less)).collect();
        }
        Some(Expr::new(ty.clone(), op, values))
    }

    /// An operation that only moves cells, and the type of what it is given.
    fn layout(&mut self, ty: &Ty, inner: Len, brackets: bool) -> Option<(Op, Ty)> {
        if self.dense {
            return matches!(ty, Ty::Vec(..) | Ty::Grid(..)).then(|| (Op::Compact, ty.clone()));
        }
        let start = self.random.below(3);
        // Now and then the range or the number of cells does not fit.
        let from = if self.random.chance(50) {
            inner
        } else {
            Len::Any
        };
        let slice = |axis, k| Op::SliceAxis([axis, start, start + k], brackets);
        // Often an array that is long enough.
        let fits = self.random.chance(60);
        let around = |k| {
            if fits {
                Len::Fixed(start + k + usize::from(brackets))
            } else {
                from
            }
        };
        Some(match ty {
            Ty::Vec(item, len) if item.number() => {
                let item = || (**item).clone();
                match (len, self.random.below(3)) {
                    (Len::Any, 0 | 1) => (Op::Flatten, grid(item(), inner, from)),
                    (Len::Any, _) => (Op::Reshape(vec![None], brackets), grid(item(), from, inner)),
                    (&Len::Fixed(k), 0) => (slice(0, k), vec_of(item(), around(k))),
                    (&Len::Fixed(k), 1) => {
                        let part = grid(item(), Len::Fixed(1), Len::Fixed(k));
                        (Op::Flatten, part)
                    }
                    _ => (Op::Compact, ty.clone()),
                }
            }
            Ty::Grid(item, m, n) if item.number() => {
                let item = || (**item).clone();
                match (m, n, self.random.below(4)) {
                    (&Len::Fixed(k), _, 0) => (slice(0, k), grid(item(), around(k), *n)),
                    (_, &Len::Fixed(k), 1) => (slice(1, k), grid(item(), *m, around(k))),
                    (&Len::Fixed(m), &Len::Fixed(n), _) => {
                        let part = match self.random.chance(70) {
                            true => grid(item(), Len::Fixed(n), Len::Fixed(m)),
                            false => vec_of(item(), Len::Any),
                        };
                        (Op::Reshape(vec![Some(m), Some(n)], brackets), part)
                    }
                    (Len::Any, &Len::Fixed(n), _) => {
                        let n_or_any = if fits { Len::Fixed(n) } else { Len::Any };
                        let part = grid(item(), from, n_or_any);
                        (Op::Reshape(vec![None, Some(n)], brackets), part)
                    }
                    (&Len::Fixed(m), Len::Any, _) => {
                        let m_or_any = if fits { Len::Fixed(m) } else { Len::Any };
                        let part = grid(item(), m_or_any, from);
                        (Op::Reshape(vec![Some(m), None], brackets), part)
                    }
                    _ => (Op::Compact, ty.clone()),
                }
            }
            _ => return None,
        })
    }

    /// A call of a helper with this result.
    fn call(&mut self, ty: &Ty, depth: usize) -> Option<Expr> {
        let mut fitting = vec![];
        for (at, helper) in self.helpers.iter().enumerate() {
            // One that starts tasks has an effect, which a recursive one cannot have.
            if !self.tasks && self.starts_tasks(helper) || helper.name.starts_with("work") {
                continue;
            }
            let mut meaning = Meaning::default();
            let fits = meaning.meets(&helper.result, ty);
            // An array for a type parameter has to be there with exactly its type.
            let has = |ty: &Ty| ty.plain() || !self.known(ty, true).is_empty();
            if fits && meaning.types.iter().all(|(_, ty)| has(ty)) {
                fitting.push(at);
            }
        }
        if fitting.is_empty() {
            return None;
        }
        let helper = self.helpers[*self.random.pick(&fitting)].clone();
        let mut meaning = Meaning::default();
        meaning.meets(&helper.result, ty);
        let mut args = vec![];
        for (_, param) in &helper.params {
            let wanted = meaning.ty(param, self);
            let name = matches!(param, Ty::Param(_)) && !wanted.plain();
            args.push(match self.found(&wanted, true) {
                Some(found) if name => found,
                // The rows of a grid, for a function that takes a list of them.
                _ if self.random.chance(50) && self.as_rows(&wanted).is_some() => {
                    self.as_rows(&wanted).expect("just found")
                }
                // What `map` gives has the length of its array.
                _ if self.random.chance(15)
                    && matches!(wanted, Ty::Vec(_, Len::Named(_) | Len::Any)) =>
                {
                    self.mapped(&wanted, depth - 1)
                }
                // An argument of unknown length for a fixed one.
                _ if self.random.chance(12) => {
                    let wider = wanted.with_lengths(&mut |len| {
                        if matches!(len, Len::Fixed(_)) {
                            Len::Any
                        } else {
                            len
                        }
                    });
                    self.unwritten(&wider, &wanted, depth - 1)
                }
                _ => self.expr(&wanted, depth - 1),
            });
        }
        Some(Expr::new(ty.clone(), Op::Call(helper.name), args))
    }

    /// An array as `wider`, whose length only the run knows. `check` knows the length
    /// of one that is written out and refuses it if it does not fit, so then `ty`.
    fn unwritten(&mut self, wider: &Ty, ty: &Ty, depth: usize) -> Expr {
        let value = self.expr(wider, depth);
        if value.written() {
            self.expr(ty, depth)
        } else {
            value
        }
    }

    fn starts_tasks(&self, function: &Function) -> bool {
        // A recursive one has no effects, and may call itself.
        if function.name.starts_with("rec") {
            return false;
        }
        let calls = function.calls();
        let mut others = self
            .helpers
            .iter()
            .filter(|other| calls.contains(&other.name));
        function.has_tasks() || others.any(|other| self.starts_tasks(other))
    }

    /// A grid whose rows can stand for this list.
    fn as_rows(&mut self, ty: &Ty) -> Option<Expr> {
        let Ty::Seq(row) = ty else {
            return None;
        };
        let (Ty::Seq(cell) | Ty::Vec(cell, _)) = &**row else {
            return None;
        };
        let fits = |ty: &Ty| matches!(ty, Ty::Grid(item, _, n) if item == cell && !matches!(**row, Ty::Vec(_, len) if len != Len::Any && len != *n));
        let (name, ty) = self.scope.iter().find(|(_, ty)| fits(ty))?.clone();
        Some(Expr::name(&name, ty))
    }

    /// `map` over an array of this length, or the array itself.
    fn mapped(&mut self, ty: &Ty, depth: usize) -> Expr {
        let Ty::Vec(item, len) = ty else {
            unreachable!("an array with a length");
        };
        // Sometimes one that may be longer, or a list, whose length no array
        // says: both have to be refused.
        let of = match self.random.below(100) {
            0..12 => [Ty::Int, Ty::F64].map(seq),
            12..24 => [Ty::Int, Ty::F64].map(|number| vec_of(number, Len::Any)),
            _ => [Ty::Int, Ty::F64].map(|number| vec_of(number, *len)),
        };
        let found = self
            .found(&of[0], false)
            .or_else(|| self.found(&of[1], false));
        let (Some(source), false) = (found, **item == Ty::Bool || self.dense) else {
            return self.expr(ty, depth);
        };
        let cell = source.ty.item().expect("numbers");
        let name = self.fresh("i");
        let body = self.inside(&[(&name, &cell)], item, depth.min(1));
        Expr::bind(ty.clone(), Op::Map, &[&name], vec![source, body])
    }

    /// A part of something that holds a value of this type.
    fn taken(&mut self, ty: &Ty, depth: usize) -> Option<Expr> {
        let mut found = vec![];
        for (name, have) in self.scope.clone() {
            let whole = Expr::name(&name, have.clone());
            match &have {
                Ty::Record(fields) => {
                    let fields = fields.iter().filter(|(_, part)| part == ty);
                    found.extend(fields.map(|(field, _)| {
                        Expr::new(ty.clone(), Op::Field(field), vec![whole.clone()])
                    }));
                }
                Ty::Tuple(items) => {
                    let items = items.iter().enumerate().filter(|(_, part)| *part == ty);
                    found.extend(
                        items.map(|(at, _)| {
                            Expr::new(ty.clone(), Op::Part(at), vec![whole.clone()])
                        }),
                    );
                }
                // A stop, so not too often.
                Ty::Option(item) | Ty::Result(item, _)
                    if **item == *ty
                        && (matches!(have, Ty::Result(..)) || self.random.chance(25)) =>
                {
                    found.push(Expr::new(ty.clone(), Op::Must, vec![whole]));
                }
                Ty::Option(item) if **item == *ty => {
                    let other = if depth == 0 {
                        self.literal(ty)
                    } else {
                        self.expr(ty, depth - 1)
                    };
                    found.push(Expr::new(ty.clone(), Op::OrElse, vec![whole, other]));
                }
                // A key is often not there, and that stops the program.
                Ty::Map(key, value) if **value == *ty && self.random.chance(30) => {
                    let key = if depth == 0 {
                        self.literal(key)
                    } else {
                        self.expr(key, 0)
                    };
                    found.push(Expr::new(ty.clone(), Op::Lookup, vec![whole, key]));
                }
                // An array may be empty, so not too often without a known length.
                have if have.item().as_ref() == Some(ty)
                    && (long(have) || self.random.chance(12)) =>
                {
                    let at = if long(have) && self.random.chance(90) {
                        Expr::new(Ty::Int, Op::Int(self.random.below(2) as i64), vec![])
                    } else {
                        self.index()
                    };
                    found.push(Expr::new(ty.clone(), Op::Index, vec![whole, at]));
                }
                _ => {}
            }
        }
        (!found.is_empty()).then(|| self.random.pick(&found).clone())
    }

    /// Mostly the first items, so that most programs go on.
    fn index(&mut self) -> Expr {
        if self.random.chance(10) {
            return self
                .named(&Ty::Int)
                .unwrap_or_else(|| self.literal(&Ty::Int));
        }
        let at = *self.random.pick(&[0, 0, 0, 0, 0, 1, 1, 2]);
        Expr::new(Ty::Int, Op::Int(at), vec![])
    }

    /// An expression that sees these names as well.
    fn inside(&mut self, vars: &[(&String, &Ty)], ty: &Ty, depth: usize) -> Expr {
        let outside = self.scope.len();
        self.scope.extend(
            vars.iter()
                .map(|(name, ty)| ((*name).clone(), (*ty).clone())),
        );
        // A loop often reads its state.
        let value = self.expr(ty, depth);
        self.scope.truncate(outside);
        value
    }

    /// `map`, `filter` or a loop.
    fn over(
        &mut self,
        op: Op,
        ty: &Ty,
        items: &Ty,
        state: Option<&Ty>,
        body: &Ty,
        depth: usize,
    ) -> Expr {
        let words = seq(Ty::Text);
        let nested = items.item().is_some_and(|item| item.is_array());
        let (items, source) = match self.found(items, true) {
            Some(name) if nested => (items, name),
            None if nested => (&words, self.expr(&words, depth - 1)),
            _ => (items, self.expr(items, depth - 1)),
        };
        let item_ty = items.item().expect("items");
        let item = self.fresh("i");
        let Some(state) = state else {
            let body = self.inside(&[(&item, &item_ty)], body, depth - 1);
            return Expr::bind(ty.clone(), op, &[&item], vec![source, body]);
        };
        let start = self.same(state, depth - 1);
        let so_far = self.fresh("z");
        // A step may return an array of another length than the state says. The
        // program compares it in each turn (bn-138nh).
        let fixed = |ty: &Ty| matches!(ty, Ty::Vec(_, Len::Fixed(_)) | Ty::Grid(..));
        let wider = body.with_lengths(&mut |_| Len::Any);
        let loose = body.any(&fixed) && self.random.chance(45);
        let vars = [(&so_far, state), (&item, &item_ty)];
        let step = loose.then(|| self.inside(&vars, &wider, depth - 1));
        let body = step.filter(|step| !step.written()).unwrap_or_else(|| {
            // `tryFold` returns the state inside a Result.
            self.exact = body == state;
            self.inside(&vars, body, depth - 1)
        });
        Expr::bind(ty.clone(), op, &[&so_far, &item], vec![source, start, body])
    }

    /// A loop with a size. It gets smaller in most of them, and the others stop with
    /// both sizes. None has more than 255 rounds.
    fn shrinking(&mut self, ty: &Ty, depth: usize) -> Expr {
        let less = depth - 1;
        let state = self.random.pick(&[Ty::Int, Ty::Text, seq(Ty::Int)]).clone();
        let state = if ty.any(&Ty::is_array) || self.random.chance(40) {
            state
        } else {
            ty.clone()
        };
        let int = |op, parts| Expr::new(Ty::Int, op, parts);
        let number = |n| int(Op::Int(n), vec![]);
        let small = |value, most| int(Op::BitAnd, vec![value, number(most)]);
        let start = self.same(&state, less);
        let from = if self.random.chance(60) {
            number(self.random.below(12) as i64)
        } else {
            small(self.expr(&Ty::Int, less), 15)
        };
        let (so_far, left) = (self.fresh("z"), self.fresh("k"));
        let vars = [(&so_far, &state), (&left, &Ty::Int)];
        let k = Expr::name(&left, Ty::Int);
        let size = match self.random.below(10) {
            0 => int(Op::Add, vec![k.clone(), number(3)]),
            1 => small(self.inside(&vars, &Ty::Int, less), 255),
            _ => k.clone(),
        };
        let end = Expr::new(Ty::Bool, Op::AtMost, vec![k.clone(), number(0)]);
        let done = match self.random.below(10) {
            0 => self.inside(&vars, &Ty::Bool, less),
            1..=3 => {
                let early = self.inside(&vars, &Ty::Bool, less);
                Expr::new(Ty::Bool, Op::Or, vec![end, early])
            }
            _ => end,
        };
        let result = self.inside(&vars, ty, less);
        self.exact = true;
        let next = self.inside(&vars, &state, less);
        let lower = match self.random.below(12) {
            0 => k,
            1 => self.inside(&vars, &Ty::Int, less),
            2..=4 => int(Op::Quotient, vec![k, number(2)]),
            _ => int(Op::Sub, vec![k, number(1)]),
        };
        let parts = vec![start, from, size, done, result, next, lower];
        Expr::bind(ty.clone(), Op::Shrinking, &[&so_far, &left], parts)
    }

    /// Something to go through.
    fn items(&mut self) -> Ty {
        let arrays: Vec<_> = self
            .scope
            .iter()
            .map(|(_, ty)| ty)
            .filter(|ty| matches!(ty, Ty::Seq(_) | Ty::Vec(..)))
            .cloned()
            .collect();
        if arrays.is_empty() || self.random.chance(20) {
            return seq(self.ty(0));
        }
        self.random.pick(&arrays).clone()
    }

    fn made(&mut self, ty: &Ty, depth: usize) -> Expr {
        let less = depth - 1;
        let new = |op, parts| Expr::new(ty.clone(), op, parts);
        if !self.dense && self.random.chance(4) {
            // A recursive call in each of its rounds would take forever.
            let recursion = self.recursion.take();
            let value = self.shrinking(ty, depth);
            self.recursion = recursion;
            return value;
        }
        match ty {
            Ty::Int | Ty::F64 if self.dense => {
                let whole = self.scope[self.random.below(self.scope.len())].1.clone();
                new(Op::Sum, vec![self.expr(&whole, less)])
            }
            Ty::Int => match self.random.below(15) {
                0..=2 => new(Op::Add, vec![self.expr(ty, less), self.expr(ty, less)]),
                3 => new(Op::Sub, vec![self.expr(ty, less), self.expr(ty, less)]),
                4 | 5 => new(Op::Mul, vec![self.expr(ty, less), self.expr(ty, less)]),
                6 => new(Op::Quotient, vec![self.expr(ty, less), self.expr(ty, less)]),
                7 | 8 => {
                    let of = self.items();
                    new(Op::Length, vec![self.expr(&of, less)])
                }
                9 | 10 => {
                    let len = self.len();
                    let of = if self.random.chance(50) {
                        vec_of(Ty::Int, len)
                    } else {
                        seq(Ty::Int)
                    };
                    let op = if self.random.chance(30) {
                        Op::Product
                    } else {
                        Op::Sum
                    };
                    new(op, vec![self.expr(&of, less)])
                }
                11 | 12 => {
                    let of = self.items();
                    self.over(Op::Fold, ty, &of, Some(ty), ty, depth)
                }
                13 => {
                    let ops = [Op::BitAnd, Op::BitAnd, Op::BitOr, Op::BitXor, Op::CountOnes];
                    let op = self.random.pick(&ops).clone();
                    let mut parts = vec![self.expr(ty, less)];
                    if op == Op::CountOnes {
                        // Of what is not negative, in most cases.
                        let low = Expr::new(Ty::Int, Op::Int(i64::MAX), vec![]);
                        parts = vec![Expr::new(Ty::Int, Op::BitAnd, vec![parts.remove(0), low])];
                    } else {
                        parts.push(self.expr(ty, less));
                    }
                    new(op, parts)
                }
                _ => new(Op::Length, vec![self.expr(&Ty::Text, less)]),
            },
            Ty::F64 => match self.random.below(8) {
                0 | 1 => new(Op::Add, vec![self.expr(ty, less), self.expr(ty, less)]),
                2 => new(Op::Mul, vec![self.expr(ty, less), self.expr(ty, less)]),
                3 => new(Op::Div, vec![self.expr(ty, less), self.expr(ty, less)]),
                4 => new(Op::ToFloat, vec![self.expr(&Ty::Int, less)]),
                5 | 6 => new(Op::Sum, vec![self.expr(&vec_of(Ty::F64, Len::Any), less)]),
                _ => new(
                    Op::Div,
                    vec![self.expr(&Ty::Int, less), self.expr(&Ty::Int, less)],
                ),
            },
            Ty::Bool => {
                let mut of = self.ty(1);
                if of.any(&|ty| matches!(ty, Ty::Result(..))) {
                    of = Ty::Shape;
                }
                // Values whose lengths may differ can be compared too.
                if self.random.chance(60) {
                    of = of.with_lengths(&mut |_| Len::Any);
                }
                // Two arrays that are given, whatever their lengths.
                if self.random.chance(20)
                    && let Some([a, b]) = self.alike()
                {
                    return new(Op::Equal, vec![a, b]);
                }
                match self.random.below(8) {
                    0..=2 => new(Op::Equal, vec![self.expr(&of, less), self.expr(&of, less)]),
                    3 => new(
                        Op::Unequal,
                        vec![self.expr(&of, less), self.expr(&of, less)],
                    ),
                    4 => new(
                        Op::Less,
                        vec![self.expr(&Ty::Int, less), self.expr(&Ty::Int, less)],
                    ),
                    5 => new(
                        Op::AtMost,
                        vec![self.expr(&Ty::F64, less), self.expr(&Ty::F64, less)],
                    ),
                    6 => new(
                        self.random.pick(&[Op::And, Op::Or]).clone(),
                        vec![self.expr(ty, less), self.expr(ty, less)],
                    ),
                    _ => new(Op::Not, vec![self.expr(ty, less)]),
                }
            }
            Ty::Text if self.random.chance(35) => match self.random.below(3) {
                0 => new(Op::Upper, vec![self.expr(ty, less)]),
                1 => new(Op::Trim, vec![self.expr(ty, less)]),
                _ => {
                    let number = |n: i64| Expr::new(Ty::Int, Op::Int(n), vec![]);
                    // Every text of the pool and one more letter: no failure.
                    let some = Expr::new(
                        ty.clone(),
                        Op::Show,
                        vec![self.expr(ty, less), self.expr(&Ty::Int, 0)],
                    );
                    new(
                        Op::Slice,
                        vec![some, number(0), number(1 + self.random.below(2) as i64)],
                    )
                }
            },
            Ty::Text => {
                let of = self.ty(1);
                new(Op::Show, vec![self.expr(ty, less), self.expr(&of, less)])
            }
            Ty::Vec(item, len) => self.vector(ty, item, *len, depth),
            Ty::Grid(item, rows, columns) => match self.random.below(10) {
                0..=3 => {
                    let op = self.arithmetic();
                    new(op, vec![self.expr(ty, less), self.expr(ty, less)])
                }
                4 | 5 => {
                    let op = self.arithmetic();
                    new(op, vec![self.expr(ty, less), self.scalar(item, less)])
                }
                _ if self.dense => self.expr(ty, less),
                6 if *rows == Len::Any => {
                    let inner = if let Len::Fixed(_) = columns {
                        *columns
                    } else {
                        Len::Any
                    };
                    let of = seq(vec_of((**item).clone(), inner));
                    match self.found(&of, true) {
                        Some(name) if *columns == inner => new(Op::Stack, vec![name]),
                        _ => self.expr(ty, 0),
                    }
                }
                _ => match rows {
                    Len::Named(_) => self.expr(ty, 0),
                    rows => {
                        let row = vec_of((**item).clone(), *columns);
                        let count = if let Len::Fixed(n) = rows {
                            *n
                        } else {
                            1 + self.random.below(2)
                        };
                        new(
                            Op::Items(vec![false; count]),
                            (0..count).map(|_| self.expr(&row, less)).collect(),
                        )
                    }
                },
            },
            Ty::Seq(item) => self.list(ty, item, depth),
            Ty::Option(item) => match self.random.below(6) {
                0 => {
                    let none = Expr::new(ty.clone(), Op::None, vec![]);
                    let some = Expr::new(ty.clone(), Op::Some, vec![self.expr(item, less)]);
                    new(Op::If, vec![self.expr(&Ty::Bool, less), none, some])
                }
                1 => {
                    let of = Ty::Map(Ty::Text.into(), item.clone());
                    let whole = self.expr(&of, less);
                    let key = self.expr(&Ty::Text, 0);
                    new(Op::Find, vec![whole, key])
                }
                _ => new(Op::Some, vec![self.expr(item, less)]),
            },
            Ty::Result(ok, error) => match self.random.below(8) {
                0 | 1 => self.either(ty, ok, error, less),
                2..=5 => {
                    let of = self.items();
                    self.over(Op::TryFold, ty, &of, Some(ok), ty, depth)
                }
                _ => self.either(ty, ok, error, less),
            },
            Ty::Tuple(items) => {
                let both = self.tasks && items.len() == 2 && self.random.chance(45);
                new(
                    if both { Op::Both } else { Op::Tuple },
                    items.iter().map(|ty| self.expr(ty, less)).collect(),
                )
            }
            Ty::Record(fields) => {
                if self.random.chance(30)
                    && let Some(whole) = self.known(ty, true).first()
                {
                    let (field, part) = self.random.pick(fields);
                    return new(
                        Op::Update(field),
                        vec![Expr::name(&whole.0, ty.clone()), self.expr(part, less)],
                    );
                }
                new(
                    Op::Record,
                    fields.iter().map(|(_, ty)| self.expr(ty, less)).collect(),
                )
            }
            Ty::Map(key, value) => {
                if self.random.chance(50) {
                    return new(
                        Op::Insert,
                        vec![
                            self.expr(ty, less),
                            self.expr(key, 0),
                            self.expr(value, less),
                        ],
                    );
                }
                let pair = Ty::Tuple(vec![(**key).clone(), (**value).clone()]);
                new(
                    Op::Dict,
                    (0..1 + self.random.below(2))
                        .map(|_| self.expr(&pair, 1))
                        .collect(),
                )
            }
            Ty::Shape => {
                let cases = cases();
                let (name, holds) = self.random.pick(&cases);
                new(
                    Op::Case(name),
                    holds.iter().map(|ty| self.expr(ty, less)).collect(),
                )
            }
            Ty::Param(_) | Ty::Unit | Ty::Ticket(_) => unreachable!("no expression has it"),
        }
    }

    /// Both cases, so that each says a part of the type.
    fn either(&mut self, ty: &Ty, ok: &Ty, error: &Ty, depth: usize) -> Expr {
        let value = Expr::new(ty.clone(), Op::Ok, vec![self.expr(ok, depth)]);
        let wrong = Expr::new(ty.clone(), Op::Err, vec![self.expr(error, depth)]);
        Expr::new(
            ty.clone(),
            Op::If,
            vec![self.expr(&Ty::Bool, depth), value, wrong],
        )
    }

    /// Two names of arrays whose types differ in lengths at most.
    fn alike(&mut self) -> Option<[Expr; 2]> {
        let mut pairs = vec![];
        for (at, (a, one)) in self.scope.iter().enumerate() {
            for (b, two) in &self.scope[at + 1..] {
                let any = |ty: &Ty| ty.with_lengths(&mut |_| Len::Any);
                if one.any(&Ty::is_array) && any(one) == any(two) {
                    pairs.push([Expr::name(a, one.clone()), Expr::name(b, two.clone())]);
                }
            }
        }
        (!pairs.is_empty()).then(|| self.random.pick(&pairs).clone())
    }

    fn arithmetic(&mut self) -> Op {
        self.random
            .pick(&[Op::Add, Op::Add, Op::Sub, Op::Mul])
            .clone()
    }

    /// A number beside an array.
    fn scalar(&mut self, ty: &Ty, depth: usize) -> Expr {
        if !self.dense {
            return self.expr(ty, depth);
        }
        if *ty == Ty::F64 && self.random.chance(40) {
            return self.whole(2);
        }
        self.literal(ty)
    }

    /// An Int of literals and lengths, which meets an F64.
    fn whole(&mut self, depth: usize) -> Expr {
        if depth == 0 || self.random.chance(25) {
            if self.random.chance(40) {
                let (name, ty) = self.scope[0].clone();
                return Expr::new(Ty::Int, Op::Length, vec![Expr::name(&name, ty)]);
            }
            let near = [1, 2, 3, 7, (1 << 53) + 1, 1 << 53, (1 << 53) - 1, i64::MAX];
            return Expr::new(Ty::Int, Op::Int(*self.random.pick(&near)), vec![]);
        }
        // Large ones that cancel: only exact arithmetic gets these right.
        if self.random.chance(40) {
            let large = *self.random.pick(&[1 << 53, 1 << 54, 1 << 60]);
            let number = |n: i64| Expr::new(Ty::Int, Op::Int(large + n), vec![]);
            let (a, b) = (self.random.below(4) as i64, self.random.below(4) as i64);
            return Expr::new(Ty::Int, Op::Sub, vec![number(a), number(b)]);
        }
        let op = self.arithmetic();
        Expr::new(
            Ty::Int,
            op,
            vec![self.whole(depth - 1), self.whole(depth - 1)],
        )
    }

    /// Comparisons of numbers item by item.
    fn mask(&mut self, ty: &Ty, len: Len, depth: usize) -> Expr {
        let number = if self.random.chance(60) {
            Ty::Int
        } else {
            Ty::F64
        };
        let of = vec_of(number.clone(), len);
        let one = self.named(&of).unwrap_or_else(|| self.literal(&of));
        let other = match self.random.below(3) {
            0 if len != Len::Any => self.expr(&of, depth),
            1 => one.clone(),
            _ => return Expr::new(ty.clone(), Op::Less, vec![one, self.expr(&number, depth)]),
        };
        let op = self
            .random
            .pick(&[Op::Less, Op::AtMost, Op::EachEqual])
            .clone();
        Expr::new(ty.clone(), op, vec![one, other])
    }

    fn vector(&mut self, ty: &Ty, item: &Ty, len: Len, depth: usize) -> Expr {
        let less = depth - 1;
        if *item == Ty::Bool {
            return if self.random.chance(80) {
                self.mask(ty, len, less)
            } else {
                self.literal_of(ty, less)
            };
        }
        let new = |op, parts| Expr::new(ty.clone(), op, parts);
        match self.random.below(if self.dense { 5 } else { 12 }) {
            0..=2 => {
                // Two of unknown length are the same array, or may differ.
                if len == Len::Any && self.random.chance(75) {
                    let one = self.named(ty).unwrap_or_else(|| self.literal(ty));
                    // Often as long, and a native build has to refuse it.
                    if self.random.chance(12) {
                        let name = self.fresh("i");
                        let least = self.literal(item);
                        let keep = Expr::new(
                            Ty::Bool,
                            Op::Less,
                            vec![least, Expr::name(&name, item.clone())],
                        );
                        let kept =
                            Expr::bind(ty.clone(), Op::Filter, &[&name], vec![one.clone(), keep]);
                        return new(self.arithmetic(), vec![one, kept]);
                    }
                    return new(self.arithmetic(), vec![one.clone(), one]);
                }
                let left = self.expr(ty, less);
                new(self.arithmetic(), vec![left, self.expr(ty, less)])
            }
            3 | 4 => {
                let op = self.arithmetic();
                let mut parts = vec![self.expr(ty, less), self.scalar(item, less)];
                if self.random.chance(30) {
                    parts.reverse();
                }
                new(op, parts)
            }
            5 | 6 => new(
                self.random.pick(&[Op::Reverse, Op::Sort]).clone(),
                vec![self.expr(ty, less)],
            ),
            7 if len == Len::Any && self.random.chance(40) => {
                // A name twice, so that the lengths are known to be equal.
                let one = self.named(ty).unwrap_or_else(|| self.literal(ty));
                let test = Expr::new(
                    vec_of(Ty::Bool, Len::Any),
                    Op::Less,
                    vec![one.clone(), self.expr(item, less)],
                );
                new(Op::Keep, vec![one, test])
            }
            7 | 8 if len == Len::Any => {
                let of = vec_of(item.clone(), self.len());
                self.over(Op::Filter, ty, &of, None, &Ty::Bool, depth)
            }
            9 => {
                let of = self.items();
                self.over(Op::Fold, ty, &of, Some(ty), ty, depth)
            }
            _ => self.literal_of(ty, less),
        }
    }

    fn list(&mut self, ty: &Ty, item: &Ty, depth: usize) -> Expr {
        let less = depth - 1;
        let new = |op, parts| Expr::new(ty.clone(), op, parts);
        match self.random.below(16) {
            0..=3 => {
                let of = self.items();
                let op = if self.tasks && self.random.chance(35) {
                    Op::MapTasks(1 + self.random.below(3))
                } else {
                    Op::Map
                };
                self.over(op, ty, &of, None, item, depth)
            }
            4 if !item.is_array() || !self.known(ty, true).is_empty() => {
                self.over(Op::Filter, ty, ty, None, &Ty::Bool, depth)
            }
            5 | 6 => {
                let count = 1 + self.random.below(3);
                let whole: Vec<_> = (0..count).map(|_| self.random.chance(35)).collect();
                let parts = whole.iter().map(|whole| {
                    if *whole {
                        self.expr(ty, less)
                    } else {
                        self.expr(item, less)
                    }
                });
                let parts = parts.collect();
                new(Op::Items(whole), parts)
            }
            // These take no array with a length yet (bn-4ca2).
            7 | 10 if self.known(ty, true).is_empty() => self.literal_of(ty, less),
            7 => {
                let end = 1 + self.random.below(2);
                let number = |n: usize| Expr::new(Ty::Int, Op::Int(n as i64), vec![]);
                new(
                    Op::Slice,
                    vec![self.same(ty, 0), number(self.random.below(2)), number(end)],
                )
            }
            8 if !item.is_array() => new(Op::Reverse, vec![self.expr(ty, less)]),
            9 if matches!(item, Ty::Int | Ty::F64 | Ty::Text) => {
                if *item == Ty::Text && self.random.chance(40) {
                    return new(Op::Words, vec![self.expr(item, less)]);
                }
                if self.random.chance(40) {
                    return self.over(Op::SortBy, ty, ty, None, &Ty::Int, depth);
                }
                new(Op::Sort, vec![self.expr(ty, less)])
            }
            10 => new(Op::Append, vec![self.same(ty, 0), self.same(ty, 0)]),
            11 => {
                let of = self.items();
                self.over(Op::Scan, ty, &of, Some(item), item, depth)
            }
            12 | 13 => {
                let of = self.items();
                self.over(Op::Fold, ty, &of, Some(ty), ty, depth)
            }
            14 if item.number() => {
                let op = self.arithmetic();
                new(op, vec![self.expr(ty, less), self.expr(item, less)])
            }
            _ => self.literal_of(ty, less),
        }
    }

    fn literal(&mut self, ty: &Ty) -> Expr {
        self.literal_of(ty, 0)
    }

    /// A written value whose parts may still be expressions.
    fn literal_of(&mut self, ty: &Ty, depth: usize) -> Expr {
        let new = |op, parts| Expr::new(ty.clone(), op, parts);
        match ty {
            Ty::Int => new(Op::Int(*self.random.pick(&INTS)), vec![]),
            Ty::F64 => new(Op::Float(*self.random.pick(&FLOATS)), vec![]),
            Ty::Bool => new(Op::Flag(self.random.chance(50)), vec![]),
            Ty::Text => new(Op::Text((*self.random.pick(&TEXTS)).into()), vec![]),
            Ty::Vec(item, len) => {
                let count = match len {
                    Len::Fixed(n) => *n,
                    Len::Any => 1 + self.random.below(3),
                    // The program compares this one, or is refused.
                    Len::Named(_) => {
                        return self.named(ty).unwrap_or_else(|| {
                            self.literal(&vec_of((**item).clone(), Len::Fixed(2)))
                        });
                    }
                };
                new(
                    Op::Items(vec![false; count]),
                    (0..count).map(|_| self.expr(item, depth)).collect(),
                )
            }
            Ty::Grid(item, rows, columns) => {
                if let Some(name) = self.named(ty) {
                    return name;
                }
                let count = if let Len::Fixed(n) = rows { *n } else { 2 };
                let columns = if *columns == Len::Any {
                    Len::Fixed(2)
                } else {
                    *columns
                };
                let row = vec_of((**item).clone(), columns);
                new(
                    Op::Items(vec![false; count]),
                    (0..count).map(|_| self.expr(&row, depth)).collect(),
                )
            }
            Ty::Seq(item) => {
                // Written rows of different lengths need a type around them.
                let count = if item.is_array() {
                    1
                } else {
                    1 + self.random.below(2)
                };
                new(
                    Op::Items(vec![false; count]),
                    (0..count).map(|_| self.expr(item, depth)).collect(),
                )
            }
            Ty::Option(item) => new(Op::Some, vec![self.expr(item, depth)]),
            Ty::Result(ok, error) => self.either(ty, ok, error, depth),
            Ty::Tuple(items) => new(
                Op::Tuple,
                items.iter().map(|ty| self.expr(ty, depth)).collect(),
            ),
            Ty::Record(fields) => new(
                Op::Record,
                fields.iter().map(|(_, ty)| self.expr(ty, depth)).collect(),
            ),
            Ty::Map(key, value) => {
                let pair = Ty::Tuple(vec![(**key).clone(), (**value).clone()]);
                new(Op::Dict, vec![self.literal_of(&pair, depth)])
            }
            Ty::Shape => new(Op::Case("Circle"), vec![self.expr(&Ty::Int, depth)]),
            Ty::Param(_) | Ty::Unit | Ty::Ticket(_) => unreachable!("no expression has it"),
        }
    }
}
