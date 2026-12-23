//! Updates a table in place when a loop is about to discard the old one.
//!
//! Slots keep their last value until they are written again, so an old table
//! usually has several references that nobody will read. Clearing them first
//! lets `Arc::make_mut` reuse the storage. It still copies if any reference
//! remains, so the only obligation here is never to clear a slot that is read
//! before it is next written.
//!
//! Steps run in index order, and a control follows its nested steps. At an
//! update in step i of a loop body, a slot defined in that body is dead if
//! * its defining step is i or later, because that step runs before any read, or
//! * no step left on the selected path reads it.
//!
//! The next iteration writes every body slot before reading it.
use super::super::{
    Evaluation, Exit, Kind, Plan, Scalar, ScalarOp, Step, TextOp, collections, keys::Key,
    tables::TableOp, tasks::step_reads,
};
use std::{collections::BTreeMap, ops::Range, sync::Arc};

/// Whether a value of this kind can hold a table.
fn holds_table(kind: &Kind) -> bool {
    match kind {
        Kind::Map(..) | Kind::Set(_) | Kind::Nominal(_) | Kind::Applied(..) => true,
        Kind::Seq(kind) | Kind::Option(kind) => holds_table(kind),
        Kind::Branded(_, _, kind) => holds_table(kind),
        Kind::Result(ok, error) | Kind::Transition(ok, error) => holds_table(ok) || holds_table(error),
        Kind::Tuple(kinds) => kinds.iter().any(holds_table),
        Kind::Record(fields) => fields.iter().any(|(_, kind)| holds_table(kind)),
        _ => false,
    }
}

pub(super) fn updates(op: &ScalarOp) -> Option<TableOp> {
    match op {
        ScalarOp::Text(
            TextOp::Table(
                op @ (TableOp::MapInsert
                | TableOp::StoreOptionalEntry
                | TableOp::MapRemove
                | TableOp::SetInsert
                | TableOp::SetRemove),
            ),
            _,
        ) => Some(*op),
        _ => None,
    }
}

/// Table updates in loops, with the slots to clear before each one.
pub(super) fn plan(plan: &Plan) -> BTreeMap<usize, Vec<usize>> {
    let mut found = BTreeMap::new();
    let updates = |step: &Step| updates(&step.op).is_some();
    if !plan.steps.iter().any(updates) {
        return found;
    }
    let tables = Tables::new(plan);
    for (i, step) in plan.steps.iter().enumerate() {
        if updates(step)
            && let Some(dead) = tables.dead_slots(i)
        {
            found.insert(i, dead);
        }
    }
    found
}

/// Where a plan reads its tables. Building this once keeps planning linear in
/// the steps, where a search from each update would be quadratic.
struct Tables<'a> {
    plan: &'a Plan,
    /// The control around each step, and which of its blocks holds the step.
    around: Vec<Option<(usize, usize)>>,
    /// The steps that read each slot, in order. `None` cannot hold a table.
    reads: Vec<Option<Vec<usize>>>,
}

impl<'a> Tables<'a> {
    fn new(plan: &'a Plan) -> Self {
        let mut around = vec![None; plan.steps.len()];
        let mut reads: Vec<_> = (plan.slots.iter())
            .map(|kind| holds_table(kind).then(Vec::new))
            .collect();
        for (i, step) in plan.steps.iter().enumerate() {
            for (index, block) in step.op.nested().iter().enumerate() {
                for inner in plan.block_steps(block.steps.clone()) {
                    around[inner] = Some((i, index));
                }
            }
            for slot in step_reads(step) {
                if let Some(reads) = &mut reads[slot] {
                    reads.push(i);
                }
            }
        }
        Self {
            plan,
            around,
            reads,
        }
    }

