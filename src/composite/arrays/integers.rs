// structured conflict at src/composite/arrays/integers.rs
// base blob: 7036fda72cad325efa1184b9eb607fb871d7b6f7
// side epoch blob: 317c169da2f35977e4197a3c06c4c3d99251ddbd
// side large-ints blob: c9112026dfa1f66ff850fc0211879476b05c1790

//! Int arithmetic inside an F64 or F32 array program.
//!
//! Every slot of such a plan holds floats, but literals and `length` are Int,
//! and so is their `+`, `-` and `×`. An Int is exact and checked, and becomes a
//! float once, where it meets one. Constants are computed here. Arithmetic with
//! a length stays in floats: one operation on exact operands rounds once, as
//! converting the exact Int does, so it takes a very long array or a large
//! factor to be wrong. An Int that could be rounded beside an F64 is refused, as
//! in scalars (bn-264m9), and `÷` of two constants rounds only the quotient.
use super::{ArrayOp, Shape};
use crate::composite::evaluator::Refusal;

/// Every whole number up to this size is a binary64 number.
const EXACT: i128 = 1 << 53;
/// An array in memory has fewer items.
const LONGEST: i128 = 1 << 47;

/// Arithmetic that is wrong for arrays this short is wrong for nearly all.
const LENGTHS: [i128; 4] = [1, 2, 3, 4];

/// An Int, and what the elements hold for it, for each of [`LENGTHS`].
#[derive(Clone, Copy)]
struct Int {
    constant: bool,
    samples: [(i128, f64); LENGTHS.len()],
    /// Bounds for arrays of any length.
    range: (i128, i128),
}

impl Int {
    /// Whether an F64 holds it for arrays of any length.
    fn exact(&self) -> bool {
        let (low, high) = self.range;
        -EXACT <= low && high <= EXACT || self.constant && low as f64 as i128 == low
    }
}

pub(super) struct Ints {
    single: bool,
    /// Each slot that is an Int.
    slots: Vec<Option<Int>>,
    /// What the arguments of each open call are outside of it.
    calls: Vec<Vec<(usize, Option<Int>)>>,
    /// A constant that overflows.
    pub overflow: Option<Refusal>,
    /// Conversions that could round.
    pub rounded: Vec<String>,
    /// Whether arithmetic with a length is wrong already for a short array.
    /// The scalar evaluator takes the program if it can; the rest is bn-2ngs9.
    pub inexact: bool,
}

impl Ints {
    pub fn new(single: bool) -> Self {
        Self {
            single,
            slots: vec![None],
            calls: vec![],
            overflow: None,
            rounded: vec![],
            inexact: false,
        }
    }

    /// The parameters of a helper have float types, so they are not Ints.
    pub fn enter(&mut self, args: impl Iterator<Item = usize>, line: usize) {
        let outside: Vec<_> = args.map(|slot| (slot, self.slots[slot].take())).collect();
        for (_, int) in &outside {
            self.convert_exactly(*int, line);
        }
        self.calls.push(outside);
    }

    /// Neither is its result, although it can be the slot of an argument.
    pub fn leave(&mut self, results: &[usize]) {
        // An argument given twice was an Int only the first time.
        for (slot, int) in self.calls.pop().unwrap().into_iter().rev() {
            self.slots[slot] = int;
        }
        for &slot in results {
            self.slots[slot] = None;
        }
    }

    /// Record the next step, and compute it if it is a constant Int.
    pub fn step(&mut self, op: &mut ArrayOp, source: usize, shapes: &[Shape], line: usize) {
        if let ArrayOp::Binary(name, b) = *op {
            match (name, self.slots[source], self.slots[b]) {
                ("/", Some(n), Some(d)) => {
                    // Two that are exact are rounded once anyway.
                    let known = n.constant && d.constant && !self.single && d.range.0 != 0;
                    if known && let [Ok(n), Ok(d)] = [n, d].map(|int| i64::try_from(int.range.0)) {
                        *op = ArrayOp::Literal(crate::ratio::quotient(n, d));
                    } else {
                        self.inexact |= !self.single && !(n.exact() && d.exact());
                    }
                }
                (_, Some(_), Some(_)) => {}
                (_, a, b) => self.convert_exactly(a.or(b), line),
            }
        }
        let int = self.int(op, source, shapes, line);
        if let Some(int) = int.filter(|int| int.constant)
            && !matches!(op, ArrayOp::Length)
        {
            // As in scalars: `-0` alone keeps its sign beside an F32.
            let minus = self.single && matches!(op, ArrayOp::IntLiteral((0, true)));
            *op = ArrayOp::Literal(if minus { -0.0 } else { int.samples[0].1 });
        }
        self.slots.push(int);
    }

