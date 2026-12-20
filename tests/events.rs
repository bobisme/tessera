use serde_json::{Value, json};
use tessera::observe::events::{
    code::{kind as k, outcome as o, role as r},
    *,
};

fn fixture() -> Run {
    let header = serde_json::from_value(json!({
        "major":1,"minor":0,"dictionary":"D","run":"R","channels":["spans"],
        "filters":[],"permitted_fields":[],"required_features":[],
        "producers":{"1":1,"2":2,"3":2},
        "clocks":{"1":{"kind":"monotonic","unit":"ns"},"2":{"kind":"device","unit":"tick"}},
        "work":{"7":[1],"8":[2],"9":[3],"10":[4],"11":[5,6],"12":[7]}
    }))
    .unwrap();
    let trailer=serde_json::from_value(json!({
        "sequences":{"1":{"value":"8","overflow":false},"2":{"value":"2","overflow":false},"3":{"value":"2","overflow":false}},
        "loss":{"spans":{"value":"0","overflow":false}},"collection_complete":true,"application":"failed"
    })).unwrap();
    let doc = include_str!("../notes/observability/events.md");
    type Row = (
        u32,
        u64,
        String,
        u32,
        u32,
        u32,
        String,
        u64,
        Vec<String>,
        String,
    );
    let rows: Vec<Row> = serde_json::from_str(
        doc.split("```json\n")
            .nth(1)
            .unwrap()
            .split("```")
            .next()
            .unwrap(),
    )
    .unwrap();
    let events = rows
        .into_iter()
        .map(
            |(producer, sequence, kind, invocation, work, attempt, clock, tick, links, outcome)| {
                let kind = match kind.as_str() {
                    "begin" => k::BEGIN,
                    "end" => k::END,
                    "use" => k::USE,
                    "attempt" => k::ATTEMPT,
                    "enqueue" => k::ENQUEUE,
                    _ => panic!(),
                };
                let outcome = match outcome.as_str() {
                    "ok" => o::OK,
                    "pending" => o::PENDING,
                    "accepted" => o::ACCEPTED,
                    "timeout" => o::TIMEOUT,
                    _ => panic!(),
                };
                let links = links
                    .iter()
                    .map(|s| {
                        let mut parts = s.split(':');
                        let role = match parts.next().unwrap() {
                            "begin" => r::BEGIN,
                            "value" => r::VALUE,
                            "launch" => r::LAUNCH,
                            "retry" => r::RETRY,
                            _ => panic!(),
                        };
                        (
                            role,
                            Id {
                                producer: parts.next().unwrap().parse().unwrap(),
                                sequence: parts.next().unwrap().parse().unwrap(),
                            },
                        )
                    })
                    .collect();
                Event {
                    id: Id { producer, sequence },
                    kind,
                    invocation,
                    work,
                    attempt,
                    clock: if clock == "host" { 1 } else { 2 },
                    tick,
                    links,
                    outcome,
                }
            },
        )
        .collect();
    Run {
        header,
        events,
        trailer: Some(trailer),
        truncated: false,
        unknown_required: false,
    }
}

fn bytes(run: &Run) -> Vec<u8> {
    encode(&run.header, &run.events, run.trailer.as_ref()).unwrap()
}

