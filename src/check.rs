use crate::{Analysis, ExecutionFailure, Graph, Safety, Ty, Value};
use std::fmt;

impl Ty {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Vector => "Int[]",
            Self::Reals => "Real[]",
            Self::Counts => "OrderedCounts",
            Self::Int => "Int",
            Self::Real => "Real",
            Self::Bool => "Bool",
            Self::Tuple => "Tuple",
        }
    }
}

impl fmt::Display for Analysis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.contracts.is_empty() {
            writeln!(f, "Entry contract:\n  {}", self.contracts.join("\n  "))?;
        }
        if self.safety == Safety::Impossible {
            return writeln!(
                f,
                "Inferred: no input can succeed.\n  {}",
                self.guards.join("\n  ")
            );
        }
        if !self.guarantees.is_empty() {
            writeln!(
                f,
                "Inferred on success:\n  {}",
                self.guarantees.join("\n  ")
            )?;
        }
        if self.guards.is_empty() {
            writeln!(f, "Inferred: no unresolved length or arithmetic checks.")
        } else {
            writeln!(
                f,
                "Remaining runtime conditions:\n  {}",
                self.guards.join("\n  ")
            )
        }
    }
}

pub enum FailureSearch {
    Witness {
        input: Vec<i64>,
        failure: ExecutionFailure,
    },
    NoFailure {
        tested: usize,
    },
    NoAdmittedInputs,
}

impl fmt::Display for FailureSearch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Witness { input, failure } => {
                write!(f, "Failure witness: {input:?}\n  {failure}")
            }
            Self::NoFailure { tested } => {
                write!(f, "No failure in {tested} test inputs; search is bounded.")
            }
            Self::NoAdmittedInputs => {
                f.write_str("Failure search inconclusive: no admitted test inputs.")
            }
        }
    }
}

#[derive(Debug)]
pub enum ComparisonFailure {
    Different(String),
    Inconclusive(String),
    Review(String),
}

impl fmt::Display for ComparisonFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Different(message) | Self::Inconclusive(message) | Self::Review(message) => {
                f.write_str(message)
            }
        }
    }
}

impl Graph {
    pub fn requirements(&self) -> String {
        format!("{}{}", self.signature(), self.analyze())
    }

    pub fn signature(&self) -> String {
        if let Some(layout) = &self.output_layout {
            return format!(
                "Types: Int[] → {}\n",
                layout.label(&|id| self.ty(*id).label().into())
            );
        }
        let fields = self
            .outputs
            .iter()
            .map(|(name, id)| format!("{name}: {}", self.ty(*id).label()))
            .collect::<Vec<_>>()
            .join(", ");
        format!("Types: Int[] → ⟨{fields}⟩\n")
    }

    pub fn find_failure(&self) -> Result<String, String> {
        let search = self.search_failure();
        match search {
            FailureSearch::NoFailure { .. } => Ok(search.to_string()),
            _ => Err(search.to_string()),
        }
    }

    pub fn search_failure(&self) -> FailureSearch {
        let mut tested = 0;
        for xs in failure_inputs() {
            if self.admit(&xs).is_err() {
                continue;
            }
            tested += 1;
            if let Err(failure) = self.execute_checked(xs.clone(), false) {
                return FailureSearch::Witness { input: xs, failure };
            }
        }
        if tested == 0 {
            return FailureSearch::NoAdmittedInputs;
        }
        FailureSearch::NoFailure { tested }
    }

    // Compare typed fields, including their order. A failure is observable, but
    // two failures have no output; source line numbers are not semantic results.
    fn observe(&self, xs: &[i64]) -> Result<Value, String> {
        let slots = self.execute(xs.to_vec(), false)?;
        Ok(self.result_layout().value(&slots))
    }

    fn compare_input(&self, reference: &Graph, xs: &[i64]) -> Result<bool, ComparisonFailure> {
        let before = reference.observe(xs);
        let after = self.observe(xs);
        if before.is_err() && after.is_err() {
            return Ok(false);
        }
        if before != after {
            return Err(ComparisonFailure::Different(format!(
                "Counterexample: {xs:?}\n  reference: {}\n  candidate: {}",
                display(before),
                display(after)
            )));
        }
        Ok(true)
    }

    pub fn compare(&self, reference: &Graph, sample: Option<&[i64]>) -> Result<String, String> {
        self.compare_checked(reference, sample)
            .map_err(|e| e.to_string())
    }

    pub fn compare_checked(
        &self,
        reference: &Graph,
        sample: Option<&[i64]>,
    ) -> Result<String, ComparisonFailure> {
        self.preserve(reference)
            .map_err(ComparisonFailure::Review)?;
        const KEYS: [i64; 4] = [2, 3, 5, 7];
        let mut tested = 0;
        let mut failed = 0;
        if let Some(xs) = sample {
            tested += 1;
            failed += usize::from(!self.compare_input(reference, xs)?);
        }
        for xs in inputs(&KEYS, 6) {
            tested += 1;
            failed += usize::from(!self.compare_input(reference, &xs)?);
        }
        if tested == failed {
            return Err(ComparisonFailure::Inconclusive(format!(
                "Comparison inconclusive: both programs failed on all {tested} cases."
            )));
        }
        Ok(format!(
            "Bounded comparison: no difference in {tested} cases ({failed} both failed); not a proof."
        ))
    }
}

pub(crate) const FAILURE_ALPHABET: &[i64] = &[0, 1, -1, 2, i64::MIN, i64::MAX];
pub(crate) const FAILURE_LENGTH: u32 = 4;

pub(crate) fn failure_inputs() -> impl Iterator<Item = Vec<i64>> {
    inputs(FAILURE_ALPHABET, FAILURE_LENGTH)
}

pub(crate) fn inputs(keys: &[i64], max_len: u32) -> impl Iterator<Item = Vec<i64>> {
    (0..=max_len).flat_map(move |len| {
        (0..keys.len().pow(len)).map(move |mut digits| {
            let mut xs = vec![0; len as usize];
            for x in xs.iter_mut().rev() {
                *x = keys[digits % keys.len()];
                digits /= keys.len();
            }
            xs
        })
    })
}

fn display(result: Result<Value, String>) -> String {
    match result {
        Ok(Value::Record(fields)) => format!(
            "⟨{}⟩",
            fields
                .iter()
                .map(|(name, value)| format!("{name}: {value:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Ok(value) => format!("⟨result: {value:?}⟩"),
        Err(e) => format!("error: {e}"),
    }
}