    /// Note an Int that meets a float, and could be rounded there.
    fn convert_exactly(&mut self, int: Option<Int>, line: usize) {
        let Some(int) = int.filter(|int| !self.single && !int.exact()) else {
            return;
        };
        self.rounded.push(if int.constant {
            let value = int.range.0;
            format!("line {line}: no F64 is exactly {value}; write toF64({value}) for the nearest one")
        } else {
            format!("line {line}: an F64 cannot hold every whole number above 2^53, and this Int can be larger; write toF64(…) around it")
        });
    }

    /// Note an Int that meets a float, and could be rounded there.
    fn convert_exactly(&mut self, int: Option<Int>, line: usize) {
        let Some(int) = int.filter(|int| !self.single && !int.exact()) else {
            return;
        };
        self.rounded.push(if int.constant {
            let value = int.range.0;
            format!("line {line}: no F64 is exactly {value}; write toF64({value}) for the nearest one")
        } else {
            format!("line {line}: an F64 cannot hold every whole number above 2^53, and this Int can be larger; write toF64(…) around it")
        });
    }

    fn int(&mut self, op: &ArrayOp, source: usize, shapes: &[Shape], line: usize) -> Option<Int> {
        let constant = |value| self.exact(true, [value; LENGTHS.len()], (value, value));
        let a = self.slots[source];
        match op {
            ArrayOp::IntLiteral((value, _)) => Some(constant(i128::from(*value))),
            ArrayOp::Length => {
                let length = shapes[source][0].parse();
                Some(length.map_or_else(|_| self.exact(false, LENGTHS, (0, LONGEST)), constant))
            }
            ArrayOp::Sum => a,
<<<<<<< epoch (current)
            ArrayOp::Unary("sign") => a.map(|a| {
                let range = (a.range.0.signum(), a.range.1.signum());
                self.exact(a.constant, a.samples.map(|(int, _)| int.signum()), range)
            }),
||||||| base
            ArrayOp::Unary("sign") => {
                a.map(|a| self.exact(a.constant, a.samples.map(|(int, _)| int.signum())))
            }
=======
            ArrayOp::Unary("sign") => {
                a.map(|a| {
                    let range = (a.range.0.signum(), a.range.1.signum());
                    self.exact(a.constant, a.samples.map(|(int, _)| int.signum()), range)
                })
            }
>>>>>>> large-ints (workspace changes)
            ArrayOp::Unary("abs") => {
                let a = a?;
                let samples = a.samples.map(|(int, float)| (int.abs(), float.abs()));
<<<<<<< epoch (current)
                let (low, high) = a.range;
                let least = if low <= 0 && 0 <= high {
                    0
                } else {
                    low.abs().min(high.abs())
                };
                let range = (least, low.abs().max(high.abs()));
                Some(self.checked(a.constant, samples, range, line))
||||||| base
                Some(self.checked(a.constant, samples, line))
=======
                let (low, high) = a.range;
                let least = if low <= 0 && 0 <= high { 0 } else { low.abs().min(high.abs()) };
                let range = (least, low.abs().max(high.abs()));
                Some(self.checked(a.constant, samples, range, line))
>>>>>>> large-ints (workspace changes)
            }
            ArrayOp::Binary(op @ ("+" | "-" | "*"), b) => {
                let (a, b) = (a?, self.slots[*b]?);
                // The Ints cannot overflow here: each operand fits in an i64.
                let samples = std::array::from_fn(|i| {
                    let ((x, p), (y, q)) = (a.samples[i], b.samples[i]);
                    match *op {
                        "+" => (x + y, p + q),
                        "-" => (x - y, p - q),
                        _ => (x * y, p * q),
                    }
                });
                let ((l, h), (u, v)) = (a.range, b.range);
                let range = match *op {
                    "+" => (l + u, h + v),
                    "-" => (l - v, h - u),
                    _ => {
                        let ends = [(l, u), (l, v), (h, u), (h, v)];
                        // Bounds that do not fit an i128 are far outside of an F64.
                        let ends = ends.map(|(x, y)| x.saturating_mul(y));
                        (*ends.iter().min().unwrap(), *ends.iter().max().unwrap())
                    }
                };
                Some(self.checked(a.constant && b.constant, samples, range, line))
            }
            _ => None,
        }
    }

    /// Ints that the elements hold rounded once.
    fn exact(&self, constant: bool, ints: [i128; LENGTHS.len()], range: (i128, i128)) -> Int {
        let samples = ints.map(|int| (int, self.convert(int)));
        Int {
            constant,
            samples,
            range,
        }
    }

