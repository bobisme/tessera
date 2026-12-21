/// A pair cost, written once as an S-expression over x and y, such as
/// `(min (abs (- x y)) 3)` or `(if (< y x) 1 0)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairCost {
    X,
    Y,
    Int(i64),
    /// `+`, `-`, `*`, `min` or `max`
    Binary(Op, Box<[PairCost; 2]>),
    /// `if a < b then c else d`
    Less(Box<[PairCost; 4]>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Min,
    Max,
}

impl PairCost {
    pub fn parse(source: &str) -> Result<Self, String> {
        let spaced = source.replace('(', " ( ").replace(')', " ) ");
        let mut tokens = spaced.split_whitespace();
        let cost = Self::term(&mut tokens, 0)?;
        match tokens.next() {
            None => Ok(cost),
            Some(extra) => Err(format!("unexpected {extra} after pair cost")),
        }
    }

    fn term<'a>(tokens: &mut impl Iterator<Item = &'a str>, depth: usize) -> Result<Self, String> {
        if depth > 64 {
            return Err("pair cost is nested too deeply".into());
        }
        let token = tokens.next().ok_or("pair cost ended early")?;
        if token != "(" {
            return match token {
                "x" => Ok(Self::X),
                "y" => Ok(Self::Y),
                n => n
                    .parse()
                    .map(Self::Int)
                    .map_err(|_| format!("expected x, y or an integer, found {n}")),
            };
        }
        let head = tokens.next().ok_or("pair cost ended early")?;
        let op = match head {
            "+" => Op::Add,
            "-" => Op::Sub,
            "*" => Op::Mul,
            "min" => Op::Min,
            "max" => Op::Max,
            "abs" => {
                let e = Self::term(tokens, depth + 1)?;
                let negated = Self::binary(Op::Sub, Self::Int(0), e.clone());
                Self::close(tokens)?;
                return Ok(Self::binary(Op::Max, e, negated));
            }
            "if" => {
                for want in ["(", "<"] {
                    if tokens.next() != Some(want) {
                        return Err("expected (if (< a b) then else)".into());
                    }
                }
                let a = Self::term(tokens, depth + 1)?;
                let b = Self::term(tokens, depth + 1)?;
                Self::close(tokens)?;
                let yes = Self::term(tokens, depth + 1)?;
                let no = Self::term(tokens, depth + 1)?;
                Self::close(tokens)?;
                return Ok(Self::Less(Box::new([a, b, yes, no])));
            }
            other => return Err(format!("unknown operation {other}")),
        };
        let a = Self::term(tokens, depth + 1)?;
        let b = Self::term(tokens, depth + 1)?;
        Self::close(tokens)?;
        Ok(Self::binary(op, a, b))
    }

    fn close<'a>(tokens: &mut impl Iterator<Item = &'a str>) -> Result<(), String> {
        match tokens.next() {
            Some(")") => Ok(()),
            other => Err(format!("expected ), found {other:?}")),
        }
    }

    pub fn binary(op: Op, a: Self, b: Self) -> Self {
        Self::Binary(op, Box::new([a, b]))
    }

    pub fn eval(&self, x: i64, y: i64) -> Option<i64> {
        match self {
            Self::X => Some(x),
            Self::Y => Some(y),
            Self::Int(n) => Some(*n),
            Self::Binary(op, args) => {
                let (a, b) = (args[0].eval(x, y)?, args[1].eval(x, y)?);
                match op {
                    Op::Add => a.checked_add(b),
                    Op::Sub => a.checked_sub(b),
                    Op::Mul => a.checked_mul(b),
                    Op::Min => Some(a.min(b)),
                    Op::Max => Some(a.max(b)),
                }
            }
            Self::Less(args) => {
                let branch = if args[0].eval(x, y)? < args[1].eval(x, y)? {
                    2
                } else {
                    3
                };
                args[branch].eval(x, y)
            }
        }
    }

    pub(super) fn lean(&self) -> String {
        match self {
            Self::X => "x".into(),
            Self::Y => "y".into(),
            Self::Int(n) => format!("({n})"),
            Self::Binary(op, args) => {
                let (a, b) = (args[0].lean(), args[1].lean());
                match op {
                    Op::Add => format!("({a} + {b})"),
                    Op::Sub => format!("({a} - {b})"),
                    Op::Mul => format!("({a} * {b})"),
                    Op::Min => format!("(min {a} {b})"),
                    Op::Max => format!("(max {a} {b})"),
                }
            }
            Self::Less(args) => {
                let [a, b, yes, no] = args.each_ref().map(Self::lean);
                format!("(if {a} < {b} then {yes} else {no})")
            }
        }
    }

    /// Whether x and y occur, to name only used Lean binders.
    pub(super) fn uses(&self) -> (bool, bool) {
        let join = |args: &[Self]| {
            args.iter()
                .map(Self::uses)
                .fold((false, false), |a, b| (a.0 || b.0, a.1 || b.1))
        };
        match self {
            Self::X => (true, false),
            Self::Y => (false, true),
            Self::Int(_) => (false, false),
            Self::Binary(_, args) => join(&args[..]),
            Self::Less(args) => join(&args[..]),
        }
    }
}
