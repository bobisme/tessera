//! Change one operator of a compiled test, to see whether the test notices.
use super::*;

/// An operator that mutation testing can change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Operator {
    Binary(Binary),
    And,
    Or,
}

impl From<crate::Binary> for Operator {
    fn from(op: crate::Binary) -> Self {
        Self::Binary(match op {
            crate::Binary::Add => Binary::Add,
            crate::Binary::Sub => Binary::Sub,
            crate::Binary::Mul => Binary::Mul,
            crate::Binary::Div => Binary::Div,
        })
    }
}

impl Operator {
    fn of(op: &ScalarOp) -> Option<Self> {
        match op {
            ScalarOp::Binary(op, _) | ScalarOp::Elementwise(op, _) => Some(Self::Binary(*op)),
            ScalarOp::Logical { and: true, .. } => Some(Self::And),
            ScalarOp::Logical { and: false, .. } => Some(Self::Or),
            _ => None,
        }
    }

    /// A change that a careless edit could make. An order comparison moves by
    /// one, since tests often miss the exact boundary.
    pub(crate) fn replacement(self) -> Option<Self> {
        Some(match self {
            Self::And => Self::Or,
            Self::Or => Self::And,
            Self::Binary(op) => Self::Binary(match op {
                Binary::Add => Binary::Sub,
                Binary::Sub | Binary::Mul => Binary::Add,
                Binary::Div => Binary::Mul,
                Binary::Equal => Binary::Unequal,
                Binary::Unequal => Binary::Equal,
                Binary::Less => Binary::LessEqual,
                Binary::LessEqual => Binary::Less,
                Binary::Greater => Binary::GreaterEqual,
                Binary::GreaterEqual => Binary::Greater,
                Binary::Quotient | Binary::QuotientResult => return None,
            }),
        })
    }

    pub(crate) fn arithmetic(self) -> bool {
        matches!(
            self,
            Self::Binary(Binary::Add | Binary::Sub | Binary::Mul | Binary::Div)
        )
    }

    /// As written in source.
    pub(crate) fn symbol(self) -> &'static str {
        match self {
            Self::And => "and",
            Self::Or => "or",
            Self::Binary(op) => match op {
                Binary::Add => "+",
                Binary::Sub => "-",
                Binary::Mul => "×",
                Binary::Div | Binary::Quotient | Binary::QuotientResult => "÷",
                Binary::Equal => "=",
                Binary::Unequal => "≠",
                Binary::Less => "<",
                Binary::LessEqual => "≤",
                Binary::Greater => ">",
                Binary::GreaterEqual => "≥",
            },
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::And => "and",
            Self::Or => "or",
            Self::Binary(op) => match op {
                Binary::Equal => "equal",
                Binary::Unequal => "unequal",
                Binary::Less => "less",
                Binary::LessEqual => "less_or_equal",
                Binary::Greater => "greater",
                Binary::GreaterEqual => "greater_or_equal",
                op => op.name(),
            },
        }
    }
}

/// What some steps computed in one run: every true or false, and the last value
/// of each step if the run succeeded.
#[derive(Default, PartialEq)]
pub(crate) struct Observed {
    booleans: Vec<bool>,
    last: Vec<Scalar>,
}

impl Plan {
    /// Replaceable operators inside the functions that a test calls. Leaves
    /// out the test's own operators and the ones in contracts, which say what
    /// the code should do. `entry` adds the operators of the entry itself,
    /// for a plan whose entry is a function and not a test.
    pub(crate) fn operators(&self, entry: bool) -> Vec<(usize, Operator, &SourceSpan)> {
        let contracts: Vec<_> = self
            .steps
            .iter()
            .filter_map(|step| match &step.op {
                ScalarOp::Contract { predicate, .. } => Some(predicate.steps.clone()),
                _ => None,
            })
            .collect();
        let generated = self.generated_steps();
        self.steps
            .iter()
            .enumerate()
            .filter(|(i, step)| {
                !generated[*i]
                    && (entry || step.call.is_some())
                    && !contracts.iter().any(|steps| steps.contains(i))
            })
            .filter_map(|(i, step)| {
                let operator = Operator::of(&step.op).filter(|op| op.replacement().is_some())?;
                Some((i, operator, step.origin.as_ref()?))
            })
            .collect()
    }

    /// Replace the operator at each step. Refuses a change of result type and
    /// leaves the plan alone.
    pub(crate) fn replace_operators(
        &mut self,
        steps: &[usize],
        with: Operator,
    ) -> Result<(), String> {
        for &i in steps {
            let step = &self.steps[i];
            let kind = &self.slots[i + 1];
            let operands =
                |op, rhs| super::arithmetic_kinds(op, [step.src, rhs], &self.steps, &self.slots);
            let changed = match (&step.op, with) {
                (ScalarOp::Binary(_, rhs), Operator::Binary(op)) => {
                    let [left, right] = operands(op, *rhs);
                    op.kind(&left, &right)?
                }
                (ScalarOp::Elementwise(_, rhs), Operator::Binary(op)) => {
                    let [left, right] = operands(op, *rhs);
                    collections::elementwise_kind(op, &left, &right)?.expect("collection operand")
                }
                (ScalarOp::Logical { .. }, Operator::And | Operator::Or) => Kind::Bool,
                _ => unreachable!("replacement of the same family"),
            };
            if changed != *kind {
                return Err(format!(
                    "replacement changes the result from {kind} to {changed}"
                ));
            }
        }
        for &i in steps {
            match (&mut self.steps[i].op, with) {
                (
                    ScalarOp::Binary(op, _) | ScalarOp::Elementwise(op, _),
                    Operator::Binary(replacement),
                ) => *op = replacement,
                (ScalarOp::Logical { and, .. }, with) => *and = with == Operator::And,
                _ => unreachable!("checked replacement"),
            }
        }
        Ok(())
    }