    /// The slots to clear before the update in step `i`, if its own table is
    /// one of them.
    fn dead_slots(&self, i: usize) -> Option<Vec<usize>> {
        let steps = &self.plan.steps;
        // What is still to run in this iteration, and the slots that it
        // leaves for the control around it.
        let (mut ahead, mut kept) = (vec![], vec![]);
        // The step at the current level: the update, then each control
        // around it, outwards to the nearest loop.
        let mut inner = i;
        let body = loop {
            let (control, index) = self.around[inner]?;
            let blocks = steps[control].op.nested();
            ahead.push(inner + 1..blocks[index].steps.end);
            kept.push(blocks[index].result);
            match &steps[control].op {
                ScalarOp::Repeat(_) | ScalarOp::TryFold { .. } => break &blocks[index].steps,
                ScalarOp::Select { .. } | ScalarOp::Boundary(_) => {}
                // Blocks alternate guard and arm. A failed guard tries the
                // later patterns. An arm is final. Unguarded arms have no
                // steps.
                ScalarOp::Match(_) => {
                    if index % 2 == 0 {
                        kept.push(steps[control].src);
                        for block in &blocks[index + 1..] {
                            ahead.push(block.steps.clone());
                            kept.push(block.result);
                        }
                    }
                }
                _ => return None,
            }
            inner = control;
        };
        let dead = |slot: usize| {
            body.contains(&(slot - 1))
                && self.reads[slot].as_ref().is_some_and(|reads| {
                    let read = |steps: &Range<usize>| {
                        let next = reads.partition_point(|step| *step < steps.start);
                        reads.get(next).is_some_and(|step| *step < steps.end)
                    };
                    slot > i || !kept.contains(&slot) && !ahead.iter().any(read)
                })
        };
        let source = steps[i].src;
        (source > 0 && dead(source)).then(|| {
            (body.start + 1..=body.end)
                .filter(|slot| dead(*slot))
                .collect()
        })
    }
}

impl Plan {
    pub(in super::super) fn update_table(
        &self,
        i: usize,
        dead: &[usize],
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<Scalar, Exit> {
        let step = &self.steps[i];
        let ScalarOp::Text(TextOp::Table(op), [Some(key), item]) = &step.op else {
            unreachable!("planned table update")
        };
        let key = Key::try_from(&run.values[*key]).map_err(|e| step.failure(e.into()))?;
        let item = item.map(|id| run.values[id].clone());
        let mut table = std::mem::replace(&mut run.values[step.src], Scalar::Unit);
        for &slot in dead {
            run.values[slot] = Scalar::Unit;
        }
        let check = |item: &Scalar| {
            let Kind::Map(_, expected) = &self.slots[i + 1] else {
                unreachable!("checked map result")
            };
            collections::check_value(item, expected).map_err(|e| step.failure(e))
        };
        match (&mut table, op, item) {
            (Scalar::Map(table), TableOp::MapInsert, Some(item)) => {
                check(&item)?;
                owned(table).insert(key, item);
            }
            (Scalar::Map(table), TableOp::StoreOptionalEntry, Some(Scalar::Option(Some(item)))) => {
                check(&item)?;
                owned(table).insert(key, item.as_ref().clone());
            }
            (Scalar::Map(table), TableOp::StoreOptionalEntry | TableOp::MapRemove, _) => {
                owned(table).remove(&key);
            }
            (Scalar::Set(table), TableOp::SetInsert, _) => {
                owned(table).get_or_insert(key, ());
            }
            (Scalar::Set(table), TableOp::SetRemove, _) => owned(table).remove(&key),
            _ => unreachable!("checked table update"),
        }
        Ok(table)
    }
}

fn owned<T: Clone>(table: &mut Arc<T>) -> &mut T {
    #[cfg(test)]
    tests::REUSED.fetch_add(
        usize::from(Arc::get_mut(table).is_some()),
        std::sync::atomic::Ordering::Relaxed,
    );
    Arc::make_mut(table)
}

#[cfg(test)]
mod tests {
    use super::super::super::{Block, Plan, ScalarOp, tasks::step_reads};
    use super::{holds_table, updates};
    use crate::modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project};
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    /// Updates that did not copy the table, in any thread.
    pub(super) static REUSED: AtomicUsize = AtomicUsize::new(0);

