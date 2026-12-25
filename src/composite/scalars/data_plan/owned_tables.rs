//! Lets a table update reuse the storage of a table that nobody reads again,
//! and an append that of a list that lost its last items.
//!
//! Slots keep their last value until they are written again, so an old table
//! usually has several references that nobody will read. Clearing them first
//! lets `Arc::make_mut` reuse the storage. It still copies if any reference
//! remains, so the only obligation here is never to clear what is read before
//! it is next written.
//!
//! Three kinds of steps take over a value: a table update takes its table, a
//! loop its first state, and a call its arguments. Each clears the references
//! that are dead when it starts, so a table that is handed on stays unshared.
//!
//! Records and tuples are followed field by field. `⟨s ∥ m: insert(s.m)⟩`
//! still reads `s` after the insert, but not `s.m`, so only that field is
//! cleared, in a copy of the record if something else holds the record.
//!
//! Steps run in index order, and a control follows its nested steps. At step
//! i of a loop body, or of a plan outside its loops, a slot defined there is
//! dead if
//! * its defining step is i or later, because that step runs before any read, or
//! * no step left on the selected path reads it.
//!
//! The next iteration writes every body slot before reading it.
//!
//! A table that something still holds is copied (`table_storage.rs`). A list
//! needs none of this to grow, only to grow after it got shorter, because the
//! longer version is then what still holds the storage (`items.rs`). So an
//! append clears nothing unless its list was cut short.
use super::super::{
    Evaluation, Exit, Kind, Plan, Scalar, ScalarOp, Step, TextOp, Unary, collections, keys::Key,
    patterns::Projection, tables::TableOp, tasks::step_reads, value_ops,
};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    ops::Range,
    sync::Arc,
};

/// Whether a value of this kind can hold a table.
fn holds_table(kind: &Kind) -> bool {
    match kind {
        Kind::Map(..) | Kind::Set(_) | Kind::Nominal(_) | Kind::Applied(..) => true,
        Kind::Seq(kind) | Kind::Option(kind) => holds_table(kind),
        Kind::Branded(_, _, kind) => holds_table(kind),
        Kind::Result(ok, error) | Kind::Transition(ok, error) => {
            holds_table(ok) || holds_table(error)
        }
        Kind::Tuple(kinds) => kinds.iter().any(holds_table),
        Kind::Record(fields) => fields.iter().any(|(_, kind)| holds_table(kind)),
        _ => false,
    }
}

/// Whether a value of this kind can hold a list.
fn holds_list(kind: &Kind) -> bool {
    match kind {
        Kind::Seq(_) | Kind::Nominal(_) | Kind::Applied(..) => true,
        Kind::Map(_, kind) | Kind::Option(kind) | Kind::Branded(_, _, kind) => holds_list(kind),
        Kind::Result(ok, error) | Kind::Transition(ok, error) => {
            holds_list(ok) || holds_list(error)
        }
        Kind::Tuple(kinds) => kinds.iter().any(holds_list),
        Kind::Record(fields) => fields.iter().any(|(_, kind)| holds_list(kind)),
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

/// The slots whose values a step takes over.
fn taken(step: &Step) -> &[usize] {
    match &step.op {
        ScalarOp::Recurse(_, args) => args,
        // Later segments start from the seed again.
        ScalarOp::Repeat(repeat) if !repeat.kind.segmented() => repeat.seed.as_slice(),
        ScalarOp::TryFold { seed, .. } => std::slice::from_ref(seed),
        ScalarOp::Text(TextOp::ConcatSeq, _) => std::slice::from_ref(&step.src),
        op if updates(op).is_some() => std::slice::from_ref(&step.src),
        _ => &[],
    }
}

/// The references to clear when a step takes over a value.
#[derive(Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Release {
    slots: Vec<usize>,
    /// Fields of slots that are still read: the slot and the path in it.
    fields: Vec<(usize, Vec<usize>)>,
}

/// The steps that take over a value, with what to clear before each one.
pub(super) fn plan(plan: &Plan) -> BTreeMap<usize, Release> {
    let updates = |op: &_| updates(op).is_some() || matches!(op, ScalarOp::Recurse(..));
    releases(plan, updates, holds_table)
}

/// The same for lists.
fn plan_lists(plan: &Plan) -> BTreeMap<usize, Release> {
    let appends = |op: &_| {
        matches!(
            op,
            ScalarOp::Text(TextOp::ConcatSeq, _) | ScalarOp::Recurse(..)
        )
    };
    releases(plan, appends, holds_list)
}

fn releases(
    plan: &Plan,
    wanted: impl Fn(&ScalarOp) -> bool,
    holds: fn(&Kind) -> bool,
) -> BTreeMap<usize, Release> {
    let mut found = BTreeMap::new();
    if !plan.steps.iter().any(|step| wanted(&step.op)) {
        return found;
    }
    let tables = Tables::new(plan, holds);
    for i in 0..plan.steps.len() {
        if let Some(release) = tables.release(i) {
            found.insert(i, release);
        }
    }
    found
}

/// What the steps that are left read of a value. A field that is absent may be
/// cleared, and so may a value without any needed field. A record that a step
/// takes apart or updates always has entries, since it must stay a record.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Need {
    All,
    Fields(BTreeMap<usize, Need>),
}

impl Need {
    const NOTHING: Self = Self::Fields(BTreeMap::new());

