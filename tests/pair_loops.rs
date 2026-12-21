use tessera::modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project};

struct Pure;
impl EffectProvider for Pure {
    fn supports(&self, _: Capability) -> bool {
        false
    }
}

const NOTE: &str = "sorted prefix sums";

#[test]
fn ordinary_pair_loops_keep_their_results() {
    let project = Project::load("examples/pair-loops.tes").unwrap();
    let grants = EffectGrants::default();
    for (entry, planned) in [
        ("distances", true),
        ("main", true),
        ("rank", true),
        ("near", true),
        ("crossing", true),
        // y * y < x is not linear in y.
        ("quadratic", false),
    ] {
        let linked = project.link_entry(Some(entry), false).unwrap();
        let plan = linked.scalar_plan().unwrap();
        assert_eq!(plan.explain().contains(NOTE), planned, "{entry}");
        let mut strict = linked.scalar_plan().unwrap();
        strict.require_verified_optimizations();
        assert!(!strict.explain().contains(NOTE), "{entry}");
        for xs in [
            vec![],
            vec![5],
            vec![3; 9],
            vec![7, -2, 7, 3, 0, 0, -9, 41, 8, -2],
            // Fits every row, fits some rows, then fits none.
            vec![1 << 30, 0, 1, 2, 3, 4, 5, 6, 7],
            vec![1 << 62, 0, 1, 2, 3, 4, 5, 6, 7],
            vec![1, 2, 3, 4, 5, 6, 7, i64::MIN, i64::MAX],
        ] {
            let raw = if entry == "near" {
                serde_json::to_string(&(&xs, &xs, 2)).unwrap()
            } else {
                serde_json::to_string(&[&xs]).unwrap()
            };
            let mut pure = Pure;
            let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
            let expected = format!("{:?}", plan.reference(&raw, false, &mut bindings));
            for plan in [&plan, &strict] {
                let actual = plan.run(&raw, false, &mut bindings);
                assert_eq!(format!("{actual:?}"), expected, "{entry} {xs:?}");
            }
        }
    }
}

#[test]
fn inspection_still_shows_every_step() {
    let project = Project::load("examples/pair-loops.tes").unwrap();
    let linked = project.link_entry(Some("rank"), false).unwrap();
    let plan = linked.scalar_plan().unwrap();
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    let raw = "[[9,8,7,6,5,4,3,2,1]]";
    let inspected = plan.run(raw, true, &mut bindings).unwrap();
    let reference = plan.reference(raw, true, &mut bindings).unwrap();
    assert_eq!(inspected, reference);
}