    /// The rule at the top, applied by a search from each update. The planner
    /// must find the same slots.
    impl Plan {
        fn searched_slots(&self, i: usize) -> Option<Vec<usize>> {
            let mut live = BTreeSet::new();
            // The step at the current level: the update, then each control
            // around it, outwards to the nearest loop.
            let mut inner = i;
            for (control, step) in self.steps.iter().enumerate().skip(i + 1) {
                let blocks = step.op.nested();
                let Some(index) = blocks.iter().position(|b| b.steps.contains(&i)) else {
                    continue;
                };
                self.reads_from(inner + 1, &blocks[index], &mut live);
                match &step.op {
                    ScalarOp::Repeat(_) | ScalarOp::TryFold { .. } => {
                        let body = &blocks[index].steps;
                        return Some(
                            (body.start + 1..=body.end)
                                .filter(|slot| *slot > i || !live.contains(slot))
                                .filter(|slot| holds_table(&self.slots[*slot]))
                                .collect(),
                        );
                    }
                    ScalarOp::Select { .. } | ScalarOp::Boundary(_) => {}
                    // Blocks alternate guard and arm. A failed guard tries the
                    // later patterns. An arm is final.
                    ScalarOp::Match(_) => {
                        if index % 2 == 0 {
                            live.insert(step.src);
                            for block in &blocks[index + 1..] {
                                self.reads_from(block.steps.start, block, &mut live);
                            }
                        }
                    }
                    _ => return None,
                }
                inner = control;
            }
            None
        }

        /// Reads in a block from `start` onwards. Unguarded arms have no steps.
        fn reads_from(&self, start: usize, block: &Block, live: &mut BTreeSet<usize>) {
            live.insert(block.result);
            for step in &self.steps[start..block.steps.end] {
                live.extend(step_reads(step));
            }
        }
    }

    fn check_against_search(plan: &Plan) {
        let updates =
            (plan.steps.iter().enumerate()).filter(|(_, step)| updates(&step.op).is_some());
        let searched: BTreeMap<_, _> = updates
            .filter_map(|(i, step)| Some((i, plan.searched_slots(i)?, step.src)))
            .filter(|(_, dead, source)| dead.contains(source))
            .map(|(i, dead, _)| (i, dead))
            .collect();
        assert_eq!(super::plan(plan), searched);
    }