    fn add(&mut self, more: Self) {
        match (&mut *self, more) {
            (Self::All, _) => {}
            (_, Self::All) => *self = Self::All,
            (Self::Fields(fields), Self::Fields(more)) => {
                for (at, need) in more {
                    match fields.entry(at) {
                        Entry::Vacant(entry) => drop(entry.insert(need)),
                        Entry::Occupied(mut entry) => entry.get_mut().add(need),
                    }
                }
            }
        }
    }

    fn field(&self, at: usize) -> Self {
        match self {
            Self::All => Self::All,
            Self::Fields(fields) => fields.get(&at).cloned().unwrap_or(Self::NOTHING),
        }
    }

    /// The paths to what `holds` finds in a value of this kind, where it is
    /// not needed.
    fn unneeded(
        &self,
        kind: &Kind,
        holds: fn(&Kind) -> bool,
        path: &mut Vec<usize>,
        found: &mut Vec<Vec<usize>>,
    ) {
        let Self::Fields(fields) = self else { return };
        if !holds(kind) {
            return;
        }
        if fields.is_empty() {
            found.push(path.clone());
            return;
        }
        let kinds: Vec<_> = match kind {
            Kind::Tuple(kinds) => kinds.iter().collect(),
            Kind::Record(fields) => fields.iter().map(|(_, kind)| kind).collect(),
            _ => vec![],
        };
        for (at, kind) in kinds.into_iter().enumerate() {
            path.push(at);
            self.field(at).unneeded(kind, holds, path, found);
            path.pop();
        }
    }
}

/// Where a plan reads its tables, or its lists. Building this once keeps
/// planning linear in the steps, where a search from each update would be
/// quadratic.
struct Tables<'a> {
    plan: &'a Plan,
    holds: fn(&Kind) -> bool,
    /// The control around each step, and which of its blocks holds the step.
    around: Vec<Option<(usize, usize)>>,
    /// The slots that can hold a table, in order.
    holders: Vec<usize>,
    /// The steps that read each of those slots, in order.
    reads: Vec<Vec<usize>>,
    /// What all of these steps together need of the slot.
    needs: Vec<Need>,
}

/// What is still to run when a step starts.
struct Rest {
    /// The slots of the innermost loop body, or of the whole plan.
    slots: Range<usize>,
    ahead: Vec<Range<usize>>,
    /// Slots that are read after some nested steps: by the result of this
    /// control, or in a way that needs all of the value.
    kept: Vec<(Option<usize>, usize)>,
}

impl<'a> Tables<'a> {
    fn new(plan: &'a Plan, holds_kind: fn(&Kind) -> bool) -> Self {
        let mut around = vec![None; plan.steps.len()];
        let mut holds: Vec<_> = plan.slots.iter().map(holds_kind).collect();
        for (i, step) in plan.steps.iter().enumerate() {
            // `eval_map` writes over its last result if nothing else has it.
            // No append made that list, so only its items can be in the way.
            if let (ScalarOp::Map { .. }, Kind::Seq(item)) = (&step.op, &plan.slots[i + 1]) {
                holds[i + 1] = holds_kind(item);
            }
        }
        let mut reads = vec![Vec::new(); plan.slots.len()];
        for (i, step) in plan.steps.iter().enumerate() {
            for (index, block) in step.op.nested().iter().enumerate() {
                for inner in plan.block_steps(block.steps.clone()) {
                    around[inner] = Some((i, index));
                }
            }
            // The message of a failed assertion shows what was compared.
            let compared = match step.op {
                ScalarOp::Unary(Unary::Assert) => step.src.checked_sub(1),
                _ => None,
            };
            let compared = (compared.into_iter()).flat_map(|i| step_reads(&plan.steps[i]));
            for slot in step_reads(step).chain(compared) {
                if holds[slot] {
                    reads[slot].push(i);
                }
            }
        }
        let mut tables = Self {
            plan,
            holds: holds_kind,
            around,
            holders: (0..holds.len()).filter(|&slot| holds[slot]).collect(),
            reads,
            needs: vec![Need::NOTHING; plan.slots.len()],
        };
        for (_, slot) in &plan.outputs {
            tables.needs[*slot] = Need::All;
        }
        // The result of a step comes after every slot that the step reads.
        for &slot in tables.holders.iter().rev() {
            let mut need = std::mem::replace(&mut tables.needs[slot], Need::NOTHING);
            for &step in &tables.reads[slot] {
                need.add(tables.need_of(step, slot));
            }
            tables.needs[slot] = need;
        }
        tables
    }

