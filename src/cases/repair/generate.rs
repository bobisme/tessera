//! Propose single-token edits from the baseline's first checked failures.
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use serde::Serialize;

use crate::{
    ExecutionFailure, FailureClass, SourceSpan,
    source::{self, Kind},
};

use super::{
    Entry, FixtureEvidence, Report, SHRINK_ATTEMPTS, Sources, Verdict, check_evidence,
    collect_evidence, read_fixtures,
};

const CANDIDATE_LIMIT: usize = 12;

#[derive(Serialize)]
struct Edit {
    file: PathBuf,
    line: usize,
    start: usize,
    end: usize,
    before: String,
    replacement: String,
}

struct Proposal {
    offset: usize,
    edit: Edit,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Check {
    Checked { report: Box<Report> },
    Rejected { diagnostic: String },
}

#[derive(Serialize)]
struct Candidate {
    edit: Edit,
    cause: ExecutionFailure,
    check: Check,
}

impl Candidate {
    fn passed(&self) -> bool {
        matches!(&self.check, Check::Checked { report } if report.passed())
    }
}

#[derive(Serialize)]
pub struct GenerationReport {
    schema_version: u32,
    baseline_snapshot: String,
    reference_snapshot: String,
    verdict: Verdict,
    candidate_limit: usize,
    candidate_budget_exhausted: bool,
    shrink_attempt_limit: usize,
    evidence: Vec<FixtureEvidence>,
    candidates: Vec<Candidate>,
}

impl GenerationReport {
    pub fn passed(&self) -> bool {
        self.verdict == Verdict::Passed
    }
}

/// Generate proposals using only the loaded baseline source and checked
/// failure sites. The public reference is used as an execution oracle.
pub fn generate(
    baseline: &Path,
    reference: &Path,
    fixtures: &[u8],
) -> Result<GenerationReport, String> {
    let fixtures = read_fixtures(fixtures)?;
    let (baseline, sources) =
        Entry::load_with_sources(baseline, true).map_err(|error| format!("baseline: {error}"))?;
    let reference = Entry::load(reference).map_err(|error| format!("reference: {error}"))?;
    let evidence = collect_evidence(fixtures, &baseline, &reference);
    let mut seen = HashSet::new();
    let proposals = evidence
        .iter()
        .filter_map(|fixture| fixture.original.cause())
        .flat_map(|cause| {
            proposals(cause, &sources)
                .into_iter()
                .map(move |edit| (cause, edit))
        })
        .filter(|(_, proposal)| seen.insert(proposal.edit_key()))
        .take(CANDIDATE_LIMIT + 1)
        .collect::<Vec<_>>();
    let candidate_budget_exhausted = proposals.len() > CANDIDATE_LIMIT;
    let candidates: Vec<_> = proposals
        .into_iter()
        .take(CANDIDATE_LIMIT)
        .map(|(cause, proposal)| {
            let candidate = proposal.compile(&sources);
            let check = match candidate {
                Ok(entry) => Check::Checked {
                    report: Box::new(check_evidence(&baseline, &entry, &reference, &evidence)),
                },
                Err(diagnostic) => Check::Rejected { diagnostic },
            };
            Candidate {
                edit: proposal.edit,
                cause: cause.clone(),
                check,
            }
        })
        .collect();
    let verdict = if candidates.iter().any(Candidate::passed) {
        Verdict::Passed
    } else if candidates.iter().any(|candidate| match &candidate.check {
        Check::Checked { report } => report.verdict == Verdict::Failed,
        Check::Rejected { .. } => true,
    }) {
        Verdict::Failed
    } else {
        Verdict::Inconclusive
    };
    Ok(GenerationReport {
        schema_version: 1,
        baseline_snapshot: baseline.snapshot,
        reference_snapshot: reference.snapshot,
        verdict,
        candidate_limit: CANDIDATE_LIMIT,
        candidate_budget_exhausted,
        shrink_attempt_limit: SHRINK_ATTEMPTS,
        evidence,
        candidates,
    })
}

impl Proposal {
    fn edit_key(&self) -> (PathBuf, usize, String) {
        (
            self.edit.file.clone(),
            self.offset,
            self.edit.replacement.clone(),
        )
    }