#[test]
fn authorized_export_projects_links_spans_and_loss_without_free_text_or_clocks() {
    use std::path::Path;
    use tessera::observe::{
        CapturePolicy, Classification, Grant,
        export::{DestinationGrant, Input},
    };

    let local = Path::new("export.json");
    let metadata = Grant::Metadata;
    let allowed = CapturePolicy::new(metadata, metadata, metadata, metadata);
    for denied in [
        DestinationGrant::new(local, Grant::Deny).authorize(local, allowed, Classification::Public),
        DestinationGrant::new(local, metadata).authorize(
            Path::new("./export.json"),
            allowed,
            Classification::Public,
        ),
        DestinationGrant::new(local, metadata).authorize(
            local,
            CapturePolicy::new(metadata, Grant::Deny, metadata, metadata),
            Classification::Public,
        ),
        DestinationGrant::new(local, metadata).authorize(local, allowed, Classification::Secret),
        DestinationGrant::new(local, metadata).authorize(local, allowed, Classification::Unknown),
    ] {
        assert!(denied.is_err());
    }
    let destination = DestinationGrant::new(local, Grant::Source)
        .authorize(local, allowed, Classification::Public)
        .unwrap();

    let mut run = fixture();
    let password = "secret-password-marker";
    let url = format!("https://private.example/{password}");
    let fingerprint = blake3::hash(password.as_bytes()).to_hex().to_string();
    run.header.run = fingerprint.clone();
    run.header.dictionary = "the-private-dictionary".into();
    run.header.filters.push(url.clone());
    run.header.permitted_fields.insert(password.into());
    run.header.clocks.get_mut(&2).unwrap().kind = Domain::Virtual;
    run.header.clocks.get_mut(&2).unwrap().epoch = Some("private-epoch".into());
    run.header.clocks.get_mut(&2).unwrap().unit = "private-unit".into();
    run.header.channels.insert(url.clone());
    let trailer = run.trailer.as_mut().unwrap();
    trailer.loss.insert(
        url.clone(),
        Count {
            value: u64::MAX,
            overflow: true,
        },
    );
    trailer.sequences.get_mut(&1).unwrap().add(2);

    let prepare =
        |run: &Run, salvage| destination.prepare(&bytes(run), Input::BinaryEvents, salvage);
    let payload = String::from_utf8(prepare(&run, false).unwrap()).unwrap();
    for private in [
        password,
        &url,
        &fingerprint,
        "the-private-dictionary",
        "private-epoch",
        "private-unit",
        "\"tick\"",
    ] {
        assert!(!payload.contains(private), "{payload}");
    }
    let view: Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(view["spans"].as_array().unwrap().len(), 3);
    assert_eq!(
        view["links"][0],
        json!({"event":{"producer":1,"sequence":"3"},"role":r::VALUE,
               "target":{"producer":1,"sequence":"2"}})
    );
    assert_eq!(view["links"].as_array().unwrap().len(), 5);
    assert_eq!(view["counters"]["observed_attempts"]["value"], "2");
    assert_eq!(view["counters"]["observed_consumers"]["value"], "2");
    assert_eq!(view["collection"]["sequence_gaps"]["value"], "2");
    assert_eq!(view["collection"]["complete"], false);
    assert_eq!(view["collection"]["application"], "failed");
    assert_eq!(
        view["collection"]["loss"],
        json!([{"value":"0","overflow":false},{"value":u64::MAX.to_string(),"overflow":true}])
    );
    for omission in [
        "graph_inventory_and_origins",
        "clock_domains_and_timestamps_including_virtual_time",
        "proof_status",
        "replay_data",
    ] {
        assert!(
            view["omissions"]
                .as_array()
                .unwrap()
                .contains(&json!(omission))
        );
    }

    run.trailer = None;
    run.events.remove(1); // Leave an unfinished span and two dangling links.
    assert!(prepare(&run, false).is_err());
    let view: Value = serde_json::from_slice(&prepare(&run, true).unwrap()).unwrap();
    assert_eq!(view["collection"]["complete"], false);
    assert_eq!(view["collection"]["loss"], Value::Null);
    assert_eq!(
        view["collection"]["unfinished"].as_array().unwrap().len(),
        1
    );
    assert_eq!(view["collection"]["orphans"].as_array().unwrap().len(), 2);
    assert_eq!(view["links"].as_array().unwrap().len(), 3);
}

#[test]
fn binds_the_actual_work_inventory_and_rejects_stale_ids() {
    use tessera::observe::Mode;
    let dictionary = tessera::parse(include_str!("../examples/day1.tes"))
        .unwrap()
        .execution_dictionary(Mode::Optimized)
        .unwrap();
    let mut h = fixture().header;
    assert!(h.check_dictionary(&dictionary).is_err());
    h.dictionary = dictionary.id.clone();
    h.work = dictionary
        .work
        .iter()
        .map(|w| {
            (
                w.id as u32,
                w.operations.iter().map(|&op| op as u32).collect(),
            )
        })
        .collect();
    h.check_dictionary(&dictionary).unwrap();
    h.work.pop_last();
    assert!(h.check_dictionary(&dictionary).is_err());
}

#[test]
fn documented_run_distinguishes_consumers_attempts_and_completion() {
    let mut run = fixture();
    let report = decode(&bytes(&run)).unwrap().validate().unwrap();
    assert!(report.complete, "{:?}", report.issues);
    assert_eq!(report.consumers.value, 2);
    assert_eq!(report.attempts.value, 2);
    assert_eq!(report.results.value, 0);
    assert_eq!(report.spans.len(), 3);
    assert_eq!(report.clocks[&2].busy.value, 20);
    assert_eq!(report.clocks[&2].overlap.value, 7);
    assert_eq!(report.clocks[&1].busy.value, 4);
    assert!(matches!(report.application, Some(Application::Failed)));
    let mut result = run.events[5].clone();
    result.links = vec![(r::FINAL, result.id)];
    result.kind = k::RESULT;
    result.attempt = 0;
    result.id.sequence = 9;
    result.tick = u64::MAX;
    run.events.push(result);
    run.trailer
        .as_mut()
        .unwrap()
        .sequences
        .get_mut(&1)
        .unwrap()
        .add(1);
    let wire = bytes(&run);
    let loaded = decode(&wire).unwrap();
    assert_eq!(loaded.validate().unwrap().results.value, 1);
    assert_eq!(
        json!(loaded.events.last().unwrap())["tick"],
        u64::MAX.to_string()
    );
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), wire).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["events", "check"])
        .arg(file.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", out.stderr);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["complete"], true);
    assert_eq!(report["clocks"]["2"]["busy"]["value"], "20");

    #[cfg(unix)]
    {
        let dir = tempfile::tempdir().unwrap();
        let export = dir.path().join("handoff.json");
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["trace", "export"])
            .arg(file.path())
            .arg("--to")
            .arg(&export)
            .arg("--events")
            .output()
            .unwrap();
        assert!(out.status.success(), "{:?}", out.stderr);
        assert!(out.stdout.is_empty());
        let payload: Value = serde_json::from_slice(&std::fs::read(export).unwrap()).unwrap();
        assert_eq!(payload["collection"]["complete"], true);
        assert_eq!(payload["spans"].as_array().unwrap().len(), 3);
        assert_eq!(payload["counters"]["observed_results"]["value"], "1");
    }
}

