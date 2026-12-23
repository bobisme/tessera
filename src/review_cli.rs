//! Transactional review of a Git-backed source snapshot.
mod authority;
mod review_git;

use crate::ci_evidence::{self, EvidenceReport, Policy};
use authority::Authority;
use review_git::{Git, Tree};
use serde::Serialize;
use std::{
    fs,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    process::ExitCode,
};
use tessera::{
    modules::{native_evidence_source, semantic_diff, validate_review_packages},
    simulation::native::{self, Axis, Exploration, Verdict},
};

pub const USAGE: &str = "tessera review PATCH --ref refs/tessera/review/NAME --simulate [--package DIR] [--require-proof REPORT | --reuse-proof REPORT] [--attest AUTHOR.sig [--approve APPROVER.sig]]";

struct Options<'a> {
    patch: &'a str,
    reference: &'a str,
    package: &'a Path,
    proof: Policy<'a>,
    attest: Option<&'a str>,
    approve: Option<&'a str>,
}

impl<'a> Options<'a> {
    fn parse(args: &'a [String]) -> Result<Self, String> {
        let mut args = args.iter().map(String::as_str);
        let (mut patch, mut reference, mut package, mut proof, mut approve) =
            (None, None, None, None, None);
        let mut simulate = false;
        let mut attest = None;
        while let Some(arg) = args.next() {
            let value = |value: Option<&'a str>| {
                value
                    .filter(|v| !v.is_empty() && !v.starts_with('-'))
                    .ok_or_else(|| format!("expected a value after {arg}"))
            };
            match arg {
                "--ref" if reference.is_none() => reference = Some(value(args.next())?),
                "--package" if package.is_none() => package = Some(value(args.next())?),
                "--approve" if approve.is_none() => approve = Some(value(args.next())?),
                "--attest" if attest.is_none() => attest = Some(value(args.next())?),
                "--require-proof" if proof.is_none() => {
                    proof = Some(Policy::RequireReport(Path::new(value(args.next())?)));
                }
                "--reuse-proof" if proof.is_none() => {
                    proof = Some(Policy::ReuseReport(Path::new(value(args.next())?)));
                }
                "--simulate" if !simulate => simulate = true,
                arg if patch.is_none() && !arg.starts_with('-') => patch = Some(arg),
                _ => return Err(format!("usage: {USAGE}")),
            }
        }
        let (Some(patch), Some(reference), true) = (patch, reference, simulate) else {
            return Err(format!("usage: {USAGE}"));
        };
        if approve.is_some() && attest.is_none() {
            return Err("publication requires both --attest and --approve signatures".into());
        }
        if attest.is_some() && proof.is_some() {
            return Err("attested review requires locally checked proofs".into());
        }
        let package = Path::new(package.unwrap_or("."));
        if !package.components().all(|part| {
            matches!(
                part,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        }) || !reference.starts_with("refs/tessera/review/")
        {
            return Err(
                "expected a repository-relative package and a refs/tessera/review/ ref".into(),
            );
        }
        Ok(Self {
            patch,
            reference,
            package,
            proof: proof.unwrap_or(Policy::Prove),
            attest,
            approve,
        })
    }
}

#[derive(Serialize)]
struct Report<'a> {
    schema: &'static str,
    version: u8,
    reference: &'a str,
    base: &'a str,
    candidate_tree: &'a str,
    files: Vec<&'a Path>,
    semantic_diff: semantic_diff::Review,
    ci: EvidenceReport,
    simulations: Vec<Simulation>,
    policy_failures: Vec<&'static str>,
    assurance: Assurance,
    published: Option<String>,
}

#[derive(Serialize)]
struct Assurance {
    policy: Option<Authority>,
    policy_specification_changes: Vec<semantic_diff::SpecificationChange>,
    author_verified: bool,
    approval_verified: bool,
    review_id: String,
    signing: Option<Signing>,
}

#[derive(Serialize)]
struct Signing {
    author: String,
    approval: String,
}

