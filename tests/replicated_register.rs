use std::{num::NonZeroUsize, path::Path};

use serde::Deserialize;
use serde_json::{Value, json};
use tessera::{
    FailureClass,
    modules::{EffectGrants, OrderedPlan, Project},
    simulation::{
        self, Budgets, Config, Outcome, Stop, TaskId, World,
        minimize::{FailureIdentity, Refusal, Reproduction, reduce},
        network::{Delivery, DeliveryOutcome, MessageId, NodeId},
        scheduler::{Admission, Arrival, Instruction, Packet, ReplayEvent, Scheduler, Turn, Wait},
    },
};

const A: NodeId = NodeId(0);
const B: NodeId = NodeId(1);
const C: NodeId = NodeId(2);
const FINISH: Wait = Wait::External(0);
const PACKET_READY: Wait = Wait::External(1);
const HEAL_TICK: u64 = 1;
const DRAIN_TICK: u64 = 8;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    seed: u64,
    stale: Vec<u64>,
    retry: Vec<u64>,
    lose_retry: bool,
    versions: [u64; 3],
    verdict: String,
}

#[derive(Debug, PartialEq, Eq)]
struct Execution {
    before_heal: Vec<Delivery<Packet>>,
    after_heal: Vec<Delivery<Packet>>,
}

#[derive(Debug, PartialEq, Eq)]
struct Evidence {
    tick: u64,
    observation: String,
    transcript: Vec<ReplayEvent>,
}

fn cases() -> Vec<Case> {
    serde_json::from_str(include_str!("fixtures/simulation/replicated-register.json")).unwrap()
}

fn config(seed: u64) -> Config {
    Config::new(
        seed,
        Budgets {
            fuel: 100_000,
            events: 100,
            horizon: DRAIN_TICK,
        },
    )
}

fn initial() -> Value {
    json!({"version": 1, "value": "first"})
}

fn latest() -> Value {
    json!({"version": 2, "value": "second"})
}

fn project() -> Project {
    Project::load(Path::new("examples/replicated-register.tes")).unwrap()
}

fn send(scheduler: &mut Scheduler, to: NodeId, write: Value, delays: &[u64]) -> Outcome<MessageId> {
    scheduler.send_message(
        A,
        to,
        Packet {
            body: serde_json::to_vec(&write).unwrap(),
            wake: PACKET_READY,
        },
        delays,
    )
}

fn network_batch(batch: Vec<Admission>) -> impl Iterator<Item = Delivery<Packet>> {
    batch.into_iter().map(|admission| match admission {
        Admission::Network(delivery) => delivery,
        Admission::Timer(timer) => panic!("unexpected timer during network admission: {timer:?}"),
    })
}

fn execute(scheduler: &mut Scheduler, case: &Case) -> Outcome<Execution> {
    scheduler.turn(|_, _| Ok(Instruction::Block(FINISH)))?;
    scheduler.partition(A, C)?;
    for replica in [A, B, C] {
        send(scheduler, replica, latest(), &[HEAL_TICK])?;
    }
    if !case.stale.is_empty() {
        send(scheduler, B, initial(), &case.stale)?;
    }
    let Turn::Admitted(batch) = scheduler.turn(|_, _| panic!("driver is blocked"))? else {
        panic!("expected first round of deliveries");
    };
    let before_heal = network_batch(batch).collect();

    assert_eq!(scheduler.world().now(), HEAL_TICK);
    scheduler.heal(A, C)?;
    if !case.retry.is_empty() {
        let retry = send(scheduler, C, latest(), &case.retry)?;
        if case.lose_retry {
            for copy in 0..case.retry.len() {
                scheduler.lose_delivery(retry, copy)?;
            }
        }
    }

    // The check is at the same drained boundary, even without a retry.
    let delay = i64::try_from(DRAIN_TICK - scheduler.world().now()).unwrap();
    scheduler.schedule_delivery(TaskId::ROOT, delay, FINISH)?;
    let mut after_heal = Vec::new();
    loop {
        match scheduler.turn(|_, world| {
            assert_eq!(world.now(), DRAIN_TICK);
            Ok(Instruction::Complete)
        })? {
            Turn::Admitted(batch) => after_heal.extend(network_batch(batch)),
            Turn::Delivered(_) | Turn::Ran { .. } => {}
            Turn::Complete => break,
            other => panic!("unexpected terminal outcome: {other:?}"),
        }
    }
    assert_eq!(scheduler.world().now(), DRAIN_TICK);
    Ok(Execution {
        before_heal,
        after_heal,
    })
}

