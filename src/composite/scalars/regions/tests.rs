use super::super::{Plan, ScalarOp};
use super::{
    compare::{Body, compare},
    select::{Policy, Reason, Selection, select},
};
use crate::modules::{Linked, Project};
use std::fs;

fn linked(text: &str) -> (tempfile::TempDir, Linked) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(&path, text).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    (dir, linked)
}

/// The first difference between the first two bodies of `name`.
fn difference(text: &str, name: &str) -> Option<&'static str> {
    let (_dir, linked) = linked(text);
    let plan = linked.scalar_plan().unwrap();
    let plan = plan.scalar_plan();
    let bodies: Vec<_> = plan
        .regions
        .iter()
        .filter(|region| linked.source_name(&region.name) == Some(name))
        .map(|region| Body { plan, region })
        .collect();
    let [a, b, ..] = bodies[..] else {
        panic!("{} bodies of {name}: {text}", bodies.len());
    };
    for body in [a, b] {
        assert_eq!(compare(body, body), Ok(()));
    }
    let result = compare(a, b);
    assert_eq!(result, compare(b, a), "{text}");
    result.err()
}

const ALL: Policy = Policy {
    least: 1,
    keep: None,
};

/// Select by the steps alone. A native build can refuse more bodies.
fn selected(plan: &Plan, policy: &Policy) -> Selection {
    select(plan, policy, |region| {
        let mut steps = plan.steps[region.body..region.end].iter();
        let effect = steps.find_map(|step| step.op.effect());
        effect.map_or(Ok(()), |effect| Err(Reason::Effect(effect)))
    })
}

const CALLS: &str = "
add(x, y) : Int × Int → Int ← x + y * 2
twice(x, y) : Int × Int → Int ← add(x, y) + add(y, x)
";

#[test]
fn equal_bodies_match_with_other_slots_and_places() {
    let text = format!("{CALLS}main(a, b) : Int × Int → Int ← twice(a, b) + twice(b, 7)\n");
    assert_eq!(difference(&text, "twice"), None);
    assert_eq!(difference(&text, "add"), None);
    // Steps without an input name the first argument.
    let text = "f(x) : Int → Int ← x + 1\nmain(a) : Int → Int ← f(a) + f(a + 2)\n";
    assert_eq!(difference(text, "f"), None);
    // A lambda around one of the bodies ends with it.
    let text = format!(
        "{CALLS}main(a, b) : Int × Int → Int ← twice(a, b) + sum(map(x ↦ twice(x, b), [a]))\n"
    );
    assert_eq!(difference(&text, "twice"), None);
}

#[test]
fn argument_checks_stay_with_the_caller() {
    let (_dir, linked) = linked(&format!(
        "{CALLS}main(a, b) : Int × Int → Int ← twice(a, b)\n"
    ));
    let plan = linked.scalar_plan().unwrap();
    let regions = &plan.scalar_plan().regions;
    let [first, second, outer] = &regions[..] else {
        panic!("{} regions", regions.len());
    };
    let shape = |region: &super::Region| {
        let name = linked.source_name(&region.name).unwrap().to_owned();
        (name, region.depth, region.body)
    };
    // Each call checks two arguments before its body.
    let size = first.end - first.body;
    assert_eq!(shape(outer), ("twice".into(), 1, first.body - 2));
    assert_eq!(shape(first), ("add".into(), 2, outer.body + 2));
    assert_eq!(shape(second), ("add".into(), 2, first.end + 2));
    assert_eq!(second.end - second.body, size);
    assert!(second.end < outer.end);
}

#[test]
fn one_slot_for_two_is_a_difference() {
    let text = "f(x, y) ← x + y\nmain(a, b) : Int × Int → Int ← f(a, b) + f(a, a)\n";
    assert_eq!(difference(text, "f"), Some("source slot"));
    // The same steps, at two types.
    let text = "f(x) ← x = x\nmain(a, b) : Int × Bool → Bool ← f(a) and f(b)\n";
    assert_eq!(difference(text, "f"), Some("right slot"));
}

/// The first difference between the body of `f` in two plans.
fn between(one: &Plan, other: &Plan) -> Option<&'static str> {
    let [a, b] = [one, other].map(|plan| {
        // The entry has no region, and calls inside `f` come before it.
        let region = plan.regions.last().unwrap();
        Body { plan, region }
    });
    compare(a, b).err()
}

