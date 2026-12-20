//! Bounded semantic coverage for Tessera's built-in, pure data conversions.
use crate::{ExecutionFailure, FailureClass, composite::Program};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod generate;
mod oracle;
use generate::Recipe;
use oracle::{Feature, bytes_expected, text_expected};

pub const MAX_DRAWS: u32 = 4096;
pub const MAX_ARTIFACT_BYTES: usize = 512 * 1024;
const MAX_ITEMS: usize = 32;
const SHRINK_CHECKS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Version {
    #[serde(rename = "local-roundtrip/1")]
    V1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Input {
    Bytes(Vec<u8>),
    Text(Vec<char>),
    Json(JsonExample),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum JsonExample {
    EscapedText,
    WrongOuterType,
    MissingArgument,
    WrongByteType,
    ByteAboveRange,
    NegativeByte,
    FractionalByte,
    IsolatedSurrogate,
    TrailingData,
}

impl JsonExample {
    const ALL: [Self; 9] = [
        Self::EscapedText,
        Self::WrongOuterType,
        Self::MissingArgument,
        Self::WrongByteType,
        Self::ByteAboveRange,
        Self::NegativeByte,
        Self::FractionalByte,
        Self::IsolatedSurrogate,
        Self::TrailingData,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Check {
    BytesDecode,
    Utf8ErrorOffset,
    TextRoundTrip,
    JsonText,
    JsonPrecondition,
}

// Group by the check, expected semantic feature, and observed result category.
// Offsets, values and diagnostic text are deliberately not identities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Failure {
    check: Check,
    feature: Feature,
    observed_failure: Option<FailureClass>,
}

struct Driver {
    bytes: Program,
    text: Program,
}

impl Driver {
    fn new() -> Result<Self, String> {
        let parse = |source| Program::parse(source).map_err(|_| "cannot compile round-trip check");
        Ok(Self {
            bytes: parse(concat!(
                "f : Bytes → ⟨decoded: Result String Utf8Error ∥ encoded: Bytes⟩\n",
                "f(b) ←\n",
                "  decoded ← decodeUtf8 b\n",
                "  ⟨decoded: decoded ∥ encoded: encodeUtf8(utf8Or(\"\", decoded))⟩",
            ))?,
            text: parse(concat!(
                "f : String → ⟨bytes: Bytes ∥ decoded: Result String Utf8Error ∥ runes: String⟩\n",
                "f(s) ←\n",
                "  bytes ← encodeUtf8 s\n",
                "  ⟨bytes: bytes ∥ decoded: decodeUtf8(bytes) ∥ runes: fromRunes(toRunes(s))⟩",
            ))?,
        })
    }

    fn evaluate(&self, input: &Input) -> (BTreeSet<Feature>, Option<Failure>) {
        let (program, raw, wanted, check, features) = match input {
            Input::Bytes(bytes) => {
                let (wanted, features) = bytes_expected(bytes);
                let check = if wanted.is_ok() {
                    Check::BytesDecode
                } else {
                    Check::Utf8ErrorOffset
                };
                let wanted = match wanted {
                    Ok(text) => format!("⟨decoded: Ok({text:?}), encoded: {bytes:?}⟩"),
                    Err(offset) => {
                        format!("⟨decoded: Err(Utf8Error(byteOffset: {offset})), encoded: []⟩")
                    }
                };
                (
                    &self.bytes,
                    serde_json::json!([bytes]).to_string(),
                    Some(wanted),
                    check,
                    features,
                )
            }
            Input::Text(chars) => (
                &self.text,
                serde_json::json!([chars.iter().collect::<String>()]).to_string(),
                Some(text_expected(chars)),
                Check::TextRoundTrip,
                oracle::text_features(chars),
            ),
            Input::Json(example) => {
                let (raw, feature) = oracle::json_example(*example);
                let (program, wanted, check) = match example {
                    JsonExample::EscapedText => (
                        &self.text,
                        Some(text_expected(&['\0', '\n', '"', '\\', 'λ', '🙂'])),
                        Check::JsonText,
                    ),
                    JsonExample::IsolatedSurrogate => (&self.text, None, Check::JsonPrecondition),
                    _ => (&self.bytes, None, Check::JsonPrecondition),
                };
                (
                    program,
                    raw.into(),
                    wanted,
                    check,
                    BTreeSet::from([feature]),
                )
            }
        };
        let observed = program.run_scalars(&raw, false);
        let matches = match (&observed, wanted) {
            (Ok((value, warnings)), Some(wanted)) => value == &wanted && warnings.is_empty(),
            (Err(error), None) => input_precondition(error),
            _ => false,
        };
        let failure = (!matches).then(|| Failure {
            check,
            feature: if check == Check::TextRoundTrip {
                Feature::TextRoundTrip
            } else {
                // For decoding errors the final feature is the rejected sequence.
                *features.last().expect("every case has a feature")
            },
            observed_failure: observed.err().map(|error| error.class),
        });
        (features, failure)
    }
}

fn input_precondition(error: &ExecutionFailure) -> bool {
    error.class == FailureClass::Precondition && error.operation.as_deref() == Some("input")
}

#[derive(Serialize)]
pub struct Report {
    version: Version,
    draws: u32,
    passed: u32,
    mismatches: u32,
    unreproduced: u32,
    coverage: BTreeMap<Feature, u32>,
    retained: usize,
    distinct_failures: usize,
}

impl Report {
    pub fn passed(&self) -> bool {
        self.mismatches == 0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Classification {
    #[serde(rename = "private")]
    Private,
    #[serde(rename = "reviewed_public")]
    ReviewedPublic,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Campaign {
    version: Version,
    classification: Classification,
    seed: u64,
    draws: u32,
    cases: Vec<Retained>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Retained {
    recipe: Recipe,
    original: Input,
    minimized: Option<Input>,
    failure: Option<Failure>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Regression {
    version: Version,
    classification: Classification,
    input: Input,
}

pub fn run(seed: u64, draws: u32) -> Result<(Report, Campaign), String> {
    if !(1..=MAX_DRAWS).contains(&draws) {
        return Err(format!("draw count must be in 1..={MAX_DRAWS}"));
    }
    let driver = Driver::new()?;
    Ok(campaign(seed, draws, |input| driver.evaluate(input)))
}

fn campaign(
    seed: u64,
    draws: u32,
    mut evaluate: impl FnMut(&Input) -> (BTreeSet<Feature>, Option<Failure>),
) -> (Report, Campaign) {
    let mut report = Report {
        version: Version::V1,
        draws,
        passed: 0,
        mismatches: 0,
        unreproduced: 0,
        coverage: Feature::ALL
            .into_iter()
            .map(|feature| (feature, 0))
            .collect(),
        retained: 0,
        distinct_failures: 0,
    };
    let mut cases = Vec::new();
    let mut parents = BTreeMap::new();
    let mut failures = BTreeSet::new();
    for draw in 0..draws {
        let recipe = generate::choose(draw, &parents, &report.coverage);
        let input = recipe.input(seed);
        let (features, failure) = evaluate(&input);
        if let Some(failure) = failure {
            report.mismatches += 1;
            let mut same_failure = |input: &Input| evaluate(input).1 == Some(failure);
            let minimized = shrink(&input, &mut same_failure);
            if !(same_failure(&input) && same_failure(&minimized)) {
                report.unreproduced += 1;
            } else if failures.insert(failure) {
                cases.push(Retained {
                    recipe,
                    original: input,
                    minimized: Some(minimized),
                    failure: Some(failure),
                });
            }
            continue;
        }
        report.passed += 1;
        let mut novel = false;
        for feature in features {
            let count = report.coverage.entry(feature).or_default();
            if *count == 0 {
                parents.insert(feature, recipe.clone());
                novel = true;
            }
            *count += 1;
        }
        if novel {
            cases.push(Retained {
                recipe,
                original: input,
                minimized: None,
                failure: None,
            });
        }
    }
    report.retained = cases.len();
    report.distinct_failures = failures.len();
    let saved = Campaign {
        version: Version::V1,
        classification: Classification::Private,
        seed,
        draws,
        cases,
    };
    (report, saved)
}

fn shrink(input: &Input, mut preserves_failure: impl FnMut(&Input) -> bool) -> Input {
    fn delete<T: Clone>(
        mut items: Vec<T>,
        create: impl Fn(Vec<T>) -> Input,
        preserves: &mut impl FnMut(&Input) -> bool,
    ) -> Input {
        let mut checks = 0;
        let mut width = items.len();
        while width > 0 {
            let mut start = 0;
            while start + width <= items.len() {
                if checks == SHRINK_CHECKS {
                    return create(items);
                }
                checks += 1;
                let mut candidate = items.clone();
                candidate.drain(start..start + width);
                if preserves(&create(candidate.clone())) {
                    items = candidate;
                } else {
                    start += 1;
                }
            }
            width /= 2;
        }
        create(items)
    }
    match input {
        Input::Bytes(bytes) => delete(bytes.clone(), Input::Bytes, &mut preserves_failure),
        Input::Text(chars) => delete(chars.clone(), Input::Text, &mut preserves_failure),
        Input::Json(_) => input.clone(),
    }
}

impl Campaign {
    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        let campaign: Self = decode(bytes)?;
        if campaign.classification != Classification::Private
            || !(1..=MAX_DRAWS).contains(&campaign.draws)
            || campaign.cases.len() > campaign.draws as usize
        {
            return Err("invalid private round-trip campaign".into());
        }
        let mut last = None;
        for case in &campaign.cases {
            let draw = case.recipe.validate(campaign.draws)?;
            if last.is_some_and(|last| last >= draw)
                || case.original != case.recipe.input(campaign.seed)
                || case.failure.is_some() != case.minimized.is_some()
                || case
                    .minimized
                    .as_ref()
                    .is_some_and(|input| !is_reduction(&case.original, input))
            {
                return Err("invalid retained round-trip case".into());
            }
            last = Some(draw);
        }
        Ok(campaign)
    }

    pub fn to_json(&self) -> Result<Vec<u8>, String> {
        encode(self)
    }

    pub fn replay(&self, index: usize) -> Result<(), String> {
        let case = self.cases.get(index).ok_or("no such retained case index")?;
        let driver = Driver::new()?;
        let reproduces = |input| driver.evaluate(input).1 == case.failure;
        if !reproduces(&case.original)
            || case
                .minimized
                .as_ref()
                .is_some_and(|input| !reproduces(input))
        {
            return Err("retained case no longer reproduces its recorded outcome".into());
        }
        Ok(())
    }

    /// The caller must obtain human privacy review before publishing this file.
    /// Only a generated input or its verified deletion reduction can be promoted.
    pub fn reviewed_case(&self, index: usize) -> Result<Regression, String> {
        let case = self.cases.get(index).ok_or("no such retained case index")?;
        Ok(Regression {
            version: Version::V1,
            classification: Classification::ReviewedPublic,
            input: case
                .minimized
                .clone()
                .unwrap_or_else(|| case.original.clone()),
        })
    }
}

fn is_reduction(original: &Input, reduced: &Input) -> bool {
    fn subsequence<T: PartialEq>(original: &[T], reduced: &[T]) -> bool {
        let mut items = original.iter();
        reduced.iter().all(|item| items.any(|next| next == item))
    }
    match (original, reduced) {
        (Input::Bytes(a), Input::Bytes(b)) => subsequence(a, b),
        (Input::Text(a), Input::Text(b)) => subsequence(a, b),
        _ => original == reduced,
    }
}

impl Regression {
    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        let regression: Self = decode(bytes)?;
        let bounded = match &regression.input {
            Input::Bytes(items) => items.len() <= MAX_ITEMS,
            Input::Text(items) => items.len() <= MAX_ITEMS,
            Input::Json(_) => true,
        };
        if !bounded || regression.classification != Classification::ReviewedPublic {
            return Err("invalid reviewed round-trip regression".into());
        }
        Ok(regression)
    }

    pub fn to_json(&self) -> Result<Vec<u8>, String> {
        encode(self)
    }

    pub fn check(&self) -> Result<(), String> {
        if Driver::new()?.evaluate(&self.input).1.is_some() {
            return Err("reviewed regression disagrees with its oracle".into());
        }
        Ok(())
    }
}

fn decode<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, String> {
    if bytes.len() > MAX_ARTIFACT_BYTES {
        return Err("round-trip artifact exceeds byte budget".into());
    }
    serde_json::from_slice(bytes).map_err(|_| "invalid round-trip artifact schema".into())
}

fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, String> {
    let mut bytes =
        serde_json::to_vec_pretty(value).map_err(|_| "cannot encode round-trip artifact")?;
    bytes.push(b'\n');
    if bytes.len() > MAX_ARTIFACT_BYTES {
        return Err("round-trip artifact exceeds byte budget".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_runs_cover_the_generated_text_shapes_and_repeat() {
        let (report, cases) = run(71, 1024).unwrap();
        assert!(report.passed());
        assert_eq!(report.coverage.len(), Feature::ALL.len());
        assert!(report.coverage.values().all(|&count| count > 0));
        assert!(report.retained < report.draws as usize);
        let (repeat, repeat_cases) = run(71, 1024).unwrap();
        assert_eq!(encode(&report).unwrap(), encode(&repeat).unwrap());
        assert_eq!(cases.to_json().unwrap(), repeat_cases.to_json().unwrap());

        let guided = generate::choose(
            23,
            &BTreeMap::from([
                (
                    Feature::OneByte,
                    generate::choose(1, &BTreeMap::new(), &BTreeMap::new()),
                ),
                (
                    Feature::TwoBytes,
                    generate::choose(2, &BTreeMap::new(), &BTreeMap::new()),
                ),
            ]),
            &BTreeMap::from([(Feature::OneByte, 4), (Feature::TwoBytes, 1)]),
        );
        assert_eq!(
            serde_json::to_value(&guided).unwrap(),
            serde_json::json!([2, 23])
        );
        let fresh = generate::choose(21, &BTreeMap::new(), &BTreeMap::new());
        assert_ne!(fresh.input(71), fresh.input(72));
    }

    #[test]
    fn oracle_decodes_exact_scalars_and_locates_the_first_bad_sequence() {
        assert_eq!(
            bytes_expected(&[0, 0xc2, 0x80, 0xef, 0xbf, 0xbf, 0xf4, 0x8f, 0xbf, 0xbf]).0,
            Ok("\0\u{80}\u{ffff}\u{10ffff}".into())
        );
        for (bytes, expected) in [
            (&[0xce, 0xbb, 0xf0, 0x90][..], Feature::TruncatedSequence),
            (
                &[0xce, 0xbb, 0xe0, 0x9f, 0xbf][..],
                Feature::OverlongEncoding,
            ),
            (
                &[0xce, 0xbb, 0xed, 0xa0, 0x80][..],
                Feature::SurrogateEncoding,
            ),
            (
                &[0xce, 0xbb, 0xf4, 0x90, 0x80, 0x80][..],
                Feature::AboveUnicodeRange,
            ),
        ] {
            assert_eq!(
                bytes_expected(bytes),
                (
                    Err(2),
                    BTreeSet::from([Feature::TwoBytes, Feature::ErrorAfterPrefix, expected])
                )
            );
        }
    }

    #[test]
    fn only_reproduced_failures_are_retained_and_reduced_before_deduplication() {
        let failure = Failure {
            check: Check::BytesDecode,
            feature: Feature::OneByte,
            observed_failure: None,
        };
        let mut first = true;
        let (report, cases) = campaign(0, 4, |input| {
            let Input::Bytes(bytes) = input else {
                panic!("fixed byte cases")
            };
            let fails = match bytes.as_slice() {
                [] => std::mem::take(&mut first),
                _ => true,
            };
            (BTreeSet::new(), fails.then_some(failure))
        });
        assert_eq!(report.mismatches, 4);
        assert_eq!(report.unreproduced, 1);
        assert_eq!(report.distinct_failures, 1);
        assert_eq!(cases.cases[0].minimized, Some(Input::Bytes(vec![0x7f])));
        let raw = cases.to_json().unwrap();
        let valid = Campaign::from_json(&raw).unwrap();
        assert!(valid.replay(0).is_err());
        assert_eq!(
            valid.reviewed_case(0).unwrap().input,
            Input::Bytes(vec![0x7f])
        );

        let mut forged: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        forged["cases"][0]["minimized"] = serde_json::json!({"bytes": [42]});
        assert!(Campaign::from_json(&serde_json::to_vec(&forged).unwrap()).is_err());
    }
}
