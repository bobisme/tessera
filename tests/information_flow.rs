use std::{fs, num::NonZeroU64};
use tessera::{
    ExecutionFailure, FailureClass,
    modules::{
        Capability, EffectBindings, EffectGrants, EffectProvider, FlowPolicy, Project,
        ProviderError, Release, ReleaseAudit, VirtualProvider,
    },
    observe::{CapturePolicy, Classification, Grant::Metadata, Mode, effects::EffectTrace},
};

const SECRET: &str = "synthetic-private-read-payload";
const READ: Capability = Capability::ReadText;
const PRIVATE: &str = include_str!("fixtures/information-flow/private-read.tes");
const RELEASE: &str = include_str!("fixtures/information-flow/release.tes");
const CONTROL: &str = include_str!("fixtures/information-flow/untrusted-control.tes");

fn linked(source: &str) -> tessera::modules::Linked {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(&entry, source).unwrap();
    Project::load(&entry).unwrap().link().unwrap()
}

fn grants() -> EffectGrants {
    EffectGrants::default().read("fixture").write("output")
}

#[derive(Default)]
struct Provider {
    reads: usize,
    abort: bool,
    replay: bool,
}

impl EffectProvider for Provider {
    fn supports(&self, capability: Capability) -> bool {
        matches!(capability, READ | Capability::Stdout)
    }

    fn read_text(&mut self, _: &str) -> Result<String, ProviderError> {
        self.reads += 1;
        if self.abort {
            Err(ExecutionFailure::new(FailureClass::HostAbort, "read", SECRET).into())
        } else {
            Ok(SECRET.into())
        }
    }

    fn replay_position(&self) -> Option<(u64, u64)> {
        self.replay.then_some((0, 0))
    }
}

#[derive(Default)]
struct Audit {
    events: Vec<Release>,
    refuse: bool,
}

impl ReleaseAudit for Audit {
    fn record(&mut self, release: Release) -> bool {
        self.events.push(release);
        !self.refuse
    }
}

#[test]
fn a_private_collection_can_be_carried_without_authorizing_disclosure() {
    let linked = linked(PRIVATE);
    let plan = linked.ordered_plan().unwrap().unwrap();
    let policy = FlowPolicy::default().protect(READ);
    let grants = grants();
    for abort in [false, true] {
        let mut provider = Provider {
            abort,
            ..Default::default()
        };
        let mut bindings =
            EffectBindings::new(&mut provider, &grants, &grants, &grants).with_flow_policy(&policy);
        assert_eq!(
            plan.run("", false, &mut bindings).unwrap().0,
            "⟨result: 42⟩"
        );
        assert_eq!(
            plan.reference("", false, &mut bindings).unwrap().0,
            "⟨result: 42⟩"
        );
        assert_eq!(provider.reads, 2);
    }
}

#[test]
fn discarding_a_protected_outcome_returns_public_unit() {
    let linked =
        linked("use std.fs (tryReadText)\nmain() : () → Unit ← discard(tryReadText(\"fixture\"))");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let policy = FlowPolicy::default().protect(READ);
    let grants = grants();
    let mut provider = Provider::default();
    let mut bindings =
        EffectBindings::new(&mut provider, &grants, &grants, &grants).with_flow_policy(&policy);
    assert_eq!(
        plan.run("", false, &mut bindings).unwrap().0,
        "⟨result: ()⟩"
    );
    assert_eq!(provider.reads, 1);
}