/// The two programs have the same positions, so one thing differs.
#[test]
fn a_difference_names_the_field() {
    let body = |text: &str| format!("f(x) ←\n  {text}\nmain(a) : Int → Int ← f(a)\n");
    for (one, other, field) in [
        ("x + 1", "x + 1", None),
        ("x + 1", "x - 1", Some("binary")),
        ("x + 1", "x + 2", Some("literal")),
        ("x + 1", " x + 1", Some("origin")),
        ("toInt(0.00)", "toInt(-0.0)", Some("literal")),
        (
            "map(v ↦ ⟨p: v ∥ q: 1⟩, [x])[0].p",
            "map(v ↦ ⟨p: v ∥ r: 1⟩, [x])[0].p",
            Some("product"),
        ),
        (
            "if x > 0 then x else 1",
            "if x < 0 then x else 1",
            Some("binary"),
        ),
    ] {
        let [(_a, one), (_b, other)] = [one, other].map(|text| linked(&body(text)));
        let plans = [&one, &other].map(|linked| linked.function_plan().unwrap());
        assert_eq!(between(&plans[0], &plans[1]), field, "{}", one.source);
    }
}

/// What the source cannot change alone.
#[test]
fn tables_and_blocks_are_compared() {
    let text = "f(x) ←
  y ← if x > 0 then x + 1 else 1
  sum(map(v ↦ v + y, [x]))
main(a) : Int → Int ← f(a)
";
    let (_dir, linked) = linked(text);
    let whole = linked.function_plan().unwrap();
    let region = whole.regions.last().unwrap();
    let inside = region.body + 1;
    let changed = |change: &dyn Fn(&mut Plan)| {
        let mut plan = linked.function_plan().unwrap();
        change(&mut plan);
        between(&whole, &plan)
    };
    assert_eq!(changed(&|_| ()), None);
    let arms = changed(&|plan| {
        let arms = plan.steps.iter_mut().find_map(|step| match &mut step.op {
            ScalarOp::Select { arms, .. } => Some(arms),
            _ => None,
        });
        arms.unwrap()[0].steps.start += 1;
    });
    assert_eq!(arms, Some("arms"));
    assert_eq!(changed(&|plan| plan.closures.clear()), Some("closures"));
    let last = region.end - 1;
    let moved = changed(&|plan| {
        assert!(plan.steps[last].src > inside);
        plan.steps[last].src = inside;
    });
    assert_eq!(moved, Some("source slot"));
    let reads = changed(&|plan| assert!(plan.array_reads.insert(inside)));
    assert_eq!(reads, Some("array read as a sequence"));
    let names = changed(&|plan| assert!(plan.durable_names.insert(inside, "n".into()).is_none()));
    assert_eq!(names, Some("durable names"));
    let calls = changed(&|plan| plan.steps[inside].call = None);
    assert_eq!(calls, Some("call"));
    let lines = changed(&|plan| {
        plan.steps[inside].call_lines.insert(0, 1);
        plan.steps[inside].helper_depth += 1;
    });
    assert_eq!(lines, Some("call lines"));
}

#[test]
fn only_the_copy_that_stays_counts() {
    let (_dir, linked) = linked(&format!(
        "{CALLS}main(a, b) : Int × Int → Int ← twice(a, b) + twice(b, a) + add(a, a)\n"
    ));
    let plan = linked.scalar_plan().unwrap();
    let plan = plan.scalar_plan();
    let size = |index: usize| plan.regions[index].end - plan.regions[index].body;
    let (add, twice) = (size(0), size(2));
    // `add` stays once, inside the `twice` that stays.
    let calls: Vec<_> = selected(plan, &ALL)
        .groups
        .iter()
        .map(|group| (size(group.body), group.copies.len()))
        .collect();
    assert_eq!(calls, [(twice, 1), (add, 2)]);
}

#[test]
fn effects_and_values_read_from_inside_are_refused() {
    let reasons = |text: &str| {
        let (_dir, linked) = linked(text);
        let plan = linked.scalar_plan().unwrap();
        let result = selected(plan.scalar_plan(), &ALL);
        let reasons: Vec<_> = result.refused.iter().map(|one| one.1).collect();
        (result.groups.len(), reasons)
    };
    let text = "use std.io (printOrFail)
f(x) : String → Unit ← printOrFail(x)
main(a) : String → Unit ←
  _ ← f(a)
  f(a)
";
    assert_eq!(reasons(text), (0, vec![Reason::Effect("io.stdout"); 2]));
    let text = "f(x) ← (x + 1, x + 2)
main(a) : Int → Int ←
  (b, c) ← f(a)
  (d, e) ← f(a + 1)
  b + c + d + e
";
    assert_eq!(reasons(text), (0, vec![Reason::Inside; 2]));
}

