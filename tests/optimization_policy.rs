use std::{
    io::Write,
    process::{Command, Output, Stdio},
};
use tessera::{
    FailureClass,
    modules::{
        Capability, EffectBindings, EffectGrants, EffectProvider, FlowPolicy, Project,
        ProviderError,
    },
};

const FIXTURE: &str = "tests/fixtures/strict-optimization.tes";

#[derive(Default, Debug, PartialEq)]
struct Provider {
    events: Vec<String>,
    steps: usize,
    source_steps: bool,
}

impl EffectProvider for Provider {
    fn supports(&self, capability: Capability) -> bool {
        matches!(capability, Capability::Stdout | Capability::ReadText)
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.events.push(format!("print:{text}"));
        Ok(())
    }

    fn read_text(&mut self, path: &str) -> Result<String, ProviderError> {
        self.events.push(format!("read:{path}"));
        Ok("fixture-private-value".into())
    }

    fn before_step(&mut self) -> Result<(), tessera::ExecutionFailure> {
        self.steps += 1;
        Ok(())
    }

    fn requires_source_steps(&self) -> bool {
        self.source_steps
    }
}

#[test]
fn workers_and_speculation_preserve_effects_grants_and_first_failure() {
    let linked = Project::load(FIXTURE).unwrap().link().unwrap();
    let plan = linked.scalar_plan().unwrap();
    let mut strict = linked.scalar_plan().unwrap();
    strict.require_verified_optimizations();
    let baseline = plan.explain();
    assert!(baseline.contains("folded if to 42"));
    assert!(baseline.contains("CPU workers, ordered outcomes"));

    let allowed = EffectGrants::default().stdout();
    let denied = EffectGrants::default();
    for (input, events) in [
        ("[[1,2]]", &["print:before", "print:after"][..]),
        ("[[1,9223372036854775807,-1,4]]", &["print:before"][..]),
    ] {
        let mut reference = Provider::default();
        let mut bindings = EffectBindings::new(&mut reference, &allowed, &allowed, &allowed);
        let expected = plan.reference(input, false, &mut bindings);
        if events.len() == 1 {
            let failure = expected.as_ref().unwrap_err();
            assert_eq!(failure.class, FailureClass::Arithmetic);
            assert_eq!(failure.operation.as_deref(), Some("add"));
            assert_eq!(failure.declaration.as_ref().unwrap().line, 5);
        } else {
            assert_eq!(expected.as_ref().unwrap().0, "⟨result: [43, 44]⟩");
        }
        assert_eq!(reference.events, events);
        for (plan, source_steps, expect_source) in [
            (&plan, false, false),
            (&plan, true, true),
            (&strict, false, true),
        ] {
            let mut provider = Provider {
                source_steps,
                ..Default::default()
            };
            let mut bindings = EffectBindings::new(&mut provider, &allowed, &allowed, &allowed);
            assert_eq!(plan.run(input, false, &mut bindings), expected);
            assert_eq!(provider.events, reference.events);
            if expect_source {
                assert_eq!(provider.steps, reference.steps);
            } else {
                assert!(
                    provider.steps < reference.steps,
                    "fold must skip source dispatch"
                );
            }
        }
    }

    for ceiling in 0..3 {
        let [operator, package, delegation] =
            [0, 1, 2].map(|layer| if layer == ceiling { &denied } else { &allowed });
        let mut provider = Provider::default();
        let mut bindings = EffectBindings::new(&mut provider, operator, package, delegation);
        let baseline = plan.run("[[1,2]]", false, &mut bindings).unwrap_err();
        assert_eq!(
            strict.run("[[1,2]]", false, &mut bindings).unwrap_err(),
            baseline
        );
        assert!(baseline.message.contains("Denied"), "{baseline}");
        assert!(provider.events.is_empty());
    }
}