#[test]
fn protected_outcomes_cannot_reach_results_diagnostics_or_control() {
    let policy = FlowPolicy::default().protect(READ);
    let grants = grants().stdout();
    for (source, message) in [
        (RELEASE.to_owned(), "result cannot disclose"),
        (
            "use std.fs (tryReadText)\n\
             main() : () → Seq (Result String IOError) ← [tryReadText(\"fixture\")]"
                .into(),
            "result cannot disclose",
        ),
        (
            "use std.fs (tryReadText)\n\
             main() : () → Int ← length([tryReadText(\"fixture\")])"
                .into(),
            "diagnostics or effects",
        ),
        (
            "use std.fs (tryReadText)\n\
             use std.io (tryPrint)\n\
             main() : () → Unit ← match tryReadText(\"fixture\")\n  \
               Ok(_) → discard(tryPrint(\"read\"))\n  \
               Err(_) → ()"
                .into(),
            "diagnostics or effects",
        ),
        (
            "use std.fs (tryReadText)\n\
             main() : () → Result Int IOError ←\n  \
               _ ← tryReadText(\"fixture\")?\n  \
               Ok(1)"
                .into(),
            "diagnostics or effects",
        ),
    ] {
        let linked = linked(&source);
        let plan = linked.ordered_plan().unwrap().unwrap();
        let mut provider = Provider::default();
        let mut bindings =
            EffectBindings::new(&mut provider, &grants, &grants, &grants).with_flow_policy(&policy);
        let error = plan.run_entry("", false, &mut bindings).unwrap_err();
        assert!(error.message.contains(message), "{error}");
        assert!(!format!("{error:?}").contains(SECRET));
        assert_eq!(provider.reads, 0);
    }
}

#[test]
fn release_needs_each_grant_and_a_successful_audit() {
    let linked = linked(RELEASE);
    let plan = linked.ordered_plan().unwrap().unwrap();
    let policy = FlowPolicy::default().protect(READ).release(READ);
    let read = grants();
    let release = grants().allow_release(READ);
    for selected in [0, 1, 2, 3, 4] {
        let permissions = [0, 1, 2].map(|index| if selected == index { &read } else { &release });
        let [operator, package, delegated] = permissions;
        let mut provider = Provider::default();
        let mut audit = Audit {
            refuse: selected == 4,
            ..Default::default()
        };
        let mut bindings = EffectBindings::new(&mut provider, operator, package, delegated)
            .with_flow_policy(&policy);
        if selected != 3 {
            bindings = bindings.with_release_audit(&mut audit);
        }
        let error = plan.run("", false, &mut bindings).unwrap_err();
        assert!(error.message.contains("audit"), "{error}");
        assert_eq!(provider.reads, 0);
        assert_eq!(audit.events.len(), usize::from(selected == 4));
    }
    for abort in [false, true] {
        let mut provider = Provider {
            abort,
            ..Default::default()
        };
        let mut audit = Audit::default();
        let mut bindings = EffectBindings::new(&mut provider, &release, &release, &release)
            .with_flow_policy(&policy)
            .with_release_audit(&mut audit);
        let result = plan.run("", false, &mut bindings).unwrap().0;
        assert_eq!(result.contains(SECRET), !abort, "{result}");
        if abort {
            assert_eq!(result, "⟨result: Err(Unavailable)⟩");
        }
        assert_eq!(provider.reads, 1);
        assert_eq!(audit.events.len(), 1);
        assert_eq!(audit.events[0].capability, READ);
        assert!(audit.events[0].step > 0);
    }
}

#[test]
fn package_manifest_is_an_independent_release_ceiling() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/main.tes"), RELEASE).unwrap();
    let policy = FlowPolicy::default().protect(READ).release(READ);
    let grants = grants().allow_release(READ);
    for permits in [false, true] {
        let manifest = "[package]\nname = 'releaseapp'\nversion = '1.0.0'\n\
                        [grants]\nreads = ['fixture']\n";
        fs::write(
            dir.path().join("tessera.toml"),
            format!(
                "{manifest}{}",
                if permits {
                    "releases = ['fs.read']\n"
                } else {
                    ""
                }
            ),
        )
        .unwrap();
        let linked = Project::load(dir.path()).unwrap().link().unwrap();
        let plan = linked.ordered_plan().unwrap().unwrap();
        let mut provider = Provider::default();
        let mut audit = Audit::default();
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants)
            .with_flow_policy(&policy)
            .with_release_audit(&mut audit);
        let result = plan.run("", false, &mut bindings);
        if permits {
            assert!(result.unwrap().0.contains(SECRET));
        } else {
            assert!(result.unwrap_err().message.contains("grants"));
        }
        assert_eq!(provider.reads, usize::from(permits));
        assert_eq!(audit.events.len(), usize::from(permits));
    }
}

