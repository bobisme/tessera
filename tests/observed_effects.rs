use std::num::{NonZeroU64, NonZeroUsize};
use tessera::{
    modules::{
        Capability, EffectBindings, EffectGrants, EffectProvider, IoError, Project, ProviderError,
    },
    observe::{
        CapturePolicy, Classification,
        Grant::{Deny, Metadata},
        effects::{Attempts, Clock, EffectTrace, Kind, MAX_PENDING, Outcome},
    },
    simulation::{
        self, Budgets, Config, FaultRule, Operation, OperationOutcome, ProviderVersion, Stop,
        TaskId, World,
    },
};

const COPY: &str = "tests/fixtures/observed-effects/copy.tes";
const READ: &str = "tests/fixtures/observed-effects/read.tes";
const INPUT: &str = r#"["private-path"]"#;
const DATA: &str = "private-contents";

fn policy() -> CapturePolicy {
    CapturePolicy::new(Metadata, Metadata, Metadata, Metadata)
}

fn trace(capacity: usize) -> EffectTrace {
    EffectTrace::new(policy(), Classification::Public, capacity, NonZeroU64::MIN).unwrap()
}

#[test]
fn clock_reads_are_attempts_and_only_an_admitted_wait_commits() {
    use tessera::modules::{Timestamp, VirtualClock, VirtualProvider};
    let linked = Project::load("tests/fixtures/time/deadline.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let reads = EffectGrants::default().monotonic_clock().wall_clock();
    let all = reads.clone().timer();
    for (grants, admitted) in [(&reads, false), (&all, true)] {
        let mut recorder = trace(32);
        let mut provider = VirtualProvider::default()
            .with_clock(VirtualClock::new(Timestamp::from_unix_nanos(42)));
        let result = plan.run(
            "true",
            false,
            &mut EffectBindings::new(&mut provider, &all, &all, grants).with_trace(&mut recorder),
        );
        assert_eq!(result.is_ok(), admitted);
        let timer = recorder
            .pending()
            .find(|r| r.kind == Kind::Call(Capability::Timer))
            .unwrap()
            .sequence;
        assert_eq!(
            recorder
                .pending()
                .filter(|r| matches!(r.kind, Kind::Attempt {call, ..} if call == timer))
                .count(),
            usize::from(admitted)
        );
        let commits: Vec<_> = recorder
            .pending()
            .filter_map(|r| match r.kind {
                Kind::Committed { call, .. } => Some(call),
                _ => None,
            })
            .collect();
        assert_eq!(
            commits,
            admitted.then_some(timer).into_iter().collect::<Vec<_>>()
        );
    }
}

#[derive(Default)]
struct RetryProvider {
    ops: Vec<Capability>,
}

impl RetryProvider {
    fn read_once(&mut self) -> Result<String, ProviderError> {
        self.ops.push(Capability::ReadText);
        if self.ops.len() == 1 {
            return Err(IoError::Unavailable.into());
        }
        Ok(DATA.into())
    }
}

impl EffectProvider for RetryProvider {
    fn supports(&self, capability: Capability) -> bool {
        matches!(capability, Capability::ReadText | Capability::WriteText)
    }

    fn read_text(&mut self, path: &str) -> Result<String, ProviderError> {
        self.read_text_with_attempts(path, None)
    }

    fn read_text_with_attempts(
        &mut self,
        path: &str,
        mut attempts: Option<&mut Attempts<'_>>,
    ) -> Result<String, ProviderError> {
        assert_eq!(path, "private-path");
        let mut run = || match attempts.as_deref_mut() {
            Some(trace) => trace.read(|| self.read_once()),
            None => self.read_once(),
        };
        match run() {
            Err(ProviderError::Modeled(IoError::Unavailable)) => run(),
            result => result,
        }
    }

    fn write_text(&mut self, path: &str, text: &str) -> Result<(), ProviderError> {
        assert_eq!((path, text), ("destination", DATA));
        self.ops.push(Capability::WriteText);
        Ok(())
    }
}

#[test]
fn retry_is_one_failed_attempt_and_one_successful_call_before_the_committed_write() {
    let linked = Project::load(COPY).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default()
        .read("private-path")
        .write("destination");
    let mut ordinary = RetryProvider::default();
    let output = plan.run(
        INPUT,
        false,
        &mut EffectBindings::new(&mut ordinary, &grants, &grants, &grants),
    );
    let output = output.unwrap();
    assert_eq!(
        ordinary.ops,
        [
            Capability::ReadText,
            Capability::ReadText,
            Capability::WriteText
        ]
    );

    let mut recorder = trace(20);
    let mut observed = RetryProvider::default();
    assert_eq!(
        plan.run(
            INPUT,
            false,
            &mut EffectBindings::new(&mut observed, &grants, &grants, &grants)
                .with_trace(&mut recorder)
        )
        .unwrap(),
        output
    );
    assert_eq!(observed.ops, ordinary.ops);
    let records: Vec<_> = recorder.pending().copied().collect();
    assert_eq!(records.len(), 9);
    assert_eq!(records[0].kind, Kind::Call(Capability::ReadText));
    assert!(matches!(
        records[1].kind,
        Kind::Attempt {
            call: 1,
            retry_of: None,
            outcome: Outcome::Unavailable,
            started: Clock::HostNanoseconds(_)
        }
    ));
    assert!(matches!(
        records[2].kind,
        Kind::Attempt {
            call: 1,
            retry_of: Some(2),
            outcome: Outcome::Ok,
            ..
        }
    ));
    assert_eq!(
        records[3].kind,
        Kind::AllocatedReadResult {
            call: 1,
            attempt: Some(3)
        }
    );
    assert_eq!(
        records[4].kind,
        Kind::Returned {
            call: 1,
            outcome: Outcome::Ok
        }
    );
    assert_eq!(records[5].kind, Kind::Call(Capability::WriteText));
    assert_eq!(
        records[7].kind,
        Kind::Committed {
            call: 6,
            attempt: Some(7)
        }
    );
    assert_eq!(
        records[8].kind,
        Kind::Returned {
            call: 6,
            outcome: Outcome::Ok
        }
    );
    assert!(
        records
            .iter()
            .all(|record| matches!(record.clock, Clock::HostNanoseconds(_)))
    );
    let metadata = format!("{records:?}");
    assert!(!metadata.contains("private"));
    assert!(!metadata.contains("destination"));

    let mut stalled = trace(1);
    let mut observed = RetryProvider::default();
    assert_eq!(
        plan.reference(
            INPUT,
            false,
            &mut EffectBindings::new(&mut observed, &grants, &grants, &grants)
                .with_trace(&mut stalled)
        )
        .unwrap(),
        output
    );
    assert_eq!(observed.ops, ordinary.ops);
    assert_eq!(stalled.health().capacity_drops, 8);
    stalled.sink_failed();
    let mut observed = RetryProvider::default();
    plan.run(
        INPUT,
        false,
        &mut EffectBindings::new(&mut observed, &grants, &grants, &grants).with_trace(&mut stalled),
    )
    .unwrap();
    assert_eq!(observed.ops, ordinary.ops);
    assert_eq!(stalled.pending().len(), 0);
    assert_eq!(stalled.health().stopped_drops, 10);
}

#[test]
fn admission_requires_an_independent_metadata_grant_and_cannot_enable_a_read() {
    for grants in [
        [Deny, Metadata, Metadata, Metadata],
        [Metadata, Deny, Metadata, Metadata],
        [Metadata, Metadata, Deny, Metadata],
        [Metadata, Metadata, Metadata, Deny],
    ] {
        let [app, host, requester, sink] = grants;
        assert!(
            EffectTrace::new(
                CapturePolicy::new(app, host, requester, sink),
                Classification::Public,
                1,
                NonZeroU64::MIN
            )
            .is_err()
        );
    }
    for class in [
        Classification::Unknown,
        Classification::Sensitive,
        Classification::Secret,
    ] {
        assert!(EffectTrace::new(policy(), class, 1, NonZeroU64::MIN).is_err());
    }
    assert!(
        EffectTrace::new(
            policy(),
            Classification::Public,
            MAX_PENDING + 1,
            NonZeroU64::MIN
        )
        .is_err()
    );

    let linked = Project::load(READ).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default();
    let mut provider = RetryProvider::default();
    let mut recorder = trace(10);
    let result = plan
        .run(
            INPUT,
            false,
            &mut EffectBindings::new(&mut provider, &grants, &grants, &grants)
                .with_trace(&mut recorder),
        )
        .unwrap()
        .0;
    assert!(result.contains("Err(Denied)"));
    assert!(provider.ops.is_empty());
    assert_eq!(
        recorder.pending().map(|r| r.kind).collect::<Vec<_>>(),
        [
            Kind::Call(Capability::ReadText),
            Kind::Returned {
                call: 1,
                outcome: Outcome::Denied
            },
        ]
    );
}

#[test]
fn virtual_handoffs_link_in_delivery_order_and_preserve_the_world_budget() {
    let budget = Budgets {
        fuel: 100,
        events: 5,
        horizon: 100,
    };
    let mut config = Config::new(1, budget);
    config.providers.insert(ProviderVersion::TextFilesV1);
    config.files.insert("private-path".into(), DATA.into());
    let mut world = World::new_observed(config, trace(20));
    let late = world.schedule_timer(42, 77).unwrap();
    let early = world.schedule_timer(42, 7).unwrap();
    assert_eq!(world.advance_to_next_timer().unwrap(), [early]);
    let linked = Project::load(READ).unwrap().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default().read("private-path");
    assert!(
        world
            .run(&plan, INPUT, false, &grants, &grants, &grants)
            .is_ok()
    );
    assert_eq!(world.advance_to_next_timer().unwrap(), [late]);
    assert_eq!(world.now(), 77);
    assert!(world.schedule_timer(42, 1).is_err());
    let records: Vec<_> = world.effect_trace().unwrap().pending().copied().collect();
    assert_eq!(records.len(), 8);
    assert_eq!(records[0].kind, Kind::TimerEnqueued);
    assert_eq!(records[1].kind, Kind::TimerEnqueued);
    assert_eq!(records[2].kind, Kind::TimerDelivered { enqueue: 2 });
    assert_eq!(records[7].kind, Kind::TimerDelivered { enqueue: 1 });
    assert!(
        records[2..7]
            .iter()
            .all(|record| record.clock == Clock::VirtualNanoseconds(7))
    );
    assert!(matches!(
        records[4].kind,
        Kind::Attempt {
            started: Clock::VirtualNanoseconds(7),
            ..
        }
    ));
    assert_eq!(records[7].clock, Clock::VirtualNanoseconds(77));
}

#[test]
fn virtual_rate_limit_is_independent_from_sampling_and_pending_capacity() {
    let every = NonZeroU64::new(100).unwrap();
    let recorder = EffectTrace::new(policy(), Classification::Public, 1, every).unwrap();
    let mut config = Config::new(
        1,
        Budgets {
            fuel: 0,
            events: MAX_PENDING + 4,
            horizon: 1_000_000_000,
        },
    );
    config.providers.insert(ProviderVersion::RandomSystemV1);
    let mut world = World::new_observed(config, recorder);
    let grants = EffectGrants::default().random_system();
    assert!(
        world
            .system_seed(&grants, &grants, &grants)
            .unwrap()
            .is_ok()
    );
    let trace = world.effect_trace().unwrap();
    assert_eq!(trace.health().capacity_drops, 2);
    world.acknowledge_effect_trace(1);
    assert!(
        world
            .system_seed(&grants, &grants, &grants)
            .unwrap()
            .is_ok()
    );
    assert_eq!(world.effect_trace().unwrap().health().unsampled_calls, 1);

    for _ in 1..=MAX_PENDING {
        world.schedule_timer(7, 1_000_000_000).unwrap();
        world.acknowledge_effect_trace(1);
    }
    let health = world.effect_trace().unwrap().health();
    assert_eq!(health.rate_drops, 1);
    assert_eq!(health.virtual_rate_loss_windows, Some((0, 0)));
    assert_eq!(health.host_rate_loss_windows, None);
}

#[test]
fn language_seed_scripted_fault_and_commit_before_invariant_abort_match_with_observation() {
    let seed = Project::load("tests/fixtures/simulation/system-seed.tes")
        .unwrap()
        .link()
        .unwrap();
    let seed = simulation::compile(&seed).unwrap();
    let copy = Project::load(COPY).unwrap().link().unwrap();
    let copy = simulation::compile(&copy).unwrap();
    let grants = EffectGrants::default()
        .random_system()
        .read("private-path")
        .write("destination");
    let exercise = |recorder| {
        let mut config = Config::new(
            11,
            Budgets {
                fuel: 100,
                events: 4,
                horizon: 100,
            },
        );
        config.providers.extend([
            ProviderVersion::RandomSystemV1,
            ProviderVersion::TextFilesV1,
        ]);
        config.files.insert("private-path".into(), DATA.into());
        let mut world = match recorder {
            Some(recorder) => World::new_observed(config, recorder),
            None => World::new(config),
        };
        world
            .arm_faults([FaultRule {
                task: TaskId::ROOT,
                operation: Operation::ReadText("private-path".into()),
                occurrence: NonZeroUsize::MIN,
                error: IoError::Unavailable,
            }])
            .unwrap();
        world.register_invariant("private invariant", |_, transition| {
            if matches!(transition.operation, Operation::WriteText(_)) {
                return Err("private invariant diagnostic".into());
            }
            Ok(())
        });

        let output = world
            .run(&seed, "", false, &grants, &grants, &grants)
            .unwrap();
        assert!(output.0.contains("Ok("));
        let fault = world
            .run(&copy, INPUT, false, &grants, &grants, &grants)
            .unwrap_err();
        assert!(
            matches!(fault, Stop::Failed(ref error) if error.class == tessera::FailureClass::HostOperation)
        );
        assert_eq!(world.file("destination"), None);
        let violation = world
            .run(&copy, INPUT, false, &grants, &grants, &grants)
            .unwrap_err();
        assert!(
            matches!(violation, Stop::Failed(ref error) if error.class == tessera::FailureClass::Postcondition)
        );
        assert_eq!(world.file("destination"), Some(DATA));
        assert_eq!(
            world.run(&seed, "", false, &grants, &grants, &grants),
            Err(violation)
        );
        (output, world)
    };
    let (ordinary_output, ordinary) = exercise(None);
    let (observed_output, observed) = exercise(Some(trace(20)));
    assert_eq!(observed_output, ordinary_output);
    assert_eq!(observed.transitions(), ordinary.transitions());
    assert_eq!(observed.transitions()[0].operation, Operation::SystemSeed);
    assert_eq!(observed.transitions()[1].fault, Some(NonZeroUsize::MIN));
    assert_eq!(observed.transitions()[3].outcome, OperationOutcome::Ok);
    let records: Vec<_> = observed
        .effect_trace()
        .unwrap()
        .pending()
        .copied()
        .collect();
    assert!(
        records
            .iter()
            .all(|record| record.clock == Clock::VirtualNanoseconds(0))
    );
    assert_eq!(records[0].kind, Kind::Call(Capability::RandomSystem));
    assert_eq!(records[3].kind, Kind::Call(Capability::ReadText));
    assert!(matches!(
        records[4].kind,
        Kind::Attempt {
            outcome: Outcome::Unavailable,
            ..
        }
    ));
    assert!(matches!(
        records[11].kind,
        Kind::Attempt {
            outcome: Outcome::Ok,
            ..
        }
    ));
    assert_eq!(
        records[12].kind,
        Kind::Committed {
            call: 11,
            attempt: Some(12)
        }
    );
    assert_eq!(
        records[13].kind,
        Kind::Returned {
            call: 11,
            outcome: Outcome::Aborted
        }
    );
    assert_eq!(records.len(), 14);
    assert!(!format!("{records:?}").contains("private"));
}