    fn compile(&self, sources: &Sources) -> Result<Entry, String> {
        let mut overlays = sources.overlays.clone();
        let text = overlays
            .get_mut(&self.edit.file)
            .expect("proposal uses a captured source");
        text.replace_range(
            self.offset..self.offset + self.edit.before.len(),
            &self.edit.replacement,
        );
        let snapshot = Sources::new(sources.workspace.clone(), overlays);
        snapshot.compile(false).map(|(entry, _)| entry)
    }
}

fn proposals(cause: &ExecutionFailure, sources: &Sources) -> Vec<Proposal> {
    // Only alter the selected package (or the standalone file), even when
    // the failure points into a resolved dependency.
    cause
        .declaration
        .iter()
        .chain(cause.call.iter())
        .filter_map(|span| {
            let file = span.file.as_ref()?;
            if !sources.editable.contains(file) {
                return None;
            }
            Some(edits_at(
                file,
                sources.overlays.get(file)?,
                span,
                cause.class,
            ))
        })
        .flatten()
        .take(CANDIDATE_LIMIT + 1)
        .collect()
}

fn edits_at(file: &Path, text: &str, span: &SourceSpan, class: FailureClass) -> Vec<Proposal> {
    let tokens = source::scan(text).tokens;
    let tokens = tokens
        .iter()
        .filter(|token| token.line + 1 == span.line)
        .collect::<Vec<_>>();
    let covered = |token: &source::Token| (span.start..span.end).contains(&token.column);
    let spelling = |token: &source::Token| &text[token.span.clone()];
    let mut proposals = Vec::new();
    for (i, &token) in tokens.iter().enumerate() {
        if !covered(token) {
            continue;
        }
        let tail = &tokens[i + 1..];
        let mut targets = vec![token];
        match (spelling(token), tail) {
            ("take" | "drop", [count, ..]) if count.kind == Kind::Number && !covered(count) => {
                targets.push(count);
            }
            ("take" | "drop", [open, count, close, ..])
                if spelling(open) == "("
                    && spelling(close) == ")"
                    && count.kind == Kind::Number
                    && !covered(count) =>
            {
                targets.push(count);
            }
            ("quotient" | "remainder", [open, a, comma, b, close, ..])
                if spelling(open) == "(" && spelling(comma) == "," && spelling(close) == ")" =>
            {
                // Only simple positional arguments, never a nested expression.
                targets.extend(
                    [*a, *b]
                        .into_iter()
                        .filter(|arg| arg.kind == Kind::Number && !covered(arg)),
                );
            }
            _ => {}
        }
        for target in targets {
            let before = spelling(target);
            let replacements = match target.kind {
                Kind::Number => neighboring_integers(before),
                Kind::Symbol | Kind::Name if class == FailureClass::Arithmetic => {
                    operators(before).iter().map(|op| (*op).into()).collect()
                }
                _ => Vec::new(),
            };
            for replacement in replacements {
                proposals.push(Proposal {
                    offset: target.span.start,
                    edit: Edit {
                        file: file.into(),
                        line: span.line,
                        start: target.column,
                        end: target.column + before.len(),
                        before: before.into(),
                        replacement,
                    },
                });
                if proposals.len() > CANDIDATE_LIMIT {
                    return proposals;
                }
            }
        }
    }
    proposals
}

fn neighboring_integers(literal: &str) -> Vec<String> {
    if !literal.bytes().all(|byte| byte.is_ascii_digit()) {
        return Vec::new();
    }
    literal
        .parse::<i64>()
        .ok()
        .into_iter()
        .flat_map(|value| [value.checked_sub(1), value.checked_add(1)])
        .flatten()
        .filter(|&value| value >= 0)
        .map(|value| value.to_string())
        .collect()
}

fn operators(operator: &str) -> &[&str] {
    match operator {
        "+" => &["-", "×"],
        "-" => &["+", "×"],
        "×" | "*" => &["+", "-"],
        "/" | "÷" => &["×", "+", "-"],
        "quotient" => &["remainder"],
        "remainder" => &["quotient"],
        _ => &[],
    }
}
