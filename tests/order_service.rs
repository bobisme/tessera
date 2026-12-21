use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
};

use serde::{Deserialize, Serialize};
use tessera::{
    modules::{EffectGrants, IoError, OrderedPlan, Project},
    simulation::{
        self, Budgets, Config, FaultRule, Operation, OperationOutcome, ProviderVersion, Stop,
        World, scheduler::Choice,
    },
};

const SERVICE: &str = "examples/order_service.tes";
const MUTANT: &str = "examples/order_service_duplicate.tes";
const DEADLINE: u64 = 3;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Signal {
    Payment,
    Cancel,
    Ship,
    Timeout,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
struct Delivery {
    signal: Signal,
    at: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
struct Order {
    id: u64,
    deliveries: Vec<Delivery>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
struct Scenario {
    seed: u64,
    orders: Vec<Order>,
}

fn order(id: u64, deliveries: &[(Signal, u64)]) -> Order {
    Order {
        id,
        deliveries: deliveries
            .iter()
            .map(|&(signal, at)| Delivery { signal, at })
            .collect(),
    }
}

// Fixed-order data and integer-only seed arithmetic yield byte-identical inputs.
// Equal-time producers are independent Tessera tasks; World chooses their order.
fn scenario(seed: u64) -> Scenario {
    use Signal::*;
    let race_at = 1 + seed % 2;
    let mut orders = vec![
        order(1, &[(Cancel, race_at), (Payment, race_at), (Payment, 4)]),
        order(
            2,
            &[(Ship, 0), (Payment, 1), (Ship, 2), (Ship, 2), (Cancel, 4)],
        ),
        order(3, &[(Ship, 1), (Payment, 4 + seed % 2), (Payment, 6)]),
        order(4, &[(Cancel, 1), (Cancel, 2)]),
        order(5, &[]),
    ];
    let rotation = (seed % orders.len() as u64) as usize;
    orders.rotate_left(rotation);
    Scenario { seed, orders }
}

// Independent pure machine: model payment disposition, withdrawal and shipment
// as facts. A provider effect is expected only when one of the facts changes.
#[derive(Clone, Copy, Default)]
struct Machine {
    charged: bool,
    withdrawn: bool,
    shipped: bool,
}

impl Machine {
    fn waiting(self) -> bool {
        !self.charged && !self.withdrawn
    }

    fn label(self) -> &'static str {
        match (self.charged, self.withdrawn, self.shipped) {
            (_, _, true) => "shipped",
            (true, true, false) => "refunded",
            (false, true, false) => "closed",
            (true, false, false) => "paid",
            (false, false, false) => "waiting",
        }
    }

    fn refunded(self) -> bool {
        self.charged && self.withdrawn
    }

    fn step(self, signal: Signal) -> (Self, Vec<Effect>) {
        let next = Self {
            charged: self.charged || signal == Signal::Payment,
            withdrawn: self.withdrawn
                || (!self.shipped && signal == Signal::Cancel)
                || (self.waiting() && signal == Signal::Timeout),
            shipped: self.shipped || (self.charged && !self.withdrawn && signal == Signal::Ship),
        };
        let effects = if next.shipped && !self.shipped {
            vec![Effect::Item, Effect::Label, Effect::Shipment]
        } else if next.refunded() && !self.refunded() {
            vec![Effect::Refund]
        } else {
            Vec::new()
        };
        (next, effects)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Effect {
    Item,
    Label,
    Shipment,
    Refund,
}

#[derive(Debug, PartialEq, Eq)]
enum Violation {
    DuplicateShipment { id: u64, delivery: usize },
    Trace(String),
}

fn require(condition: bool, detail: impl FnOnce() -> String) -> Result<(), Violation> {
    condition
        .then_some(())
        .ok_or_else(|| Violation::Trace(detail()))
}

#[derive(Default)]
struct Observation<'a> {
    intake: Option<u64>,
    start: Option<u64>,
    reservation: bool,
    released: bool,
    machine: Machine,
    received: Vec<Delivery>,
    effects: Vec<Effect>,
    expected: Option<Vec<Effect>>,
    finished: Option<&'a str>,
}

impl Observation<'_> {
    fn event(&mut self, id: u64, tick: u64, signal: Signal) -> Result<(), Violation> {
        require(!self.released && self.expected.is_none(), || {
            format!("order {id}: overlapping event or event after release")
        })?;
        let at = tick - self.start.expect("event before start");
        if self.machine.waiting() {
            require(
                if signal == Signal::Timeout {
                    at == DEADLINE
                } else {
                    at <= DEADLINE
                },
                || format!("order {id}: {signal:?} at {at} while awaiting payment"),
            )?;
        } else {
            require(signal != Signal::Timeout, || {
                format!("order {id}: spurious timeout")
            })?;
        }
        let (next, expected) = self.machine.step(signal);
        self.machine = next;
        self.expected = Some(expected);
        self.received.push(Delivery { signal, at });
        Ok(())
    }

    fn effect(&mut self, id: u64, effect: Effect) -> Result<(), Violation> {
        let delivery = self.received.len();
        require(self.expected.is_some(), || {
            format!("order {id}: {effect:?} outside an event")
        })?;
        if effect == Effect::Shipment
            && (self.effects.contains(&effect) || self.expected.as_deref() == Some(&[]))
            && self.machine.shipped
        {
            return Err(Violation::DuplicateShipment { id, delivery });
        }
        self.effects.push(effect);
        Ok(())
    }

    fn state(&mut self, id: u64, actual: &str) -> Result<(), Violation> {
        let expected = self.expected.take().expect("state without an event");
        // Item and label are sibling reads, both must precede the shipment.
        if self.effects.starts_with(&[Effect::Label, Effect::Item]) {
            self.effects.swap(0, 1);
        }
        require(
            self.effects == expected && actual == self.machine.label(),
            || {
                format!(
                    "order {id}, delivery {}: expected ({expected:?}, {}), observed ({:?}, {actual})",
                    self.received.len(),
                    self.machine.label(),
                    self.effects,
                )
            },
        )?;
        self.effects.clear();
        Ok(())
    }
}

struct Run {
    world: World,
    result: String,
}

fn setup(scenario: &Scenario) -> (Config, EffectGrants, String) {
    let mut config = Config::new(
        scenario.seed,
        Budgets {
            fuel: 12000,
            events: 3000,
            horizon: 40,
        },
    );
    config.providers.extend([
        ProviderVersion::ReadFilesV1,
        ProviderVersion::TextFilesV1,
        ProviderVersion::StdoutV1,
        ProviderVersion::VirtualMonotonicV1,
    ]);
    let mut grants = EffectGrants::default().stdout().monotonic_clock().timer();
    for Order { id, .. } in &scenario.orders {
        for (kind, value) in [
            ("reservation", "stock"),
            ("item", "widget"),
            ("label", "destination"),
        ] {
            let path = format!("{kind}/{id}");
            grants = grants.read(&path);
            config.files.insert(path, value.into());
        }
        grants = grants
            .write(format!("shipment/{id}"))
            .write(format!("refund/{id}"));
    }
    (
        config,
        grants,
        serde_json::json!([scenario.orders]).to_string(),
    )
}

fn drive(plan: &OrderedPlan<'_>, scenario: &Scenario, replay: Option<Vec<Choice>>) -> Run {
    let (config, grants, input) = setup(scenario);
    let mut world = match replay {
        Some(choices) => World::new_replay(config, choices),
        None => World::new(config),
    };
    let (result, _) = world
        .run(plan, &input, false, &grants, &grants, &grants)
        .unwrap_or_else(|stop| {
            panic!(
                "{stop:?}\ninput: {input}\n{}",
                replay_data(scenario, &world)
            )
        });
    Run { world, result }
}

#[test]
fn rejected_refund_write_aborts_and_releases_reservation() {
    use Signal::*;
    let scenario = Scenario {
        seed: 22,
        orders: vec![order(3, &[(Payment, 4), (Ship, 9)])],
    };
    let linked = Project::load(SERVICE).unwrap().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let baseline = drive(&plan, &scenario, None);
    assert!(check(&baseline, &scenario).is_ok());
    let task = baseline
        .world
        .transitions()
        .iter()
        .find_map(|transition| {
            (transition.operation == Operation::WriteText("refund/3".into()))
                .then_some(transition.task)
        })
        .expect("expected refund attempt in the baseline");
    let (config, grants, input) = setup(&scenario);
    let mut world = World::new(config);
    world
        .arm_faults([FaultRule {
            task,
            operation: Operation::WriteText("refund/3".into()),
            occurrence: NonZeroUsize::MIN,
            error: IoError::Unavailable,
        }])
        .unwrap();
    let Err(Stop::Failed(failure)) = world.run(&plan, &input, false, &grants, &grants, &grants)
    else {
        panic!("expected a checked compensation failure");
    };
    assert_eq!(failure.operation.as_deref(), Some("writeText"));
    let last = world.transitions().last().unwrap();
    assert_eq!(last.operation, Operation::WriteText("refund/3".into()));
    assert_eq!(
        last.outcome,
        OperationOutcome::IoError(IoError::Unavailable)
    );
    assert_eq!(last.fault, Some(NonZeroUsize::MIN));
    assert_eq!(world.released_files(), 1);
    assert_eq!(world.file("refund/3"), None);
    assert_eq!(world.file("shipment/3"), None);
    assert_eq!(world.now(), 5); // Neither the pending delivery nor the lease timer runs.
    assert!(world.stdout().ends_with("3 event payment\n"));
}

#[derive(Deserialize, Serialize)]
struct Replay {
    scenario: Scenario,
    choices: Vec<Choice>,
}

fn replay_data(scenario: &Scenario, world: &World) -> String {
    serde_json::to_string(&Replay {
        scenario: scenario.clone(),
        choices: world.task_choices().to_vec(),
    })
    .unwrap()
}

struct Checked {
    orders: BTreeMap<u64, Vec<Delivery>>,
    peak: usize,
}

fn check(run: &Run, scenario: &Scenario) -> Result<Checked, Violation> {
    let world = &run.world;
    let mut orders: BTreeMap<_, _> = scenario
        .orders
        .iter()
        .map(|order| (order.id, Observation::default()))
        .collect();
    let mut lines = world.stdout().lines();
    let mut active = 0;
    let mut peak = 0;
    for transition in world.transitions() {
        assert_eq!(transition.outcome, OperationOutcome::Ok, "{transition:?}");
        match &transition.operation {
            Operation::Stdout => {
                let (id, message) = lines.next().unwrap().split_once(' ').unwrap();
                let id = id.parse().unwrap();
                let observation = orders.get_mut(&id).expect("unknown order in stdout");
                match message.split_once(' ').unwrap_or((message, "")) {
                    ("intake", "") => {
                        assert!(observation.intake.replace(transition.tick).is_none());
                        active += 1;
                        peak = peak.max(active);
                        assert!(active <= 2, "bounded concurrent map exceeded its limit");
                    }
                    ("start", "") => {
                        assert!(observation.reservation && observation.start.is_none());
                        assert!(transition.tick > observation.intake.expect("start before intake"));
                        observation.start = Some(transition.tick);
                    }
                    ("event", signal) => {
                        let signal = serde_json::from_value(serde_json::json!(signal)).unwrap();
                        observation.event(id, transition.tick, signal)?;
                    }
                    ("state", label) => observation.state(id, label)?,
                    ("released", "") => {
                        assert!(observation.expected.is_none() && !observation.released);
                        observation.released = true;
                    }
                    ("finish", label) => {
                        assert!(observation.released && observation.finished.is_none());
                        assert_eq!(label, observation.machine.label());
                        assert!(
                            !observation.machine.waiting(),
                            "order finished without a required timeout"
                        );
                        observation.finished = Some(label);
                        active -= 1;
                    }
                    _ => panic!("unexpected service observation: {message}"),
                }
            }
            Operation::OpenFile(path) => {
                let id = path.strip_prefix("reservation/").unwrap().parse().unwrap();
                let observation = orders.get_mut(&id).expect("unknown reservation");
                assert!(!observation.reservation);
                observation.reservation = true;
            }
            Operation::ReadText(path) | Operation::WriteText(path) => {
                let (kind, id) = path.split_once('/').unwrap();
                let id = id.parse().unwrap();
                let effect = match (&transition.operation, kind) {
                    (Operation::ReadText(_), "item") => Effect::Item,
                    (Operation::ReadText(_), "label") => Effect::Label,
                    (Operation::WriteText(_), "shipment") => Effect::Shipment,
                    (Operation::WriteText(_), "refund") => Effect::Refund,
                    _ => panic!("unexpected provider operation: {transition:?}"),
                };
                orders
                    .get_mut(&id)
                    .expect("unknown order in provider log")
                    .effect(id, effect)?;
            }
            Operation::MonotonicNow => {}
            _ => panic!("unexpected provider transition: {transition:?}"),
        }
    }
    assert_eq!(lines.next(), None);
    assert_eq!(active, 0);
    assert_eq!(world.released_files(), orders.len());
    assert!(
        world.now() < 100,
        "reservation timer should have been cancelled"
    );
    let mut final_states = Vec::new();
    for order in &scenario.orders {
        let observation = &orders[&order.id];
        let mut received = observation.received.clone();
        received.retain(|event| event.signal != Signal::Timeout);
        received.sort_unstable();
        let mut expected = order.deliveries.clone();
        expected.sort_unstable();
        assert_eq!(
            received, expected,
            "wrong delivery multiset for order {}",
            order.id
        );
        for (kind, exists, content) in [
            (
                "shipment",
                observation.machine.shipped,
                "widget:destination",
            ),
            ("refund", observation.machine.refunded(), "refunded"),
        ] {
            assert_eq!(
                world.file(&format!("{kind}/{}", order.id)),
                exists.then_some(content)
            );
        }
        final_states.push(observation.finished.expect("order did not finish"));
    }
    assert_eq!(run.result, format!("⟨result: {final_states:?}⟩"));
    Ok(Checked {
        orders: orders
            .into_iter()
            .map(|(id, observation)| (id, observation.received))
            .collect(),
        peak,
    })
}

#[test]
fn seeded_order_service_matches_machine() {
    let linked = Project::load(SERVICE).unwrap().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let mut race_winners = BTreeSet::new();
    for seed in 0..32 {
        let scenario = scenario(seed);
        let run = drive(&plan, &scenario, None);
        let checked = check(&run, &scenario).unwrap_or_else(|violation| {
            panic!("{violation:?}\n{}", replay_data(&scenario, &run.world))
        });
        assert_eq!(
            checked.peak,
            2,
            "{}\n{}",
            run.world.stdout(),
            replay_data(&scenario, &run.world)
        );
        race_winners.insert(checked.orders[&1][0].signal);
        assert_eq!(checked.orders[&3][1].signal, Signal::Timeout);
        assert_eq!(checked.orders[&5][0].signal, Signal::Timeout);
        assert_eq!(
            checked.orders[&2]
                .iter()
                .filter(|event| event.signal == Signal::Ship && event.at == 2)
                .count(),
            2
        );
        if seed == 0 {
            let mut different_seed = scenario.clone();
            different_seed.seed = 99;
            let replay = drive(
                &plan,
                &different_seed,
                Some(run.world.task_choices().to_vec()),
            );
            assert_eq!(replay.result, run.result);
            assert_eq!(replay.world.transitions(), run.world.transitions());
            assert_eq!(replay.world.stdout(), run.world.stdout());
            assert_eq!(replay.world.released_files(), run.world.released_files());
        }
    }
    assert_eq!(
        race_winners,
        BTreeSet::from([Signal::Cancel, Signal::Payment])
    );
}

fn duplicate_ship(plan: &OrderedPlan<'_>, input: &Scenario) -> bool {
    matches!(
        check(&drive(plan, input, None), input),
        Err(Violation::DuplicateShipment { id: 2, .. })
    )
}

#[test]
fn duplicate_shipment_negative_control_minimizes_and_replays() {
    let linked = Project::load(MUTANT).unwrap().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let mut small = scenario(0);
    assert!(duplicate_ship(&plan, &small));

    for index in (0..small.orders.len()).rev() {
        let mut candidate = small.clone();
        candidate.orders.remove(index);
        if duplicate_ship(&plan, &candidate) {
            small = candidate;
        }
    }
    assert_eq!(small.orders.len(), 1);
    for index in (0..small.orders[0].deliveries.len()).rev() {
        let mut candidate = small.clone();
        candidate.orders[0].deliveries.remove(index);
        if duplicate_ship(&plan, &candidate) {
            small = candidate;
        }
    }
    let run = drive(&plan, &small, None);
    let expected = Some(Violation::DuplicateShipment { id: 2, delivery: 3 });
    assert_eq!(check(&run, &small).err(), expected);
    let saved: Replay = serde_json::from_str(include_str!(
        "fixtures/simulation/order-service-duplicate-replay.json"
    ))
    .unwrap();
    assert_eq!(small, saved.scenario);
    assert_eq!(run.world.task_choices(), saved.choices);
    for index in 0..small.orders[0].deliveries.len() {
        let mut candidate = small.clone();
        candidate.orders[0].deliveries.remove(index);
        assert!(check(&drive(&plan, &candidate, None), &candidate).is_ok());
    }
    small.seed = 99;
    let replay = drive(&plan, &small, Some(saved.choices.clone()));
    assert_eq!(replay.world.task_choices(), saved.choices);
    assert_eq!(replay.world.transitions(), run.world.transitions());
    assert_eq!(replay.world.stdout(), run.world.stdout());
    assert_eq!(replay.result, run.result);
    assert_eq!(check(&replay, &small).err(), expected);

    let linked = Project::load(SERVICE).unwrap().link().unwrap();
    let fixed = simulation::compile(&linked).unwrap();
    let replay = drive(&fixed, &small, Some(saved.choices));
    assert!(check(&replay, &small).is_ok());
}
