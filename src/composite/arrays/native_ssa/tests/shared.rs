//! One function for equal forward kernels, against a function for each step.
use super::*;
use std::path::{Path, PathBuf};

/// A function without its name and places. Failure sites are numbered by their
/// first use, and each has its meaning beside it.
fn anonymous(
    module: &ssa::Module,
    id: ssa::FunctionId,
) -> (String, Vec<(ssa::SiteId, ssa::FailureSite)>) {
    let mut function = module.functions[id.0].clone();
    function.name.clear();
    let mut sites: Vec<(ssa::SiteId, ssa::FailureSite)> = vec![];
    for block in &mut function.body.as_mut().unwrap().blocks {
        block.metadata.origin = None;
        for instruction in &mut block.instructions {
            instruction.metadata.origin = None;
        }
        let exit = block.exit.as_mut().unwrap();
        exit.metadata.origin = None;
        if let ssa::Terminator::Fail { site, .. } | ssa::Terminator::FailLanes { site, .. } =
            &mut exit.term
        {
            let at = sites
                .iter()
                .position(|(old, _)| old == site)
                .unwrap_or_else(|| {
                    let mut meaning = module.failure_sites[site.0].clone();
                    meaning.origin = None;
                    sites.push((*site, meaning));
                    sites.len() - 1
                });
            *site = ssa::SiteId(at);
        }
    }
    // Values and blocks carry the number of their function. A forward kernel
    // names no other one.
    let text = format!("{function:?}").replace(&format!("{id:?}"), "own");
    assert!(!text.contains("FunctionId"));
    (text, sites)
}

/// Every forward stage: its step, its function and the sites it lists.
fn stages(entry: &NativeArray<'_>) -> Vec<(usize, ssa::FunctionId, Vec<ssa::SiteId>)> {
    let mut all = vec![];
    let run = |index, stage: &Stage| {
        let sites = stage.sites;
        let listed = [sites.arithmetic, sites.accumulation, sites.bounds];
        (
            index,
            stage.function,
            listed.into_iter().flatten().collect(),
        )
    };
    for (index, step) in entry.steps.iter().enumerate() {
        match step {
            StepAction::Run(stage) => all.push(run(index, stage)),
            StepAction::Layout(stage) if stage.own.is_some() => {
                let sites = stage.failures.iter().map(|(site, _)| *site);
                let sites = sites.chain(stage.bounds.iter().copied()).collect();
                all.push((index, stage.function, sites));
            }
            StepAction::Each(each) => {
                for stage in each.lifted.iter().flat_map(|lifted| &lifted.stages) {
                    if let StepAction::Run(stage) = stage {
                        all.push(run(index, stage));
                    }
                }
            }
            _ => {}
        }
    }
    all
}

/// Lower a program both ways, compare every step, and return the numbers of
/// forward stages, functions used, and distinct functions.
fn both(name: &str, program: &Program, linked: Option<&Linked>) -> Option<[usize; 3]> {
    let entry = match program.native_array(linked) {
        Ok(entry) => entry,
        // Outside the native subset. Any other error is a wrong kernel.
        Err(error) if error.class == FailureClass::UnsupportedTarget => return None,
        Err(error) => panic!("{name}: {error}"),
    };
    super::super::shared::EXPAND.set(true);
    let expanded = program.native_array(linked);
    super::super::shared::EXPAND.set(false);
    let expanded = expanded.unwrap_or_else(|error| panic!("{name}: {error}"));
    let (shared, own) = (stages(&entry), stages(&expanded));
    assert_eq!(shared.len(), own.len(), "{name}");
    let mut used = std::collections::BTreeSet::new();
    let mut distinct = std::collections::BTreeSet::new();
    for ((index, function, sites), (step, copy, copied)) in shared.iter().zip(&own) {
        assert_eq!(index, step, "{name}");
        let (body, meaning) = anonymous(&entry.module, *function);
        let (expected, expected_meaning) = anonymous(&expanded.module, *copy);
        assert_eq!(body, expected, "{name}: step {}", index + 1);
        assert_eq!(
            entry.storage.get(function),
            expanded.storage.get(copy),
            "{name}"
        );
        // Each listed site stands for the same failure of the body.
        let place = |all: &[(ssa::SiteId, ssa::FailureSite)], listed: &[ssa::SiteId]| {
            listed
                .iter()
                .map(|site| {
                    all.iter()
                        .find(|(old, _)| old == site)
                        .map(|(_, meaning)| meaning.clone())
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            place(&meaning, sites),
            place(&expected_meaning, copied),
            "{name}: step {}",
            index + 1
        );
        let position = |all: &[(ssa::SiteId, ssa::FailureSite)], listed: &[ssa::SiteId]| {
            listed
                .iter()
                .map(|site| all.iter().position(|(old, _)| old == site))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            position(&meaning, sites),
            position(&expected_meaning, copied),
            "{name}: step {}",
            index + 1
        );
        used.insert(*function);
        distinct.insert(expected);
    }
    // Without equal kernels, nothing at all may change.
    if used.len() == shared.len() {
        assert_eq!(entry.module, expanded.module, "{name}");
    }
    Some([shared.len(), used.len(), distinct.len()])
}

fn sources(directory: &Path, all: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, all);
        } else if path.extension().is_some_and(|name| name == "tes") {
            all.push(path);
        }
    }
}