    /// What step `i` needs of a slot that it reads, given what is needed of
    /// its own result.
    fn need_of(&self, i: usize, slot: usize) -> Need {
        let step = &self.plan.steps[i];
        let result = &self.needs[i + 1];
        if self.plan.array_reads.contains(&i) {
            return Need::All;
        }
        match &step.op {
            // These pass the value on as it is.
            ScalarOp::Ascribe(..) | ScalarOp::Boundary(_) | ScalarOp::Select { .. } => {
                result.clone()
            }
            ScalarOp::Match(_) if slot != step.src => result.clone(),
            ScalarOp::Field(name) | ScalarOp::MatchProject(Projection::Field(name)) => {
                match self.plan.slots[slot].field(name) {
                    Some((at, _)) => Need::Fields([(at, result.clone())].into()),
                    None => Need::All,
                }
            }
            ScalarOp::RecordUpdate(updates) if updates.iter().all(|(_, id)| *id != slot) => {
                let Kind::Record(fields) = &self.plan.slots[slot] else {
                    return Need::All;
                };
                let old = |(at, (name, _)): (usize, &(String, Kind))| {
                    let replaced = updates.iter().any(|(label, _)| label == name);
                    // An entry even for a replaced field: the step needs a
                    // record to write to.
                    let need = if replaced {
                        Need::NOTHING
                    } else {
                        result.field(at)
                    };
                    (at, need)
                };
                Need::Fields(fields.iter().enumerate().map(old).collect())
            }
            _ => Need::All,
        }
    }

    /// What is left to run when step `i` starts, unless a control around it is
    /// one that this does not follow.
    fn rest(&self, i: usize) -> Option<Rest> {
        let steps = &self.plan.steps;
        // In a plan outside its loops, later slots have no value yet.
        let mut rest = Rest {
            slots: 0..i + 1,
            ahead: vec![],
            kept: vec![],
        };
        // A loop still runs its body, and takes its items from its source.
        for block in steps[i].op.nested() {
            rest.ahead.push(block.steps.clone());
            rest.kept
                .extend([(None, block.result), (None, steps[i].src)]);
        }
        // The step at the current level: the given one, then each control
        // around it, outwards to the nearest loop.
        let mut inner = i;
        while let Some((control, index)) = self.around[inner] {
            let blocks = steps[control].op.nested();
            rest.ahead.push(inner + 1..blocks[index].steps.end);
            rest.kept.push((Some(control), blocks[index].result));
            match &steps[control].op {
                ScalarOp::Repeat(_) | ScalarOp::TryFold { .. } => {
                    let body = &blocks[index].steps;
                    rest.slots = body.start + 1..body.end + 1;
                    return Some(rest);
                }
                ScalarOp::Select { .. } | ScalarOp::Boundary(_) => {}
                // Blocks alternate guard and arm. A failed guard tries the
                // later patterns. An arm is final. Unguarded arms have no
                // steps.
                ScalarOp::Match(_) => {
                    if index % 2 == 0 {
                        rest.kept.push((None, steps[control].src));
                        for block in &blocks[index + 1..] {
                            rest.ahead.push(block.steps.clone());
                            rest.kept.push((Some(control), block.result));
                        }
                    }
                }
                _ => return None,
            }
            inner = control;
        }
        rest.ahead.push(inner + 1..steps.len());
        let outputs = self.plan.outputs.iter();
        rest.kept.extend(outputs.map(|(_, slot)| (None, *slot)));
        Some(rest)
    }

    /// What the rest needs of a slot when step `i` starts.
    fn need(&self, i: usize, rest: &Rest, slot: usize) -> Need {
        let mut need = Need::NOTHING;
        // This step writes its own slot and those of its nested steps.
        let first = self.plan.steps[i].op.first_nested_step().unwrap_or(i);
        if slot > first {
            return need;
        }
        for &(control, kept) in &rest.kept {
            if kept == slot {
                need.add(control.map_or(Need::All, |control| self.need_of(control, slot)));
            }
        }
        let reads = &self.reads[slot];
        for steps in &rest.ahead {
            let next = reads.partition_point(|step| *step < steps.start);
            for &step in reads[next..].iter().take_while(|step| **step < steps.end) {
                if need == Need::All {
                    return need;
                }
                need.add(self.need_of(step, slot));
            }
        }
        need
    }

    /// What to clear when step `i` starts, if that frees a value it takes.
    fn release(&self, i: usize) -> Option<Release> {
        let mut taken = (taken(&self.plan.steps[i]).iter())
            .filter(|slot| self.holders.binary_search(slot).is_ok())
            .peekable();
        taken.peek()?;
        let rest = self.rest(i)?;
        if !taken
            .any(|slot| rest.slots.contains(slot) && self.need(i, &rest, *slot) == Need::NOTHING)
        {
            return None;
        }
        let mut release = Release::default();
        let [first, last] = [rest.slots.start, rest.slots.end]
            .map(|slot| self.holders.partition_point(|holder| *holder < slot));
        for &slot in &self.holders[first..last] {
            let mut paths = vec![];
            let need = self.need(i, &rest, slot);
            need.unneeded(&self.plan.slots[slot], self.holds, &mut vec![], &mut paths);
            for path in paths {
                if path.is_empty() {
                    release.slots.push(slot);
                } else {
                    release.fields.push((slot, path));
                }
            }
        }
        Some(release)
    }
}

/// Whether a value holds a long list, also in the fields of a record.
fn has_long_list(value: &Scalar) -> bool {
    match value {
        Scalar::Seq(items) => items.is_long_and_shared(),
        Scalar::Tuple(items) => items.iter().any(has_long_list),
        Scalar::Record(fields) => fields.iter().any(|(_, value)| has_long_list(value)),
        _ => false,
    }
}