fn delivered(delivery: &Delivery<Packet>) -> Option<Value> {
    let DeliveryOutcome::Delivered(packet) = &delivery.outcome else {
        return None;
    };
    Some(json!({
        "replica": delivery.destination.0,
        "incoming": serde_json::from_slice::<Value>(&packet.body).unwrap()
    }))
}

fn observe(
    plan: &OrderedPlan<'_>,
    case: &Case,
    deliveries: Vec<Value>,
    delivery_opportunity: bool,
) -> Outcome<String> {
    let input = json!([initial(), latest(), deliveries, delivery_opportunity]);
    let grants = EffectGrants::default();
    World::new(config(case.seed))
        .run(plan, &input.to_string(), false, &grants, &grants, &grants)
        .map(|(result, _)| result)
}

fn expected(versions: [u64; 3], verdict: &str) -> String {
    format!("⟨result: Ok(⟨versions: {versions:?} ∥ convergence: {verdict}()⟩)⟩")
}

fn drained_observation(
    plan: &OrderedPlan<'_>,
    case: &Case,
    execution: &Execution,
) -> Outcome<String> {
    let admitted = execution
        .before_heal
        .iter()
        .chain(&execution.after_heal)
        .filter_map(delivered)
        .collect();
    observe(plan, case, admitted, !case.lose_retry)
}

fn fresh_trial(plan: &OrderedPlan<'_>, case: &Case) -> Outcome<Evidence> {
    let mut scheduler = Scheduler::record(config(case.seed), NonZeroUsize::MIN);
    let execution = execute(&mut scheduler, case)?;
    Ok(Evidence {
        tick: scheduler.world().now(),
        observation: drained_observation(plan, case, &execution)?,
        transcript: scheduler.recorded_events().unwrap().to_vec(),
    })
}

fn convergence_failure(tick: u64) -> FailureIdentity {
    FailureIdentity {
        entry: "replicated-register/main".into(),
        obligation: "converge after healing under bounded delivery".into(),
        class: "ConvergenceViolation".into(),
        boundary: format!("drained at tick {tick}"),
    }
}

fn reproduce(evidence: Evidence) -> Option<Reproduction<Evidence>> {
    (evidence.observation == expected([2, 2, 1], "ConvergenceViolation")).then(|| Reproduction {
        failure: convergence_failure(evidence.tick),
        evidence,
    })
}

fn remove_stale_copy(case: &Case) -> Box<dyn Iterator<Item = Case> + '_> {
    Box::new((0..case.stale.len()).map(|copy| {
        let mut candidate = case.clone();
        candidate.stale.remove(copy);
        candidate
    }))
}

fn stale_admission_count(evidence: &Evidence) -> usize {
    evidence
        .transcript
        .iter()
        .filter_map(|event| match event {
            ReplayEvent::Admit { tick, arrivals } if *tick > HEAL_TICK => Some(arrivals),
            _ => None,
        })
        .flatten()
        .filter(|arrival| matches!(arrival, Arrival::Network { destination: B, .. }))
        .count()
}

#[test]
fn replays_partition_retry_and_loss_against_the_tessera_register() {
    let linked = project().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    for case in &cases() {
        let configuration = config(case.seed);
        let mut recording = Scheduler::record(configuration.clone(), NonZeroUsize::MIN);
        let original = execute(&mut recording, case).unwrap_or_else(|stop| {
            panic!(
                "{}: {case:?}: {stop:?}; recorded: {:?}",
                case.name,
                recording.recorded_events()
            )
        });
        let transcript = recording.recorded_events().unwrap().to_vec();
        let mut playback =
            Scheduler::replay_events(configuration, NonZeroUsize::MIN, transcript.clone());
        let replay = execute(&mut playback, case)
            .unwrap_or_else(|stop| panic!("{case:?}: {stop:?}; transcript: {transcript:?}"));
        assert_eq!(original.before_heal, replay.before_heal, "{case:?}");
        assert_eq!(original.after_heal, replay.after_heal, "{case:?}");
        assert!(matches!(
            &original.before_heal[..],
            [a, b, c]
                if a.destination == A && b.destination == B && c.destination == C
                && matches!(c.outcome, DeliveryOutcome::Partitioned)
        ));
        let before_heal: Vec<_> = original.before_heal.iter().filter_map(delivered).collect();
        assert_eq!(
            observe(&plan, case, before_heal, false),
            Ok(expected([2, 2, 1], "DeliveryAssumptionUnmet")),
            "{case:?}"
        );
        let stale: Vec<_> = original
            .after_heal
            .iter()
            .filter(|delivery| delivery.destination == B)
            .map(|delivery| {
                assert_eq!(
                    delivered(delivery),
                    Some(json!({"replica": B.0, "incoming": initial()})),
                    "{case:?}"
                );
                delivery.tick
            })
            .collect();
        assert_eq!(stale, case.stale, "{case:?}");
        let attempts: Vec<_> = original
            .after_heal
            .iter()
            .filter(|delivery| delivery.destination == C)
            .collect();
        assert_eq!(attempts.len(), case.retry.len(), "{case:?}");
        for (copy, attempt) in attempts.iter().enumerate() {
            assert_eq!(attempt.message, attempts[0].message, "{case:?}");
            assert_ne!(attempt.message, original.before_heal[2].message, "{case:?}");
            assert_eq!(attempt.copy, copy, "{case:?}");
            assert_eq!(attempt.sent_at, HEAL_TICK, "{case:?}");
            assert_eq!(attempt.tick, HEAL_TICK + case.retry[copy], "{case:?}");
            if case.lose_retry {
                assert!(matches!(attempt.outcome, DeliveryOutcome::Lost), "{case:?}");
            } else {
                assert!(delivered(attempt).is_some(), "{case:?}");
            }
        }
        assert_eq!(
            drained_observation(&plan, case, &original),
            Ok(expected(case.versions, &case.verdict)),
            "{case:?}; transcript: {transcript:?}"
        );
    }
}

