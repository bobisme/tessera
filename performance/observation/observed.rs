use super::*;
use tessera::observe::{
    CapturePolicy, Classification, Grant, Mode,
    coverage::Coverage,
    events::{MetadataRecorder, Recording, check_trace, write_trace},
};

fn policy() -> CapturePolicy {
    let grant = Grant::Metadata;
    CapturePolicy::new(grant, grant, grant, grant)
}

pub struct Counters<'a>(Coverage<'a>);

impl<'a> Counters<'a> {
    pub fn new(graph: &'a Graph) -> Self {
        Self(Coverage::new(graph, policy(), Classification::Public).unwrap())
    }
}

fn record(graph: &Graph, xs: &[i64], capacity: usize) -> (ResultValue, Recording) {
    let recorder = MetadataRecorder::new(
        graph,
        Mode::Optimized,
        policy(),
        Classification::Public,
        capacity,
    )
    .unwrap();
    recorder.run_with(black_box(xs).to_vec(), Value::to_string)
}

pub fn measure(
    counters: &mut Counters<'_>,
    graph: &Graph,
    xs: &[i64],
    mode: &str,
    timed: bool,
) -> String {
    if mode == "drain" {
        let (_, recording) = record(graph, xs, 64);
        let mut bytes = Vec::new();
        write_trace(&mut bytes, &recording).unwrap();
        assert!(check_trace(&bytes, false).is_ok());
        let len = bytes.len();
        let (ns, calls) = batch(
            || {
                // The CLI starts with a fresh writer per artifact too.
                let mut bytes = Vec::new();
                write_trace(&mut bytes, black_box(&recording)).unwrap();
                drop(black_box(bytes));
            },
            timed,
        );
        return format!("{ns}\t{calls}\t0\t0\t{len}");
    }
    let mut events = 0;
    let mut dropped = 0;
    let mut invocation = 0_u64;
    let mut call = || {
        invocation += 1;
        match mode {
            "counter" => counters
                .0
                .run_with(black_box(xs).to_vec(), Value::to_string),
            // Whole invocations; the rule resets at each batch. Unsampled is not loss.
            "sample" if invocation % 100 != 1 => ordinary(graph, xs),
            "sample" | "detail" | "full" => {
                let (result, recording) = record(graph, xs, usize::from(mode != "full") * 64);
                events += recording.events.len();
                dropped += recording.trailer.loss["integer_metadata"].value;
                assert_eq!(recording.trailer.collection_complete, mode != "full");
                drop(black_box(recording));
                result
            }
            _ => panic!("unknown observed mode {mode}"),
        }
    };
    if !timed {
        return describe(call());
    }
    let (ns, calls) = batch(
        || {
            drop(black_box(call()));
        },
        true,
    );
    if mode == "counter" {
        assert!(!counters.0.report().lower_bound);
    }
    format!("{ns}\t{calls}\t{events}\t{dropped}\t0")
}
