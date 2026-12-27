//! Which evaluator runs a program, and why the other two refuse one.
use super::{Program, arrays, scalars, types};
use crate::ExecutionFailure;

/// The evaluator of a program. The linker chooses it once and records it, so
/// that `run`, every backend and the reports agree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Evaluator {
    /// The pipeline graph of one integer vector.
    #[default]
    Vector,
    Array,
    Scalar,
}

impl Evaluator {
    /// The evaluator to try first. A program that an array evaluator accepts
    /// stays there.
    pub(crate) fn first(source: &str) -> Self {
        if scalars::declared(source) || scalar_map(source) {
            Self::Scalar
        } else if arrays::recognized(source) {
            Self::Array
        } else {
            Self::Vector
        }
    }

    /// The evaluator of a source that the linker has not seen.
    pub(crate) fn of(source: &str) -> Self {
        let Ok(text) = crate::source::strip(&crate::modules::production_source(source)) else {
            return Self::default();
        };
        let first = Self::first(&text);
        if first == Self::Scalar || types::signature(&text).is_none() {
            return first;
        }
        let moves = Program::refusal(&text, first).is_some_and(|refusal| {
            let budget = Default::default();
            refusal.is_missing()
                && Program::parse_linked_scalars(&text, &Default::default(), budget).is_ok()
        });
        if moves { Self::Scalar } else { first }
    }
}

/// Whether a `map` over inputs of fixed lengths starts on the scalar evaluator,
/// although arrays have `map` too. Workaround until bn-2onoe: native array lowering
/// has fewer operations inside `map`, so such a program could stop building.
fn scalar_map(source: &str) -> bool {
    types::signature(source).is_some_and(|(_, _, sig)| {
        sig.split_once('→').is_some_and(|(args, _)| {
            crate::products::split(args, '×').all(|arg| scalars::Kind::parse(arg).is_some())
        }) && source.split_once('←').is_some_and(|(_, body)| maps(body))
            && !arrays::prefers_ranked_map(source, sig)
    })
}

/// Whether a program uses `map`, other than as `map(toF64, xs)`, which the
/// graph of one integer vector has too.
pub(super) fn maps(source: &str) -> bool {
    let tokens = crate::source::scan(source).tokens;
    let word = |at: usize| tokens.get(at).map(|token| &source[token.span.clone()]);
    (0..tokens.len()).any(|at| {
        word(at) == Some("map")
            && [1, 2, 3].map(|after| word(at + after)) != [Some("("), Some("toF64"), Some(",")]
    })
}

/// Why the vector graph or the array evaluator refuses a program. Every
/// refusal is `Wrong` unless its site says otherwise, so an unmarked shape or
/// type error is never handed to an evaluator that checks it only at run time.
#[derive(Debug)]
pub(crate) enum Refusal {
    /// The evaluator lacks a construct that the scalar evaluator has.
    Missing(ExecutionFailure),
    /// It lacks the type of the result, or conditions, or texts, so it can never
    /// run the program. If the scalar evaluator refuses it too, that refusal is
    /// the one to show.
    MissingType(ExecutionFailure),
    /// Its floats get Int arithmetic of the program wrong. Only a scalar
    /// program that compiles is better than this one.
    Inexact(ExecutionFailure),
    /// The program is wrong.
    Wrong(ExecutionFailure),
}

impl Refusal {
    pub(crate) fn missing(message: impl Into<ExecutionFailure>) -> Self {
        Self::Missing(message.into())
    }

    pub(crate) fn missing_type(message: impl Into<ExecutionFailure>) -> Self {
        Self::MissingType(message.into())
    }

    pub(crate) fn is_missing(&self) -> bool {
        !matches!(self, Self::Wrong(_))
    }

    /// Choose between this refusal and the scalar evaluator's answer.
    pub(crate) fn or_scalar<T, E>(self, scalar: Result<T, E>) -> Result<T, Self>
    where
        Self: From<E>,
    {
        match scalar {
            Ok(program) if self.is_missing() => Ok(program),
            Err(failure) if matches!(self, Self::MissingType(_)) => Err(failure.into()),
            _ => Err(self),
        }
    }

