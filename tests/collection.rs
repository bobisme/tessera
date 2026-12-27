use std::num::NonZeroU64;
use tessera::observe::{
    CapturePolicy, Classification, Grant, Mode, WorkKind,
    collection::{Channel, Collection, Detail, FRAME_BYTES, FrameKind, MAX_KEYS, Options, Sample},
    events::code::outcome,
};

fn grants(grant: Grant) -> CapturePolicy {
    CapturePolicy::new(grant, grant, grant, grant)
}

#[test]
fn observations_do_not_share_loss_or_change_execution() {
    let graph = tessera::parse(include_str!("../examples/day1.tes")).unwrap();
    let dictionary = graph.execution_dictionary(Mode::Optimized).unwrap();
    let optimized = dictionary
        .work
        .iter()
        .find(|work| work.selected && work.kind == WorkKind::StableFrequencyPrefix)
        .unwrap()
        .id;
    let mut collection = Collection::new(
        &graph,
        Mode::Optimized,
        grants(Grant::Metadata),
        Classification::Public,
        Options {
            aggregate: true,
            sampled: Some(Sample {
                every: NonZeroU64::new(2).unwrap(),
                capacity: 9,
            }),
            detailed: Some(Detail {
                bytes_per_second: FRAME_BYTES - 1,
                ..Detail::new(&[0, optimized], 2)
            }),
            flight_bytes: Some(FRAME_BYTES * 3),
        },
    )
    .unwrap();

    let input = vec![1, 2, 3];
    let expected = graph
        .run_with_failure(input.clone(), false, ToString::to_string)
        .unwrap();
    let actual = collection.run_with(input, ToString::to_string).unwrap();
    assert_eq!(actual.fields, expected.fields);
    let first: Vec<_> = collection.pending(Channel::Sampled).copied().collect();
    assert_eq!(first.len(), 9);
    assert!(first.iter().all(|frame| frame.invocation == 1));
    assert_eq!(first[0].kind, FrameKind::Admission);
    assert_eq!(first[8].kind, FrameKind::Termination);
    assert!(first.iter().any(|frame| frame.work as usize == optimized));
    assert_eq!(collection.health().detailed.rate_dropped.value, 3);
    assert!(collection.health().detailed.rate_loss_windows.is_some());
    assert_eq!(collection.pending(Channel::Detailed).count(), 0);

    let bad = vec![1, 1, 2];
    let expected = graph
        .run_with_failure(bad.clone(), false, ToString::to_string)
        .err()
        .unwrap();
    let actual = collection.run_with(bad, ToString::to_string).err().unwrap();
    assert_eq!(actual.class, expected.class);
    assert_eq!(actual.to_string(), expected.to_string());
    assert_eq!(collection.health().unsampled_invocations.value, 1);
    assert_eq!(collection.health().sampled.capacity_dropped.value, 0);

    let frozen: Vec<_> = collection.flight_frames().copied().collect();
    assert_eq!(frozen.len(), 3);
    assert!(frozen.iter().all(|frame| frame.invocation == 2));
    assert_eq!(
        frozen.iter().map(|frame| frame.ordinal).collect::<Vec<_>>(),
        [3, 4, 5]
    );
    assert_eq!(frozen[1].outcome, outcome::BOUNDS);
    assert_eq!(frozen[2].kind, FrameKind::Termination);
    assert_eq!(frozen[2].outcome, outcome::BOUNDS);
    assert_eq!(collection.health().flight_evicted.value, 11);
    assert!(collection.health().flight_frozen);

    assert!(collection.acknowledge(Channel::Sampled, 10).is_err());
    collection.acknowledge(Channel::Sampled, 1).unwrap();
    collection
        .run_with(vec![1, 2, 3], ToString::to_string)
        .unwrap();
    assert_eq!(collection.health().sampled.capacity_dropped.value, 8);
    assert_eq!(
        collection
            .pending(Channel::Sampled)
            .last()
            .unwrap()
            .invocation,
        3
    );
    collection.sink_failed();
    collection.sink_failed();
    assert_eq!(
        collection
            .health()
            .sampled
            .undelivered_at_sink_failure
            .value,
        9
    );
    assert!(collection.health().sink_dead);
    assert_eq!(collection.pending(Channel::Sampled).count(), 0);

    for _ in 0..2 {
        collection
            .run_with(vec![1, 2, 3], ToString::to_string)
            .unwrap();
    }
    assert_eq!(collection.health().failed_invocations.value, 1);
    assert_eq!(collection.health().sampled.stopped_invocations.value, 1);
    assert_eq!(collection.health().detailed.stopped_invocations.value, 2);
    assert_eq!(
        collection.flight_frames().copied().collect::<Vec<_>>(),
        frozen
    );
    let (_, counter) = collection
        .counters()
        .find(|(work, _)| *work == optimized)
        .unwrap();
    assert_eq!(counter.completed.value, 5);
    let failed = collection
        .counters()
        .find(|(work, _)| *work == frozen[1].work as usize)
        .unwrap()
        .1;
    assert_eq!(failed.failed.value, 1);
}

