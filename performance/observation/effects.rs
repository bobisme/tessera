//! Paired benchmark linked to the release Tessera library.
use std::{
    fs::{self, File},
    hint::black_box,
    num::NonZeroU64,
    time::Instant,
};
use tessera::{
    modules::{DirectoryProvider, EffectBindings, EffectGrants, OrderedPlan, Project},
    observe::{
        CapturePolicy, Classification,
        Grant::Metadata,
        effects::{EffectTrace, Health, Kind, Outcome},
    },
};

const CALLS: usize = 400;
const PAIRS: usize = 30;
const WARMUPS: usize = 5;

#[derive(Clone, Copy)]
enum Mode {
    Off,
    Sampled,
    Detail,
    Stalled,
}

impl Mode {
    fn trace(self) -> Option<EffectTrace> {
        let (capacity, sample) = match self {
            Self::Off => return None,
            Self::Sampled => (CALLS * 4, 100),
            Self::Detail => (CALLS * 4, 1),
            Self::Stalled => (32, 1),
        };
        let policy = CapturePolicy::new(Metadata, Metadata, Metadata, Metadata);
        Some(
            EffectTrace::new(
                policy,
                Classification::Public,
                capacity,
                NonZeroU64::new(sample).unwrap(),
            )
            .unwrap(),
        )
    }
}

struct Timing {
    setup: u128,
    total: u128,
    p99: u128,
    drain: u128,
    retained: usize,
    health: Health,
    samples: [u128; CALLS],
}

fn verify(
    plan: &OrderedPlan<'_>,
    provider: &mut DirectoryProvider,
    grants: &EffectGrants,
    input: &str,
    expected: &str,
    missing: bool,
) {
    let baseline = plan
        .run(
            input,
            false,
            &mut EffectBindings::new(provider, grants, grants, grants),
        )
        .unwrap();
    assert_eq!(baseline.0, expected);
    let mut trace = Mode::Detail.trace().unwrap();
    let result = plan
        .run(
            input,
            false,
            &mut EffectBindings::new(provider, grants, grants, grants).with_trace(&mut trace),
        )
        .unwrap();
    assert_eq!(result, baseline);
    let records: Vec<_> = trace.pending().collect();
    let outcome = if missing {
        Outcome::NotFound
    } else {
        Outcome::Ok
    };
    assert_eq!(records.len(), if missing { 3 } else { 4 });
    assert!(matches!(records[1].kind, Kind::Attempt { outcome: seen, .. } if seen == outcome));
    if !missing {
        assert_eq!(
            records[2].kind,
            Kind::AllocatedReadResult {
                call: 1,
                attempt: Some(2)
            },
        );
    }
    assert_eq!(
        records.last().unwrap().kind,
        Kind::Returned { call: 1, outcome }
    );
}

fn batch(
    plan: &OrderedPlan<'_>,
    provider: &mut DirectoryProvider,
    grants: &EffectGrants,
    input: &str,
    mode: Mode,
) -> Timing {
    let start = Instant::now();
    let mut trace = mode.trace();
    let mut bindings = EffectBindings::new(provider, grants, grants, grants);
    if let Some(trace) = &mut trace {
        bindings = bindings.with_trace(trace);
    }
    let setup = start.elapsed().as_nanos();
    let mut samples = [0; CALLS];
    let start = Instant::now();
    for sample in &mut samples {
        let call = Instant::now();
        black_box(plan.run(black_box(input), false, &mut bindings).unwrap());
        *sample = call.elapsed().as_nanos();
    }
    let total = start.elapsed().as_nanos();
    let mut drain = 0;
    let mut retained = 0;
    let mut health = Health::default();
    if let Some(trace) = &mut trace {
        let start = Instant::now();
        retained = trace.pending().len();
        health = trace.health();
        if !matches!(mode, Mode::Stalled) {
            for record in trace.pending() {
                black_box(record);
            }
            trace.acknowledge(retained);
        }
        drain = start.elapsed().as_nanos();
    }
    let mut sorted = samples;
    sorted.sort_unstable();
    Timing {
        setup,
        total,
        p99: sorted[CALLS * 99 / 100 - 1],
        drain,
        retained,
        health,
        samples,
    }
}

fn main() {
    let root = std::env::args_os().nth(1).expect("fixture directory");
    let root = std::path::Path::new(&root);
    let fixture = "x".repeat(4096);
    fs::write(root.join("data"), &fixture).unwrap();
    assert!(!root.join("missing").exists());
    let mut provider = DirectoryProvider::new(File::open(root).unwrap()).unwrap();
    let linked = Project::load("tests/fixtures/observed-effects/read.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().read("data").read("missing");
    let mut seed = 0x4019_ed11_u64;
    println!(
        "workload\tmode\tpair\tobserved_first\tcalls\toff_ns\ton_ns\toff_p99_ns\ton_p99_ns\toff_setup_ns\ton_setup_ns\tdrain_ns\tretained\tunsampled\tcapacity_drops\trate_drops\toff_calls_ns\ton_calls_ns"
    );
    for (workload, input, expected, frames) in [
        (
            "warm-4k",
            r#"["data"]"#,
            format!("⟨result: Ok(\"{fixture}\")⟩"),
            4,
        ),
        (
            "missing",
            r#"["missing"]"#,
            "⟨result: Err(NotFound)⟩".into(),
            3,
        ),
    ] {
        verify(&plan, &mut provider, &grants, input, &expected, frames == 3);
        for (name, mode, expected_retained, expected_unsampled) in [
            (
                "sampled",
                Mode::Sampled,
                CALLS / 100 * frames,
                CALLS - CALLS / 100,
            ),
            ("detail", Mode::Detail, CALLS * frames, 0),
            ("stalled", Mode::Stalled, 32, 0),
        ] {
            for index in 0..WARMUPS + PAIRS {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let observed_first = seed >> 63 != 0;
                let mut run = |mode| batch(&plan, &mut provider, &grants, input, mode);
                let (off, on) = if observed_first {
                    let on = run(mode);
                    (run(Mode::Off), on)
                } else {
                    (run(Mode::Off), run(mode))
                };
                assert_eq!(on.retained, expected_retained);
                assert_eq!(on.health.unsampled_calls, expected_unsampled as u64);
                assert_eq!(
                    on.health.capacity_drops,
                    ((CALLS - expected_unsampled) * frames - expected_retained) as u64
                );
                assert_eq!(on.health.rate_drops, 0);
                assert_eq!(on.health.id_drops, 0);
                assert_eq!(on.health.stopped_drops, 0);
                if index >= WARMUPS {
                    print!(
                        "{workload}\t{name}\t{}\t{observed_first}\t{CALLS}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                        index - WARMUPS,
                        off.total,
                        on.total,
                        off.p99,
                        on.p99,
                        off.setup,
                        on.setup,
                        on.drain,
                        on.retained,
                        on.health.unsampled_calls,
                        on.health.capacity_drops,
                        on.health.rate_drops
                    );
                    for samples in [off.samples, on.samples] {
                        print!("\t{}", samples.map(|ns| ns.to_string()).join(","));
                    }
                    println!();
                }
            }
        }
    }
}
