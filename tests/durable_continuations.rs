use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command};
use tessera::{
    durable::{Effect, FORMAT, Ineligible, Plan, Refusal, Schema, State},
    modules::{EffectBindings, EffectGrants, Project, Timestamp, VirtualClock, VirtualProvider},
};

const TIMERS: &str = include_str!("fixtures/durable/timers.tes");

fn checked(file: &str, version: u32) -> Result<Plan, Box<Ineligible>> {
    Project::load(PathBuf::from("tests/fixtures/durable").join(file))
        .unwrap()
        .link()
        .unwrap()
        .scalar_plan()
        .unwrap()
        .durable_plan("fulfillment", version)
}

fn edited(source: &str) -> Result<Plan, Box<Ineligible>> {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("entry.tes");
    fs::write(&entry, source).unwrap();
    Project::load(entry)
        .unwrap()
        .link()
        .unwrap()
        .scalar_plan()
        .unwrap()
        .durable_plan("fulfillment", 7)
}

fn stock_state() -> State {
    State {
        suspension: "waitForStock".into(),
        slots: [
            ("local:retained.order".into(), json!(5)),
            ("local:retained.active".into(), json!(true)),
            ("arg:0".into(), json!(4)),
        ]
        .into(),
    }
}

#[test]
fn manifests_name_only_live_slots_and_codecs_round_trip() {
    let plan = checked("timers.tes", 7).unwrap();
    let schema = plan.schema();
    let stock = &schema.continuations()["waitForStock"];
    let link = plan.lowering("waitForStock").unwrap();
    assert_eq!(stock.effect(), Effect::RelativeTimer);
    assert_eq!(
        stock.fields().keys().collect::<Vec<_>>(),
        ["arg:0", "local:retained.active", "local:retained.order"]
    );
    assert_eq!(
        schema.continuations()["waitForShipment"]
            .fields()
            .keys()
            .collect::<Vec<_>>(),
        ["arg:0", "local:total"]
    );
    assert_eq!(*link.live_slots.get("arg:0").unwrap(), 0);
    assert!(
        !link
            .live_slots
            .values()
            .any(|&slot| slot == link.completion_slot)
    );
    assert_ne!(link.request_slot, link.completion_slot);
    let manifest = serde_json::to_value(schema).unwrap();
    assert_eq!(manifest["format"], FORMAT);
    assert_eq!(manifest["workflow"], "fulfillment");
    assert_eq!(manifest["version"], 7);
    assert!(
        manifest["continuations"]["waitForStock"]
            .get("lowering")
            .is_none()
    );
    let state = stock_state();
    let wire = schema.encode(&state).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&wire).unwrap(),
        json!([
            FORMAT,
            schema.schema_identity(),
            "waitForStock",
            [
                ["arg:0", 4],
                ["local:retained.active", true],
                ["local:retained.order", 5]
            ]
        ])
    );
    assert_eq!(schema.decode(&wire).unwrap(), state);
    let mut compiled = serde_json::to_vec(schema).unwrap();
    let restored = Schema::from_compiled_manifest(&compiled, schema.schema_identity()).unwrap();
    assert_eq!(restored.decode(&wire).unwrap(), state);
    compiled.push(b' ');
    assert!(Schema::from_compiled_manifest(&compiled, schema.schema_identity()).is_err());

    let linked = Project::load("tests/fixtures/durable/timers.tes")
        .unwrap()
        .link()
        .unwrap();
    let grants = EffectGrants::default().timer();
    let mut provider =
        VirtualProvider::default().with_clock(VirtualClock::new(Timestamp::from_unix_nanos(0)));
    let result = linked
        .scalar_plan()
        .unwrap()
        .run_entry(
            "4",
            false,
            &mut EffectBindings::new(&mut provider, &grants, &grants, &grants),
        )
        .unwrap();
    assert_eq!(result.0, "⟨result: 11⟩");
}

#[test]
fn unrelated_edits_move_lowering_without_changing_manifest_or_wire() {
    let before = checked("timers.tes", 7).unwrap();
    let after = edited(&TIMERS.replace(
        "main(request) : Int → Int ←\n",
        "unused(x) ← x * 91\n\n# Shift the entry and its frame slots.\nmain(request) : Int → Int ←\n  unusedLocal ← request + 120\n",
    )).unwrap();
    assert_eq!(
        serde_json::to_value(before.schema()).unwrap(),
        serde_json::to_value(after.schema()).unwrap()
    );
    assert_ne!(
        before.lowering("waitForStock").unwrap().statement,
        after.lowering("waitForStock").unwrap().statement
    );
    let wire = before.schema().encode(&stock_state()).unwrap();
    assert_eq!(after.schema().decode(&wire).unwrap(), stock_state());
    assert_eq!(after.schema().encode(&stock_state()).unwrap(), wire);

    let renamed = edited(&TIMERS.replace("waitForStock", "waitForInventory")).unwrap();
    let changed = edited(
        &TIMERS
            .replace("active: true", "active: 1")
            .replace("if retained.active", "if retained.active > 0"),
    )
    .unwrap();
    for incompatible in [renamed, changed, checked("timers.tes", 8).unwrap()] {
        assert!(
            incompatible
                .schema()
                .decode(&wire)
                .unwrap_err()
                .contains("incompatible")
        );
    }
}