#[derive(Serialize)]
struct Simulation {
    file: PathBuf,
    error: Option<String>,
    evidence: Option<native::Report>,
}

impl Simulation {
    fn run(file: &Path, root: &Path) -> Self {
        let two = NonZeroUsize::new(2).unwrap();
        let result = native::run_review_module(
            &root.join(file),
            Exploration {
                seeds: Axis::First(two),
                faults: Axis::First(two),
                schedules: Axis::First(two),
                ..Default::default()
            },
        );
        let (evidence, error) = match result {
            Ok(report) => (Some(report), None),
            Err(error) => (None, Some(error)),
        };
        Self {
            file: file.to_owned(),
            error,
            evidence,
        }
    }

    fn passed(&self) -> bool {
        self.evidence.as_ref().is_some_and(|report| {
            !report.cases.is_empty()
                && report.cases.iter().all(|case| {
                    !case.trials.is_empty()
                        && case
                            .trials
                            .iter()
                            .all(|trial| trial.outcome == Verdict::Passed)
                })
        })
    }
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args == ["--help"] {
        println!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    }
    let options = Options::parse(args)?;
    let git = Git::current()?;
    let package: PathBuf = options
        .package
        .components()
        .filter_map(|part| match part {
            std::path::Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    let base = git.tip(options.reference)?;
    let authority = Authority::load(&git, options.reference, &package)?;
    if options.attest.is_some() && authority.is_none() {
        return Err("no protected review policy is installed for the publication ref".into());
    }
    let patch = read(Path::new(options.patch))?;
    let tmp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let tmp_path = tmp
        .path()
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let scratch = git.scratch(&tmp_path.join("git"))?;
    let candidate = scratch.apply(&base, &patch)?;
    let old_tree = Tree::load(&scratch, &base)?;
    let new_tree = Tree::load(&scratch, &candidate)?;
    let before = tmp_path.join("before");
    let after = tmp_path.join("after");
    old_tree.materialize(&scratch, &before)?;
    new_tree.materialize(&scratch, &after)?;
    let old_root = before.join(&package);
    let new_root = after.join(&package);
    validate_review_packages(&before, &old_root)?;
    validate_review_packages(&after, &new_root)?;
    let source = new_root.join("src");
    let source = source.canonicalize().map_err(|error| error.to_string())?;
    let source = source
        .strip_prefix(&after)
        .map_err(|error| error.to_string())?;
    let files = old_tree.changed_sources(&new_tree, source)?;
    for file in &files {
        let load = |root: &Path, tree: &Tree| -> Result<String, String> {
            if !tree.contains(file) {
                return Ok(String::new());
            }
            String::from_utf8(read(&root.join(file))?)
                .map_err(|error| format!("{}: {error}", file.display()))
        };
        if native_evidence_source(&load(&before, &old_tree)?)
            != native_evidence_source(&load(&after, &new_tree)?)
        {
            return Err(format!(
                "{}: production patch changes native test or simulation declarations",
                file.display()
            ));
        }
    }
    let old = semantic_diff::load(&old_root)?;
    let new = semantic_diff::load(&new_root)?;
    for file in &files {
        let owned = |project: &tessera::modules::Project, checkout: &Path, tree: &Tree| {
            !tree.contains(file) || project.owns_source(&checkout.join(file))
        };
        if !owned(&old, &before, &old_tree) || !owned(&new, &after, &new_tree) {
            return Err(format!(
                "{}: source is not owned by the selected package",
                file.display()
            ));
        }
    }
    let semantic_diff = semantic_diff::compare(&old, &new)?;
    let mut policy_specification_changes = Vec::new();
    if let Some(authority) = &authority
        && authority.specification() != base
    {
        let pinned = tmp_path.join("specification");
        Tree::load(&scratch, authority.specification())?.materialize(&scratch, &pinned)?;
        let pinned_package = pinned.join(&package);
        validate_review_packages(&pinned, &pinned_package)?;
        policy_specification_changes =
            semantic_diff::specification_changes(&semantic_diff::load(&pinned_package)?, &new)?;
    }

    let prior_file = tmp_path.join("prior.json");
    let (prior_id, proof) = match options.proof {
        Policy::RequireReport(path) | Policy::ReuseReport(path) => {
            let bytes = read(path)?;
            fs::write(&prior_file, &bytes).map_err(|error| error.to_string())?;
            let proof = match options.proof {
                Policy::RequireReport(_) => Policy::RequireReport(&prior_file),
                _ => Policy::ReuseReport(&prior_file),
            };
            (Some(blake3::hash(&bytes).to_hex().to_string()), proof)
        }
        _ => (None, Policy::Prove),
    };
    let policy = proof.label();
    let ci = ci_evidence::evaluate(&new_root, 0, proof);
    let identity = serde_json::to_vec(&(
        env!("TESSERA_BUILD_ID"),
        git.identity(),
        options.reference,
        &base,
        &candidate,
        blake3::hash(&patch).to_hex().to_string(),
        package,
        &semantic_diff.before,
        &semantic_diff.after,
        policy,
        prior_id,
        ci.proof_scope(),
        authority.as_ref().map(|policy| &policy.commit),
    ))
    .map_err(|error| error.to_string())?;
    let review_id = blake3::Hasher::new_derive_key("Tessera source review attestation v2")
        .update(&identity)
        .finalize()
        .to_hex()
        .to_string();
    let signing = Signing {
        author: format!("tessera.source-review/v2 author {review_id}"),
        approval: format!("tessera.source-review/v2 approval {review_id}"),
    };
    let mut author_verified = false;
    let mut approval_verified = false;
    if let (Some(policy), Some(signature)) = (&authority, options.attest) {
        policy.attest(&signing.author, signature, false)?;
        author_verified = true;
        if let Some(signature) = options.approve {
            policy.attest(&signing.approval, signature, true)?;
            approval_verified = true;
        }
    }

    let mut simulations = Vec::new();
    for file in new.files.keys().filter(|file| new.owns_source(file)) {
        let text = fs::read_to_string(file).map_err(|error| error.to_string())?;
        if native::has_cases(&text) {
            let relative = file
                .strip_prefix(&after)
                .map_err(|error| error.to_string())?;
            simulations.push(Simulation::run(relative, &after));
        }
    }

    let mut policy_failures = Vec::new();
    if !semantic_diff.authority.is_empty() {
        policy_failures.push("package authority changed");
    }
    if !semantic_diff.specification_changes.is_empty() || !policy_specification_changes.is_empty() {
        policy_failures.push("protected specification changed");
    }
    if !ci.passed() {
        policy_failures.push("CI tests or required proof did not pass");
    }
    if simulations.is_empty() || simulations.iter().any(|result| !result.passed()) {
        policy_failures.push("simulation is missing, failed or inconclusive");
    }
    let passed = policy_failures.is_empty();
    let signable = passed && authority.is_some() && matches!(proof, Policy::Prove);
    let mut report = Report {
        schema: "tessera.source-review",
        version: 2,
        reference: options.reference,
        base: &base,
        candidate_tree: &candidate,
        files,
        semantic_diff,
        ci,
        simulations,
        assurance: Assurance {
            policy: authority,
            policy_specification_changes,
            author_verified,
            approval_verified,
            review_id,
            signing: signable.then_some(signing),
        },
        policy_failures,
        published: None,
    };
    if git.tip(options.reference)? != base {
        return Err("stale review: publication ref moved during validation".into());
    }
    if let Some(policy) = &report.assurance.policy
        && signable
        && approval_verified
    {
        report.published = Some(git.publish(
            &scratch,
            options.reference,
            &base,
            &candidate,
            (&policy.policy_ref, &policy.commit),
            &report.assurance.review_id,
        )?);
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
    );
    Ok(if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
