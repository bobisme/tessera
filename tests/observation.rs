use std::{fs, path::Path, process::Command};
use tessera::observe::events::code::{kind as k, outcome as o};
use tessera::observe::{
    CapturePolicy, Classification, ContractKind, Dictionary, Grant, Location, MatchKind, Mode,
    Policy, Rename, WorkKind,
    events::{self, Application, MetadataCapture, MetadataRecorder, OperationOutcome, Recording},
};

fn metadata_grant() -> CapturePolicy {
    CapturePolicy::new(
        Grant::Metadata,
        Grant::Metadata,
        Grant::Metadata,
        Grant::Metadata,
    )
}

fn record(
    graph: &tessera::Graph,
    mode: Mode,
    input: Vec<i64>,
    capacity: usize,
) -> (
    Result<tessera::RunOutput, tessera::ExecutionFailure>,
    Recording,
) {
    MetadataRecorder::new(
        graph,
        mode,
        metadata_grant(),
        Classification::Public,
        capacity,
    )
    .unwrap()
    .run_with(input, ToString::to_string)
}

fn event_rows(recording: &Recording) -> Vec<(u32, u32, u32)> {
    recording
        .events
        .iter()
        .map(|event| (event.kind, event.work, event.outcome))
        .collect()
}

fn validate_recording(recording: &Recording) -> events::Report {
    recording
        .header
        .check_dictionary(&recording.dictionary)
        .unwrap();
    let bytes = events::encode(
        &recording.header,
        &recording.events,
        Some(&recording.trailer),
    )
    .unwrap();
    events::decode(&bytes).unwrap().validate().unwrap()
}

fn local(path: &Path, text: &str) -> Dictionary {
    fs::write(path, text).unwrap();
    Dictionary::inspect_path(path, None, None, Mode::Optimized, Policy::LocalSource).unwrap()
}

#[test]
fn day1_inventory_distinguishes_dispatch_from_graph_slots() {
    let text = include_str!("../examples/day1.tes");
    let graph = tessera::parse(text).unwrap();
    let optimized = graph.execution_dictionary(Mode::Optimized).unwrap();
    let reference = graph.execution_dictionary(Mode::Reference).unwrap();
    assert_eq!(optimized.operations.len(), 7);
    assert_eq!(optimized.slots[0].producer, None);
    assert_eq!(optimized.results, [4, 7]);
    assert_eq!(optimized.operations, reference.operations);
    assert_eq!(
        optimized.work.iter().filter(|work| work.selected).count(),
        7
    );
    for producer in [2, 5] {
        let is_prefix = |w: &&tessera::observe::Work| {
            w.kind == WorkKind::StableFrequencyPrefix && w.operations == [producer]
        };
        assert!(optimized.work.iter().find(is_prefix).unwrap().selected);
        assert!(!reference.work.iter().find(is_prefix).unwrap().selected);
        let take = optimized
            .work
            .iter()
            .find(|w| w.operations == [producer + 1])
            .unwrap();
        assert!(take.selected);
        assert_eq!(take.kind, WorkKind::Interpret);
    }
}

