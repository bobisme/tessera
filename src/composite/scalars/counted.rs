//! Lists that are made only to be counted, such as `length(mapEntries(m))`.
//!
//! Every step keeps its place, but the slot of such a list holds its length. The
//! step that would make the list takes the number from the map, the set or the
//! text, later steps hand it on, and `length` returns it. So the count is that of
//! the moment at which the list was made, also if the map changes afterwards.
//!
//! Only steps that cannot fail may hand the number on: a type that checks
//! nothing, and a `map` that takes each item apart, such as the keys of a map.
use super::{
    Block, Plan, Scalar, ScalarOp, TextOp, native_ssa::readers::Readers, patterns::Projection,
    tables::TableOp,
};
use std::collections::BTreeSet;

/// Whether a slot holds a list that is only counted.
pub(super) fn counted(plan: &Plan, readers: &Readers, slot: usize) -> bool {
    let Some(index) = slot.checked_sub(1) else {
        return false;
    };
    match plan.steps[index].op {
        ScalarOp::Text(TextOp::SplitLiteral, _) => only_counted(plan, readers, slot),
        _ if lists_table(plan, index) => only_counted(plan, readers, slot),
        ScalarOp::Ascribe(..) | ScalarOp::Map { .. } => {
            counted(plan, readers, plan.steps[index].src)
        }
        _ => false,
    }
}

fn only_counted(plan: &Plan, readers: &Readers, slot: usize) -> bool {
    readers.only(slot, |index| match &plan.steps[index].op {
        // The item of a `map` reads its list, and so does the `map`, judged below.
        ScalarOp::Text(TextOp::Length, _) | ScalarOp::MapItem => true,
        ScalarOp::Ascribe(..) => {
            !plan.slots[index + 1].has_shape() && only_counted(plan, readers, index + 1)
        }
        ScalarOp::Map {
            body,
            parallel: false,
            ..
        } => takes_apart(plan, body) && only_counted(plan, readers, index + 1),
        _ => false,
    })
}

/// Whether a step lists the entries of a map or the items of a set.
fn lists_table(plan: &Plan, index: usize) -> bool {
    let op = &plan.steps[index].op;
    matches!(
        op,
        ScalarOp::Text(TextOp::Table(TableOp::MapEntries | TableOp::SetItems), _)
    )
}

/// Whether each turn only takes parts of its item and puts them together.
fn takes_apart(plan: &Plan, body: &Block) -> bool {
    body.steps.clone().all(|index| {
        matches!(
            plan.steps[index].op,
            ScalarOp::MapItem
                | ScalarOp::Field(_)
                | ScalarOp::MatchProject(Projection::Field(_))
                | ScalarOp::Product(..)
        ) || matches!(plan.steps[index].op, ScalarOp::Ascribe(..))
            && !plan.slots[index + 1].has_shape()
    })
}

/// The steps between a map or a set and the `length` of its list, with both ends.
/// The evaluator and generated Rust count these without a list, except in a durable
/// build, whose journal saves the list.
pub(super) fn steps(plan: &Plan) -> BTreeSet<usize> {
    let mut found = BTreeSet::new();
    if !(0..plan.steps.len()).any(|index| lists_table(plan, index)) {
        return found;
    }
    let readers = Readers::new(plan);
    for (index, step) in plan.steps.iter().enumerate() {
        let passes = match step.op {
            // Its source comes first, so the chain is known already.
            ScalarOp::Text(TextOp::Length, _) | ScalarOp::Ascribe(..) | ScalarOp::Map { .. } => {
                (step.src.checked_sub(1)).is_some_and(|source| found.contains(&source))
            }
            _ => lists_table(plan, index) && counted(plan, &readers, index + 1),
        };
        if passes {
            found.insert(index);
        }
    }
    found
}

/// The value of such a step.
pub(super) fn value(source: &Scalar) -> Scalar {
    match source {
        Scalar::Map(_) | Scalar::Set(_) => source.length(),
        count => count.clone(),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use crate::modules::Project;
    use std::cell::Cell;

    thread_local! {
        /// Entries that were taken out of tables to make a list.
        static LISTED: Cell<usize> = const { Cell::new(0) };
    }

    pub(in super::super) fn list(entries: usize) {
        LISTED.set(LISTED.get() + entries);
    }

    /// The result for a table of `n` entries, and how many of them were listed.
    fn run(body: &str, n: usize, reference: bool) -> (Result<String, String>, usize) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.tes");
        let source = format!(
            "use std.collections as c
type State ← ⟨m: Map Int Int ∥ s: Option (Set Int)⟩
main(n: Int) → Int ←
  m ← mapFromEntries(map(k ↦ (k, k), 0..<n))
  s ← setFromItems(0..<n)
  {body}
"
        );
        std::fs::write(&file, source).unwrap();
        let linked = Project::load(&file).and_then(|p| p.link_entry(Some("main"), false));
        let linked = linked.unwrap_or_else(|e| panic!("{e}\n{body}"));
        let plan = linked
            .scalar_plan()
            .unwrap_or_else(|e| panic!("{e}\n{body}"));
        LISTED.set(0);
        let result =
            (plan.scalar_plan()).run_ordered(&format!("[{n}]"), false, None, reference, false);
        let result = result.map(|(output, _)| output).map_err(|e| e.to_string());
        (result, LISTED.get())
    }

    #[test]
    fn counting_in_a_loop_lists_nothing() {
        for body in [
            "length(mapEntries(m))",
            "length(setItems(s))",
            "length(c.keysOf(m))",
            "length(map(((_, v)) ↦ (v, v), mapEntries(m)))",
            "length(mapEntries(⟨m: m ∥ s: Some(s)⟩.m))",
            "length(setItems(getOr(⟨m: m ∥ s: Some(s)⟩.s, setFromItems([]))))",
        ] {
            let body = format!("fold((t, k) ↦ t + k + ({body}), 0, 0..<20)");
            for n in [0, 1, 1000] {
                let (result, listed) = run(&body, n, false);
                assert_eq!(listed, 0, "{n}\n{body}");
                let (long, all) = run(&body, n, true);
                assert_eq!(result, long, "{n}\n{body}");
                assert_eq!(all, 20 * n, "{n}\n{body}");
            }
        }
    }

    #[test]
    fn a_list_that_something_else_needs_is_made() {
        for (body, listed) in [
            (
                "(all ↦ length(all) + sum(map(((k, _)) ↦ k, all)))(mapEntries(m))",
                50,
            ),
            ("length(filter(k ↦ k > 7, setItems(s)))", 50),
            ("length(map(k ↦ quotient(9, k - 60), setItems(s)))", 50),
            ("(if setItems(s) = [3] then 1 else 0)", 50),
            ("length(map(k ↦ quotient(9, k - 7), setItems(s)))", 50),
        ] {
            let found = run(body, 50, false);
            assert_eq!(found.1, listed, "{body}");
            assert_eq!(found, run(body, 50, true), "{body}");
        }
    }

    /// The table changes in place between the list and its count.
    #[test]
    fn the_count_is_that_of_the_moment() {
        let body = "fold(((x, t), k) ↦ (all ↦ (mapInsert(k + n, 0, x), t + length(all)))(mapEntries(x)), (m, 0), 0..<10).1";
        let (result, listed) = run(body, 100, false);
        assert_eq!(result.unwrap(), format!("⟨result: {}⟩", 10 * 100 + 45));
        assert_eq!(listed, 0);
    }
}
