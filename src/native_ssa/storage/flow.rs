use super::*;
use std::{
    borrow::Cow,
    cmp::Reverse,
    collections::{BTreeSet, BinaryHeap},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Handle {
    root: ValueId,
    writable: bool,
    length: Option<i64>,
    /// Immutable text or rows backed by the caller for this entire function,
    /// static text or compiler-created empty padding. It cannot depend on a
    /// local owner.
    stable_text: bool,
    /// Static text or empty padding, which stays valid whatever is released.
    /// It may stand in for a view of any owner.
    constant: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Bound {
    Nonnegative(ValueId),
    BelowLength { buffer: ValueId, index: ValueId },
}

impl Bound {
    fn mentions(self, value: ValueId) -> bool {
        match self {
            Self::Nonnegative(index) => value == index,
            Self::BelowLength { buffer, index } => value == buffer || value == index,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct State {
    owners: BTreeMap<ValueId, Owner>,
    order: Option<Vec<ValueId>>,
    handles: BTreeMap<ValueId, Handle>,
    bounds: BTreeSet<Bound>,
}

impl State {
    fn handle(&self, value: ValueId, at: Location) -> Result<Handle, StorageError> {
        self.handles
            .get(&value)
            .copied()
            .ok_or_else(|| error(at, StorageProblem::DeadBuffer(value)))
    }

    fn write(&self, value: ValueId, at: Location) -> Result<Handle, StorageError> {
        let handle = self.handle(value, at)?;
        if !handle.writable {
            return Err(error(at, StorageProblem::NotWritable(value)));
        }
        if self
            .handles
            .iter()
            .any(|(&other, h)| other != value && h.root == handle.root)
        {
            return Err(error(at, StorageProblem::Aliasing(value)));
        }
        Ok(handle)
    }

    fn owner(&self, value: ValueId, at: Location) -> Result<Owner, StorageError> {
        self.handle(value, at)?;
        self.owners
            .get(&value)
            .copied()
            .ok_or_else(|| error(at, StorageProblem::NotOwner(value)))
    }

    /// The owners alone, without borrowed views or facts about them.
    fn owners_only(&self) -> Self {
        let handles = self.owners.keys().map(|owner| {
            let handle = Handle {
                length: None,
                ..self.handles[owner]
            };
            (*owner, handle)
        });
        Self {
            handles: handles.collect(),
            owners: self.owners.clone(),
            order: self.order.clone(),
            bounds: BTreeSet::new(),
        }
    }

    fn consume(&mut self, root: ValueId) {
        self.owners.remove(&root);
        self.handles.retain(|_, handle| handle.root != root);
        if let Some(order) = &mut self.order {
            order.retain(|&owner| owner != root);
        }
    }

    fn redefine(&mut self, value: ValueId, at: Location) -> Result<(), StorageError> {
        if self.owners.contains_key(&value) {
            return Err(error(at, StorageProblem::LeakedOwner(value)));
        }
        self.handles.remove(&value);
        // `join` drops these too, so no test can miss this; see `tests/refused.rs`.
        self.bounds.retain(|fact| !fact.mentions(value));
        Ok(())
    }

    fn clean_exit(&self, at: Location) -> Result<(), StorageError> {
        if let Some((&owner, _)) = self.owners.first_key_value() {
            return Err(error(at, StorageProblem::LeakedOwner(owner)));
        }
        Ok(())
    }

    fn join(
        &mut self,
        incoming: &Self,
        target: BlockId,
        at: Location,
    ) -> Result<bool, StorageError> {
        if self.owners != incoming.owners {
            return Err(error(at, StorageProblem::JoinOwners(target)));
        }
        if self.order != incoming.order {
            return Err(error(at, StorageProblem::CleanupOrder(target)));
        }
        // A handle or proof can only be used if it has the same meaning
        // on every incoming path. Owners instead have to agree exactly.
        let mut changed = false;
        self.handles.retain(|id, old| {
            if let Some(new) = incoming.handles.get(id)
                && (old.root == new.root && old.writable == new.writable
                    || old.stable_text && new.stable_text
                    || !old.writable && !new.writable && (old.constant || new.constant))
            {
                // A view of an owner replaces a constant, and dies with that
                // owner on both paths.
                if old.constant != new.constant {
                    if old.constant {
                        old.root = new.root;
                        changed = true;
                    }
                } else if old.root != new.root && old.root != *id {
                    old.root = *id;
                    changed = true;
                }
                if old.constant && !new.constant {
                    old.constant = false;
                    changed = true;
                }
                if old.length.is_some() && old.length != new.length {
                    old.length = None;
                    changed = true;
                }
                if old.stable_text && !new.stable_text {
                    old.stable_text = false;
                    changed = true;
                }
                true
            } else {
                changed = true;
                false
            }
        });
        let before = self.bounds.len();
        self.bounds.retain(|bound| incoming.bounds.contains(bound));
        Ok(changed || self.bounds.len() != before)
    }
}

#[cfg(test)]
thread_local! {
    /// Blocks visited by walks on this thread.
    pub(super) static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct Flow<'a> {
    body: &'a Body,
    contracts: &'a [Option<&'a Contract>],
    definitions: Vec<Option<&'a Op>>,
    /// The values that index a load or store; no other needs a bound.
    indexes: BTreeSet<ValueId>,
}

pub(super) fn check(
    function: FunctionId,
    body: &Body,
    contracts: &[Option<&Contract>],
) -> Result<(), StorageError> {
    walk(function, body, contracts, None)
}

pub(super) fn walk(
    function: FunctionId,
    body: &Body,
    contracts: &[Option<&Contract>],
    mut cleanup: Option<&mut cleanup::Schedule<'_>>,
) -> Result<(), StorageError> {
    let mut definitions = vec![None; body.value_types.len()];
    let mut indexes = BTreeSet::new();
    for block in &body.blocks {
        for instruction in &block.instructions {
            if let Op::Load(_, index) | Op::Store(_, index, _) = instruction.op {
                indexes.insert(index);
            }
            for result in &instruction.results {
                definitions[result.1] = Some(&instruction.op);
            }
        }
    }
    let flow = Flow {
        body,
        contracts,
        definitions,
        indexes,
    };
    let contract = contracts[function.0];
    let mut entry = State {
        order: cleanup.is_some().then(Vec::new),
        ..State::default()
    };
    if let Some(contract) = contract {
        for (&id, &param) in body.blocks[0].params.iter().zip(&contract.params) {
            if param != Param::Scalar {
                entry.handles.insert(
                    id,
                    Handle {
                        root: id,
                        // Like an owner that a helper returned.
                        writable: matches!(param, Param::Write | Param::Take(Owner::Unique)),
                        length: None,
                        stable_text: param == Param::Read
                            && matches!(body.value_types[id.1], Type::TEXT | Type::ROWS),
                        constant: false,
                    },
                );
                if let Param::Take(owner) = param {
                    entry.owners.insert(id, owner);
                    if let Some(order) = &mut entry.order {
                        order.push(id);
                    }
                }
            }
        }
    }
    let order = super::super::verify::reverse_postorder(body, function).expect("verified CFG");
    let mut rank = vec![0; order.len()];
    for (position, &block) in order.iter().enumerate() {
        rank[block] = position;
    }
    let mut predecessors = vec![0; body.blocks.len()];
    for block in &body.blocks {
        for target in block.exit.as_ref().unwrap().term.successors() {
            predecessors[target.1] += 1;
        }
    }
    let mut states = vec![None; body.blocks.len()];
    states[0] = Some(entry);
    // Visit the earliest block in reverse postorder, so that every path into
    // a block but the back edges of loops arrives before it is visited.
    let mut work = BinaryHeap::from([Reverse(0)]);
    let mut queued = vec![false; body.blocks.len()];
    while let Some(Reverse(position)) = work.pop() {
        let index = order[position];
        #[cfg(test)]
        VISITS.set(VISITS.get() + 1);
        queued[index] = false;
        let block = &body.blocks[index];
        let id = BlockId(function, index);
        // Only a block that several edges enter has to remember its state.
        let state = if predecessors[index] > 1 {
            states[index].clone()
        } else {
            states[index].take()
        };
        let mut state = state.expect("queued block has a state");
        for (i, instruction) in block.instructions.iter().enumerate() {
            flow.instruction(&mut state, instruction, Location::instruction(id, i))?;
        }
        let at = Location::block(id);
        let terminator = &block.exit.as_ref().expect("verified terminator").term;
        if let Terminator::Return(values) = terminator {
            flow.transfer_results(&mut state, values, contract, at)?;
        }
        if let Some(schedule) = cleanup.as_deref_mut() {
            let order = state.order.as_deref().unwrap();
            schedule.end_block(at, &state.owners, order, terminator)?;
            if cleanup::terminal(terminator) {
                // Every owner still live here has its release scheduled.
                continue;
            }
            for root in schedule.released(id) {
                state.consume(root);
            }
        }
        // A borrowed state passes on its owners alone.
        let mut enqueue = |target: BlockId, incoming: Cow<'_, State>| {
            let changed = if let Some(current) = &mut states[target.1] {
                current.join(&incoming, target, at)?
            } else {
                states[target.1] = Some(match incoming {
                    Cow::Owned(state) => state,
                    Cow::Borrowed(state) => state.owners_only(),
                });
                true
            };
            if changed && !queued[target.1] {
                queued[target.1] = true;
                work.push(Reverse(rank[target.1]));
            }
            Ok::<_, StorageError>(())
        };
        match terminator {
            Terminator::Return(_)
            | Terminator::Fail { .. }
            | Terminator::FailLanes { .. }
            | Terminator::Resume => state.clean_exit(at)?,
            // Cleanup only releases owners, so nothing else has to agree
            // between the failures that share a block.
            Terminator::Unwind { cleanup, .. } => enqueue(cleanup.target, Cow::Borrowed(&state))?,
            Terminator::TryCall {
                callee,
                args,
                success,
                cleanup: exit,
                sites: _,
            } => {
                // The callee releases what it was handed, also when it fails.
                // The caller still owns the rest, and no result.
                let mut failure = state.clone();
                if let Some(contract) = contracts[callee.0] {
                    for (&arg, mode) in args.iter().zip(&contract.params) {
                        if matches!(mode, Param::Take(_)) {
                            failure.consume(arg);
                        }
                    }
                }
                match (exit, cleanup.as_deref_mut()) {
                    (Some(exit), _) => enqueue(exit.target, Cow::Borrowed(&failure))?,
                    (None, Some(schedule)) => {
                        let order = failure.order.as_deref().unwrap();
                        schedule.fail(at, &failure.owners, order)?;
                    }
                    (None, None) => failure.clean_exit(at)?,
                }
                flow.call(
                    &mut state,
                    *callee,
                    args,
                    &body.blocks[success.1].params,
                    at,
                )?;
                enqueue(*success, Cow::Owned(state))?;
            }
            Terminator::Jump(_) | Terminator::Branch(..) => {
                let mut state = Some(state);
                let last = terminator.edges().count() - 1;
                for (arm, edge) in terminator.edges().enumerate() {
                    let target = edge.target.1;
                    let feedback = rank[target] <= rank[index];
                    if flow.only_fails(edge.target) {
                        let state = state.as_ref().expect("the last edge takes the state");
                        flow.scratch(state, feedback, at)?;
                        let term = &body.blocks[target].exit.as_ref().unwrap().term;
                        // A failure that no other path enters is checked here,
                        // and needs no copy of the state.
                        let at = Location::block(edge.target);
                        match (term, cleanup.as_deref_mut()) {
                            _ if predecessors[target] > 1 => {
                                enqueue(edge.target, Cow::Borrowed(state))?;
                            }
                            (Terminator::Unwind { cleanup, .. }, None) => {
                                enqueue(cleanup.target, Cow::Borrowed(state))?;
                            }
                            (_, None) => state.clean_exit(at)?,
                            (_, Some(schedule)) if cleanup::terminal(term) => {
                                let order = state.order.as_deref().unwrap();
                                schedule.end_block(at, &state.owners, order, term)?;
                            }
                            (_, Some(_)) => enqueue(edge.target, Cow::Borrowed(state))?,
                        }
                        continue;
                    }
                    let mut incoming = if arm == last {
                        state.take()
                    } else {
                        state.clone()
                    }
                    .expect("the last edge takes the state");
                    if let Terminator::Branch(cond, ..) = *terminator {
                        flow.guard(&mut incoming, cond, arm == 0);
                    }
                    flow.edge(&mut incoming, edge, feedback, at)?;
                    enqueue(edge.target, Cow::Owned(incoming))?;
                }
            }
        }
    }
    Ok(())
}

impl Flow<'_> {
    /// Whether a block does nothing but fail, so that it can read no buffer.
    fn only_fails(&self, block: BlockId) -> bool {
        let block = &self.body.blocks[block.1];
        let term = &block.exit.as_ref().expect("verified terminator").term;
        block.params.is_empty() && block.instructions.is_empty() && term.failure().is_some()
    }

    fn constant(&self, value: ValueId) -> Option<i64> {
        match self.definitions[value.1] {
            Some(Op::Const(Constant::I64(value))) => Some(*value),
            _ => None,
        }
    }

    fn check_bounds(
        &self,
        state: &State,
        buffer: ValueId,
        index: ValueId,
        handle: Handle,
        at: Location,
    ) -> Result<(), StorageError> {
        let constant = self.constant(index);
        let lower =
            constant.is_some_and(|i| i >= 0) || state.bounds.contains(&Bound::Nonnegative(index));
        let upper = constant
            .zip(handle.length)
            .is_some_and(|(i, length)| i < length)
            || state.bounds.contains(&Bound::BelowLength { buffer, index });
        if lower && upper {
            return Ok(());
        }
        Err(error(at, StorageProblem::UnprovenBounds { buffer, index }))
    }

    fn guard(&self, state: &mut State, cond: ValueId, taken: bool) {
        let Some(&Op::Compare(compare, a, b)) = self.definitions[cond.1] else {
            return;
        };
        if self.body.value_types[a.1] != Type::I64 {
            return;
        }
        // Normalize the condition on the taken edge to `left < right` or
        // `left <= right`. The latter cannot prove an exclusive upper bound.
        let (left, right, strict) = match (compare, taken) {
            (Compare::Lt, true) | (Compare::Ge, false) => (a, b, true),
            (Compare::Gt, true) | (Compare::Le, false) => (b, a, true),
            (Compare::Le, true) | (Compare::Gt, false) => (a, b, false),
            (Compare::Ge, true) | (Compare::Lt, false) => (b, a, false),
            (Compare::Eq | Compare::Ne, _) => return,
        };
        if self.indexes.contains(&right)
            && self
                .constant(left)
                .is_some_and(|i| i >= if strict { -1 } else { 0 })
        {
            state.bounds.insert(Bound::Nonnegative(right));
        }
        if strict
            && self.indexes.contains(&left)
            && let Some(&Op::Len(buffer)) = self.definitions[right.1]
        {
            state.bounds.insert(Bound::BelowLength {
                buffer,
                index: left,
            });
        }
    }

    fn instruction(
        &self,
        state: &mut State,
        instruction: &Instruction,
        at: Location,
    ) -> Result<(), StorageError> {
        if let Op::Call(callee, args) = &instruction.op {
            return self.call(state, *callee, args, &instruction.results, at);
        }
        for &value in &instruction.results {
            state.redefine(value, at)?;
        }
        match instruction.op {
            Op::EmptyText
            | Op::EmptySpan
            | Op::EmptyRows
            | Op::EmptyBytes
            | Op::Text(_)
            | Op::Bytes(_) => {
                let result = instruction.results[0];
                state.handles.insert(
                    result,
                    Handle {
                        root: result,
                        writable: false,
                        length: (!matches!(instruction.op, Op::Text(_) | Op::Bytes(_)))
                            .then_some(0),
                        stable_text: !matches!(
                            instruction.op,
                            Op::EmptySpan | Op::EmptyBytes | Op::Bytes(_)
                        ),
                        constant: true,
                    },
                );
            }
            Op::EmptyOwner(_) => {
                let result = instruction.results[0];
                state.owners.insert(result, Owner::Unique);
                if let Some(order) = &mut state.order {
                    order.push(result);
                }
                state.handles.insert(
                    result,
                    Handle {
                        root: result,
                        writable: true,
                        length: Some(0),
                        stable_text: false,
                        constant: false,
                    },
                );
            }
            Op::Len(buffer) => {
                state.handle(buffer, at)?;
            }
            Op::Load(buffer, index) | Op::Store(buffer, index, _) => {
                let handle = if matches!(instruction.op, Op::Store(..)) {
                    state.write(buffer, at)?
                } else {
                    state.handle(buffer, at)?
                };
                self.check_bounds(state, buffer, index, handle, at)?;
            }
            Op::Select(_, left, right) if is_buffer(&self.body.value_types[left.1]) => {
                let mut handle = state.handle(left, at)?;
                let other = state.handle(right, at)?;
                if handle.root != other.root {
                    if handle.constant || other.constant {
                        handle.root = if handle.constant { other } else { handle }.root;
                    } else if handle.stable_text && other.stable_text {
                        handle.root = instruction.results[0];
                    } else {
                        return Err(error(
                            at,
                            StorageProblem::AmbiguousView(instruction.results[0]),
                        ));
                    }
                }
                handle.writable = false;
                handle.stable_text &= other.stable_text;
                handle.constant &= other.constant;
                if handle.length != other.length {
                    handle.length = None;
                }
                state.handles.insert(instruction.results[0], handle);
            }
            Op::Call(..) => unreachable!(),
            Op::Const(_)
            | Op::Padding(_)
            | Op::Checked(..)
            | Op::CheckedExp(_)
            | Op::CheckedLog(_)
            | Op::CheckedSqrt(_)
            | Op::CheckedHypot(..)
            | Op::SignBit(_)
            | Op::I64ToF64(_)
            | Op::I64ToF32(_)
            | Op::F32ToF64(_)
            | Op::CheckedF64ToF32(_)
            | Op::CheckedFloatToI64(_)
            | Op::WrapAdd(..)
            | Op::WrapSub(..)
            | Op::WrapMul(..)
            | Op::Compare(..)
            | Op::Select(..) => {}
        }
        Ok(())
    }

    fn call(
        &self,
        state: &mut State,
        callee: FunctionId,
        args: &[ValueId],
        results: &[ValueId],
        at: Location,
    ) -> Result<(), StorageError> {
        let mut accesses = BTreeMap::new();
        let mut releases = BTreeSet::new();
        let contract = self.contracts[callee.0];
        for (&arg, &mode) in args
            .iter()
            .zip(contract.into_iter().flat_map(|c| &c.params))
        {
            let handle = match mode {
                Param::Resource => unreachable!("a refused contract"),
                Param::Scalar => continue,
                Param::Read => state.handle(arg, at)?,
                Param::Write => state.write(arg, at)?,
                Param::Release(class) | Param::Take(class) => {
                    if !releases.insert(arg) {
                        return Err(error(at, StorageProblem::DuplicateTransfer(arg)));
                    }
                    if state.owner(arg, at)? != class {
                        return Err(error(at, StorageProblem::WrongOwner(arg)));
                    }
                    state.handle(arg, at)?
                }
            };
            let exclusive = mode != Param::Read;
            if let Some(previous) = accesses.insert(handle.root, exclusive)
                && (previous || exclusive)
            {
                return Err(error(at, StorageProblem::Aliasing(arg)));
            }
        }
        // Snapshot views before redefining any successor parameters.
        let mut bindings = Vec::new();
        for (&result, &mode) in results
            .iter()
            .zip(contract.into_iter().flat_map(|c| &c.results))
        {
            let (handle, owner) = match mode {
                ResultMode::Resource => unreachable!("a refused contract"),
                ResultMode::Scalar => continue,
                // A view of a constant is one too, so that a later path into
                // this block can still show it to be a view of an owner.
                ResultMode::View(arg) => (
                    Handle {
                        root: state.handle(args[arg], at)?.root,
                        writable: false,
                        length: None,
                        stable_text: matches!(
                            self.body.value_types[result.1],
                            Type::TEXT | Type::ROWS
                        ) && state.handle(args[arg], at)?.stable_text,
                        constant: state.handle(args[arg], at)?.constant,
                    },
                    None,
                ),
                ResultMode::Constant => (
                    Handle {
                        root: result,
                        writable: false,
                        length: None,
                        stable_text: matches!(
                            self.body.value_types[result.1],
                            Type::TEXT | Type::ROWS
                        ),
                        constant: true,
                    },
                    None,
                ),
                ResultMode::Allocate { owner, length } => (
                    Handle {
                        root: result,
                        writable: owner != Owner::Shared,
                        length: length.map(i64::from),
                        stable_text: false,
                        constant: false,
                    },
                    Some(owner),
                ),
                ResultMode::OptionalText { .. } => {
                    return Err(error(
                        at,
                        StorageProblem::InvalidContract(
                            "optional text is an entry-only publication",
                        ),
                    ));
                }
            };
            bindings.push((result, handle, owner));
        }
        for &result in results {
            state.redefine(result, at)?;
        }
        for arg in releases {
            state.consume(arg);
        }
        for (result, handle, owner) in bindings {
            if let Some(owner) = owner {
                state.owners.insert(result, owner);
                if let Some(order) = &mut state.order {
                    order.push(result);
                }
            }
            state.handles.insert(result, handle);
        }
        Ok(())
    }

    fn transfer_results(
        &self,
        state: &mut State,
        values: &[ValueId],
        contract: Option<&Contract>,
        at: Location,
    ) -> Result<(), StorageError> {
        if let Some(contract) = contract {
            let mut transfers = BTreeSet::new();
            for (&value, &mode) in values.iter().zip(&contract.results) {
                let owner = match mode {
                    ResultMode::Resource => unreachable!("a refused contract"),
                    ResultMode::Allocate { owner, .. } => Some(owner),
                    ResultMode::OptionalText { present } => {
                        match self.definitions[values[present].1] {
                            Some(Op::Const(Constant::Bool(true))) => Some(Owner::Unique),
                            Some(Op::Const(Constant::Bool(false)))
                                if matches!(self.definitions[value.1], Some(Op::EmptyText)) =>
                            {
                                None
                            }
                            _ => {
                                return Err(error(
                                    at,
                                    StorageProblem::InvalidContract(
                                        "optional text must publish a live owner or an explicit empty lane",
                                    ),
                                ));
                            }
                        }
                    }
                    ResultMode::View(arg) => {
                        let handle = state.handle(value, at)?;
                        let source = self.body.blocks[0].params[arg];
                        if handle.root != source && !handle.constant {
                            return Err(error(at, StorageProblem::EscapingView(value)));
                        }
                        None
                    }
                    ResultMode::Constant => {
                        if !state.handle(value, at)?.constant {
                            return Err(error(at, StorageProblem::EscapingView(value)));
                        }
                        None
                    }
                    ResultMode::Scalar => None,
                };
                if let Some(owner) = owner {
                    let handle = state.handle(value, at)?;
                    let actual = state.owners.get(&handle.root).copied();
                    if handle.root != value || matches!(actual, None | Some(Owner::Scratch)) {
                        return Err(error(at, StorageProblem::EscapingView(value)));
                    }
                    if actual != Some(owner) {
                        return Err(error(at, StorageProblem::WrongOwner(value)));
                    }
                    if !transfers.insert(value) {
                        return Err(error(at, StorageProblem::DuplicateTransfer(value)));
                    }
                }
            }
            for value in transfers {
                state.consume(value);
            }
        }
        Ok(())
    }

    /// Refuse an edge back to the head of a loop while scratch storage lives.
    fn scratch(&self, state: &State, feedback: bool, at: Location) -> Result<(), StorageError> {
        if feedback {
            for (&root, &owner) in &state.owners {
                if owner == Owner::Scratch {
                    return Err(error(at, StorageProblem::ScratchBackedge(root)));
                }
            }
        }
        Ok(())
    }

    fn edge(
        &self,
        state: &mut State,
        edge: &Edge,
        feedback: bool,
        at: Location,
    ) -> Result<(), StorageError> {
        let params = &self.body.blocks[edge.target.1].params;
        let mut moved = BTreeSet::new();
        let mut bindings = Vec::new();
        let mut renames = BTreeMap::new();
        // Read every argument before rebinding any parameter (including swaps).
        for (&arg, &param) in edge.args.iter().zip(params) {
            if !is_buffer(&self.body.value_types[arg.1]) {
                continue;
            }
            let mut handle = state.handle(arg, at)?;
            let owner = state.owners.get(&arg).copied();
            if owner.is_some() {
                if !moved.insert(arg) {
                    return Err(error(at, StorageProblem::DuplicateTransfer(arg)));
                }
                renames.insert(arg, param);
                handle.root = param;
            } else {
                handle.writable = false;
            }
            bindings.push((param, handle, owner));
        }
        self.scratch(state, feedback, at)?;
        // Owners moved by one edge come last, in the order of its parameters,
        // so that paths which acquired them in different orders can meet. An
        // owner that no path moves was acquired before the paths parted. Order
        // only schedules releases, and owners are independent of each other.
        let order = state.order.take().map(|mut order| {
            order.retain(|root| !renames.contains_key(root));
            let renamed: BTreeSet<_> = renames.values().copied().collect();
            order.extend(params.iter().filter(|param| renamed.contains(param)));
            order
        });
        // Immutable views follow the owner whose text, bytes or rows they read. The
        // storage is the same; only the name of its owner changes.
        let views: Vec<_> = state
            .handles
            .iter()
            .filter(|&(value, handle)| {
                moved.contains(&handle.root)
                    && *value != handle.root
                    && (matches!(self.body.value_types[value.1], Type::TEXT | Type::BYTES)
                        || self.body.value_types[handle.root.1] == Type::ROWS)
            })
            .map(|(&value, &handle)| (value, handle))
            .collect();
        for &root in &moved {
            state.consume(root);
        }
        for &param in params {
            state.redefine(param, at)?;
        }
        for (value, mut handle) in views {
            if !params.contains(&value) {
                handle.root = renames[&handle.root];
                state.handles.insert(value, handle);
            }
        }
        for (param, handle, owner) in bindings {
            if let Some(owner) = owner {
                state.owners.insert(param, owner);
            } else if moved.contains(&handle.root) {
                return Err(error(at, StorageProblem::Aliasing(param)));
            }
            state.handles.insert(param, handle);
        }
        state.order = order;
        Ok(())
    }
}