#[test]
fn day1_records_completions_from_the_selected_execution() {
    let graph = tessera::parse(include_str!("../examples/day1.tes")).unwrap();
    let admitted = (k::ADMISSION, 0, o::OK);
    for (mode, second, fifth) in [(Mode::Reference, 3, 9), (Mode::Optimized, 4, 10)] {
        let input = vec![1, 2, 3];
        let ordinary = graph
            .run_output(input.clone(), mode == Mode::Reference)
            .unwrap();
        let (output, recording) = record(&graph, mode, input, 64);
        let output = output.unwrap();
        assert!(output.trace.is_empty());
        assert_eq!(output.fields, ordinary.fields);
        assert_eq!(output.to_string(), "⟨most: 6, least: 6⟩");
        assert_eq!(
            event_rows(&recording),
            [admitted]
                .into_iter()
                .chain([1, second, 5, 7, fifth, 11, 13].map(|id| (k::ATTEMPT, id, o::OK)))
                .collect::<Vec<_>>()
        );
        let report = validate_recording(&recording);
        assert!(report.complete);
        assert_eq!(report.attempts.value, 7);
        assert!(matches!(report.application, Some(Application::Ok)));

        let input = vec![1, 1, 2];
        let ordinary = graph
            .run_with_failure(input.clone(), mode == Mode::Reference, ToString::to_string)
            .err()
            .unwrap();
        let (output, recording) = record(&graph, mode, input, 64);
        assert_eq!(output.err().unwrap(), ordinary);
        assert_eq!(ordinary.class, tessera::FailureClass::Bounds);
        assert_eq!(
            ordinary.message,
            "line 3: take 3 requires length ≥ 3, got 2 (from %2)"
        );
        assert_eq!(
            event_rows(&recording),
            [
                admitted,
                (k::ATTEMPT, 1, o::OK),
                (k::ATTEMPT, second, o::OK),
                (k::ATTEMPT, 5, o::BOUNDS),
            ]
        );
        let report = validate_recording(&recording);
        assert!(report.complete);
        assert_eq!(report.attempts.value, 3);
        assert!(matches!(report.application, Some(Application::Failed)));
    }
}

#[test]
fn rejected_admission_cannot_support_a_successful_run_or_an_older_schema() {
    let graph = tessera::parse("requires input nonempty\nf(xs) ← sum xs").unwrap();
    let (_, mut recording) = record(&graph, Mode::Reference, vec![], 8);
    assert!(validate_recording(&recording).complete);
    recording.trailer.application = Application::Ok;
    assert!(!validate_recording(&recording).complete);
    recording.trailer.application = Application::Failed;
    recording.header.minor = 1;
    assert!(!validate_recording(&recording).complete);
}

#[test]
fn recorder_stops_at_the_first_rejected_clause() {
    let graph = tessera::parse(
        "requires input nonempty\n\
         requires input length ≥ 2\n\
         ensures result length = input\n\
         ensures result nondecreasing\n\
         ensures result nonempty\n\
         f(xs) ← xs → reverse\n",
    )
    .unwrap();
    let (result, rejected) = record(&graph, Mode::Optimized, vec![1], 64);
    assert_eq!(
        result.err().unwrap().class,
        tessera::FailureClass::Precondition
    );
    assert_eq!(
        event_rows(&rejected),
        [
            (k::ATTEMPT, 3, o::OK),
            (k::ATTEMPT, 4, o::PRECONDITION),
            (k::ADMISSION, 0, o::PRECONDITION),
        ]
    );
    assert!(validate_recording(&rejected).complete);
    let (result, rejected) = record(&graph, Mode::Optimized, vec![1, 2], 64);
    assert_eq!(
        result.err().unwrap().class,
        tessera::FailureClass::Postcondition
    );
    assert_eq!(
        event_rows(&rejected),
        [
            (k::ATTEMPT, 3, o::OK),
            (k::ATTEMPT, 4, o::OK),
            (k::ADMISSION, 0, o::OK),
            (k::ATTEMPT, 1, o::OK),
            (k::ATTEMPT, 5, o::OK),
            (k::ATTEMPT, 6, o::POSTCONDITION),
        ]
    );
    assert!(validate_recording(&rejected).complete);
    let (result, accepted) = record(&graph, Mode::Optimized, vec![2, 1], 64);
    assert!(result.is_ok());
    assert_eq!(event_rows(&accepted).last(), Some(&(k::ATTEMPT, 7, o::OK)));
    assert!(validate_recording(&accepted).complete);
}