/// How many calls of each function share a body and how many stay expanded, by
/// the rule that keeps a body with at most `keep` levels of loops.
fn kept(text: &str, keep: usize) -> Vec<(String, usize, usize)> {
    let (_dir, linked) = linked(text);
    let plan = linked.scalar_plan().unwrap();
    let policy = Policy {
        least: 4,
        keep: Some(keep),
    };
    let plan = plan.scalar_plan();
    let result = selected(plan, &policy);
    let mut all = std::collections::BTreeMap::new();
    let mut count = |region: usize, shared: usize, kept: usize| {
        if let Some(name) = linked.source_name(&plan.regions[region].name) {
            let one = all.entry(name.to_owned()).or_insert((0, 0));
            *one = (one.0 + shared, one.1 + kept);
        }
    };
    for group in &result.groups {
        count(group.body, group.copies.len() + 1, 0);
    }
    for &(region, reason) in &result.refused {
        if reason == Reason::Loop {
            count(region, 0, 1);
        }
    }
    all.into_iter().map(|(name, (a, b))| (name, a, b)).collect()
}

const LEAF: &str = "leaf(x) : Int → Int ← x * 3 + x * 5 - x * 7";

/// Four levels: a loop calls `outer`, its loop calls `middle`, whose loop calls
/// `inner`, whose loop calls `leaf`. `outer` nests three loops that call another
/// body, `middle` two and `inner` one.
#[test]
fn a_body_that_nests_more_loops_is_shared() {
    let helpers = [
        LEAF,
        "inner(x) : Int → Int ← sum(map(v ↦ leaf(v), [x, x + 1]))",
        "middle(x) : Int → Int ← sum(map(v ↦ inner(v), [x, x + 2]))",
        "outer(x) : Int → Int ← sum(map(v ↦ middle(v), [x, x + 3]))",
        "main(a) : Int → Int ← sum(map(v ↦ outer(v), [a])) + sum(map(v ↦ outer(v), [a, 1])) + sum(map(v ↦ middle(v), [a]))",
    ];
    let outer = ("outer".to_owned(), 2, 0);
    let one = |name: &str| (name.to_owned(), 0, 2);
    // Inside `middle` one copy of `inner` is left once `middle` is shared.
    for (keep, expected) in [
        (
            3,
            vec![
                ("inner".into(), 0, 3),
                ("leaf".into(), 0, 3),
                ("middle".into(), 0, 3),
                ("outer".into(), 0, 2),
            ],
        ),
        (
            2,
            vec![one("inner"), one("leaf"), one("middle"), outer.clone()],
        ),
        (1, vec![("middle".into(), 2, 0), outer.clone()]),
    ] {
        // The order of the declarations changes nothing.
        for order in [[0, 1, 2, 3, 4], [4, 3, 2, 1, 0], [2, 0, 3, 1, 4]] {
            let text = order.map(|at| helpers[at]).join("\n") + "\n";
            assert_eq!(kept(&text, keep), expected, "{keep} {order:?}");
        }
    }
}

#[test]
fn each_calling_loop_is_judged_alone() {
    let main = |body: &str| format!("{LEAF}\nmain(a) : Int → Int ←\n  {body}\n");
    let leaf = |shared, kept| vec![("leaf".to_owned(), shared, kept)];
    // Loops of different depth, where each turn makes one call.
    let text =
        main("sum(map(v ↦ leaf(v), [a])) + sum(map(v ↦ sum(map(w ↦ leaf(w + v), [a, 2])), [a]))");
    assert_eq!(kept(&text, 0), leaf(0, 2));
    // A turn of the outer loop also makes the calls of the inner one, so its
    // own calls are shared.
    let text = main("sum(map(v ↦ leaf(v) + leaf(v + 1) + sum(map(w ↦ leaf(w), [a, 2])), [a]))");
    assert_eq!(kept(&text, 0), leaf(2, 1));
    // A turn takes one arm.
    let text = main("sum(map(v ↦ if v > 0 then leaf(v) else leaf(0 - v), [a, 1]))");
    assert_eq!(kept(&text, 0), leaf(0, 2));
    assert_eq!(kept(&main("leaf(a) + leaf(a + 1)"), 0), leaf(2, 0));
}

/// Each function calls the one it is given in its loop. After expansion one is
/// always inside the other, so no body is both.
#[test]
fn bodies_that_call_each_other_nest_one_way() {
    let lines = [
        "first(f, x) ← sum(map(v ↦ f(v), [x, 1])) + x * 2 + x * 3",
        "second(f, x) ← sum(map(v ↦ f(v), [x, 2])) + x * 5 + x * 7",
        "one(x) : Int → Int ← first(v ↦ second(w ↦ w + 1, v), x)",
        "two(x) : Int → Int ← second(v ↦ first(w ↦ w + 1, v), x)",
        "main(a) : Int → Int ← sum(map(u ↦ one(u) + two(u), [a])) + sum(map(u ↦ one(u) + two(u), [a, 1]))",
    ];
    let expected = vec![("one".to_owned(), 2, 0), ("two".to_owned(), 2, 0)];
    for order in [[0, 1, 2, 3, 4], [4, 3, 2, 1, 0], [1, 3, 0, 4, 2]] {
        let text = order.map(|at| lines[at]).join("\n") + "\n";
        assert_eq!(kept(&text, 0), expected, "{order:?}");
    }
}
