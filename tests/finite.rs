use tessera::indexed::{Program, Representation::*};
#[test]
#[ignore = "requires Lean"]
fn check_tables_and_corruptions() {
    let p = Program::parse(SPREAD).unwrap();
    let good = p.infer_windows(&[-100, 2, 79], 3).unwrap().lean().unwrap();
    assert!(good.contains("theorem lookup"));
    let wrong_h = good.replace(":= [[0,", ":= [[1,");
    let wrong_lookup = good.replace("values : List Int := [0,", "values : List Int := [1,");
    assert_ne!(wrong_h, good);
    assert_ne!(wrong_lookup, good);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Check.lean");
    for (src, ok) in [(good, true), (wrong_h, false), (wrong_lookup, false)] {
        std::fs::write(&path, src).unwrap();
        let out = std::process::Command::new("lean")
            .arg("-DwarningAsError=true")
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(
            out.status.success(),
            ok,
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
}
const ENERGY: &str = "f(x) ← ∑i,j x[i]²*x[j]²";
const SPREAD: &str = "f(x) ← ∑i,j (x[i]-x[j])²";
#[test]
fn automatic_windows_preserve_source_order() {
    let eighth = Program::parse(EIGHTH).unwrap();
    let long = (0..66_000).map(|i| i % 3 - 1).collect::<Vec<_>>();
    assert_eq!(
        eighth.windows(&long, 15).unwrap(),
        eighth.plan().unwrap().power_windows(&long, 15).unwrap()
    );
    for src in [SPREAD, ENERGY, EIGHTH, "f(x) ← ∑i,j x[i]*x[j]-x[i]*x[j]"] {
        let p = Program::parse(src).unwrap();
        assert!(p.windows(&[], 0).is_err());
        for xs in [
            vec![],
            vec![0, 0, 1, i64::MAX, i64::MIN],
            (0..70).collect(),
            (0..256).map(|i| [-3, 0, 2][i % 3]).collect(),
        ] {
            for w in [1, 2, 7, 23, 4097] {
                let want = xs
                    .windows(w)
                    .enumerate()
                    .map(|(i, x)| {
                        p.reference(x)
                            .map(|v| v[0])
                            .map_err(|e| format!("window {i}: {e}"))
                    })
                    .collect::<Result<Vec<_>, _>>();
                assert_eq!(p.windows(&xs, w), want);
            }
        }
    }
}
#[test]
fn compiled_finite_kernels_preserve_guards() {
    let p = Program::parse(ENERGY).unwrap();
    let plan = p.domain_windows(-3, 3, 23).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("kernels.rs");
    let bin = dir.path().join("kernels");
    let xs = (0..99).map(|i| i % 7 - 3).collect::<Vec<_>>();
    let answers = plan.windows(&xs).unwrap();
    let h = plan.rust_for(Histogram).unwrap();
    let lookup = plan.rust_for(Lookup).unwrap();
    std::fs::write(
        &src,
        format!(
            r#"
mod hist{{{h}}}
mod lut{{{lookup}}}
fn main(){{
    for f in [hist::sliding,lut::sliding]{{
        assert_eq!(f(&{xs:?},23),Some(vec!{answers:?}));
        assert_eq!(f(&[4;23],23),None);
        assert_eq!(f(&[i64::MIN;23],23),None);
        assert_eq!(f(&[0;23],22),None);
        assert_eq!(f(&[i64::MAX;3],23),Some(vec![]));
    }}
}}"#
        ),
    )
    .unwrap();
    assert!(
        std::process::Command::new("rustc")
            .arg(&src)
            .arg("-o")
            .arg(&bin)
            .status()
            .unwrap()
            .success()
    );
    assert!(std::process::Command::new(bin).status().unwrap().success());
}
const EIGHTH: &str = include_str!("../performance/state/b/3.tes");

#[test]
fn infer_from_data_and_recheck_outliers() {
    let p = Program::parse(SPREAD).unwrap();
    for xs in [
        vec![3, 1, 2],
        vec![-1000, 0, 1000],
        vec![-1000, 3, 55],
        vec![i64::MAX - 2, i64::MAX, i64::MAX - 1],
        vec![i64::MIN; i64::BITS as usize],
    ] {
        let plan = p.infer_windows(&xs, 3).unwrap();
        let mut symbols = xs.clone();
        symbols.sort_unstable();
        symbols.dedup();
        assert_eq!(plan.alphabet(), symbols);
        for data in [&xs[..], &[5, 9, 10, 17], &[3, 3, 3, i64::MAX]] {
            let expected = data
                .windows(3)
                .enumerate()
                .map(|(i, w)| {
                    p.reference(w)
                        .map(|v| v[0])
                        .map_err(|e| format!("window {i}: {e}"))
                })
                .collect::<Result<Vec<_>, _>>();
            assert_eq!(plan.windows(data), expected);
        }
    }
    assert!(p.infer_windows(&[], 1).is_none());
    assert!(p.infer_windows(&[1], 0).is_none());
    assert!(p.infer_windows(&(0..33).collect::<Vec<_>>(), 3).is_none());
    assert!(p.infer_windows(&[i64::MAX, i64::MIN], 2).is_none());
}

#[test]
fn native_observed_holes_are_guarded() {
    let p = Program::parse(SPREAD).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("inferred.rs");
    let bin = dir.path().join("inferred");
    let mut code = String::new();
    for (i, xs) in [
        [-100, 0, 100],
        [-100, 9, 100],
        [i64::MIN, i64::MIN + 3, i64::MIN + 6],
    ]
    .iter()
    .enumerate()
    {
        let plan = p.infer_windows(xs, 3).unwrap();
        let want = plan.windows(xs).unwrap();
        let kernel = plan.rust_for(Lookup).unwrap();
        code += &format!(
            "mod p{i}{{{kernel} pub fn check(){{assert_eq!(sliding(&{xs:?},3),Some(vec!{want:?})); assert!(sliding(&[{};3],3).is_none());}}}}\n",
            xs[0] + 1
        );
    }
    code += "fn main(){p0::check();p1::check();p2::check();}";
    std::fs::write(&file, code).unwrap();
    assert!(
        std::process::Command::new("rustc")
            .arg(file)
            .arg("-o")
            .arg(&bin)
            .status()
            .unwrap()
            .success()
    );
    assert!(std::process::Command::new(bin).status().unwrap().success());
}

#[test]
fn projection_collides_only_when_scores_agree() {
    let p = Program::parse(ENERGY).unwrap();
    let plan = p.domain_windows(-3, 3, 23).unwrap();
    assert_eq!(plan.classes(), 4);
    assert_eq!(plan.table_len(), Some(208));
    assert_eq!(plan.preferred(), Lookup);
    let spread = Program::parse(SPREAD).unwrap();
    let plan = spread.domain_windows(-1, 1, 3).unwrap();
    // Equal sums do not determine spread. The planner must reject a
    // projection which confuses [-1,0,1] and [0,0,0].
    assert_ne!(
        plan.run(Lookup, &[-1, 0, 1]).unwrap(),
        plan.run(Lookup, &[0, 0, 0]).unwrap()
    );
    assert_eq!(
        spread.domain_windows(-3, 3, 23).unwrap().preferred(),
        Moments
    );
    let p = Program::parse(EIGHTH).unwrap();
    assert_eq!(p.domain_windows(-3, 3, 23).unwrap().table_len(), None);
}

#[test]
fn all_paths_agree_including_asymmetry_and_errors() {
    for src in [
        SPREAD,
        ENERGY,
        EIGHTH,
        "f(x) ← ∑i,j x[i]²*x[j]-x[i]*x[j]",
        "f(x) ← ∑i,j x[i]-x[j]",
    ] {
        let p = Program::parse(src).unwrap();
        for w in [1, 2, 3, 5, 23] {
            let plan = p.domain_windows(-2, 2, w).unwrap();
            for xs in [
                vec![],
                vec![1],
                vec![0, 1, 2, 3, i64::MAX],
                vec![i64::MIN; 24],
                (0..137).map(|i| i * i * 17 % 5 - 2).collect(),
            ] {
                let want = xs
                    .windows(w)
                    .enumerate()
                    .map(|(i, x)| {
                        p.reference(x)
                            .map(|v| v[0])
                            .map_err(|e| format!("window {i}: {e}"))
                    })
                    .collect::<Result<Vec<_>, _>>();
                for rep in plan.candidates() {
                    assert_eq!(plan.run(rep, &xs), want, "{src} {rep:?} {w}");
                }
            }
        }
    }
}

#[test]
fn exhaustive_small_windows() {
    for src in [ENERGY, SPREAD, "f(x) ← ∑i,j x[i]*x[j]²+x[i]"] {
        let p = Program::parse(src).unwrap();
        let plan = p.domain_windows(-1, 1, 4).unwrap();
        for mut k in 0..729 {
            let xs = (0..6)
                .map(|_| {
                    let v = k % 3 - 1;
                    k /= 3;
                    v
                })
                .collect::<Vec<i64>>();
            let expected = xs
                .windows(4)
                .map(|x| p.reference(x).unwrap()[0])
                .collect::<Vec<_>>();
            for rep in plan.candidates() {
                assert_eq!(plan.run(rep, &xs).unwrap(), expected);
            }
        }
    }
}

#[test]
fn refuse_unbounded_and_failing_tables() {
    let p = Program::parse("f(x) ← ∑i,j x[i]*x[j]-x[i]*x[j]").unwrap();
    for (lo, hi, w) in [
        (1, 0, 1),
        (-100, 100, 2),
        (0, 0, 0),
        (i64::MIN, i64::MAX, 2),
        (i64::MAX, i64::MAX, 2),
    ] {
        assert!(p.domain_windows(lo, hi, w).is_none());
    }
    let plan = p.domain_windows(-1, 1, 2).unwrap();
    assert!(
        plan.windows(&[0, 0, i64::MAX])
            .unwrap_err()
            .starts_with("window 1:")
    );
}

#[test]
fn finite_search_works_beyond_the_moment_degree_limit() {
    let mut body = "x[i]*x[j]".to_string();
    for _ in 0..5 {
        body = format!("({body})²");
    }
    let p = Program::parse(&format!("f(x) ← ∑i,j {body}")).unwrap();
    assert!(p.plan().is_none());
    let plan = p.domain_windows(-1, 1, 4).unwrap();
    assert!(!plan.candidates().contains(&Moments));
    let xs = [-1, 0, 1, 1, 0, -1];
    assert_eq!(plan.windows(&xs).unwrap(), vec![9, 4, 9]);
    assert_eq!(p.windows(&xs, 4), plan.windows(&xs));
    assert_eq!(
        p.windows(&[0, 0, 0, 0, i64::MAX], 4).unwrap_err(),
        format!(
            "window 1: {}",
            p.reference(&[0, 0, 0, i64::MAX]).unwrap_err()
        )
    );
    assert_eq!(plan.run(Histogram, &xs), plan.windows(&xs));
}