/// Clear one field. A record that something else holds is copied first, but
/// not the values in it.
fn clear(value: &mut Scalar, path: &[usize]) {
    let mut held = &*value;
    for &at in path {
        // An earlier step may have cleared a record around the field.
        if !matches!(held, Scalar::Tuple(_) | Scalar::Record(_)) {
            return;
        }
        held = held.field(at);
    }
    if matches!(held, Scalar::Unit) {
        return;
    }
    let mut place = value;
    for &at in path {
        place = match place {
            Scalar::Tuple(items) => &mut Arc::make_mut(items)[at],
            Scalar::Record(fields) => &mut Arc::make_mut(fields)[at].1,
            _ => unreachable!("followed above"),
        };
    }
    *place = Scalar::Unit;
}

impl Release {
    fn clear_slots(&self, values: &mut [Scalar]) {
        for &slot in &self.slots {
            values[slot] = Scalar::Unit;
        }
    }

    fn clear_fields(&self, values: &mut [Scalar]) {
        for (slot, path) in &self.fields {
            clear(&mut values[*slot], path);
        }
    }
}

impl Plan {
    /// Clear what nobody reads once step `i` has started. The caller has its
    /// own reference to each value that the step takes over.
    pub(in super::super) fn release(&self, i: usize, run: &mut Evaluation<'_, '_, '_>) {
        if self.data_optimizations(run) {
            let long = (taken(&self.steps[i]).iter()).any(|slot| has_long_list(&run.values[*slot]));
            let lists = long.then(|| self.owned_lists());
            for releases in std::iter::once(&self.data.owned_tables).chain(lists) {
                if let Some(release) = releases.get(&i) {
                    release.clear_slots(&mut run.values);
                    release.clear_fields(&mut run.values);
                }
            }
        }
    }

    /// Most programs never need this, so it is not planned with the rest.
    fn owned_lists(&self) -> &BTreeMap<usize, Release> {
        self.data.owned_lists.get_or_init(|| {
            if self.has_secret_data {
                BTreeMap::new()
            } else {
                plan_lists(self)
            }
        })
    }

    /// Join the parts of an append. If the first one was cut short, free its
    /// storage from the longer versions that nobody reads.
    pub(in super::super) fn append(&self, i: usize, run: &mut Evaluation<'_, '_, '_>) -> Scalar {
        let mark = self.growing.get(&i).copied();
        let src = self.steps[i].src;
        let Scalar::Seq(parts) = &run.values[src] else {
            unreachable!("checked parts")
        };
        if let Some(mark) = mark
            && matches!(parts.first(), Some(Scalar::Seq(first)) if first.is_cut_short(mark))
            && self.data_optimizations(run)
            && let Some(release) = self.owned_lists().get(&i)
        {
            let mut parts = parts.clone();
            release.clear_slots(&mut run.values);
            release.clear_fields(&mut run.values);
            if let Some([Scalar::Seq(first), ..]) = parts.get_mut() {
                first.cut();
            }
            return value_ops::concat_seq(&parts, Some(mark));
        }
        value_ops::concat_seq(parts, mark)
    }

