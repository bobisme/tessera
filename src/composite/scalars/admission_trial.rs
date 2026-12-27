//! Pinned, opt-in admission study. Use the same evaluator and renderer at
//! three entry points, without making the typed machine interface public.
use super::{EvaluationMode, Input};
use crate::modules::Project;
use std::{hint::black_box, time::Instant};

#[test]
fn integer_json_matches_text_conversion() {
    use super::{Kind, Scalar, runtime, text};
    for kind in [Kind::INT, Kind::Int(Some((-1, 2))), Kind::U8] {
        for raw in [
            "-9223372036854775808",
            "9223372036854775807",
            "9223372036854775808",
            "18446744073709551615",
            "-2",
            "-1",
            "-0",
            "0",
            "1",
            "2",
            "3",
            "255",
            "256",
            "1.0",
            "1e2",
            "1.25",
            "true",
            "null",
            "\"1\"",
        ] {
            let value: serde_json::Value = serde_json::from_str(raw).unwrap();
            let original = runtime::input(kind.clone(), &value.to_string()).map_err(|error| {
                match error.contains("at most 64 bits") {
                    // The value follows the reason in a message about text.
                    true => error.split(", got").next().unwrap().to_owned(),
                    false => format!("expected {kind}"),
                }
            });
            let integer = |v: Scalar| match v {
                Scalar::Int(n) => n,
                _ => panic!("expected integer"),
            };
            assert_eq!(
                text::input(&kind, &value).map(integer),
                original.map(integer),
                "{raw}"
            );
        }
    }
    let values = serde_json::json!([0, 256, -1]);
    let error = text::input(&Kind::seq(Kind::U8), &values).err().unwrap();
    assert_eq!(error, format!("element 2: expected {}", Kind::U8));
}

fn workloads() -> Vec<(&'static str, &'static str, String)> {
    let text = "aλ文💡".repeat(4096);
    let positions: Vec<_> = (0..16384).collect();
    let lines: Vec<_> = (0..4096)
        .map(|i| match i % 7 {
            0 => "\u{3000}  ".to_owned(),
            1 => String::new(),
            _ => format!("2026-12-20T12:00:00Z\tINFO\tGET /v1/λ/{i}\t200"),
        })
        .collect();
    let selected: Vec<_> = (0..4096).step_by(2).collect();
    vec![
        ("tiny", "rune-gather", r#"["aλ文",[2,1,1]]"#.into()),
        (
            "gather",
            "rune-gather",
            serde_json::to_string(&(text, positions)).unwrap(),
        ),
        (
            "logs",
            "log-selection",
            serde_json::to_string(&(&lines, selected)).unwrap(),
        ),
        (
            "fields",
            "field-count",
            serde_json::to_string(&(lines.join("\n"), "\n")).unwrap(),
        ),
    ]
}

#[test]
#[ignore = "single CPU admission benchmark; run with --release --ignored --nocapture"]
fn compare_admission_paths() {
    let phases = ["parse", "convert", "prepared", "parsed_run", "full"];
    println!("case\tjson_bytes\tphase\tmedian_ns");
    for (name, example, raw) in workloads() {
        let linked = Project::load(format!("examples/{example}.tes"))
            .unwrap()
            .link()
            .unwrap();
        let ordered = linked.scalar_plan().unwrap();
        let plan = ordered.scalar_plan();
        assert!(plan.extent_signature.is_none());
        let parse = || serde_json::from_str::<Vec<serde_json::Value>>(black_box(&raw)).unwrap();
        let json = parse();
        let convert = || {
            plan.read_json_inputs(black_box(&json), &Default::default())
                .unwrap()
                .0
        };
        let typed = convert();
        let run = |input| {
            plan.run_evaluation::<false, _>(
                input,
                false,
                None,
                EvaluationMode::default(),
                |_| {},
                |run| plan.render(run, false, false),
            )
            .map(|(s, w, _)| (s, w))
            .unwrap()
        };
        let prepared = || run(Input::Machine(black_box(&typed)));
        let parsed = || run(Input::Simulation(black_box(&json)));
        let full = || run(Input::Launcher(black_box(&raw), ""));
        let expected = full();
        assert_eq!(prepared(), expected);
        assert_eq!(parsed(), expected);
        assert_eq!(
            full(),
            plan.run_ordered(&raw, false, None, true, false).unwrap()
        );
        let measure = |path: usize, iterations: usize| {
            let start = Instant::now();
            for _ in 0..iterations {
                match path {
                    0 => drop(black_box(parse())),
                    1 => drop(black_box(convert())),
                    2 => drop(black_box(prepared())),
                    3 => drop(black_box(parsed())),
                    _ => drop(black_box(full())),
                }
            }
            start.elapsed().as_nanos()
        };
        let mut counts = [1; 5];
        for (path, n) in counts.iter_mut().enumerate() {
            while *n < 65536 && measure(path, *n) < 4_000_000 {
                *n *= 2
            }
        }
        let mut samples = phases.map(|_| Vec::with_capacity(15));
        for round in 0..15 {
            for j in 0..phases.len() {
                let path = (round + j) % phases.len();
                samples[path].push(measure(path, counts[path]) / counts[path] as u128);
            }
        }
        for (phase, mut values) in phases.into_iter().zip(samples) {
            values.sort_unstable();
            println!("{name}\t{}\t{phase}\t{}", raw.len(), values[7]);
        }
    }
}