#[test]
fn detail_keeps_only_selected_metadata_and_termination() {
    let graph = tessera::parse("f(xs) ← sum(xs)").unwrap();
    let mut collection = Collection::new(
        &graph,
        Mode::Reference,
        grants(Grant::Metadata),
        Classification::Public,
        Options {
            detailed: Some(Detail::new(&[1], 2)),
            ..Options::default()
        },
    )
    .unwrap();
    let sentinel = 78423123931;
    collection
        .run_with(vec![sentinel], ToString::to_string)
        .unwrap();
    let frames: Vec<_> = collection.pending(Channel::Detailed).collect();
    assert_eq!(frames.len(), 2);
    assert_eq!((frames[0].ordinal, frames[0].work), (2, 1));
    assert_eq!(
        (frames[1].ordinal, frames[1].kind),
        (3, FrameKind::Termination)
    );
    assert!(
        !serde_json::to_string(&frames)
            .unwrap()
            .contains(&sentinel.to_string())
    );
    assert_eq!(collection.counters().count(), 0);
}

#[test]
fn default_sampling_keeps_whole_selected_invocations() {
    let graph = tessera::parse("f(xs) ← sum(xs)").unwrap();
    let mut collection = Collection::new(
        &graph,
        Mode::Optimized,
        grants(Grant::Metadata),
        Classification::Public,
        Options {
            sampled: Some(Sample::one_percent(6)),
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(collection.sampling_rule().unwrap().every.get(), 100);
    for _ in 0..102 {
        collection.run_with(vec![1], ToString::to_string).unwrap();
    }
    let frames = collection
        .pending(Channel::Sampled)
        .map(|f| f.invocation)
        .collect::<Vec<_>>();
    assert_eq!(frames, [1, 1, 1, 101, 101, 101]);
    assert_eq!(collection.health().sampled_invocations.value, 2);
    assert_eq!(collection.health().unsampled_invocations.value, 100);
    assert_eq!(collection.health().sampled.capacity_dropped.value, 0);
}

#[test]
fn admission_failure_freezes_a_whole_terminal_frame_even_when_the_sink_is_dead() {
    let graph = tessera::parse("requires input nonempty\nf(xs) ← sum xs").unwrap();
    let mut collection = Collection::new(
        &graph,
        Mode::Optimized,
        grants(Grant::Metadata),
        Classification::Public,
        Options {
            aggregate: true,
            detailed: Some(Detail::new(&[], 0)),
            flight_bytes: Some(FRAME_BYTES),
            ..Options::default()
        },
    )
    .unwrap();
    collection.run_with(vec![1], ToString::to_string).unwrap();
    assert_eq!(collection.health().detailed.capacity_dropped.value, 1);
    collection.sink_failed();
    assert!(collection.run_with(vec![], ToString::to_string).is_err());
    let frame = collection.flight_frames().next().unwrap();
    assert_eq!(frame.invocation, 2);
    assert_eq!(frame.ordinal, 3);
    assert_eq!(frame.kind, FrameKind::Termination);
    assert_eq!(frame.outcome, outcome::PRECONDITION);
    assert!(collection.health().flight_frozen);
    assert_eq!(collection.health().flight_evicted.value, 6);
    assert_eq!(collection.health().detailed.rate_dropped.value, 0);
    assert_eq!(collection.health().detailed.stopped_invocations.value, 1);
    let (_, body) = collection.counters().find(|(id, _)| *id == 1).unwrap();
    assert_eq!(body.completed.value, 1);
}

#[test]
fn off_needs_no_grant_or_inventory_and_follows_the_ordinary_path() {
    let graph = tessera::parse(include_str!("../examples/day1.tes")).unwrap();
    for mode in [Mode::Optimized, Mode::Reference] {
        let mut off = Collection::new(
            &graph,
            mode,
            grants(Grant::Deny),
            Classification::Unknown,
            Options::default(),
        )
        .unwrap();
        let inspect = mode == Mode::Reference;
        let expected = graph
            .run_with_failure(vec![1, 2, 3], inspect, ToString::to_string)
            .unwrap();
        assert_eq!(
            off.run_with(vec![1, 2, 3], ToString::to_string)
                .unwrap()
                .fields,
            expected.fields
        );
        let expected = graph
            .run_with_failure(vec![1, 1, 2], inspect, ToString::to_string)
            .err()
            .unwrap();
        let actual = off
            .run_with(vec![1, 1, 2], ToString::to_string)
            .err()
            .unwrap();
        assert_eq!(actual.to_string(), expected.to_string());
        assert!(off.dictionary().is_none());
        assert_eq!(off.health().invocations.value, 0);
        assert_eq!(off.flight_frames().count(), 0);
    }
}

#[test]
fn invalid_selection_or_reservations_are_refused_before_execution() {
    let graph = tessera::parse("f(xs) ← sum(xs)").unwrap();
    let configure = |options| {
        Collection::new(
            &graph,
            Mode::Optimized,
            grants(Grant::Metadata),
            Classification::Public,
            options,
        )
        .err()
        .expect("invalid options")
    };
    assert!(
        configure(Options {
            detailed: Some(Detail::new(&[0, 0], 1)),
            ..Options::default()
        })
        .contains("duplicate")
    );
    assert!(
        configure(Options {
            detailed: Some(Detail::new(&[2], 1)),
            ..Options::default()
        })
        .contains("selected work")
    );
    assert!(
        configure(Options {
            sampled: Some(Sample::one_percent(4 * 1024 * 1024 / FRAME_BYTES)),
            flight_bytes: Some(4 * 1024 * 1024),
            ..Options::default()
        })
        .contains("reservations")
    );
    assert!(
        configure(Options {
            detailed: Some(Detail {
                records_per_second: 10_001,
                ..Detail::new(&[0], 1)
            }),
            ..Options::default()
        })
        .contains("limits")
    );
    assert!(
        configure(Options {
            flight_bytes: Some(FRAME_BYTES - 1),
            ..Options::default()
        })
        .contains("flight recorder")
    );

    let oversized = format!("f(xs) ← xs{}\n", " → reverse".repeat(MAX_KEYS));
    let oversized = tessera::parse(&oversized).unwrap();
    let options = Options {
        aggregate: true,
        ..Options::default()
    };
    assert!(
        Collection::new(
            &oversized,
            Mode::Reference,
            grants(Grant::Metadata),
            Classification::Public,
            options
        )
        .err()
        .unwrap()
        .contains("4096 static keys")
    );
    assert!(
        Collection::new(
            &graph,
            Mode::Optimized,
            grants(Grant::Metadata),
            Classification::Sensitive,
            Options {
                flight_bytes: Some(FRAME_BYTES),
                ..Options::default()
            },
        )
        .is_err()
    );
}