#[test]
fn codecs_reject_invalid_save_and_restore_values() {
    let plan = checked("timers.tes", 7).unwrap();
    let schema = plan.schema();
    let mut state = stock_state();
    state.slots.insert("arg:0".into(), json!("4"));
    assert!(schema.encode(&state).unwrap_err().contains("arg:0"));
    state.slots.remove("arg:0");
    assert!(schema.encode(&state).is_err());
    let wire = schema.encode(&stock_state()).unwrap();
    let mut value: Value = serde_json::from_slice(&wire).unwrap();
    value[3][1][0] = json!("arg:0");
    assert!(schema.decode(&serde_json::to_vec(&value).unwrap()).is_err());
    value[2] = json!("unknown");
    assert!(
        schema
            .decode(&serde_json::to_vec(&value).unwrap())
            .unwrap_err()
            .contains("unknown")
    );
    assert!(schema.decode(&wire[..wire.len() - 1]).is_err());
}

#[test]
fn a_live_record_codec_checks_structure_bounds_and_exact_reals() {
    let plan = edited(
        "use std.time (sleep, nanoseconds)\n\
         main(order) : ⟨count: Int[1..5] ∥ amounts: Seq Real⟩ → ⟨count: Int[1..5] ∥ amounts: Seq Real⟩ ←\n  \
         wait ← sleep(nanoseconds(5))\n  \
         order\n",
     ).unwrap();
    let schema = plan.schema();
    let mut state = State {
        suspension: "wait".into(),
        slots: [(
            "arg:0".into(),
            json!({"count": 4, "amounts": [-0.0, 5e-324]}),
        )]
        .into(),
    };
    let wire = schema.encode(&state).unwrap();
    let decoded = schema.decode(&wire).unwrap();
    assert_eq!(
        decoded.slots["arg:0"]["amounts"][0]
            .as_f64()
            .unwrap()
            .to_bits(),
        (-0.0_f64).to_bits()
    );
    assert_eq!(
        decoded.slots["arg:0"]["amounts"][1]
            .as_f64()
            .unwrap()
            .to_bits(),
        1
    );
    state
        .slots
        .insert("arg:0".into(), json!({"count": 6, "amounts": []}));
    assert!(schema.encode(&state).is_err());
    let mut value: Value = serde_json::from_slice(&wire).unwrap();
    value[3][0][1][1][0] = json!("count");
    assert!(schema.decode(&serde_json::to_vec(&value).unwrap()).is_err());
}

#[test]
fn durable_command_emits_the_manifest_or_a_source_diagnostic() {
    let check = |file| {
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["durable", file, "fulfillment", "7"])
            .output()
            .unwrap()
    };
    let output = check("tests/fixtures/durable/timers.tes");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        serde_json::to_value(checked("timers.tes", 7).unwrap().schema()).unwrap()
    );
    let output = check("tests/fixtures/durable/reject-socket.tes");
    assert!(!output.status.success(), "{output:?}");
    let diagnostic = String::from_utf8(output.stderr).unwrap();
    for label in ["live socket", "acquisition:", "suspension:", "next use:"] {
        assert!(diagnostic.contains(label), "{diagnostic}");
    }
}

#[test]
fn refuses_nonpersistable_values_and_unclassified_effects_with_source_witnesses() {
    for (file, reason, lines) in [
        ("reject-socket.tes", Refusal::LiveSocket, [5, 6, 7]),
        ("reject-borrow.tes", Refusal::LiveBorrow, [8, 5, 6]),
        ("reject-identity.tes", Refusal::VolatileIdentity, [4, 5, 6]),
        ("reject-secret.tes", Refusal::SecretWithoutPolicy, [3, 4, 5]),
        ("reject-effect.tes", Refusal::UnclassifiedEffect, [5, 6, 7]),
    ] {
        let error = checked(file, 1).unwrap_err();
        assert_eq!(error.reason, reason, "{file}: {error}");
        for (span, line) in [&error.acquisition, &error.suspension, &error.next_use]
            .into_iter()
            .zip(lines)
        {
            let span = span.as_ref().expect("source witness");
            assert!(span.file.as_ref().unwrap().ends_with(file), "{error}");
            assert_eq!(span.line, line, "{error}");
            assert!(span.start < span.end, "{error}");
        }
    }
}

#[test]
fn unnamed_and_control_dependent_timers_are_not_assigned_instruction_ids() {
    let unnamed = TIMERS.replace("waitForStock ←", "_ ←");
    assert_eq!(
        edited(&unnamed).unwrap_err().reason,
        Refusal::UnnamedSuspension
    );
    let nested = TIMERS.replace(
        "sleep(nanoseconds(5))",
        "if request > 0 then sleep(nanoseconds(5)) else ()",
    );
    assert_eq!(
        edited(&nested).unwrap_err().reason,
        Refusal::NestedSuspension
    );
    assert_eq!(
        checked("timers.tes", 0).unwrap_err().reason,
        Refusal::InvalidIdentity
    );
}