    /// Note a result that an Int cannot have or that floats get wrong, and go
    /// on with one that fits, for the errors of later steps.
    fn checked(
        &mut self,
        constant: bool,
        samples: [(i128, f64); LENGTHS.len()],
        (low, high): (i128, i128),
        line: usize,
    ) -> Int {
        // An Int outside of this stops the program.
        let within = |bound: i128| bound.clamp(i64::MIN.into(), i64::MAX.into());
        let range = (within(low), within(high));
        let ints = samples.map(|(int, _)| int.clamp(i64::MIN.into(), i64::MAX.into()));
        // Two F32 operands round once also by way of an F64.
        let floats = samples.map(|(_, x)| if self.single { f64::from(x as f32) } else { x });
        let fits = ints == samples.map(|(int, _)| int);
        if constant {
            if !fits {
                let message = format!("line {line}: integer overflow");
                self.overflow
                    .get_or_insert_with(|| Refusal::Inexact(message.into()));
            }
            return self.exact(true, ints, range);
        }
        self.inexact |= !fits || floats != ints.map(|int| self.convert(int));
        Int {
            constant,
            samples: std::array::from_fn(|i| (ints[i], floats[i])),
            range,
        }
    }

    /// The element nearest to an Int.
    fn convert(&self, value: i128) -> f64 {
        if self.single {
            f64::from(value as f32)
        } else {
            value as f64
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LENGTHS;
    use crate::composite::{Program, evaluator::Evaluator};

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            // splitmix64
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            (z ^ (z >> 31)) % n
        }

        fn int(&mut self, depth: u64) -> String {
            const LARGE: [i64; 6] = [
                (1 << 53) + 1,
                (1 << 53) + 3,
                (1 << 54) + 1,
                1 << 62,
                i64::MAX,
                3_037_000_500,
            ];
            if depth == 0 || self.below(5) == 0 {
                return match self.below(4) {
                    0 => "length(x)".into(),
                    1 => LARGE[self.below(6) as usize].to_string(),
                    _ => self.below(6).to_string(),
                };
            }
            let op = ["+", "-", "-", "*"][self.below(4) as usize];
            format!("({} {op} {})", self.int(depth - 1), self.int(depth - 1))
        }
    }

    /// Both evaluators agree about each body that the arrays do not hand over.
    #[test]
    fn large_ints_agree_with_the_scalar_evaluator() {
        let mut rng = Rng(1);
        let (mut equal, mut overflows, mut rounded, mut inexact) = (0, 0, 0, 0);
        for _ in 0..400 {
            let (depth, op) = (1 + rng.below(3), ["*", "+"][rng.below(2) as usize]);
            let body = format!("x {op} {}", rng.int(depth));
            let source = format!("main : Vec F64 n → Vec F64 n\nmain(x) ← {body}");
            let scalar =
                Program::parse_linked_scalars(&source, &Default::default(), Default::default());
            let run = |n: i128| {
                let xs: Vec<_> = (0..n).map(|i| 1.5 + i as f64).collect();
                let scalar = scalar.as_ref().map_err(ToString::to_string)?;
                let (value, _) = scalar
                    .run_scalars(&format!("[{xs:?}]"), false)
                    .map_err(|e| e.to_string())?;
                Ok::<_, String>((xs, value))
            };
            match Program::parse_routed(&source, Evaluator::Array) {
                Err(refusal) => {
                    let failure = run(1).unwrap_err();
<<<<<<< epoch (current)
                    if refusal.to_string() == "line 2: integer overflow" {
                        // Scalars can refuse the conversion of the result first.
                        let why = ["integer overflow", "toF64("];
                        assert!(
                            why.iter().any(|why| failure.contains(why)),
                            "{body}: {failure}"
                        );
                        overflows += 1;
                    } else {
                        assert!(
                            refusal.to_string().contains("write toF64("),
                            "{body}: {refusal}"
                        );
                        assert!(failure.contains("write toF64("), "{body}: {failure}");
                        rounded += 1;
                    }
||||||| base
                    assert!(failure.contains("integer overflow"), "{body}: {failure}");
                    overflows += 1;
=======
                    if refusal.to_string() == "line 2: integer overflow" {
                        // Scalars can refuse the conversion of the result first.
                        let why = ["integer overflow", "toF64("];
                        assert!(why.iter().any(|why| failure.contains(why)), "{body}: {failure}");
                        overflows += 1;
                    } else {
                        assert!(refusal.to_string().contains("write toF64("), "{body}: {refusal}");
                        assert!(failure.contains("write toF64("), "{body}: {failure}");
                        rounded += 1;
                    }
>>>>>>> large-ints (workspace changes)
                }
                // Its floats would be wrong, so scalars take it.
                Ok(plan) if plan.arrays.as_ref().unwrap().inexact => inexact += 1,
                Ok(plan) => {
                    for n in LENGTHS {
                        let (xs, value) = run(n).unwrap_or_else(|e| panic!("{body}: {e}"));
                        assert_eq!(plan.run_real(&xs, &format!("n={n}")), Ok(value), "{body}");
                    }
                    equal += 1;
                }
            }
        }
        assert!(
            equal > 100 && overflows > 20 && rounded > 50 && inexact > 2,
            "{equal} {overflows} {rounded} {inexact}"
        );
    }
}