    /// The same refusal with another message.
    pub(crate) fn map_message(mut self, change: impl FnOnce(String) -> String) -> Self {
        let (Self::Missing(failure)
        | Self::MissingType(failure)
        | Self::Inexact(failure)
        | Self::Wrong(failure)) = &mut self;
        failure.message = change(std::mem::take(&mut failure.message));
        self
    }
}

impl From<ExecutionFailure> for Refusal {
    fn from(failure: ExecutionFailure) -> Self {
        Self::Wrong(failure)
    }
}

impl From<String> for Refusal {
    fn from(message: String) -> Self {
        Self::Wrong(message.into())
    }
}

impl From<&str> for Refusal {
    fn from(message: &str) -> Self {
        Self::Wrong(message.into())
    }
}

impl From<Refusal> for ExecutionFailure {
    fn from(refusal: Refusal) -> Self {
        let (Refusal::Missing(failure)
        | Refusal::MissingType(failure)
        | Refusal::Inexact(failure)
        | Refusal::Wrong(failure)) = refusal;
        failure
    }
}

impl From<Refusal> for String {
    fn from(refusal: Refusal) -> Self {
        ExecutionFailure::from(refusal).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::Evaluator::{self, Array, Scalar, Vector};
    use crate::modules::{Linked, Project};

    fn link(source: &str) -> Result<Linked, String> {
        let linked = Project::from_stdin(source.into())?.link()?;
        linked.composite_program()?;
        Ok(linked)
    }

    fn evaluators(programs: &[(&str, Evaluator)]) {
        for &(source, expected) in programs {
            let linked = link(source).unwrap_or_else(|error| panic!("{source}: {error}"));
            assert_eq!(linked.evaluator, expected, "{source}");
            // A reader of the linked text alone must choose the same one.
            if !linked.requires_linked_scalars() {
                assert_eq!(Evaluator::of(&linked.source), expected, "{source}");
            }
        }
    }

    #[test]
    fn arrays_keep_what_they_accept() {
        evaluators(&[
            ("main(a) : Vec Int n → Int ← sum(a)", Vector),
            ("main(a) : Vec Int 3 → Int ← sum(a)", Vector),
            ("main(a) : Vec Int n → Vec Int n ← a → sort", Vector),
            ("main(a) : Vec F64 n → F64 ← sum(a)", Array),
            ("main(a, k) : Vec Int n × Int → Int ← sum(a) + k", Array),
            ("main(m) : Matrix Int 2 2 → Int ← sum(m)", Array),
            ("main(a) : Vec Int n → Vec Int n ← map(x ↦ x + 1, a)", Array),
            // A name in the body does not choose.
            (
                "main(a, b) : Vec Int 2 × Vec Int 2 → Int ←\n  distinct ← sum(a)\n  distinct + sum(b)",
                Array,
            ),
        ]);
    }

    /// Each program needs one construct that arrays lack.
    #[test]
    fn a_missing_construct_selects_scalars() {
        for source in [
            "main(a) : Vec Int n → String ← \"x\"",
            "main(a) : Vec Int n → String ← f\"{sum(a)}\"",
            "main(a, k) : Vec Int n × Int → Bool ← sum(a) = k",
            "main(a) : Vec Int n → Seq Int ← map(x ↦ x + 1, a)",
            "main(a) : Vec Int n → Bool ← sum(a) > 3",
            "main(a) : Vec Int n → Bool ← not (sum(a) > 3)",
            "main(a, b) : Vec Int n × Vec Int n → Vec Bool n ← (a) < b",
            "main(a) : Vec Int n → Bool ← a → sum → (x ↦ x > 3)",
            "main(a) : Vec Int n → Int ←\n  t ← sum(a)\n  t + 1",
            "main(a) : Vec Int n → Int ← a[0]",
            "main(m) : Matrix Int 2 2 → Vec Int 2 ← m[0]",
            "main(a) : Vec Int n → Int ← if length(a) = 0 then 0 else a[0]",
            "main(a) : Vec Int n → Vec Int _ ← filter(x ↦ x > 1, a)",
            "main(a) : Vec Int 3 → Vec Int 2 ← a → filter([true, true, false])",
            "main(a) : Vec Int 3 → Matrix Int 1 3 ← [a] → stack",
            "main(a) : Vec Int n → Vec Int n ←\n  if sum(a) > 1 then a else a",
            "main(a) : Vec Int n → Int ←\n  for x in a\n    _ ← quotient(1, x)\n    ()\n  sum(a)",
            "main(a) : Vec Int _ → Bool ← sum(a) > 3",
            "main(a, b) : Vec Int _ × Vec Int _ → Vec Bool _ ← equalEach(a, b)",
            "main(m) : Matrix Int a b → Int ← length(m)",
            "count(s) : String → Int ← length(s)\nmain(a) : Vec Int n → Int ← sum(a) + count(\"ab\")",
            "add(a, k) ← a + k\nmain(a) : Vec Int n → Int ← add(sum(a), 1)",
            "mul(a, b) : Matrix Int m k × Matrix Int k n → Matrix Int m n ← a @ b\nmain(a, b) : Matrix Int m k × Matrix Int k n → Bool ← sum(mul(a, b)) > 3",
        ] {
            evaluators(&[(source, Scalar)]);
        }
    }

    /// Arrays compute `length` arithmetic in floats (bn-2ngs9). Scalars take a
    /// program where that is wrong for a short array, and lose no other.
    #[test]
    fn inexact_length_arithmetic_selects_scalars() {
        let vector = |ty: &str, body: &str| format!("main(x) : Vec {ty} n → Vec {ty} n ← {body}");
        for (ty, body, expected) in [
            ("F64", "x * (9007199254740993 - 9007199254740992)", Array),
            ("F64", "x * (length(x) * 60 + 1)", Array),
            ("F64", "x * (9007199254740993 ÷ length(x))", Scalar),
            // Scalars have none of these.
            ("F64", "abs(x) * (9007199254740993 ÷ 3)", Array),
            ("F32", "x * (length(x) - 16777219)", Array),
            ("F32", "x * (4 * length(x) + 4)", Array),
        ] {
            evaluators(&[(&vector(ty, body), expected)]);
        }
        for (ty, body) in [
            ("F32", "x * (9223372036854775807 + 1)"),
            ("F64", "abs(x) * (9223372036854775807 + 1)"),
        ] {
            let error = link(&vector(ty, body)).map(|_| ()).unwrap_err();
            assert!(error.contains("integer overflow"), "{error}");
        }
        for body in [
            "x * (length(x) - 9007199254740995)",
            "x * (length(x) * 1000000)",
            "x * 9007199254740993",
            "abs(x) * (length(x) - 9007199254740995)",
            "abs(x) * 9007199254740993",
        ] {
            let error = link(&vector("F64", body)).map(|_| ()).unwrap_err();
            assert!(error.contains("write toF64("), "{body}: {error}");
        }
    }

    /// Scalars would accept most of these and check the shape at run time.
    #[test]
    fn a_wrong_shape_or_type_stays_refused() {
        for (source, expected) in [
            ("main(a) : Vec Int n → Vec Int 3 ← a", "Vec Int 3"),
            (
                "main(m) : Matrix Int a b → Matrix Int b a ← m",
                "Matrix Int b a",
            ),
            ("main(a) : Vec Int n → Vec F64 n ← a", "F64"),
            (
                "main(a, b) : Vec Int 2 × Vec Int 3 → Vec Int 2 ← a + b",
                "cannot broadcast",
            ),
            ("main(a) : Vec Int n → Int ← total(a)", "total"),
            (
                "main(a) : Vec Bool n → (Vec Bool n, Bool) ← (sqrt(a), true)",
                "sqrt needs an array of numbers, got Vec Bool _",
            ),
        ] {
            let error = link(source).map(|_| ()).unwrap_err();
            assert!(error.contains(expected), "{source}: {error}");
        }
    }
}