#[test]
fn exhausted_recording_keeps_the_prefix_and_independent_application_failure() {
    let graph = tessera::parse(include_str!("../examples/day1.tes")).unwrap();
    for capacity in [0, 2] {
        let (result, recording) = record(&graph, Mode::Reference, vec![1, 1, 2], capacity);
        assert_eq!(result.err().unwrap().class, tessera::FailureClass::Bounds);
        let expected = [(k::ADMISSION, 0, o::OK), (k::ATTEMPT, 1, o::OK)];
        assert_eq!(event_rows(&recording), expected[..capacity]);
        assert_eq!(recording.trailer.sequences[&1].value, 4);
        assert_eq!(
            recording.trailer.loss["integer_metadata"].value,
            4 - capacity as u64
        );
        let report = validate_recording(&recording);
        assert!(!report.complete);
        assert!(matches!(report.application, Some(Application::Failed)));
    }
}

#[test]
fn recorder_reports_specialized_indexed_and_rank_work() {
    for (source, input, specialized) in [
        (
            "ensures result pair-distance-of input\nf(xs) ← ∑i,j (xs[i] - xs[j])²\n",
            vec![1, 2, 3],
            WorkKind::LinearDistance,
        ),
        (
            "f(xs) ← xs → selectRank(1/2, lower)\n",
            vec![1, 2, 3],
            WorkKind::PartitionRank,
        ),
    ] {
        let graph = tessera::parse(source).unwrap();
        for (mode, kind) in [
            (Mode::Optimized, specialized),
            (Mode::Reference, WorkKind::Interpret),
        ] {
            let (result, recording) = record(&graph, mode, input.clone(), 64);
            assert_eq!(
                result.unwrap().fields,
                graph
                    .run_output(input.clone(), mode == Mode::Reference)
                    .unwrap()
                    .fields
            );
            let attempt = &recording.events[1];
            assert_eq!(attempt.kind, k::ATTEMPT);
            assert_eq!(attempt.outcome, o::OK);
            let work = recording
                .dictionary
                .work
                .iter()
                .find(|w| w.id == attempt.work as usize)
                .unwrap();
            assert!(work.selected);
            assert_eq!(work.kind, kind);
        }
        if specialized == WorkKind::LinearDistance {
            let (result, recording) = record(&graph, Mode::Optimized, vec![0, i64::MAX], 64);
            assert_eq!(
                result.err().unwrap().class,
                tessera::FailureClass::Arithmetic
            );
            assert_eq!(
                event_rows(&recording),
                [(k::ADMISSION, 0, o::OK), (k::ATTEMPT, 2, o::ARITHMETIC)]
            );
            assert!(validate_recording(&recording).complete);
        }
    }
}

#[test]
fn attached_recorder_withholds_restricted_metadata_and_omits_private_values() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private-input-ry83");
    let sentinel = "-713456789038282111";
    fs::write(&path, sentinel).unwrap();
    let input: i64 = fs::read_to_string(path).unwrap().parse().unwrap();
    let graph =
        tessera::parse("# private-source-fk59\nensures result positive\nf(xs) ← xs → product\n")
            .unwrap();
    for (policy, classification) in [
        (CapturePolicy::default(), Classification::Public),
        (metadata_grant(), Classification::Secret),
        (metadata_grant(), Classification::Unknown),
    ] {
        let refused = MetadataRecorder::new(&graph, Mode::Optimized, policy, classification, 64);
        assert_eq!(refused.err().unwrap(), "observation withheld by policy");
    }
    // The caller authorizes the fact of rejection, but raw and derived
    // application values stay private even with that metadata grant.
    let (result, recording) = record(&graph, Mode::Optimized, vec![input, 2], 64);
    let derived = (input * 2).to_string();
    assert!(result.err().unwrap().message.contains(&derived));
    assert_eq!(
        event_rows(&recording).last(),
        Some(&(k::ATTEMPT, 3, o::POSTCONDITION))
    );
    assert!(validate_recording(&recording).complete);
    for bytes in [
        serde_json::to_vec(&recording.dictionary).unwrap(),
        serde_json::to_vec(&recording.events).unwrap(),
        events::encode(
            &recording.header,
            &recording.events,
            Some(&recording.trailer),
        )
        .unwrap(),
    ] {
        for forbidden in [
            sentinel,
            &derived,
            "private-input-ry83",
            "private-source-fk59",
            "got ",
        ] {
            assert!(
                !bytes
                    .windows(forbidden.len())
                    .any(|bytes| bytes == forbidden.as_bytes())
            );
        }
    }
}

