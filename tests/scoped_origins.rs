use std::{path::Path, process::Command};
use tessera::modules::{
    Capability, EffectBindings, EffectGrants, EffectProvider, IoError, Project, ProviderError,
};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/scoped_origins");

fn linked(name: &str) -> tessera::modules::Linked {
    Project::load(Path::new(FIXTURES).join(name))
        .unwrap()
        .link()
        .unwrap()
}

#[derive(Default)]
struct Registry {
    active: bool,
    validations: Vec<String>,
    output: Vec<String>,
}

impl EffectProvider for Registry {
    fn supports(&self, capability: Capability) -> bool {
        matches!(capability, Capability::TenantRestore | Capability::Stdout)
    }

    fn validate_tenant(&mut self, id: &str) -> Result<(), ProviderError> {
        self.validations.push(id.into());
        if self.active && id == "acme" {
            Ok(())
        } else {
            Err(IoError::NotFound.into())
        }
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.output.push(text.into());
        Ok(())
    }
}

#[test]
fn aligned_selection_preserves_order_and_pairs_only_matching_state() {
    let linked = linked("aligned.tes");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default();
    let mut provider = Registry::default();
    for (input, expected) in [
        (
            r#"[[[2,"two"],[-1,"minus"],[4,"four"]],[5,3]]"#,
            "⟨result: ([2, 4], [\"two\", \"four\"], [(5, 10), (3, 6)])⟩",
        ),
        (r#"[[],[]]"#, "⟨result: ([], [], [])⟩"),
        (r#"[[[-1,"minus"]],[]]"#, "⟨result: ([], [], [])⟩"),
    ] {
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
        let ordered = plan.run(input, false, &mut bindings).unwrap();
        assert_eq!(ordered.0.trim(), expected);
        assert_eq!(
            plan.reference(input, false, &mut bindings).unwrap(),
            ordered
        );
    }
}

#[test]
fn joined_rows_get_a_new_origin_and_preserve_duplicate_match_order() {
    let linked = linked("joined.tes");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default();
    let mut provider = Registry::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    let (output, _) = plan
        .run(
            r#"[[[2,"two"],[3,"three"],[2,"deux"],[1,"one"]],[[2,true],[1,false],[2,false]]]"#,
            false,
            &mut bindings,
        )
        .unwrap();
    assert_eq!(
        output.trim(),
        "⟨result: [(\"two\", true), (\"two\", false), (\"deux\", true), (\"deux\", false), (\"one\", false)]⟩"
    );
}

#[test]
fn static_rejections_identify_foreign_origins_and_forgeries() {
    let directory = tempfile::tempdir().unwrap();
    let binary = directory.path().join("app");
    for (file, expected) in [
        (
            "foreign_mask.tes",
            &["origin mismatch", "rows from", "mask from"][..],
        ),
        (
            "stale_mask.tes",
            &["origin mismatch", "rows from", "mask from"],
        ),
        (
            "join_mask.tes",
            &["origin mismatch", "rows from", "mask from"],
        ),
        (
            "foreign_state.tes",
            &["origin mismatch", "parameters from", "optimizer state from"],
        ),
        ("escape.tes", &["scoped origin", "cannot escape withRows"]),
        (
            "variant_escape.tes",
            &["scoped origin", "cannot escape withRows"],
        ),
        (
            "tenant_escape.tes",
            &["scoped origin", "cannot escape restoreTenant"],
        ),
        ("forged_tenant.tes", &["expected scoped Tenant, got String"]),
    ] {
        for subcommand in ["type", "run", "build"] {
            let mut cli = Command::new(env!("CARGO_BIN_EXE_tessera"));
            cli.current_dir(FIXTURES).args([subcommand, file]);
            if subcommand == "build" {
                cli.args(["--backend", "rust", "-o"]).arg(&binary);
            }
            let output = cli.output().unwrap();
            assert!(!output.status.success(), "{file}: {subcommand}");
            assert!(!binary.exists());
            let error = String::from_utf8(output.stderr).unwrap();
            assert!(
                expected.iter().all(|reason| error.contains(reason)),
                "{file}: {error}"
            );
        }
    }
}

#[test]
fn restore_revalidates_stored_ids_before_the_callback_under_all_grant_layers() {
    let linked = linked("restore_tenant.tes");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let allow = EffectGrants::default()
        .stdout()
        .restore_tenant("acme")
        .restore_tenant("fake");
    let deny = EffectGrants::default().stdout();
    let mut provider = Registry {
        active: true,
        ..Registry::default()
    };
    let mut bindings = EffectBindings::new(&mut provider, &allow, &allow, &allow);
    let (saved, _) = plan.run_json_entry(r#"["acme"]"#, &mut bindings).unwrap();
    assert_eq!(saved, "acme");
    assert_eq!(provider.validations, ["acme"]);
    assert_eq!(provider.output.len(), 1);

    let input = serde_json::json!([saved]).to_string();
    let foreign = EffectGrants::default().stdout().restore_tenant("foreign");
    let mut strict = EffectBindings::new(&mut provider, &allow, &foreign, &allow)
        .with_requirements(tessera::modules::ProviderRequirements {
            preflight_grants: true,
            ..Default::default()
        });
    let error = plan.run(&input, false, &mut strict).unwrap_err();
    assert_eq!(error.operation.as_deref(), Some("tenant.restore"));
    assert_eq!(provider.validations, ["acme"]);
    provider.active = false;
    for (operator, package, delegated) in [
        (&deny, &allow, &allow),
        (&allow, &deny, &allow),
        (&allow, &allow, &deny),
    ] {
        let mut bindings = EffectBindings::new(&mut provider, operator, package, delegated);
        assert!(
            plan.run(&input, false, &mut bindings)
                .unwrap()
                .0
                .contains("Err(Denied)")
        );
    }
    assert_eq!(provider.validations, ["acme"]);

    let mut bindings = EffectBindings::new(&mut provider, &allow, &allow, &allow);
    assert!(
        plan.run(&input, false, &mut bindings)
            .unwrap()
            .0
            .contains("Err(NotFound)")
    );
    assert!(
        plan.run(r#"["fake"]"#, false, &mut bindings)
            .unwrap()
            .0
            .contains("Err(NotFound)")
    );
    assert_eq!(provider.validations, ["acme", "acme", "fake"]);
    assert_eq!(provider.output.len(), 1);

    let mut missing = tessera::modules::VirtualProvider::default();
    let mut bindings = EffectBindings::new(&mut missing, &allow, &allow, &allow);
    let failure = plan.run(&input, false, &mut bindings).unwrap_err();
    assert_eq!(failure.class, tessera::FailureClass::MissingProvider);
    assert_eq!(failure.operation.as_deref(), Some("tenant.restore"));
}