#[test]
fn untimed_spans_close_without_creating_zero_duration_measurements() {
    let mut run = fixture();
    run.header.minor = 1;
    let clock = run.header.clocks.get_mut(&1).unwrap();
    clock.kind = Domain::Untimed;
    clock.unit = "none".into();
    for event in run.events.iter_mut().filter(|event| event.clock == 1) {
        event.tick = 0;
    }
    let report = decode(&bytes(&run)).unwrap().validate().unwrap();
    assert!(report.complete);
    assert!(report.unfinished.is_empty());
    assert_eq!(report.spans.len(), 2);
    assert_eq!(report.clocks.keys().copied().collect::<Vec<_>>(), [2]);
}

#[test]
fn truncation_keeps_only_complete_frames_and_marks_loss() {
    let run = fixture();
    let wire = bytes(&run);
    for i in 0..wire.len() {
        if let Ok(prefix) = decode(&wire[..i]) {
            let report = prefix.validate().unwrap();
            assert!(!report.complete);
            assert!(report.application.is_none());
        }
    }
    let mut partial = fixture();
    partial.events.pop();
    partial.events.remove(1);
    let report = partial.validate().unwrap();
    assert_eq!(report.orphans.len(), 2);
    assert_eq!(report.unfinished.len(), 2);
    assert_eq!(report.gaps.value, 2);
    assert!(!report.complete);
    let mut missing = fixture();
    let trailer = missing.trailer.as_mut().unwrap();
    trailer.sequences.remove(&2);
    let loss = trailer.loss.get_mut("spans").unwrap();
    loss.add(u64::MAX);
    loss.add(1);
    assert!(loss.overflow);
    assert_eq!(loss.value, u64::MAX);
    let report = missing.validate().unwrap();
    assert!(report.issues.contains("counter overflow"));
    assert!(report.issues.contains("incomplete trailer inventory"));
}

#[test]
fn causal_integrity_and_incomparable_clocks() {
    let mut run = fixture();
    let id = run.events[1].id;
    run.events[0].links.push((r::PARENT, id));
    assert_eq!(run.validate().unwrap_err(), "causal cycle");
    let mut run = fixture();
    run.events.push(run.events[0].clone());
    assert!(run.validate().is_err());
    let mut run = fixture();
    run.events[5].links[0].1.sequence = 2;
    assert!(
        run.validate()
            .unwrap()
            .issues
            .contains("incompatible causal endpoint")
    );
    let mut run = fixture();
    run.events[11].clock = 1;
    run.events[11].id = Id {
        producer: 1,
        sequence: 9,
    };
    run.trailer = None;
    let report = run.validate().unwrap();
    assert!(report.issues.contains("incomparable clock domains"));
    assert_eq!(report.clocks[&2].busy.value, 7);
    let mut run = fixture();
    run.header.clocks.get_mut(&1).unwrap().kind = Domain::Virtual;
    assert!(run.validate().is_err());
}

#[test]
fn extension_lengths_and_required_features_are_explicit() {
    let mut run = fixture();
    let header = encode(&run.header, &[], None).unwrap();
    let mut wire = bytes(&run);
    let pos = header.len();
    let end = pos + 1 + wire[pos] as usize;
    wire[pos] += 4;
    wire.splice(end..end, [2, 2, 255, 255]);
    assert!(decode(&wire).unwrap().validate().unwrap().complete);
    wire[end] = 3;
    assert!(!decode(&wire).unwrap().validate().unwrap().complete);
    wire[end + 1] = 3;
    assert!(decode(&wire).is_err());
    run.events[3].kind = 47;
    assert!(!decode(&bytes(&run)).unwrap().validate().unwrap().complete);
    run.header.major = 2;
    assert!(run.validate().is_err());
    assert!(decode(&[1, 2]).is_err());
    assert!(decode(&[255; 11]).is_err());
}
