//! Move a nested collection out of the table that holds it, so that an update
//! can extend it in place and store it again.
//!
//! `mapGet` returns a view into its table. Where the lowering would copy such
//! a view in order to change it, the value moves out instead, if every later
//! read of the table is an update that stores a value under the same key. The
//! move takes the table: its name is dead from then on, and the table with the
//! hole has no name in the program. Only the updates found here can reach it,
//! so a read that `Uses` missed fails storage verification.
use super::{Builder, Lowering, Point, guard, one};
use crate::composite::scalars::native_ssa::{sequence::BUFFER, uses};
use crate::native_ssa::{
    BlockId, Constant, Error, FunctionId, Metadata, Op, SiteId, Type, ValueId,
};
use std::collections::{BTreeMap, btree_map::Entry};

#[derive(Default)]
pub(super) struct Moves {
    /// The key slot of each row number that a lookup found.
    found: BTreeMap<ValueId, usize>,
    /// By the identity of a table that has a hole.
    open: BTreeMap<ValueId, Open>,
    /// Slot lanes that name a moved value instead of the view in the table.
    renamed: Vec<Renamed>,
}

struct Open {
    /// The position of its owner.
    owner: usize,
    /// The updates that may fill the hole.
    updates: Vec<usize>,
    /// The lanes of the row that were moved out.
    lanes: Vec<i64>,
}

struct Renamed {
    table: ValueId,
    slot: usize,
    lane: usize,
    view: ValueId,
}

struct Move {
    owner: usize,
    updates: Vec<usize>,
    /// Views of the table that are read again.
    views: Vec<ValueId>,
}

/// One lane of a row, as a call of an accessor reads it.
pub(super) struct Access {
    callee: FunctionId,
    rows: ValueId,
    row: ValueId,
    lane: ValueId,
    /// The words of a row and the first word of the lane.
    place: [ValueId; 2],
}