#[test]
fn local_source_identity_matches_exact_bytes_and_trivia_free_sites() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("sorted.tes");
    let before = "# private comment\r\nf(xs) ← xs → sort → take 2\r\n";
    let after = "# changed\r\n\r\nf(xs) ← xs → sort → take   2\r\n";
    let old = local(&file, before);
    let new = local(&file, after);
    let snapshot = &old.sources.as_ref().unwrap().snapshots[0];
    assert!(snapshot.matches_text(before));
    assert!(!snapshot.matches_text(after));
    assert_ne!(old.recipe_id, new.recipe_id);
    assert_ne!(old.id, new.id);
    assert!(
        old.match_sites(&old, &[])
            .iter()
            .all(|row| row.kind == MatchKind::Exact)
    );
    let matches = old.match_sites(&new, &[]);
    assert_eq!(matches.len(), 2);
    assert!(
        matches
            .iter()
            .all(|row| row.kind == MatchKind::Structural && !row.dependency_drift)
    );
    let site = &old.sources.as_ref().unwrap().sites[old.operations[1].origin.unwrap()];
    let Location::Expression { line, bytes } = &site.location else {
        panic!("expected authored take expression, got {:?}", site.location);
    };
    assert_eq!(*line, 1);
    assert_eq!(&before[bytes.clone()], "take 2");
    let changed = local(&file, &after.replace("take   2", "take   3"));
    assert_ne!(new.plan_id, changed.plan_id);
    let other_root = tempfile::tempdir().unwrap();
    assert_eq!(local(&other_root.path().join("sorted.tes"), after), new);
}

#[test]
fn resolved_shared_calls_and_explicit_rename_candidates() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let lib = dir.path().join("helpers.tes");
    let initial = "pub earlier(xs) ← xs → sort\npub other(xs) ← xs → sort\n";
    fs::write(&lib, initial).unwrap();
    let caller = |left, right| {
        format!("use helpers as h\nmain(xs) ← ⟨left: h.{left} xs ∥ right: h.{right} xs⟩\n")
    };
    let old = local(&file, &caller("earlier", "earlier"));
    assert_eq!(old.operations.len(), 1);
    assert_eq!(old.calls.len(), 2);
    assert_eq!(old.calls[0].expansion, old.calls[1].expansion);
    assert_ne!(old.calls[0].origin, old.calls[1].origin);
    assert_eq!(old.results, [1, 1]);
    let source = old.sources.as_ref().unwrap();
    let old_site = &source.sites[old.operations[0].origin.unwrap()];
    let old_definition = old_site.definition.unwrap();
    assert_eq!(old.operations[0].expansion, Some(old.calls[0].id));
    assert_eq!(source.snapshots.len(), 2);

    fs::write(&lib, initial.replace("earlier", "renamed")).unwrap();
    let new = local(&file, &caller("renamed", "other"));
    let sources = new.sources.as_ref().unwrap();
    let targets = new
        .operations
        .iter()
        .map(|op| sources.sites[op.origin.unwrap()].definition.unwrap())
        .collect::<Vec<_>>();
    let classify = |renames: &[Rename]| old.match_sites(&new, renames)[old_site.id].kind;
    assert_eq!(classify(&[]), MatchKind::Unmatched);
    let map = |new_definition| Rename {
        old_definition,
        new_definition,
    };
    assert_eq!(classify(&[map(targets[0])]), MatchKind::Candidate);
    assert_eq!(
        classify(&[map(targets[0]), map(targets[1])]),
        MatchKind::Unmatched
    );

    fs::write(&lib, initial.replace("sort", "reverse")).unwrap();
    let moved = local(&file, &caller("earlier", "earlier"));
    let call = old.calls[0].origin.unwrap();
    let comparison = &old.match_sites(&moved, &[])[call];
    assert_eq!(comparison.kind, MatchKind::Structural);
    assert!(comparison.dependency_drift);
}