    /// Whether every step adds or subtracts the Int literal zero.
    pub(crate) fn adds_zero(&self, steps: &[usize]) -> bool {
        steps.iter().all(|&i| {
            let ScalarOp::Binary(Binary::Add | Binary::Sub, rhs) = self.steps[i].op else {
                return false;
            };
            self.slots[i + 1].whole()
                && rhs.checked_sub(1).is_some_and(|rhs| {
                    matches!(&self.steps[rhs].op, ScalarOp::Constant(Scalar::Int(n), _) if n.word_or_error() == Ok(0))
                })
        })
    }

    /// Run in source order with a work budget, and note what the given steps
    /// computed.
    pub(crate) fn run_observed(
        &self,
        inputs: &[Scalar],
        work: usize,
        steps: &[usize],
    ) -> (Result<Scalar, ExecutionFailure>, Observed) {
        let mut observed = Observed::default();
        let Layout::Leaf(id) = self.result_layout else {
            return (
                Err("a function must return a single value".into()),
                observed,
            );
        };
        let outcome = self.run_evaluation::<true, _>(
            Input::Machine(inputs),
            false,
            None,
            EvaluationMode {
                reference: true,
                limits: crate::ExecutionLimits {
                    work: Some(work),
                    ..Default::default()
                },
            },
            |event| match event {
                ScalarEvent::Boolean(step, value) if steps.contains(&step) => {
                    observed.booleans.push(value);
                }
                _ => {}
            },
            |run| {
                let last = steps.iter().map(|&i| run.values[i + 1].clone());
                Ok((run.values[id].clone(), last.collect()))
            },
        );
        let outcome = outcome.map(|(value, last)| {
            observed.last = last;
            value
        });
        (outcome, observed)
    }

    /// Run in source order with a work budget. This uses no facts worked out
    /// when the plan was compiled, so it stays correct after a replacement.
    pub(crate) fn run_budgeted(
        &self,
        inputs: &[Scalar],
        work: usize,
    ) -> Result<(), ExecutionFailure> {
        let limits = crate::ExecutionLimits {
            work: Some(work),
            ..Default::default()
        };
        self.run_within(inputs, limits)
    }

    pub(crate) fn run_within(
        &self,
        inputs: &[Scalar],
        limits: crate::ExecutionLimits,
    ) -> Result<(), ExecutionFailure> {
        self.run_evaluation::<false, _>(
            Input::Machine(inputs),
            false,
            None,
            EvaluationMode {
                reference: true,
                limits,
            },
            |_| {},
            |_| Ok(()),
        )
    }
}

/// Source text for a value, where its type is known from context. None if no
/// literal can make it.
pub(crate) fn literal(value: &Scalar) -> Option<String> {
    let list = |items: &[Scalar]| {
        let items: Option<Vec<_>> = items.iter().map(literal).collect();
        items.map(|items| items.join(", "))
    };
    Some(match value {
        Scalar::Int(_) | Scalar::Bool(_) | Scalar::Unit => value.to_string(),
        // Bytes have no literal, but text does.
        Scalar::Bytes(bytes) => format!("encodeUtf8({:?})", std::str::from_utf8(bytes).ok()?),
        // `{:?}` keeps a decimal point or an exponent.
        Scalar::Real(x) if x.is_finite() => format!("{x:?}"),
        Scalar::Rune(_) | Scalar::String(_) => value.to_string(),
        Scalar::Seq(items) => format!("[{}]", list(items)?),
        Scalar::Dense { shape, cells } if shape.len() == 1 => format!("[{}]", list(cells)?),
        Scalar::Option(None) => "None()".into(),
        Scalar::Option(Some(x)) => format!("Some({})", literal(x)?),
        Scalar::Result(Ok(x)) => format!("Ok({})", literal(x)?),
        Scalar::Result(Err(x)) => format!("Err({})", literal(x)?),
        Scalar::Tuple(items) if items.len() == 1 => format!("({},)", list(items)?),
        Scalar::Tuple(items) => format!("({})", list(items)?),
        Scalar::Record(fields) => {
            let fields: Option<Vec<_>> = fields
                .iter()
                .map(|(name, x)| Some(format!("{name}: {}", literal(x)?)))
                .collect();
            format!("⟨{}⟩", fields?.join(" ∥ "))
        }
        Scalar::Variant(id, case, items) if !id.opaque && !id.secret => {
            format!("{case}({})", list(items)?)
        }
        _ => return None,
    })
}