    pub(in super::super) fn update_table(
        &self,
        i: usize,
        release: &Release,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<Scalar, Exit> {
        let step = &self.steps[i];
        let ScalarOp::Text(TextOp::Table(op), [Some(key), item]) = &step.op else {
            unreachable!("planned table update")
        };
        let key = Key::try_from(&run.values[*key]).map_err(|e| step.failure(e.into()))?;
        let item = item.map(|id| run.values[id].clone());
        let mut table = std::mem::replace(&mut run.values[step.src], Scalar::Unit);
        release.clear_slots(&mut run.values);
        let shared = match &mut table {
            Scalar::Map(table) => Arc::get_mut(table).is_none(),
            Scalar::Set(table) => Arc::get_mut(table).is_none(),
            _ => unreachable!("checked table update"),
        };
        if shared {
            release.clear_fields(&mut run.values);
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
    tests::count(Arc::get_mut(table).is_some());
    Arc::make_mut(table)
}

#[cfg(test)]
mod tests {
    use super::super::super::{Block, Plan, ScalarOp, tasks::step_reads};
    use super::{holds_table, updates};
    use crate::composite::scalars::{items::live, table_storage::copies};
    use crate::modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project};
    use std::cell::Cell;
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    /// Updates that did not copy the table, in any thread.
    static REUSED: AtomicUsize = AtomicUsize::new(0);
    thread_local! {
        /// The same in this thread, and those that did copy it.
        static HERE: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
    }

    pub(super) fn count(reused: bool) {
        REUSED.fetch_add(usize::from(reused), Relaxed);
        let [kept, copied] = HERE.get();
        HERE.set([kept + usize::from(reused), copied + usize::from(!reused)]);
    }

    /// The rule at the top for whole slots in loops, applied by a search from
    /// each update. The planner must find these slots. It may find more.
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
        let found = super::plan(plan);
        for (i, step) in plan.steps.iter().enumerate() {
            if updates(&step.op).is_some()
                && let Some(dead) = plan.searched_slots(i)
                && dead.contains(&step.src)
            {
                let release = &found[&i];
                assert!(dead.iter().all(|slot| release.slots.contains(slot)));
            }
        }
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

        /// A record of maps, from older records that may still be used later.
        fn record(&mut self, records: &[String], maps: &[String], depth: u32) -> String {
            let old = self.pick(records);
            if depth == 0 {
                return old;
            }
            let inner = self.record(records, maps, depth - 1);
            match self.below(17) {
                0 | 1 => format!("⟨{old} ∥ a: {}⟩", self.map(maps, depth)),
                2 => format!("⟨{old} ∥ a: c.mapInsert({}, 1, {old}.a)⟩", self.key()),
                3 => format!(
                    "⟨{old} ∥ r: ⟨{old}.r ∥ c: c.mapInsert({}, 2, {old}.r.c)⟩⟩",
                    self.key()
                ),
                4 | 5 => format!("put({inner}, {})", self.key()),
                6 => {
                    let other = self.record(records, maps, depth - 1);
                    format!("(if {} then {inner} else {other})", self.test(maps))
                }
                7 => format!("fold((t, y) ↦ put(t, y + x), {inner}, ys)"),
                8 => format!("visit({inner}, Many([One({}), One(x)]))", self.key()),
                9 => format!("swap({inner})"),
                10 => format!("listed({old}, {inner})"),
                11 => format!("later({inner}, ys)"),
                12 => format!("paired({inner}, {})", self.key()),
                13 | 14 => format!("popped({inner}, {})", self.key()),
                15 => format!("refused({inner}, {})", self.key()),
                _ => format!("tried({inner}, {})", self.key()),
            }
        }

        fn program(&mut self) -> String {
            let mut maps = ["base", "s.a", "s.b", "s.r.c"].map(String::from).to_vec();
            let mut records = vec!["s".to_string()];
            let mut body = String::new();
            for i in 0..1 + self.below(4) {
                if self.below(2) == 0 {
                    body += &format!("  t{i} ← {}\n", self.map(&maps, 2));
                    maps.push(format!("t{i}"));
                } else {
                    body += &format!("  r{i} ← {}\n", self.record(&records, &maps, 2));
                    records.push(format!("r{i}"));
                    maps.extend(["a", "b", "r.c"].map(|field| format!("r{i}.{field}")));
                }
            }
            let state = if self.below(2) == 0 {
                self.record(&records, &maps, 1)
            } else {
                format!(
                    "⟨n: {} ∥ a: {} ∥ b: {} ∥ r: {}.r⟩",
                    self.number(&maps),
                    self.pick(&maps),
                    self.pick(&maps),
                    self.pick(&records)
                )
            };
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
                 use std.seq as seq\n\
                 type R ← ⟨c: Map Int Int ∥ xs: Seq Int⟩\n\
                 type S ← ⟨n: Int ∥ a: Map Int Int ∥ b: Map Int Int ∥ r: R⟩\n\
                 type E ← Stop(Map Int Int) | Other\n\
                 type T ← One(Int) | Many(Seq T)\n\
                 put(s, k) : S × Int → S ←\n  \
                   ⟨s ∥ n: s.n + 1 ∥ b: c.mapInsert(k, s.n, s.b) ∥ r: ⟨c: c.mapRemove(k, s.r.c) ∥ xs: [..s.r.xs, k]⟩⟩\n\
                 swap(s) : S → S ← ⟨s ∥ a: s.b ∥ b: s.a⟩\n\
                 visit(s: S, t: T) → S ← match t\n  \
                   One(k) → put(s, k)\n  \
                   Many(ts) → fold(visit, s, ts)\n\
                 listed(s, t) : S × S → S ← getOr(seq.last([s, put(t, 4)]), s)\n\
                 later(s, ys) : S × Seq Int → S ←\n  \
                   changed ← put(s, 1)\n  \
                   ⟨changed ∥ n: sum(map(y ↦ y + length(s.b), ys)) + length(s.r.c)⟩\n\
                 paired(s, k) : S × Int → S ←\n  \
                   (old, new) ← (s, put(s, k))\n  \
                   ⟨new ∥ a: c.mapInsert(k, 5, old.b)⟩\n\
                 popped(s, k) : S × Int → S ←\n  \
                   ⟨s ∥ r: ⟨s.r ∥ xs: [..seq.dropLast(1, s.r.xs), k]⟩⟩\n\
                 change(s, k) : S × Int → Option S ←\n  \
                   next ← popped(put(put(s, k), k + 1), k)\n  \
                   if c.containsKey(k + 1, s.a) then None() else Some(next)\n\
                 refused(s, k) : S × Int → S ← match change(s, k)\n  \
                   Some(t) → ⟨t ∥ n: t.n + length(s.r.xs)⟩\n  \
                   None() → s\n\
                 attempt(s, k) : S × Int → Result S S ←\n  \
                   next ← put(s, k)\n  \
                   if c.containsKey(k, s.b) then Err(s) else Ok(next)\n\
                 tried(s, k) : S × Int → S ← match attempt(s, k)\n  \
                   Ok(t) → t\n  \
                   Err(t) → ⟨t ∥ b: c.mapInsert(k, 6, t.b)⟩\n\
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
                 start ← ⟨n: 0 ∥ a: base ∥ b: base ∥ r: ⟨c: base ∥ xs: ys⟩⟩\n  {run}\n"
            )
        }
    }

    fn compare(seeds: std::ops::Range<u64>, in_workers: bool) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.tes");
        let grants = EffectGrants::default();
        let (mut planned, mut rejected, mut failures, mut runs) = (0, 0, 0, 0);
        REUSED.store(0, Relaxed);
        live::take_work();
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
        let [_, cut] = live::take_work();
        assert!(in_workers || cut > programs, "{cut} lists were cut");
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