#[test]
fn contracts_have_their_own_work_and_local_source_is_explicit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("confidential_filename.tes");
    let text = "# my_private_label\nrequires input length ≥ 987654321\nensures result nondecreasing\nf(x) ← x → sort\n";
    let local = local(&path, text);
    assert_eq!(local.contracts.len(), 2);
    assert_eq!(local.contracts[0].kind, ContractKind::Requires);
    assert_eq!(local.contracts[1].kind, ContractKind::Ensures);
    assert_eq!(local.work[1].kind, WorkKind::CheckRequires);
    assert_eq!(local.work[2].kind, WorkKind::CheckEnsures);
    let cli = |flag| {
        let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["plan", path.to_str().unwrap(), flag])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let json = String::from_utf8(output.stdout).unwrap();
        for secret in ["my_private_label", "confidential_filename", "987654321"] {
            assert!(!json.contains(secret), "{json}");
        }
        serde_json::from_str::<Dictionary>(&json).unwrap()
    };
    let metadata = cli("--dictionary");
    assert_eq!(metadata.policy, Policy::Metadata);
    assert!(metadata.sources.is_none());
    assert!(metadata.recipe_id.is_none());
    assert!(metadata.plan_id.is_none());
    assert_ne!(cli("--dictionary").id, metadata.id);
    assert_eq!(cli("--dictionary-source"), local);
}

#[test]
fn capture_intersects_grants_before_loading_or_fingerprinting_source() {
    use Classification::{Public, Secret, Unknown};
    use Grant::{Deny, Metadata, Source};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private_observation_input.tes");
    let inspect = |policy, metadata, source| {
        Dictionary::inspect_path_with_capture(
            &path,
            None,
            None,
            Mode::Optimized,
            policy,
            metadata,
            source,
        )
    };
    for policy in [
        CapturePolicy::default(),
        CapturePolicy::new(Deny, Source, Source, Source),
        CapturePolicy::new(Source, Deny, Source, Source),
        CapturePolicy::new(Source, Source, Deny, Source),
        CapturePolicy::new(Source, Source, Source, Deny),
    ] {
        assert_eq!(
            inspect(policy, Public, Public).unwrap_err(),
            "observation withheld by policy"
        );
    }
    let authorized = CapturePolicy::new(Source, Source, Source, Source);
    assert_eq!(
        inspect(authorized, Unknown, Public).unwrap_err(),
        "observation withheld by policy"
    );

    let text = "# password_echo_sentinel\nf(xs) ← xs → take 987654321\n";
    fs::write(&path, text).unwrap();
    for (policy, source) in [
        (authorized, Public.derived_with(Unknown)),
        (authorized, Public.derived_with(Secret)),
        (CapturePolicy::new(Metadata, Source, Source, Source), Public),
        (CapturePolicy::new(Source, Metadata, Source, Source), Public),
        (CapturePolicy::new(Source, Source, Metadata, Source), Public),
        (CapturePolicy::new(Source, Source, Source, Metadata), Public),
    ] {
        let dictionary = inspect(policy, Public, source).unwrap();
        assert_eq!(dictionary.policy, Policy::Metadata);
        assert!(dictionary.sources.is_none());
        assert!(dictionary.plan_id.is_none());
        assert!(dictionary.recipe_id.is_none());
        assert_ne!(dictionary.id, inspect(policy, Public, source).unwrap().id);
        let json = serde_json::to_string(&dictionary).unwrap();
        for secret in [
            "private_observation_input",
            "password_echo_sentinel",
            "987654321",
        ] {
            assert!(!json.contains(secret));
        }
    }
    assert!(
        inspect(authorized, Public, Public)
            .unwrap()
            .sources
            .is_some()
    );

    // Parser errors must not return an arbitrary fragment of source.
    fs::write(&path, "f(xs) ← password_echo_sentinel xs\n").unwrap();
    for flag in ["--dictionary", "--dictionary-source"] {
        let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["plan", path.to_str().unwrap(), flag])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("dictionary unavailable"));
        assert!(!stderr.contains("password_echo_sentinel"));
        assert!(!stderr.contains("private_observation_input"));
    }
}