impl Lowering<'_> {
    pub(super) fn found_row(&mut self, row: ValueId, key: usize) {
        self.ownership.moves.found.insert(row, key);
    }

    /// The owner that stands for a table with a hole, for an update that may
    /// fill it. On a path without a move the table still has its name.
    pub(super) fn opened(&self, table: ValueId, update: usize) -> Option<usize> {
        let table = self.identity(table);
        let open = self.ownership.moves.open.get(&table)?;
        let moved = self.identity(self.collection_owners.get(open.owner)?.1) != table;
        (moved && open.updates.contains(&update)).then_some(open.owner)
    }

    /// Give slots the views back that they had before the arm that ends here.
    pub(super) fn restore_moved(&mut self, owners: &[(Type, ValueId)]) {
        let restored = |table| {
            let mut owners = owners.iter();
            owners.any(|&(_, owner)| self.identity(owner) == table)
        };
        let renamed = &self.ownership.moves.renamed;
        let Some(first) = renamed.iter().position(|entry| restored(entry.table)) else {
            return;
        };
        for entry in self.ownership.moves.renamed.split_off(first).iter().rev() {
            if let Some(values) = &mut self.slots[entry.slot] {
                values[entry.lane] = entry.view;
            }
        }
    }

    /// Whether an update of `value` is the last use of that value.
    pub(super) fn replaces(
        &self,
        builder: &Builder<'_>,
        value: ValueId,
        others: &[ValueId],
        at: Option<Point>,
    ) -> bool {
        let Some((uses, at)) = self.ownership.uses.zip(at) else {
            return false;
        };
        let Some(access) = self.access_of(builder, value) else {
            return false;
        };
        let reads = |mut other: ValueId| {
            while other != value {
                match self.access_of(builder, other) {
                    Some(access) => other = access.rows,
                    None => return false,
                }
            }
            true
        };
        let mut root = access.rows;
        while let Some(access) = self.access_of(builder, root) {
            root = access.rows;
        }
        !others.iter().any(|&other| reads(other))
            && !self
                .holders(self.identity(root))
                .any(|(slot, lane, held)| reads(held) && uses.read_after(slot, lane, at))
    }

    /// Positions of the owners among `values` that an update may move into the
    /// holes of its table.
    pub(super) fn moves_in(
        &self,
        builder: &Builder<'_>,
        table: ValueId,
        (first, values): (usize, &[ValueId]),
        others: &[ValueId],
        at: Option<Point>,
    ) -> Vec<Option<usize>> {
        let open = self.ownership.moves.open.get(&self.identity(table));
        let owner = |(lane, &value): (usize, &ValueId)| {
            // The key comes first.
            if !open?.lanes.contains(&((first + lane) as i64)) {
                return None;
            }
            // Exactly one operand is this value, and none is a view of it.
            let mut rest = others.to_vec();
            rest.remove(others.iter().position(|&other| other == value)?);
            self.takes(builder, value, &rest, at)
        };
        values.iter().enumerate().map(owner).collect()
    }

    pub(super) fn access_of(&self, builder: &Builder<'_>, value: ValueId) -> Option<Access> {
        let access = self.rows?;
        let nested = access.nested?;
        let (op, results) = builder.definition(value)?;
        let Op::Call(callee, args) = op else {
            return None;
        };
        let reads = [nested.child, nested.span, access.text, nested.bytes].contains(callee);
        (reads && results[0] == value).then(|| Access {
            callee: *callee,
            rows: args[0],
            row: args[1],
            lane: args[2],
            place: [args[3], args[4]],
        })
    }

    /// The view by which `value` enters the table with this identity.
    fn direct(
        &self,
        builder: &Builder<'_>,
        mut value: ValueId,
        table: ValueId,
    ) -> Option<(ValueId, Access)> {
        loop {
            let access = self.access_of(builder, value)?;
            if self.identity(access.rows) == table {
                return Some((value, access));
            }
            value = access.rows;
        }
    }

    /// Decide whether the row that `view` lies in can leave its table.
    fn plan_move(
        &self,
        builder: &Builder<'_>,
        view: &Access,
        live: &[ValueId],
        at: Option<Point>,
        rename: bool,
    ) -> Option<Move> {
        let (uses, at) = self.ownership.uses.zip(at)?;
        let table = self.identity(view.rows);
        let key = *self.ownership.moves.found.get(&view.row)?;
        let mut owners = self.collection_owners.iter();
        let owner = owners.position(|&(_, owner)| self.identity(owner) == table)?;
        if owner < self.ownership.floor {
            return None;
        }
        let mut updates = Vec::new();
        let mut views = Vec::new();
        let shape = |slot| self.shape(slot);
        for (slot, lane, value) in self.holders(table) {
            if self.identity(value) == table {
                updates.extend(uses.updates(self.plan, &shape, slot, lane, at)?);
            } else if self.reads(builder, value, table) && uses.read_within(slot, lane, at)? {
                if !rename {
                    return None;
                }
                views.push(value);
            }
        }
        updates.sort_unstable();
        updates.dedup();
        let same_key = |&update: &usize| {
            let step = &self.plan.steps[update];
            let slot = uses::stored(step, step.src).expect("an update stores a value");
            uses::same(self.plan, slot, key)
        };
        if updates.is_empty() || !updates.iter().all(same_key) || !uses.alternatives(&updates) {
            return None;
        }
        for &value in live {
            if matches!(builder.ty(value), Type::Buffer(_)) && self.reads(builder, value, table) {
                views.push(value);
            }
        }
        views.sort_unstable();
        views.dedup();
        // Two lookups of one key would find the same row under two names.
        let movable = |&value: &ValueId| {
            let direct = self.direct(builder, value, table);
            let copied = |value| matches!(builder.ty(value), Type::TEXT | Type::BYTES);
            direct.is_some_and(|(value, access)| copied(value) || access.row == view.row)
        };
        views.iter().all(movable).then_some(Move {
            owner,
            updates,
            views,
        })
    }

    /// Move the view `live[which]` out of its table, together with whatever
    /// else of its row is read again, and name the new owners in `live` and,
    /// if `rename` allows any, in slots. Returns false, and emits nothing for
    /// this table, if the table has to keep the value.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn move_out(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        live: &mut Vec<ValueId>,
        which: usize,
        at: Option<Point>,
        rename: bool,
        refused: SiteId,
        metadata: &Metadata,
    ) -> Result<bool, Error> {
        if at.is_none() || !matches!(builder.ty(live[which]), Type::ROWS | BUFFER) {
            return Ok(false);
        }
        let Some(mut access) = self.access_of(builder, live[which]) else {
            return Ok(false);
        };
        if self.access_of(builder, access.rows).is_some() {
            // The table is itself a value in another one, which gives it up
            // first. That reads this view again from the moved table.
            live.push(access.rows);
            let last = live.len() - 1;
            let moved = self.move_out(builder, block, live, last, at, rename, refused, metadata)?;
            live.pop();
            if !moved {
                return Ok(false);
            }
            access = self
                .access_of(builder, live[which])
                .expect("a view of a moved table");
        }
        let Some(plan) = self.plan_move(builder, &access, live, at, rename) else {
            return Ok(false);
        };
        let table = self.identity(access.rows);
        let mut names = BTreeMap::new();
        // Texts and bytes are copied while the table is still whole. A swap
        // ends it.
        let mut collections = Vec::new();
        for &view in &plan.views {
            let (direct, access) = self.direct(builder, view, table).expect("a movable view");
            let ty = builder.ty(direct);
            if !matches!(ty, Type::TEXT | Type::BYTES) {
                collections.push((direct, access));
            } else if let Entry::Vacant(name) = names.entry(direct) {
                let copied = if ty == Type::TEXT {
                    let copy = self.access().copy_text;
                    copy.emit(builder, block, direct, metadata)?
                } else {
                    let [copy, _] = self.access().bytes.expect("a program with Bytes");
                    let copied = Op::Call(copy, vec![direct]);
                    let copied = builder.emit(*block, copied, metadata.clone())?;
                    guard(builder, block, copied[1], refused, metadata)?;
                    copied[0]
                };
                self.collection_owners.push((ty, copied));
                name.insert(copied);
            }
        }
        let mut lanes = Vec::new();
        for (direct, access) in collections {
            if names.contains_key(&direct) {
                continue;
            }
            if let Some((&Op::Const(Constant::I64(lane)), _)) = builder.definition(access.lane) {
                lanes.push(lane);
            }
            let ty = builder.ty(direct);
            let empty = one(builder, *block, Op::EmptyOwner(ty), metadata)?;
            let rows = self.collection_owners[plan.owner].1;
            let place = [rows, access.row, access.lane, empty];
            let [rows, value] = self.swap(builder, block, place, refused, metadata)?;
            self.collection_owners[plan.owner].1 = rows;
            self.collection_owners.push((ty, value));
            names.insert(direct, value);
        }
        for &view in &plan.views {
            self.read_again(builder, *block, view, &mut names, metadata)?;
        }
        for value in live.iter_mut() {
            if let Some(&name) = names.get(value) {
                *value = name;
            }
        }
        let held: Vec<_> = self
            .holders(table)
            .filter_map(|(slot, lane, view)| Some((slot, lane, view, *names.get(&view)?)))
            .collect();
        for (slot, lane, view, name) in held {
            let mut values = self.slots[slot].clone().expect("a held value");
            values[lane] = name;
            self.define(builder, slot, values);
            self.ownership.moves.renamed.push(Renamed {
                table,
                slot,
                lane,
                view,
            });
        }
        let open = Open {
            owner: plan.owner,
            updates: plan.updates,
            lanes,
        };
        self.ownership.moves.open.insert(table, open);
        Ok(true)
    }

    /// Read a view that lies in a moved value from its new place.
    fn read_again(
        &self,
        builder: &mut Builder<'_>,
        block: BlockId,
        view: ValueId,
        names: &mut BTreeMap<ValueId, ValueId>,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        if let Some(&name) = names.get(&view) {
            return Ok(name);
        }
        let access = self.access_of(builder, view).expect("a view in a table");
        let rows = self.read_again(builder, block, access.rows, names, metadata)?;
        let [width, at] = access.place;
        let args = vec![rows, access.row, access.lane, width, at];
        let call = Op::Call(access.callee, args);
        // The first read showed that the lane is present.
        let name = builder.emit(block, call, metadata.clone())?[0];
        names.insert(view, name);
        Ok(name)
    }

    /// Exchange an owned collection with the one in a lane:
    /// `[rows, row, lane, value]` to the rows and the previous value.
    pub(super) fn swap(
        &self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        place: [ValueId; 4],
        refused: SiteId,
        metadata: &Metadata,
    ) -> Result<[ValueId; 2], Error> {
        let nested = self.access().nested.expect("the general value profile");
        let callee = if builder.ty(place[3]) == BUFFER {
            nested.swap_span
        } else {
            nested.swap
        };
        let call = Op::Call(callee, place.to_vec());
        let results = builder.emit(*block, call, metadata.clone())?;
        guard(builder, block, results[2], refused, metadata)?;
        Ok([results[0], results[1]])
    }
}