#[test]
fn classified_flow_preserves_dispatch_without_exposing_values_or_authority() {
    let project = Project::load(FIXTURE).unwrap();
    let grants = EffectGrants::default().read("fixture");
    let policy = FlowPolicy::default().protect(Capability::ReadText);
    for (entry, input, message) in [
        ("carry", "", None),
        ("leak", "", Some("result cannot disclose")),
        (
            "untrusted",
            "true",
            Some("untrusted data cannot select provider authority"),
        ),
    ] {
        let linked = project.link_entry(Some(entry), false).unwrap();
        let plan = linked.scalar_plan().unwrap();
        let mut strict = linked.scalar_plan().unwrap();
        strict.require_verified_optimizations();
        let run = |plan: &tessera::modules::OrderedPlan<'_>, reference| {
            let mut provider = Provider::default();
            let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants)
                .with_flow_policy(&policy);
            assert!(
                plan.optimization_refusal(Some(&bindings), Default::default(), false)
                    .unwrap()
                    .contains("information-flow policy")
            );
            let outcome = if reference {
                plan.reference(input, false, &mut bindings)
            } else {
                plan.run(input, false, &mut bindings)
            };
            (outcome, provider)
        };
        let expected = run(&plan, true);
        assert_eq!(run(&plan, false), expected);
        assert_eq!(run(&strict, false), expected);
        if let Some(message) = message {
            let failure = expected.0.unwrap_err();
            assert!(failure.message.contains(message), "{failure}");
            assert!(!format!("{failure:?}").contains("fixture-private-value"));
            assert_eq!(expected.1, Provider::default());
        } else {
            assert_eq!(expected.0.unwrap().0, "⟨result: 42⟩");
            assert_eq!(expected.1.events, ["read:fixture", "read:fixture"]);
        }
    }
}

fn cli(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn strict_cli_explains_its_refusal_and_matches_ordered_fusion_outcomes() {
    let fixture = "tests/fixtures/segmented-offsets-i64.tes";
    let normal = cli(&["plan", fixture, "--explain"], "");
    assert!(
        String::from_utf8(normal.stdout)
            .unwrap()
            .contains("fused checked Int")
    );
    let strict = cli(&["plan", fixture, "--explain", "--strict-opt"], "");
    assert!(strict.status.success(), "{strict:?}");
    let plan = String::from_utf8(strict.stdout).unwrap();
    assert!(plan.contains("Scalar optimization refused: strict policy requires evidence"));
    assert!(plan.contains("ordered callback; no arithmetic fusion"));
    assert!(!plan.contains("fused checked Int"));
    for (input, success) in [
        ("[[0,2,2,3],[4,5,6]]", true),
        ("[[0,2,2,3],[9223372036854775807,1,-1]]", false),
    ] {
        let ordered = cli(&["run", fixture, "--no-data-opt", "--json"], input);
        let strict = cli(&["run", fixture, "--strict-opt", "--json"], input);
        assert_eq!(ordered.status.success(), success, "{ordered:?}");
        assert_eq!(strict.status, ordered.status);
        assert_eq!(strict.stdout, ordered.stdout);
        assert_eq!(strict.stderr, ordered.stderr);
    }

    let array = cli(
        &[
            "run",
            "tests/fixtures/backends/unary-failure-index.tes",
            "--strict-opt",
            "--json",
        ],
        "",
    );
    assert!(!array.status.success(), "{array:?}");
    let failure: serde_json::Value = serde_json::from_slice(&array.stderr).unwrap();
    assert_eq!(failure["class"], "unsupported_target");
    assert_eq!(failure["target"], "strict scalar optimization policy");

    let effectful = cli(
        &[
            "plan",
            "tests/fixtures/backends/machine-effectful-prefix.tes",
            "--strict-opt",
        ],
        "",
    );
    assert!(!effectful.status.success(), "{effectful:?}");
    assert!(
        String::from_utf8(effectful.stderr)
            .unwrap()
            .contains("parMap callback must be pure; it can perform io.stdout")
    );
}