#[test]
fn metadata_capture_keeps_input_and_echoed_password_out_of_evidence() {
    use Classification::{Public, Secret, Sensitive, Unknown};
    use Grant::Metadata;

    const INPUT: i64 = 713_456_789_038_282_111;
    const PASSWORD: &str = "echoed-password-wz3p8z";
    let path = tempfile::tempdir().unwrap();
    let input_path = path.path().join("private-input-path-xt09");
    fs::write(&input_path, INPUT.to_string()).unwrap();
    let input = fs::read_to_string(&input_path).unwrap().parse().unwrap();
    let graph = tessera::parse("f(xs) ← xs → sort → take 987654321\n").unwrap();
    let run = || graph.run(vec![input; 113], false).unwrap_err();

    // Simulate a trusted host adding credentials to its separate application
    // diagnostic. The integer interpreter has no request or retry provider.
    let url = format!("https://operator:{PASSWORD}@example.invalid");
    let derived_label = format!("retry {url}");
    let application_error = format!("{}: cannot open {} via {url}", run(), input_path.display());
    assert!(application_error.contains(PASSWORD));
    assert!(application_error.contains("987654321"));
    assert!(application_error.contains("got 113"));

    let grant = CapturePolicy::new(Metadata, Metadata, Metadata, Metadata);
    let admit = |policy, classification| {
        MetadataCapture::new(&graph, Mode::Reference, policy, classification)
    };
    for (policy, classification) in [
        (CapturePolicy::default(), Public),
        (grant, Public.derived_with(Secret).derived_with(Public)),
        (grant, Public.derived_with(Sensitive)),
        (grant, Unknown.derived_with(Public)),
    ] {
        let Err(error) = admit(policy, classification) else {
            panic!("protected region admitted");
        };
        assert_eq!(error, "observation withheld by policy");
    }

    // This producer publishes only an independently authorized generic
    // outcome. It has no parameter for the application diagnostic or label.
    let mut capture = admit(grant, Public).unwrap();
    assert_eq!(
        run(),
        application_error.split(": cannot open").next().unwrap()
    );
    let header = capture.header().clone();
    header.check_dictionary(capture.dictionary()).unwrap();
    let dictionary = serde_json::to_vec(capture.dictionary()).unwrap();
    let selected: Vec<u32> = capture
        .dictionary()
        .work
        .iter()
        .filter(|work| work.selected)
        .map(|work| u32::try_from(work.id).unwrap())
        .collect();
    let buffer = [
        capture
            .completed(selected[0], OperationOutcome::Ok)
            .unwrap(),
        capture
            .completed(selected[1], OperationOutcome::Failed)
            .unwrap(),
    ];
    assert!(
        capture
            .completed(selected[0], OperationOutcome::Ok)
            .is_err()
    );
    let trailer = capture.finish(Application::Failed, Default::default());
    assert_eq!(trailer.sequences[&1].value, 2);
    let wire = events::encode(&header, &buffer, Some(&trailer)).unwrap();
    let loaded = events::decode(&wire).unwrap();
    let report = loaded.validate().unwrap();
    assert!(report.complete);
    assert_eq!(report.attempts.value, 2);
    assert!(matches!(report.application, Some(Application::Failed)));
    assert!(report.clocks.is_empty());
    assert!(buffer.iter().all(|event| event.tick == 0));

    let artifact = path.path().join("trace.events");
    fs::write(&artifact, &wire).unwrap();
    let query = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["events", "check"])
        .arg(&artifact)
        .output()
        .unwrap();
    assert!(query.status.success());
    assert!(query.stderr.is_empty());
    let exported_report = serde_json::to_vec(&report).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&query.stdout).unwrap(),
        serde_json::from_slice::<serde_json::Value>(&exported_report).unwrap()
    );
    let input_text = INPUT.to_string();
    let password_digest = blake3::hash(PASSWORD.as_bytes()).to_hex().to_string();
    let label_digest = blake3::hash(derived_label.as_bytes()).to_hex().to_string();
    for bytes in [
        dictionary,
        serde_json::to_vec(&buffer).unwrap(),
        fs::read(&artifact).unwrap(),
        query.stdout,
        exported_report,
    ] {
        for sentinel in [
            input_text.as_str(),
            "private-input-path-xt09",
            "987654321",
            "got 113",
            PASSWORD,
            &url,
            &derived_label,
            &password_digest,
            &label_digest,
        ] {
            assert!(
                !bytes
                    .windows(sentinel.len())
                    .any(|part| part == sentinel.as_bytes())
            );
        }
    }

    let mut tampered = buffer;
    tampered[0].tick = INPUT as u64;
    assert_eq!(
        events::encode(&header, &tampered, Some(&trailer)).unwrap_err(),
        "untimed event has a tick"
    );
}

