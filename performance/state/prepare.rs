use std::{fs, hint::black_box, time::Instant};
use tessera::indexed::{Program, WindowRules};

fn main() {
    let mut rules = WindowRules::default();
    for source in include_str!("train.txt").lines() {
        let p = Program::parse(source).unwrap();
        rules.learn(&p.discover_windows(256).unwrap());
    }
    fs::write("rules.json", rules.save()).unwrap();
    let rules = WindowRules::load(&rules.save()).unwrap();
    let p = Program::parse(include_str!("task.tes")).unwrap();
    let empty = WindowRules::default();
    println!("arm\tlanes\tcost\ttrials\tsearch_ns");
    for (arm, budget, lib) in [
        ("cold", 4, &empty),
        ("warm", 4, &rules),
        ("long", 256, &rules),
    ] {
        let mut times = [0; 21];
        for t in &mut times {
            let start = Instant::now();
            black_box(p.search_windows(budget, lib).unwrap());
            *t = start.elapsed().as_nanos();
        }
        times.sort_unstable();
        let state = p.search_windows(budget, lib).unwrap();
        for xs in [
            &[i64::MAX, 0, 1][..],
            &[1, 2, 3, i64::MIN],
            &[1, 2, -1, 0, 3],
            &[],
        ] {
            for w in 1..=5 {
                let expected = xs
                    .windows(w)
                    .enumerate()
                    .map(|(i, x)| {
                        p.reference(x)
                            .map(|v| v[0])
                            .map_err(|e| format!("window {i}: {e}"))
                    })
                    .collect::<Result<Vec<_>, _>>();
                assert_eq!(state.windows(xs, w), expected);
            }
        }
        println!(
            "{arm}\t{}\t{}\t{}\t{}",
            state.lanes(),
            state.cost(),
            state.trials(),
            times[10]
        );
        fs::write(format!("{arm}.txt"), state.explain()).unwrap();
        fs::write(format!("{arm}.rs"), state.rust()).unwrap();
        match state.lean() {
            Ok(text) => fs::write(format!("Proof{arm}.lean"), text).unwrap(),
            Err(e) => eprintln!("{arm}: {e}"),
        }
    }
}