#[test]
fn untrusted_data_cannot_select_authority_even_with_exact_grants() {
    let policy = FlowPolicy::default().protect(READ).release(READ);
    let grants = grants().allow_release(READ);
    for (source, input) in [
        (CONTROL, "false"),
        (
            "use std.fs (tryWriteText)\n\
             main(names) : Seq String → Result Unit IOError ←\n  \
               paths ← map(x ↦ f\"{x}\", names)\n  \
               tryWriteText(paths[0], \"content\")",
            r#"[["output"]]"#,
        ),
        (
            "use std.fs (tryReadText, tryWriteText)\n\
             main() : () → Result Unit IOError ←\n  \
               path ← tryReadText(\"fixture\")?\n  \
               tryWriteText(path, \"content\")",
            "",
        ),
    ] {
        let linked = linked(source);
        let plan = linked.ordered_plan().unwrap().unwrap();
        let mut provider = VirtualProvider::default().with_file("fixture", "output");
        let mut audit = Audit::default();
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants)
            .with_flow_policy(&policy)
            .with_release_audit(&mut audit);
        let error = plan.run(input, false, &mut bindings).unwrap_err();
        assert!(error.message.contains("untrusted"), "{error}");
        assert_eq!(provider.file("output"), None);
        assert!(audit.events.is_empty());
    }

    let linked = linked(
        "use std.fs (tryWriteText)\nmain(x) : String → Result Unit IOError ← tryWriteText(\"output\", x)",
    );
    let plan = linked.ordered_plan().unwrap().unwrap();
    let mut provider = VirtualProvider::default();
    let mut bindings =
        EffectBindings::new(&mut provider, &grants, &grants, &grants).with_flow_policy(&policy);
    plan.run(r#"["content"]"#, false, &mut bindings).unwrap();
    assert_eq!(provider.file("output"), Some("content"));
}

#[test]
fn a_release_does_not_authorize_trace_coverage_inspection_or_replay() {
    let linked = linked(RELEASE);
    let plan = linked.ordered_plan().unwrap().unwrap();
    let policy = FlowPolicy::default().protect(READ).release(READ);
    let grants = grants().allow_release(READ);
    let capture = CapturePolicy::new(Metadata, Metadata, Metadata, Metadata);
    let mut trace = EffectTrace::new(capture, Classification::Public, 32, NonZeroU64::MIN).unwrap();
    let mut provider = Provider::default();
    let mut audit = Audit::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants)
        .with_flow_policy(&policy)
        .with_release_audit(&mut audit);
    assert!(
        plan.run("", true, &mut bindings)
            .unwrap_err()
            .message
            .contains("inspection")
    );
    let mut coverage = tessera::observe::coverage::OrderedScalarCoverage::new(
        &plan,
        Mode::Optimized,
        capture,
        Classification::Public,
    )
    .unwrap();
    assert!(
        coverage
            .run("", false, &mut bindings)
            .unwrap_err()
            .message
            .contains("recording")
    );
    assert!(
        plan.run("", false, &mut bindings.with_trace(&mut trace))
            .unwrap_err()
            .message
            .contains("trace")
    );
    assert_eq!(trace.pending().len(), 0);
    assert_eq!(provider.reads, 0);
    assert!(audit.events.is_empty());

    provider.replay = true;
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants)
        .with_flow_policy(&policy)
        .with_release_audit(&mut audit);
    assert!(
        plan.run("", false, &mut bindings)
            .unwrap_err()
            .message
            .contains("replay")
    );
    assert_eq!(provider.reads, 0);
    assert!(audit.events.is_empty());
}
