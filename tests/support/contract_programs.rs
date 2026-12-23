//! The five contract programs of the CPU coverage gate, with the inputs and
//! the first failure of each. Stock Rust and packaged builds share them.
use serde_json::{Value, json};
use std::{fs, path::Path};

/// The class, operation and source line of a failure.
pub type Failure = (&'static str, &'static str, u64);

pub struct Program {
    pub name: &'static str,
    /// Prints with `--stdout`.
    pub ordered: bool,
    pub cases: Vec<(String, Option<Failure>)>,
}

pub fn write(root: &Path) {
    for (name, source) in [
        (
            "register.tes",
            include_str!("../../examples/replicated-register.tes"),
        ),
        (
            "contractChecks.tes",
            include_str!("../fixtures/native-deployment/contractChecks.tes"),
        ),
        (
            "contracts.tes",
            include_str!("../fixtures/native-deployment/contracts.tes"),
        ),
        (
            "ordered.tes",
            include_str!("../fixtures/native-deployment/contracts-effects.tes"),
        ),
        (
            "entry.tes",
            include_str!("../fixtures/result-contracts.tes"),
        ),
        (
            "scalars.tes",
            include_str!("../fixtures/native-deployment/scalarContracts.tes"),
        ),
    ] {
        fs::write(root.join(name), source).unwrap();
    }
}

pub fn programs() -> Vec<Program> {
    let initial = json!({"version": 1, "value": "first"});
    let latest = json!({"version": 2, "value": "second"});
    let delivery = |replica, incoming: &Value| json!({"replica": replica, "incoming": incoming});
    let deliveries = [
        delivery(0, &latest),
        delivery(1, &latest),
        delivery(1, &initial),
        delivery(2, &latest),
        delivery(2, &latest),
    ];
    let register_cases = [
        json!([initial, latest, deliveries, true]),
        json!([initial, latest, deliveries[..3], true]),
        json!([initial, latest, deliveries[..3], false]),
        json!([
            initial,
            latest,
            [delivery(0, &json!({"version": 1, "value": "conflict"}))],
            true
        ]),
        json!([initial, latest, [delivery(3, &latest)], true]),
    ]
    .map(|value| value.to_string());
    let checked = [
        ("6", None),
        ("-1", Some(("precondition", "requires", 6))),
        ("2", Some(("precondition", "requires", 7))),
        ("0", Some(("postcondition", "ensures", 9))),
        ("3", Some(("postcondition", "ensures", 10))),
        ("4", Some(("predicate_evaluation", "quotient", 2))),
        ("5", Some(("arithmetic", "quotient", 13))),
        (
            "9223372036854775807",
            Some(("predicate_evaluation", "add", 8)),
        ),
    ];
    [
        (
            "register.tes",
            false,
            &[
                (register_cases[0].as_str(), None),
                (register_cases[1].as_str(), None),
                (register_cases[2].as_str(), None),
                (
                    register_cases[3].as_str(),
                    Some(("returned_error", "result", 35)),
                ),
                (
                    register_cases[4].as_str(),
                    Some(("returned_error", "result", 35)),
                ),
            ][..],
        ),
        ("contracts.tes", false, &checked),
        ("ordered.tes", true, &checked),
        (
            "entry.tes",
            true,
            &[
                ("6", None),
                ("-1", Some(("precondition", "requires", 10))),
                ("0", Some(("returned_error", "result", 8))),
                ("4", Some(("predicate_evaluation", "quotient", 12))),
            ],
        ),
        (
            "scalars.tes",
            false,
            &[
                ("0", None),
                ("-1", Some(("precondition", "requires", 10))),
                ("8", Some(("precondition", "requires", 4))),
                ("4", Some(("arithmetic", "quotient", 6))),
                ("5", Some(("postcondition", "ensures", 5))),
                ("3", Some(("postcondition", "ensures", 11))),
                ("1", Some(("predicate_evaluation", "quotient", 12))),
            ],
        ),
    ]
    .into_iter()
    .map(|(name, ordered, inputs)| Program {
        name,
        ordered,
        cases: (inputs.iter())
            .map(|&(input, expected)| (input.to_owned(), expected))
            .collect(),
    })
    .collect()
}

/// What a run prints besides its failure, whatever ran it.
pub fn stdout(name: &str, input: &str, failed: bool) -> Option<&'static str> {
    match (name, failed) {
        ("ordered.tes", false) => Some("after\n⟨result: Ok(2)⟩\n"),
        ("entry.tes", false) => Some("before\n⟨result: Ok(2)⟩\n"),
        ("entry.tes", true) if input != "-1" => Some("before\n"),
        (_, true) => Some(""),
        _ => None,
    }
}