#[test]
fn every_step_uses_the_body_that_its_own_lowering_gives() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![];
    for directory in [
        "examples",
        "tests/fixtures",
        "performance/native-ir/fixtures",
    ] {
        sources(&root.join(directory), &mut files);
    }
    files.sort();
    let mut programs = 0;
    let mut sharing = 0;
    let mut stacked = false;
    for file in files {
        // Some fixtures are refused, or need a package around them.
        let Some(linked) = crate::modules::Project::load(&file)
            .ok()
            .and_then(|project| project.link().ok())
        else {
            continue;
        };
        let Ok(program) = linked.composite_program() else {
            continue;
        };
        if program.scalars.is_some() {
            continue;
        }
        let name = file.strip_prefix(root).unwrap().display().to_string();
        let Some([steps, used, distinct]) = both(&name, &program, Some(&linked)) else {
            continue;
        };
        println!("{name}: {steps} stages, {used} functions, {distinct} distinct");
        programs += 1;
        sharing += usize::from(used < steps);
        if name == "tests/fixtures/attention/stacked.tes" {
            assert!(steps > 100 && used < 20, "{name}: {steps} and {used}");
            stacked = true;
        }
    }
    assert!(programs >= 60 && sharing >= 10, "{programs} and {sharing}");
    assert!(stacked, "the largest program is not among them");
}

/// Two uses that differ in one thing, and whether they share a kernel.
#[test]
fn steps_share_a_kernel_only_if_its_lowering_reads_the_same() {
    for (inputs, body, functions) in [
        ("Matrix F64 n n", "(x → softmax 1) → softmax 1", 1),
        ("Matrix F64 n n", "(x → softmax 1) → softmax 0", 2),
        ("Matrix F64 n n", "(x → softmax 1) → layerNorm 1", 2),
        // A tied operand is one argument.
        (
            "Matrix F64 n n",
            "einsum[ij,ij→ij](einsum[ij,ij→ij](x,x),x)",
            2,
        ),
        // The sum has a kernel too.
        (
            "Matrix F64 n n",
            "einsum[ij,ij→ij](einsum[ij,ij→ij](x,x + 1),x)",
            3,
        ),
        (
            "Matrix F64 n n",
            "einsum[ij,ij→ij](einsum[ij,ji→ij](x,x + 1),x)",
            4,
        ),
        ("Matrix F64 n n", "(x + x) + x", 1),
        ("Matrix F64 n n", "(x + x) × x", 2),
        ("Matrix F64 n n", "(x + 1) + x", 3),
        ("Matrix Int n n", "(x @ x) @ x", 1),
        // The sum of a scalar takes no buffer.
        ("Matrix F64 n n", "x × (sum (einsum[ij→](x))) + (sum x)", 5),
    ] {
        let source = format!(
            "f : {inputs} → {}\nf(x) ← {body}\n",
            inputs.replace("n n", "_ _")
        );
        let program = Program::parse(&source).unwrap_or_else(|error| panic!("{source}: {error}"));
        let [_, used, _] = both(&source, &program, None).unwrap();
        assert_eq!(used, functions, "{source}");
    }
}