#[test]
fn reduces_missing_retry_by_fresh_reexecution() {
    let cases = cases();
    let case = |name| cases.iter().find(|case| case.name == name).unwrap();
    let original = case("missing retry, original");
    let frozen = case("missing retry, reduced");
    let linked = project().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let failure = convergence_failure(DRAIN_TICK);
    let mut trials = Vec::new();
    let reduction = reduce(
        original.clone(),
        &failure,
        NonZeroUsize::new(8).unwrap(),
        remove_stale_copy,
        |candidate| {
            let evidence = fresh_trial(&plan, candidate)
                .unwrap_or_else(|stop| panic!("{candidate:?}: {stop:?}"));
            assert!(matches!(
                evidence.transcript.first(),
                Some(ReplayEvent::Dispatch { choice }) if choice.index == 0 && choice.tick == 0
            ));
            trials.push((candidate.stale.clone(), stale_admission_count(&evidence)));
            reproduce(evidence)
        },
    )
    .unwrap();
    assert_eq!(trials, [(vec![2, 6], 2), (vec![6], 1), (vec![], 0)]);
    assert_eq!(reduction.attempts, trials.len());
    assert_eq!(reduction.accepted, 2);
    assert!(reduction.locally_minimal);
    assert_eq!(reduction.failure, failure);
    let mut minimized = reduction.minimized;
    minimized.name.clone_from(&frozen.name);
    assert_eq!(&minimized, frozen);
    let rerun = fresh_trial(&plan, &minimized).unwrap();
    assert_eq!(rerun, reduction.evidence);
    assert_eq!(reproduce(rerun).unwrap().failure, failure);
}

#[test]
fn minimizer_refuses_permanent_loss() {
    let loss = cases()
        .into_iter()
        .find(|case| case.name == "permanent post-heal loss")
        .unwrap();
    let linked = project().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let mut attempts = 0;
    let result = reduce(
        loss,
        &convergence_failure(DRAIN_TICK),
        NonZeroUsize::MAX,
        |_| panic!("the original must reproduce before attempting candidates"),
        |candidate| {
            attempts += 1;
            let evidence = fresh_trial(&plan, candidate).unwrap();
            assert_eq!(evidence.tick, DRAIN_TICK);
            assert_eq!(
                evidence.observation,
                expected([2, 2, 1], "DeliveryAssumptionUnmet")
            );
            reproduce(evidence)
        },
    );
    assert_eq!(result.unwrap_err(), Refusal::OriginalFailureNotReproduced);
    assert_eq!(attempts, 1);
}

#[test]
fn rejects_conflicting_equal_versions() {
    let linked = project().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let conflicting = json!({"version": 2, "value": "different"});
    let configuration = config(42);
    let grants = EffectGrants::default();
    for (first, second) in [(latest(), conflicting.clone()), (conflicting, latest())] {
        let input = json!([initial(), latest(), [
            {"replica": B.0, "incoming": first},
            {"replica": B.0, "incoming": second}
        ], true]);
        let Err(Stop::Failed(failure)) = World::new(configuration.clone()).run(
            &plan,
            &input.to_string(),
            false,
            &grants,
            &grants,
            &grants,
        ) else {
            panic!("expected conflicting version to be rejected: {input}");
        };
        assert_eq!(failure.class, FailureClass::ReturnedError);
        assert_eq!(failure.message, "entry returned Err(ConflictingVersion(2))");
    }
}
