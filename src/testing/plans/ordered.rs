//! Compare the source evaluator with the ordered scalar schedule at the provider boundary.
use super::{MAX_CASE_BYTES, MAX_DRAWS, Policy};
use crate::{
    FailureClass,
    modules::{
        Capability, EffectBindings, EffectGrants, EffectProvider, OrderedPlan, Project,
        ProviderError, VirtualProvider,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const PATH: &str = "fixture";
const LIMIT: u32 = 32;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Example {
    unused_step: bool,
    before_failure: bool,
    after_failure: bool,
    divisor: i64,
    initial_file: Option<String>,
    replacement: String,
    unused_input: String,
}

impl Example {
    fn generate(seed: u64, draw: u32) -> Self {
        let value = seed.wrapping_add(u64::from(draw));
        Self {
            unused_step: true,
            before_failure: true,
            after_failure: true,
            divisor: (value % 2) as i64,
            initial_file: (!value.is_multiple_of(5)).then(|| format!("initial {}", value % 17)),
            replacement: format!("updated {}", value % 11),
            unused_input: format!("unused {value}"),
        }
    }

    fn source(&self) -> String {
        // Optional lines keep their positions so first-error origins survive a reduction.
        let unused = if self.unused_step {
            "    unused ← extra"
        } else {
            ""
        };
        let before = if self.before_failure {
            "    _ ← print(initial)"
        } else {
            ""
        };
        let after = if self.after_failure {
            "    _ ← print(updated)"
        } else {
            ""
        };
        format!(
            r#"use std.fs (readText, writeText)
use std.io (print)

main(path, replacement, divisor, extra)
  : String × String × Int × String → String
  effects
    fs.read
    fs.write
    io.stdout
  ←
{unused}
    initial ← readText(path)
{before}
    _ ← writeText(path, replacement)
    updated ← readText(path)
    _ ← quotient(1, divisor)
{after}
    updated
"#
        )
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum Effect {
    Read {
        path: String,
        result: Value,
    },
    Write {
        path: String,
        text: String,
        result: Value,
    },
    Print {
        text: String,
        result: Value,
    },
}

struct RecordingProvider {
    provider: VirtualProvider,
    transcript: Vec<Effect>,
}

fn effect_result<T: Serialize>(result: &Result<T, ProviderError>) -> Value {
    match result {
        Ok(value) => json!({ "returned": value }),
        Err(ProviderError::Modeled(error)) => json!({ "io_error": error.to_string() }),
        Err(ProviderError::Abort(error)) => json!({ "aborted": error }),
    }
}

impl EffectProvider for RecordingProvider {
    fn supports(&self, capability: Capability) -> bool {
        matches!(
            capability,
            Capability::ReadText | Capability::WriteText | Capability::Stdout
        ) && self.provider.supports(capability)
    }

    fn read_text(&mut self, path: &str) -> Result<String, ProviderError> {
        let result = self.provider.read_text(path);
        self.transcript.push(Effect::Read {
            path: path.into(),
            result: effect_result(&result),
        });
        result
    }

    fn write_text(&mut self, path: &str, text: &str) -> Result<(), ProviderError> {
        let result = self.provider.write_text(path, text);
        self.transcript.push(Effect::Write {
            path: path.into(),
            text: text.into(),
            result: effect_result(&result),
        });
        result
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        let result = self.provider.print(text);
        self.transcript.push(Effect::Print {
            text: text.into(),
            result: effect_result(&result),
        });
        result
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    outcome: Value,
    transcript: Vec<Effect>,
    final_file: Option<String>,
    stdout: String,
}

impl Run {
    fn checked_failure(&self) -> bool {
        self.outcome.get("first_error").is_some()
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    reference: Run,
    lowered: Run,
}

fn execute(plan: &OrderedPlan<'_>, example: &Example, reference: bool) -> Run {
    let mut provider = VirtualProvider::default();
    if let Some(text) = &example.initial_file {
        provider = provider.with_file(PATH, text);
    }
    let mut recording = RecordingProvider {
        provider,
        transcript: Vec::new(),
    };
    let grants = EffectGrants::default().read(PATH).write(PATH).stdout();
    let mut bindings = EffectBindings::new(&mut recording, &grants, &grants, &grants);
    let raw = json!([
        PATH,
        example.replacement,
        example.divisor,
        example.unused_input
    ])
    .to_string();
    let result = if reference {
        plan.reference(&raw, false, &mut bindings)
    } else {
        plan.run(&raw, false, &mut bindings)
    };
    let outcome = match result {
        Ok((output, warnings)) => json!({ "returned": output, "warnings": warnings }),
        Err(error) => json!({ "first_error": error }),
    };
    Run {
        outcome,
        transcript: recording.transcript,
        final_file: recording.provider.file(PATH).map(str::to_owned),
        stdout: recording.provider.stdout().into(),
    }
}

fn with_plan<T>(source: String, run: impl FnOnce(&OrderedPlan<'_>) -> T) -> Result<T, String> {
    let linked = Project::from_restricted_source(source)?.link()?;
    let plan = linked
        .ordered_plan()?
        .ok_or("ordered effect case lost its provider operations")?;
    Ok(run(&plan))
}

fn check(example: &Example) -> Result<Pair, String> {
    with_plan(example.source(), |plan| Pair {
        reference: execute(plan, example, true),
        lowered: execute(plan, example, false),
    })
}

fn shrink(
    mut example: Example,
    original: &Pair,
    check: impl Fn(&Example) -> Result<Pair, String>,
) -> Result<(Example, Pair), String> {
    // Each candidate removes a source line or clears an unused input.
    for reduce in [
        (|example: &mut Example| example.unused_step = false) as fn(&mut Example),
        |example| example.before_failure = false,
        |example| example.after_failure = false,
        |example| example.unused_input.clear(),
    ] {
        let mut candidate = example.clone();
        reduce(&mut candidate);
        if candidate != example && check(&candidate)? == *original {
            example = candidate;
        }
    }
    let reduced = check(&example)?;
    Ok((example, reduced))
}

#[derive(Clone, Copy, Serialize, Deserialize)]
enum Version {
    #[serde(rename = "ordered-plan-case/1")]
    V1,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    version: Version,
    policy: Policy,
    seed: u64,
    draw: u32,
    original: Example,
    minimized: Example,
    original_witness: Pair,
    minimized_witness: Pair,
}

impl Case {
    pub fn to_json(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec_pretty(self).map_err(|err| err.to_string())
    }

    pub(super) fn replay(bytes: &[u8]) -> Result<(), String> {
        if bytes.len() > MAX_CASE_BYTES {
            return Err("ordered plan case exceeds the byte bound".into());
        }
        let case: Self = serde_json::from_slice(bytes).map_err(|err| err.to_string())?;
        if case.draw >= LIMIT || case.original != Example::generate(case.seed, case.draw) {
            return Err("original ordered case does not match its seed and draw".into());
        }
        let original = check(&case.original)?;
        let (minimized, reduced) = shrink(case.original, &original, check)?;
        if original.reference == original.lowered
            || original != case.original_witness
            || minimized != case.minimized
            || reduced != case.minimized_witness
        {
            return Err("ordered runs no longer reproduce the retained disagreement".into());
        }
        Ok(())
    }
}

#[derive(Serialize)]
pub struct Report {
    policy: Policy,
    optimization: &'static str,
    eligible_optimizations: usize,
    compared: u32,
    matching_returns: u32,
    matching_first_errors: u32,
    disagreements: u32,
    checked_failure_witness: Option<Pair>,
    unsupported: [&'static str; 2],
}

pub fn run(seed: u64, draws: u32) -> Result<(Report, Option<Case>), String> {
    if !(1..=MAX_DRAWS).contains(&draws) {
        return Err(format!("ordered plan draws must be in 1..={MAX_DRAWS}"));
    }
    let mut report = Report {
        policy: Policy::CheckedI64,
        optimization: "no_eligible_optimization",
        eligible_optimizations: 0,
        compared: 0,
        matching_returns: 0,
        matching_first_errors: 0,
        disagreements: 0,
        checked_failure_witness: None,
        unsupported: [
            "forcing effectful rewrites",
            "real host providers or capabilities beyond virtual read, write and stdout",
        ],
    };
    // Keep the in-memory linking budget independent of the pure graph campaign.
    for draw in 0..draws.min(LIMIT) {
        let original = Example::generate(seed, draw);
        let pair = check(&original)?;
        report.compared += 1;
        if pair.reference != pair.lowered {
            report.disagreements += 1;
            let (minimized, minimized_witness) = shrink(original.clone(), &pair, check)?;
            let case = Case {
                version: Version::V1,
                policy: report.policy,
                seed,
                draw,
                original,
                minimized,
                original_witness: pair,
                minimized_witness,
            };
            return Ok((report, Some(case)));
        }
        if pair.reference.checked_failure() {
            report.matching_first_errors += 1;
            // Prefer the arithmetic failure after a real write over a missing-file stop.
            if report.checked_failure_witness.is_none()
                && pair.reference.outcome["first_error"]["class"] == json!(FailureClass::Arithmetic)
            {
                report.checked_failure_witness = Some(pair);
            }
        } else {
            report.matching_returns += 1;
        }
    }
    Ok((report, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduction_preserves_real_different_transcripts_and_checked_failures() {
        let example = Example::generate(2, 0);
        let reordered = |example: &Example| {
            let mut pair = check(example)?;
            const ORIGINAL: &str = "    _ ← print(initial)\n    _ ← writeText(path, replacement)";
            const REORDERED: &str = "    _ ← writeText(path, replacement)\n    _ ← print(initial)";
            let source = example.source().replace(ORIGINAL, REORDERED);
            pair.lowered = with_plan(source, |plan| execute(plan, example, false))?;
            Ok(pair)
        };
        let original = reordered(&example).unwrap();
        assert_eq!(original.reference.outcome, original.lowered.outcome);
        assert_eq!(
            original.reference.outcome["first_error"]["operation"],
            "quotient"
        );
        assert_ne!(original.reference.transcript, original.lowered.transcript);
        assert_eq!(original.reference.stdout, original.lowered.stdout);
        assert_eq!(original.reference.final_file, original.lowered.final_file);
        let (minimized, witness) = shrink(example, &original, reordered).unwrap();
        assert!(!minimized.unused_step);
        assert!(minimized.before_failure);
        assert!(!minimized.after_failure);
        assert!(minimized.unused_input.is_empty());
        assert_eq!(witness, original);
        assert!(witness.reference.checked_failure() && witness.lowered.checked_failure());
    }

    #[test]
    fn missing_file_preserves_the_failed_provider_call() {
        let pair = check(&Example::generate(0, 0)).unwrap();
        assert_eq!(pair.reference, pair.lowered);
        let run = pair.reference;
        assert!(run.checked_failure());
        let [Effect::Read { path, result }] = run.transcript.as_slice() else {
            panic!("expected only the failed read: {run:?}");
        };
        assert_eq!(path, PATH);
        assert!(result.get("io_error").is_some());
        assert_eq!(run.final_file, None);
        assert!(run.stdout.is_empty());
    }
}