#[test]
fn package_closure_and_nested_shared_expansion() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (name, dependencies, file, text) in [
        (
            "main",
            "helper={path='../helper'}",
            "main.tes",
            "use helper as h\nrelay(xs) ← h.ordered(xs)\nmain(xs) ← ⟨a: relay(xs) ∥ b: relay(xs)⟩\n",
        ),
        ("helper", "", "lib.tes", "pub ordered(xs) ← xs → sort\n"),
    ] {
        let package = root.join(name);
        fs::create_dir_all(package.join("src")).unwrap();
        fs::write(
            package.join("tessera.toml"),
            format!("[package]\nname='{name}'\nversion='0.1.0'\n[dependencies]\n{dependencies}\n"),
        )
        .unwrap();
        fs::write(package.join("src").join(file), text).unwrap();
    }
    let load = || {
        Dictionary::inspect_path(
            &root.join("main"),
            None,
            None,
            Mode::Optimized,
            Policy::LocalSource,
        )
        .unwrap()
    };
    let dictionary = load();
    let sources = dictionary.sources.as_ref().unwrap();
    assert_eq!(sources.packages.len(), 2);
    assert_eq!(sources.snapshots.len(), 2);
    assert_eq!(sources.packages[sources.root].dependencies[0].package, 1);
    assert_eq!(dictionary.results, [1, 1]);
    let nested = &dictionary.calls[dictionary.operations[0].expansion.unwrap()];
    let expanded = &dictionary.calls[nested.parent.unwrap()];
    let shared = dictionary
        .calls
        .iter()
        .find(|call| call.id != expanded.id && call.expansion == expanded.id)
        .unwrap();
    assert_ne!(shared.origin, expanded.origin);
    assert_eq!(sources.sites[nested.origin.unwrap()].snapshot, 0);
    assert_eq!(
        sources.sites[dictionary.operations[0].origin.unwrap()].snapshot,
        1
    );
    fs::write(
        root.join("helper/src/lib.tes"),
        "pub ordered(xs) ← xs → reverse\n",
    )
    .unwrap();
    assert_ne!(dictionary.recipe_id, load().recipe_id);
}