    /// The result, and how many updates reused and copied their table.
    fn updates_of(source: &str, input: &str) -> (Result<String, String>, [usize; 2]) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.tes");
        std::fs::write(&file, source).unwrap();
        let linked = Project::load(&file).and_then(|p| p.link_entry(Some("main"), false));
        let linked = linked.unwrap_or_else(|e| panic!("{e}\n{source}"));
        let plan = linked
            .scalar_plan()
            .unwrap_or_else(|e| panic!("{e}\n{source}"));
        let grants = EffectGrants::default();
        let mut pure = Pure;
        let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
        let slow = plan.reference(input, false, &mut bindings);
        HERE.set([0; 2]);
        copies::take();
        live::take_work();
        let fast = plan.run(input, false, &mut bindings);
        let counts = HERE.get();
        assert_eq!(format!("{fast:?}"), format!("{slow:?}"), "{source}");
        let text = |failure| format!("{failure:?}");
        (fast.map(|(output, _)| output).map_err(text), counts)
    }

    const STATE: &str = "use std.collections as c
use std.seq as seq
type R ← ⟨ids: Set Int ∥ line: Int⟩
type S ← ⟨m: Map Int Int ∥ lists: Map Int (Seq Int) ∥ r: R ∥ xs: Seq Int ∥ k: Int⟩
type T ← One(Int) | Many(Seq T)
none : Map Int Int ← mapFromEntries([])
noLists : Map Int (Seq Int) ← mapFromEntries([])
noIds : Set Int ← setFromItems([])
start : S ← ⟨m: none ∥ lists: noLists ∥ r: ⟨ids: noIds ∥ line: 0⟩ ∥ xs: [] ∥ k: 0⟩
add(s: S, i: Int) → S ← ⟨s ∥ m: mapInsert(i, i, s.m) ∥ xs: [..s.xs, i] ∥ k: s.k + 1⟩
visit(s: S, t: T) → S ← match t
  One(i) → add(s, i)
  Many(ts) → fold(visit, s, ts)
size(s: S) → Int ← length(s.m) + length(s.lists) + length(setItems(s.r.ids))
unused(s: S) → S ← match s.k
  1 →
    t ← mapInsert(9, 9, s.m)
    s
  _ → start
sizes(s: S, old: S, t: T) → Seq Int ← match t
  One(i) → [size(add(s, i)), size(old)]
  Many(ts) → seq.flatMap(t ↦ sizes(s, old, t), ts)
