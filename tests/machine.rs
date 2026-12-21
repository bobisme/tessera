use std::process::{Command, Output};

const ORDER: &str = "examples/order-machine.tes";

fn tessera(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(args)
        .output()
        .unwrap()
}

fn run_order(entry: &str) -> String {
    let output = tessera(&["run", ORDER, "--only", entry]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn order_machine_runs_and_checks_histories() {
    assert_eq!(
        run_order("main"),
        concat!(
            "⟨result: [⟨state: Authorized(7) ∥ outcome: Ok(Some([]))⟩, ",
            "⟨state: Shipping(7) ∥ outcome: Ok(Some([Dispatch(7)]))⟩, ",
            "⟨state: Shipping(7) ∥ outcome: Ok(None)⟩, ",
            "⟨state: Shipped(\"track-7\") ∥ outcome: Ok(Some([]))⟩]⟩"
        )
    );
    assert_eq!(run_order("replayCheck"), "⟨result: true⟩");
    assert_eq!(
        run_order("cancelledHistory"),
        concat!(
            "⟨result: [⟨state: Pending() ∥ outcome: Err(UnexpectedEvent())⟩, ",
            "⟨state: Cancelled() ∥ outcome: Ok(Some([]))⟩, ",
            "⟨state: Cancelled() ∥ outcome: Err(AlreadyTerminal())⟩, ",
            "⟨state: Cancelled() ∥ outcome: Ok(None)⟩]⟩"
        )
    );
}

#[test]
fn a_pure_machine_entry_rejects_an_effectful_callback() {
    let output = tessera(&["type", "tests/fixtures/backends/effectful-machine.tes"]);
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("effects bound for 'main'"), "{stderr}");
    assert!(stderr.contains("io.stdout"), "{stderr}");
}