#[test]
fn a_failure_names_the_step_that_used_the_kernel() {
    // Both sums use one kernel. The lane and the step decide what is reported.
    let source = "f : Matrix Int m n → Matrix Int m n\nf(x) ←\n  a ← x + 1\n  b ← a × 2\n  b + 5\n";
    let program = Program::parse(source).unwrap();
    let entry = program.native_array(None).unwrap();
    let max = i64::MAX;
    // The last case would fail in the last step at an earlier lane.
    for (cells, line, lane) in [
        (&[1, max][..], 3, 1),
        (&[1, 2, max / 2], 4, 2),
        (&[max / 2 - 1, 0], 5, 0),
        (&[max / 2 - 1, 0, max], 3, 2),
    ] {
        let dims = format!("m=1,n={}", cells.len());
        let error = ranked(source, cells, &dims, Constant::I64).0.unwrap_err();
        let error = error.to_string();
        assert!(error.starts_with(&format!("line {line}:")), "{error}");
        assert!(error.ends_with(&format!("index {lane}")), "{error}");
    }
    let [first, _, last] = stages(&entry)
        .into_iter()
        .filter(|(_, _, sites)| sites.len() == 2)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_eq!(first.1, last.1);
}

/// The check that runs on every build refuses a step whose kernel is not what
/// its own roles imply, and one that lists failure sites of another kernel.
#[test]
fn a_step_with_the_wrong_kernel_is_refused() {
    let source = "f : Matrix F64 n n × Vec F64 n → Matrix F64 n n\n\
                  f(x,y) ← (((x + y) → softmax 1) → layerNorm 1) @ x\n";
    let program = Program::parse(source).unwrap();
    let fresh = || program.native_array(None).unwrap();
    let refused = |entry: NativeArray<'_>, half: &str| {
        let error = entry.check_kernels().unwrap_err().to_string();
        assert!(error.contains(half), "{half}: {error}");
    };
    let find = |entry: &NativeArray<'_>, plain: bool| {
        let kind = |step: &StepAction| match step {
            StepAction::Run(_) => plain,
            StepAction::Layout(_) => !plain,
            _ => false,
        };
        let mut found = (0..entry.steps.len()).filter(|&at| kind(&entry.steps[at]));
        [found.next().unwrap(), found.next().unwrap()]
    };
    let plain = |entry: &mut NativeArray<'_>, at: usize, change: &dyn Fn(&mut Stage)| {
        let StepAction::Run(stage) = &mut entry.steps[at] else {
            unreachable!()
        };
        change(stage);
    };
    let layout =
        |entry: &mut NativeArray<'_>, at: usize, change: &dyn Fn(&mut layouts::LayoutStage)| {
            let StepAction::Layout(stage) = &mut entry.steps[at] else {
                unreachable!()
            };
            change(stage);
        };
    let entry = fresh();
    entry.check_kernels().unwrap();
    let [sum, softmax] = [find(&entry, true)[0], find(&entry, false)[0]];
    let norm = find(&entry, false)[1];
    let function = |at: usize| match &entry.steps[at] {
        StepAction::Run(stage) => stage.function,
        StepAction::Layout(stage) => stage.function,
        _ => unreachable!(),
    };
    let half = "signature or contract";
    // A function with other parameters.
    let product = find(&entry, true)[1];
    let mut entry = fresh();
    plain(&mut entry, sum, &|stage| stage.function = function(product));
    refused(entry, half);
    let mut entry = fresh();
    plain(&mut entry, sum, &|stage| stage.function = function(softmax));
    refused(entry, half);
    let mut entry = fresh();
    layout(&mut entry, softmax, &|stage| stage.function = function(sum));
    refused(entry, half);
    // The right parameters, but one is written that the step only lends.
    let mut entry = fresh();
    layout(&mut entry, softmax, &|stage| {
        let (_, contract) = stage.own.as_mut().unwrap();
        contract.params[0] = ssa::storage::Param::Write;
    });
    refused(entry, half);
    // `softmax` and `layerNorm` take the same arguments, so only the sites
    // tell their functions apart.
    let half = "failure sites";
    let mut entry = fresh();
    layout(&mut entry, softmax, &|stage| {
        stage.function = function(norm)
    });
    refused(entry, half);
    // A site that the function returns is missing.
    let mut entry = fresh();
    layout(&mut entry, softmax, &|stage| stage.bounds.clear());
    refused(entry, half);
    let mut entry = fresh();
    plain(&mut entry, sum, &|stage| stage.sites.arithmetic = None);
    refused(entry, half);
    // One that another function returns is listed as well.
    let mut entry = fresh();
    let StepAction::Layout(stage) = &entry.steps[norm] else {
        unreachable!()
    };
    let foreign = stage.bounds[0];
    layout(&mut entry, softmax, &|stage| stage.bounds.push(foreign));
    refused(entry, half);
    let mut entry = fresh();
    plain(&mut entry, sum, &|stage| {
        stage.sites.accumulation = Some(foreign);
    });
    refused(entry, half);
}