";

    /// Parsers keep their state in such records. Each step makes `updates`
    /// updates, and only a few of all of them may copy a table.
    #[test]
    fn a_table_in_a_record_is_not_copied_for_each_update() {
        for (name, updates, step) in [
            ("field", 1, "⟨s ∥ m: mapInsert(i, i, s.m)⟩"),
            (
                "new record",
                1,
                "⟨m: mapInsert(i, i, s.m) ∥ lists: s.lists ∥ r: s.r ∥ xs: s.xs ∥ k: s.k⟩",
            ),
            ("helper", 1, "add(s, i)"),
            ("helpers in turn", 2, "add(add(s, i), i + 1000)"),
            ("called helper", 1, "visit(s, One(i))"),
            (
                "called helper, field",
                1,
                "⟨s ∥ m: visit(⟨start ∥ m: s.m⟩, One(i)).m⟩",
            ),
            (
                "loop in a called helper",
                2,
                "visit(s, Many([One(i), One(i + 1000)]))",
            ),
            ("if", 1, "if i < 0 then s else add(s, i)"),
            (
                "several",
                3,
                "⟨s ∥ m: mapInsert(i, i, s.m) ∥ lists: mapInsert(i, s.xs, s.lists) ∥ r: ⟨s.r ∥ ids: setInsert(i, s.r.ids)⟩⟩",
            ),
            (
                "lists in a map",
                1,
                "⟨s ∥ lists: mapInsert(i, [..getOr(c.mapLookup(i, s.lists), []), i], s.lists)⟩",
            ),
            (
                "record in a record",
                1,
                "⟨s ∥ r: ⟨s.r ∥ ids: setInsert(i, s.r.ids) ∥ line: s.r.line + 1⟩⟩",
            ),
            (
                "record in a new record",
                1,
                "⟨s ∥ r: ⟨ids: setInsert(i, s.r.ids) ∥ line: s.r.line + 1⟩⟩",
            ),
            (
                "inner loop over a field",
                2,
                "⟨s ∥ m: fold((m, j) ↦ mapInsert(i + j, j, m), s.m, [0, 1000])⟩",
            ),
            (
                "inner loop over the record",
                2,
                "fold(add, s, [i, i + 1000])",
            ),
            ("update", 1, "⟨s ∥ m: c.mapUpdate(i, _ ↦ Some(i), s.m)⟩"),
            (
                "removal",
                2,
                "⟨s ∥ m: c.mapRemove(i - 1, mapInsert(i, i, s.m))⟩",
            ),
        ] {
            let source = format!("{STATE}step(s: S, i: Int) → S ← {step}\n");
            for (kind, main) in [
                (
                    "fold",
                    "main(n: Int) → Int ← size(fold(step, start, 0..<n))\n",
                ),
                (
                    "tryFold",
                    "main(n: Int) → Int ←\n  match tryFold((s, i) ↦ if s.k < 0 then Err(s) else Ok(step(s, i)), start, 0..<n)\n    Ok(s) → size(s)\n    Err(s) → s.k\n",
                ),
                (
                    "foldWhile",
                    "main(n: Int) → Int ← size(foldWhile((s, i) ↦ if s.k < 0 then Stop(s) else Continue(step(s, i)), start, 0..<n))\n",
                ),
            ] {
                let (output, [reused, copied]) = updates_of(&format!("{source}{main}"), "[300]");
                assert!(output.is_ok(), "{name}: {output:?}");
                assert_eq!(reused + copied, 300 * updates, "{name}, {kind}");
                assert!(copied <= 4, "{name}, {kind}: {copied} copies");
            }
        }
    }

    /// An event is applied or refused, and the old state is read either way.
    /// Counts the entries copied with whole tables: all of them for each
    /// update would be 45,000 for one table.
    #[test]
    fn a_kept_state_does_not_copy_its_tables() {
        for (name, step) in [
            ("none", "match apply(s, i)\n  Some(next) → next\n  None → s"),
            (
                "none, new record",
                "match apply(s, i)\n  Some(next) → next\n  None → ⟨s ∥ k: s.k + 1⟩",
            ),
            (
                "if",
                "\n  next ← add(s, i)\n  if i < 0 then ⟨s ∥ k: 0⟩ else next",
            ),
            (
                "set",
                "\n  next ← ⟨s ∥ r: ⟨s.r ∥ ids: setInsert(i, s.r.ids)⟩⟩\n  if i < 0 then s else next",
            ),
            (
                "both arms",
                "match apply(s, i)\n  Some(next) → ⟨next ∥ k: length(s.m)⟩\n  None → s",
            ),
            (
                "nested",
                "match apply(s, i)\n  Some(a) →\n    match apply(a, i + 1000)\n      Some(b) → b\n      None → a\n  None → s",
            ),
            (
                "question mark",
                "match both(s, i)\n  Ok(next) → next\n  Err(_) → s",
            ),
            (
                "called helper",
                "\n  next ← visit(s, One(i))\n  if i < 0 then s else next",
            ),
            (
                "often refused",
                "\n  next ← add(s, i)\n  if i > 100 and i ≠ 9 × quotient(i, 9) then s else next",
            ),
        ] {
            let source = format!(
                "{STATE}apply(s: S, i: Int) → Option S ← if i < 0 then None() else Some(add(s, i))\n\
                 checked(s: S, i: Int) → Result S String ← if i < 0 then Err(\"no\") else Ok(add(s, i))\n\
                 both(s: S, i: Int) → Result S String ←\n  a ← checked(s, i)?\n  b ← checked(a, i + 1000)?\n  Ok(b)\n\
                 step(s: S, i: Int) → S ← {step}\n\
                 main(n: Int) → Int ← size(fold(step, start, 0..<n))\n"
            );
            let (output, _) = updates_of(&source, "[300]");
            assert!(output.is_ok(), "{name}: {output:?}");
            let copied = copies::take();
            assert!(copied < 100, "{name}: {copied} entries");
        }
    }

    /// Lists as stacks: 45,000 or more items would be copied if each step did.
    #[test]
    fn a_popped_list_is_not_copied_for_each_push() {
        for (name, step) in [
            (
                "record",
                "⟨s ∥ xs: [..seq.dropLast(1, s.xs), i] ∥ k: s.k + 1⟩",
            ),
            (
                "two records",
                "\n  popped ← ⟨s ∥ xs: slice(0, length(s.xs) - 1, s.xs)⟩\n  ⟨popped ∥ xs: [..popped.xs, s.xs[length(s.xs) - 1], i]⟩",
            ),
            (
                "match",
                "\n  popped ← ⟨s ∥ xs: seq.dropLast(1, s.xs)⟩\n  match s.xs[length(s.xs) - 1]\n    7 → popped\n    last → ⟨popped ∥ xs: [..popped.xs, last, i]⟩",
            ),
            ("called helper", "pop(s, One(i))"),
        ] {
            let source = format!(
                "{STATE}pop(s: S, t: T) → S ← match t\n  One(i) → ⟨s ∥ xs: [..seq.dropLast(1, s.xs), i]⟩\n  Many(ts) → fold(pop, s, ts)\n\
                 step(s: S, i: Int) → S ← {step}\n\
                 main(n: Int) → Int ← sum(fold(step, ⟨start ∥ xs: [..0..<n, 1]⟩, 0..<n).xs)\n"
            );
            let (output, _) = updates_of(&source, "[300]");
            assert!(output.is_ok(), "{name}: {output:?}");
            let [copied, cut] = live::take_work();
            assert!(
                copied < 2500 && cut > 100,
                "{name}: {copied} items, {cut} cuts"
            );
        }
    }

    #[test]
    fn a_match_and_a_question_mark_hand_a_record_on() {
        let source = format!(
            "{STATE}checked(s: S, i: Int) → Result S String ← if i < 0 then Err(\"negative\") else Ok(add(s, i))
step(s: S, i: Int) → Result S String ←
  t ← checked(s, i)?
  match c.mapLookup(i - 1, t.m)
    Some(old) if old > 1000 → Ok(t)
    Some(old) → Ok(⟨t ∥ m: mapInsert(i, old, t.m)⟩)
    None → Ok(add(t, i))
main(n: Int) → Int ←
  match tryFold(step, start, 0..<n)
    Ok(s) → size(s)
    Err(_) → 0
"
        );
        let (output, [reused, copied]) = updates_of(&source, "[300]");
        assert_eq!(output.unwrap(), "⟨result: 300⟩");
        assert_eq!(reused + copied, 600);
        assert!(copied <= 4, "{copied} copies");
    }

    /// Whatever still holds the old record must see the old table.
    #[test]
    fn an_old_record_keeps_its_tables() {
        for (name, body, expected) in [
            (
                "used after",
                "  t ← add(s, 9)\n  [size(s), size(t), size(s)]",
                "[1, 2, 1]",
            ),
            (
                "field used after",
                "  t ← ⟨s ∥ m: mapInsert(9, 9, s.m)⟩\n  [length(s.m), length(t.m)]",
                "[1, 2]",
            ),
            (
                "closure",
                "  old ← _ ↦ length(s.m)\n  t ← add(s, 9)\n  [size(t), ..map(old, [0])]",
                "[2, 1]",
            ),
            (
                "list",
                "  all ← [s, add(s, 9), s]\n  map(size, [..all, add(all[0], 8)])",
                "[1, 2, 1, 2]",
            ),
            (
                "tuple",
                "  (old, new) ← (s, add(s, 9))\n  [size(old), size(new)]",
                "[1, 2]",
            ),
            (
                "two updates of one",
                "  a ← add(s, 8)\n  b ← add(add(s, 9), 7)\n  [size(a), size(b)]",
                "[2, 3]",
            ),
            (
                "called helper",
                "  t ← visit(s, One(9))\n  [size(s), size(t)]",
                "[1, 2]",
            ),
            ("argument given twice", "  sizes(s, s, One(9))", "[2, 1]"),
            (
                "inner loop",
                "  t ← fold(add, s, [7, 8])\n  [size(s), size(t)]",
                "[1, 3]",
            ),
            (
                "read by the inner loop",
                "  t ← fold((t, i) ↦ ⟨t ∥ m: mapInsert(i + length(s.m), i, t.m)⟩, s, [7, 8])\n  [size(t), c.mapGet(9, t.m)]",
                "[3, 8]",
            ),
            (
                "failure value",
                "  tried ← if size(add(s, 9)) = 2 then Err(s) else Ok(s)\n  match tried\n    Ok(_) → []\n    Err(old) → [size(old)]",
                "[1]",
            ),
            ("result of an arm", "  [size(unused(s)), size(s)]", "[1, 1]"),
            (
                "list cut short",
                "  old ← ⟨s ∥ xs: [1, 2, 3, 4, 5]⟩\n  grown ← ⟨old ∥ xs: [..old.xs, 6]⟩\n  t ← ⟨grown ∥ xs: [..seq.dropLast(1, grown.xs), 7]⟩\n  [..grown.xs, ..t.xs, ..old.xs]",
                "[1, 2, 3, 4, 5, 6, 1, 2, 3, 4, 5, 7, 1, 2, 3, 4, 5]",
            ),
            (
                "one field of two",
                "  t ← ⟨s ∥ m: mapInsert(9, 9, s.m) ∥ k: length(s.m)⟩\n  [length(t.m), t.k]",
                "[2, 1]",
            ),
        ] {
            let source = format!(
                "{STATE}change(s: S) → Seq Int ←\n{body}\n\
                 main(n: Int) → Seq (Seq Int) ← fold((all, i) ↦ [..all, change(add(start, i))], [], 0..<n)\n"
            );
            let (output, _) = updates_of(&source, "[3]");
            let expected = format!("⟨result: [{expected}, {expected}, {expected}]⟩");
            assert_eq!(output.unwrap(), expected, "{name}");
        }
    }

    #[test]
    fn a_result_may_be_older_than_the_last_update() {
        for (main, expected) in [
            (
                "main(n: Int) → Map Int Int ←\n  m ← mapInsert(n, 1, none)\n  t ← mapInsert(9, 9, m)\n  m\n",
                "Map [(2, 1)]",
            ),
            (
                "main(m: Map Int Int) → Map Int Int ←\n  t ← mapInsert(9, 9, m)\n  m\n",
                "Map [(2, 1)]",
            ),
            (
                "main(n: Int) → Int ← length(fold((m, i) ↦ back(m, i), mapInsert(n, 1, none), 0..<n))\nback(m: Map Int Int, i: Int) → Map Int Int ←\n  t ← mapInsert(9, 9, m)\n  m\n",
                "1",
            ),
        ] {
            let input = if main.contains("main(m") {
                "[[[2, 1]]]"
            } else {
                "[2]"
            };
            let (output, _) = updates_of(&format!("{STATE}{main}"), input);
            assert_eq!(output.unwrap(), format!("⟨result: {expected}⟩"), "{main}");
        }
    }

    #[test]
    fn a_state_that_keeps_older_states_copies_for_each() {
        let source =
            format!("{STATE}main(n: Int) → Seq Int ← map(size, scan(add, start, 0..<n))\n");
        let (output, [reused, _]) = updates_of(&source, "[5]");
        assert_eq!(output.unwrap(), "⟨result: [1, 2, 3, 4, 5]⟩");
        assert!(reused <= 1, "{reused}");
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