    struct Pure;
    impl EffectProvider for Pure {
        fn supports(&self, _: Capability) -> bool {
            false
        }
    }

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            // splitmix64
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((z ^ (z >> 31)) % n as u64) as usize
        }

        fn pick(&mut self, names: &[String]) -> String {
            // Prefer recent names, but reach back to old tables often.
            let n = names.len();
            names[n - 1 - self.below(n).min(self.below(n))].clone()
        }

        fn key(&mut self) -> String {
            ["x", "x + 1", "x - s.n", "s.n", "3"][self.below(5)].into()
        }

        fn number(&mut self, maps: &[String]) -> String {
            match self.below(6) {
                0 => format!("length({})", self.pick(maps)),
                1 => format!(
                    "(c.mapLookup({}, {}) → getOr(s.n))",
                    self.key(),
                    self.pick(maps)
                ),
                2 if self.below(4) == 0 => format!("c.mapGet({}, {})", self.key(), self.pick(maps)),
                3 => "s.n × 1000003".into(),
                _ => self.key(),
            }
        }

        fn test(&mut self, maps: &[String]) -> String {
            match self.below(3) {
                0 => format!("c.containsKey({}, {})", self.key(), self.pick(maps)),
                1 => format!("{} < {}", self.number(maps), self.number(maps)),
                _ => format!("{} = {}", self.pick(maps), self.pick(maps)),
            }
        }

        fn map(&mut self, maps: &[String], depth: u32) -> String {
            if depth == 0 {
                return self.pick(maps);
            }
            match self.below(11) {
                0..4 => {
                    let (value, map) = (self.number(maps), self.map(maps, depth - 1));
                    format!("c.mapInsert({}, {value}, {map})", self.key())
                }
                4 => format!("c.mapRemove({}, {})", self.key(), self.map(maps, depth - 1)),
                5 | 6 => {
                    let (a, b) = (self.map(maps, depth - 1), self.map(maps, depth - 1));
                    format!("(if {} then {a} else {b})", self.test(maps))
                }
                7 => format!(
                    "guarded({}, {}, s.n)",
                    self.map(maps, depth - 1),
                    self.key()
                ),
                8 => format!(
                    "fold((t, y) ↦ older(t, y), {}, ys)",
                    self.map(maps, depth - 1)
                ),
                9 => {
                    // An inner loop that starts from an outer table.
                    let (seed, map) = (self.pick(maps), self.pick(maps));
                    format!("fold((t, y) ↦ c.mapInsert(y, x + length({map}), t), {seed}, ys)")
                }
                _ => format!(
                    "fold((t, y) ↦ if c.containsKey(y, t) then c.mapRemove(y, t) else c.mapInsert(y, length(t), t), {}, ys)",
                    self.pick(maps)
                ),
            }
        }

        fn program(&mut self) -> String {
            let mut maps = vec!["base".to_string(), "s.a".into(), "s.b".into()];
            let mut body = String::new();
            for i in 0..1 + self.below(4) {
                body += &format!("  t{i} ← {}\n", self.map(&maps, 2));
                maps.push(format!("t{i}"));
            }
            let state = format!(
                "⟨n: {} ∥ a: {} ∥ b: {}⟩",
                self.number(&maps),
                self.pick(&maps),
                self.pick(&maps)
            );
            let (result, last, run, output) = match self.below(4) {
                0 => (
                    "S",
                    state,
                    "fold((s, x) ↦ step(s, x, ys, base), start, xs)",
                    "S",
                ),
                1 => (
                    "S",
                    state,
                    "scan((s, x) ↦ step(s, x, ys, base), start, xs)",
                    "Seq S",
                ),
                _ => (
                    "Result S E",
                    format!(
                        "if {} then Err({}) else Ok({state})",
                        if self.below(3) == 0 {
                            self.test(&maps)
                        } else {
                            "x = 99".into()
                        },
                        if self.below(2) == 0 {
                            "Stop(s.a)"
                        } else {
                            "Other"
                        },
                    ),
                    "tryFold((s, x) ↦ step(s, x, ys, base), start, xs)",
                    "Result S E",
                ),
            };
            format!(
                "use std.collections as c\n\
                 type S ← ⟨n: Int ∥ a: Map Int Int ∥ b: Map Int Int⟩\n\
                 type E ← Stop(Map Int Int) | Other\n\
                 guarded(m, k, n) : Map Int Int × Int × Int → Map Int Int ←\n  \
                   match c.mapLookup(k, m)\n    \
                     Some(v) if length(c.mapInsert(n, v, m)) > 3 → c.mapRemove(k, m)\n    \
                     Some(v) if length(c.mapRemove(k, m)) > 1 → c.mapInsert(v, k, m)\n    \
                     _ → c.mapInsert(k, length(m), m)\n\
                 older(t, y) : Map Int Int × Int → Map Int Int ←\n  \
                   changed ← c.mapInsert(y, length(t), t)\n  \
                   checked ← c.mapGet(y, changed)\n  t\n\
                 step(s, x, ys, base) : S × Int × Seq Int × Map Int Int → {result} ←\n{body}  {last}\n\
                 main(xs, ys) : Seq Int × Seq Int → {output} ←\n  \
                 base ← c.mapFromEntries(map(y ↦ (y, y), ys))\n  \
                 start ← ⟨n: 0 ∥ a: base ∥ b: base⟩\n  {run}\n"
            )
        }
    }

    fn compare(seeds: std::ops::Range<u64>, in_workers: bool) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.tes");
        let grants = EffectGrants::default();
        let (mut planned, mut rejected, mut failures, mut runs) = (0, 0, 0, 0);
        REUSED.store(0, Relaxed);
        let total = seeds.end - seeds.start;
        for seed in seeds {
            let mut rng = Rng(seed);
            let mut source = rng.program();
            if in_workers {
                source = in_par_map(&source);
            }
            std::fs::write(&file, &source).unwrap();
            let linked = Project::load(&file).and_then(|p| p.link_entry(Some("main"), false));
            let linked = linked.unwrap_or_else(|e| panic!("{e}\n{source}"));
            let Ok(plan) = linked.scalar_plan() else {
                rejected += 1;
                continue;
            };
            check_against_search(plan.scalar_plan());
            planned += usize::from(plan.explain().contains("in place"));
            let mut strict = linked.scalar_plan().unwrap();
            strict.require_verified_optimizations();
            assert!(!strict.explain().contains("in place"));
            for _ in 0..6 {
                let mut items = |n: usize| -> Vec<i64> {
                    let n = rng.below(n);
                    // Keys collide, so updates replace, add and remove.
                    (0..n).map(|_| rng.below(7) as i64 - 2).collect()
                };
                let mut xs = items(12);
                // A map needs one entry to have a known type.
                let ys = [vec![1], items(5)].concat();
                xs.truncate(11);
                let raw = serde_json::to_string(&(xs, ys)).unwrap();
                let mut pure = Pure;
                let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
                let fast = plan.run(&raw, false, &mut bindings);
                let slow = plan.reference(&raw, false, &mut bindings);
                runs += 1;
                failures += usize::from(slow.is_err());
                assert_eq!(format!("{fast:?}"), format!("{slow:?}"), "{source}{raw}");
            }
        }
        let reused = REUSED.load(Relaxed);
        println!(
            "{total} programs, {rejected} rejected, {planned} planned, {runs} runs, \
             {reused} updates in place, {failures} failures"
        );
        // Guard against passing only because nothing was planned or reused.
        let programs = total as usize;
        assert!(planned > programs / 4 && failures > programs / 8 && rejected == 0);
        assert!(reused as u64 > total * 5 / 2);
    }

    /// Run the same loop on several inputs, one per `parMap` item.
    fn in_par_map(source: &str) -> String {
        let (rest, main) = source.split_once("\nmain(xs, ys) : ").unwrap();
        let output = main.split_once("→ ").unwrap().1.split_once(" ←").unwrap().0;
        format!(
            "{rest}\none(xs, ys) : {main}\
             main(xs, ys) : Seq Int × Seq Int → Seq ({output}) ←\n  \
             parMap(shift ↦ one(map(x ↦ x + shift, xs), ys), [0, 1, 97])\n"
        )
    }

    #[test]
    fn random_loops_in_workers() {
        compare(400..450, true);
    }

    /// Fixed seed ranges, split so that they run in parallel.
    macro_rules! random_loops {
        ($($name:ident: $seeds:expr),* $(,)?) => {
            $(#[test] fn $name() { compare($seeds, false) })*
        };
    }

    random_loops! {
        random_loops_0: 0..50,
        random_loops_1: 50..100,
        random_loops_2: 100..150,
        random_loops_3: 150..200,
        random_loops_4: 200..250,
        random_loops_5: 250..300,
        random_loops_6: 300..350,
        random_loops_7: 350..400,
    }

    #[test]
    #[ignore = "longer run of the same comparison"]
    fn many_random_loops_keep_results_and_failures() {
        compare(1_000..21_000, false);
        compare(21_000..31_000, true);
    }
}
