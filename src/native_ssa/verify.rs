use super::{check, *};
use std::{collections::BTreeMap, ops::Deref};

/// Read-only evidence for the current module. A transformation must release
/// the borrow, edit the module, and verify again before handing it to consumers.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Verified<'a>(&'a Module);

impl Deref for Verified<'_> {
    type Target = Module;

    fn deref(&self) -> &Self::Target {
        self.0
    }
}

impl Verified<'_> {
    /// Whether any function body contains a matching operation.
    pub(crate) fn uses(&self, matches: fn(&Op) -> bool) -> bool {
        self.functions
            .iter()
            .filter_map(|function| function.body.as_ref())
            .flat_map(|body| &body.blocks)
            .flat_map(|block| &block.instructions)
            .any(|instruction| matches(&instruction.op))
    }

    /// Materialize a failure site whose entire message is known statically.
    /// Dynamic data is left to the caller for sites without a static message.
    pub(crate) fn static_failure(&self, id: SiteId) -> Option<crate::ExecutionFailure> {
        let site = self.failure_sites.get(id.0)?;
        self.failure_with_message(id, site.message.as_ref()?)
    }

    pub(crate) fn failure_with_message(
        &self,
        id: SiteId,
        message: &str,
    ) -> Option<crate::ExecutionFailure> {
        let site = self.failure_sites.get(id.0)?;
        let mut failure = crate::ExecutionFailure::new(site.class, &site.operation, message);
        if let Some(origin) = site.origin.and_then(|origin| self.origins.get(origin.0)) {
            failure.declaration = origin.operation.clone().map(Box::new);
            failure.call = origin.inlined_at.first().cloned().map(Box::new);
            failure.related = origin.inlined_at.iter().skip(1).cloned().collect();
        }
        if let Some(clauses) = self.clauses.get(&id) {
            let mut related = failure.related.into_vec();
            related.extend(clauses.iter().cloned());
            failure.related = related.into();
        }
        Some(failure)
    }
}

impl Module {
    pub(crate) fn verify(&self) -> Result<Verified<'_>, Error> {
        for site in &self.failure_sites {
            check::origin(self, site.origin, Location::default())?;
        }
        let mut names = BTreeMap::new();
        for (index, function) in self.functions.iter().enumerate() {
            let id = FunctionId(index);
            check::types(
                function
                    .signature
                    .params
                    .iter()
                    .chain(&function.signature.results)
                    .copied(),
                Location::function(id),
            )?;
            if let Some(previous) = names.insert(&function.name, id) {
                return Err(Location::function(id).error(Problem::DuplicateFunction(previous)));
            }
            if let Some(body) = &function.body {
                verify_body(self, id, body)?;
            }
        }
        verify_calls(self)?;
        Ok(Verified(self))
    }
}

fn verify_calls(module: &Module) -> Result<(), Error> {
    let mut callers = vec![Vec::new(); module.functions.len()];
    let mut remaining = vec![0; module.functions.len()];
    for (index, function) in module.functions.iter().enumerate() {
        let Some(body) = &function.body else { continue };
        for (block_index, block) in body.blocks.iter().enumerate() {
            let mut add_call = |callee: FunctionId| {
                callers[callee.0].push(index);
                remaining[index] += 1;
            };
            for instruction in &block.instructions {
                if let Op::Call(callee, _) = instruction.op {
                    add_call(callee);
                }
            }
            if let Terminator::TryCall { callee, .. } = block.exit.as_ref().unwrap().term {
                if module.functions[callee.0].body.is_none() {
                    return Err(Location::block(BlockId(FunctionId(index), block_index))
                        .error(Problem::ExternalTryCall(callee)));
                }
                add_call(callee);
            }
        }
    }
    let mut ready: Vec<_> = (0..remaining.len())
        .filter(|&i| remaining[i] == 0)
        .collect();
    while let Some(callee) = ready.pop() {
        for &caller in &callers[callee] {
            remaining[caller] -= 1;
            if remaining[caller] == 0 {
                ready.push(caller);
            }
        }
    }
    if let Some(index) = remaining.iter().position(|&count| count != 0) {
        return Err(Location::function(FunctionId(index)).error(Problem::RecursiveCall));
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Definition {
    block: usize,
    instruction: Option<usize>,
}

pub(super) fn verify_body(module: &Module, function: FunctionId, body: &Body) -> Result<(), Error> {
    check::types(
        body.value_types.iter().copied(),
        Location::function(function),
    )?;
    let Some(entry) = body.blocks.first() else {
        return Err(Location::function(function).error(Problem::MissingEntry));
    };
    let unchecked_use = |location| check::Check {
        module,
        body,
        location,
        use_value: |_| Ok(()),
    };
    let entry_location = Location::block(BlockId(function, 0));
    unchecked_use(entry_location).definitions(
        "entry parameters",
        &entry.params,
        &module.functions[function.0].signature.params,
    )?;

    let mut definitions = vec![None; body.value_types.len()];
    let mut predecessors = vec![Vec::new(); body.blocks.len()];
    for (index, block) in body.blocks.iter().enumerate() {
        let id = BlockId(function, index);
        let location = Location::block(id);
        check::origin(module, block.metadata.origin, location)?;
        let exit = block
            .exit
            .as_ref()
            .ok_or_else(|| location.error(Problem::MissingTerminator))?;
        check::origin(module, exit.metadata.origin, location)?;
        for edge in exit.term.edges() {
            unchecked_use(location).edge_shape(edge)?;
        }
        for target in exit.term.successors() {
            unchecked_use(location).target(target)?;
            predecessors[target.1].push(index);
        }

        let mut define = |values: &[ValueId], location: Location| -> Result<(), Error> {
            for &value in values {
                unchecked_use(location).declared_type(value)?;
                if definitions[value.1].is_some() {
                    return Err(location.error(Problem::DuplicateValue(value)));
                }
                definitions[value.1] = Some(Definition {
                    block: index,
                    instruction: location.instruction,
                });
            }
            Ok(())
        };
        define(&block.params, location)?;
        for (index, instruction) in block.instructions.iter().enumerate() {
            let at = Location::instruction(id, index);
            check::origin(module, instruction.metadata.origin, at)?;
            define(&instruction.results, at)?;
        }
    }
    if let Some(index) = definitions.iter().position(Option::is_none) {
        return Err(
            Location::function(function).error(Problem::UndefinedValue(ValueId(function, index)))
        );
    }

    let order = reverse_postorder(body, function)?;
    let dominance = Dominance::compute(&order, &predecessors);
    let definitions = &definitions;
    let dominance = &dominance;
    for (index, block) in body.blocks.iter().enumerate() {
        let id = BlockId(function, index);
        let checked_use = |location: Location, use_index| check::Check {
            module,
            body,
            location,
            use_value: move |value: ValueId| {
                let definition = definitions[value.1].expect("definitions were checked");
                let valid = if definition.block == index {
                    definition
                        .instruction
                        .is_none_or(|def_index| def_index < use_index)
                } else {
                    dominance.contains(definition.block, index)
                };
                if valid {
                    Ok(())
                } else {
                    Err(location.error(Problem::DoesNotDominate(value)))
                }
            },
        };

        for (index, instruction) in block.instructions.iter().enumerate() {
            let check = checked_use(Location::instruction(id, index), index);
            let types = check.operation(&instruction.op)?;
            check.definitions("instruction results", &instruction.results, &types)?;
        }
        let exit = block.exit.as_ref().expect("terminators were checked");
        checked_use(Location::block(id), block.instructions.len()).terminator(&exit.term)?;
    }
    Ok(())
}

pub(super) fn reverse_postorder(body: &Body, function: FunctionId) -> Result<Vec<usize>, Error> {
    let mut visited = vec![false; body.blocks.len()];
    let mut order = Vec::with_capacity(visited.len());
    let mut stack = vec![(0, false)];
    while let Some((block, visited_children)) = stack.pop() {
        if visited_children {
            order.push(block);
        } else if !visited[block] {
            visited[block] = true;
            stack.push((block, true));
            let exit = body.blocks[block]
                .exit
                .as_ref()
                .expect("terminators were checked");
            stack.extend(exit.term.successors().rev().map(|id| (id.1, false)));
        }
    }
    if let Some(index) = visited.iter().position(|&visited| !visited) {
        return Err(Location::block(BlockId(function, index)).error(Problem::Unreachable));
    }
    order.reverse();
    Ok(order)
}

struct Dominance {
    enter: Vec<usize>,
    leave: Vec<usize>,
}

impl Dominance {
    fn compute(order: &[usize], predecessors: &[Vec<usize>]) -> Self {
        let count = order.len();
        let mut rank = vec![0; count];
        for (index, &block) in order.iter().enumerate() {
            rank[block] = index;
        }
        // Iterate immediate dominators in reverse postorder. Unlike sets of
        // dominators at each block this uses linear space, even for deep CFGs.
        let entry = order[0];
        let mut parent = vec![None; count];
        parent[entry] = Some(entry);
        loop {
            let mut changed = false;
            for &block in &order[1..] {
                let idom = predecessors[block]
                    .iter()
                    .copied()
                    .filter(|&pred| parent[pred].is_some())
                    .reduce(|a, b| intersect(a, b, &rank, &parent));
                if parent[block] != idom {
                    parent[block] = idom;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        let mut children = vec![Vec::new(); count];
        for (block, parent) in parent.into_iter().enumerate() {
            if block != entry {
                children[parent.expect("every reachable block has a dominator")].push(block);
            }
        }
        // Subtree intervals give constant-time dominance queries.
        let mut enter = vec![0; count];
        let mut leave = vec![0; count];
        let mut clock = 0;
        let mut stack = vec![(entry, false)];
        while let Some((block, visited_children)) = stack.pop() {
            if visited_children {
                leave[block] = clock;
            } else {
                enter[block] = clock;
                clock += 1;
                stack.push((block, true));
                stack.extend(children[block].iter().rev().map(|&child| (child, false)));
            }
        }
        Self { enter, leave }
    }

    fn contains(&self, dominator: usize, block: usize) -> bool {
        (self.enter[dominator]..self.leave[dominator]).contains(&self.enter[block])
    }
}

fn intersect(mut a: usize, mut b: usize, rank: &[usize], parent: &[Option<usize>]) -> usize {
    while a != b {
        if rank[a] > rank[b] {
            a = parent[a].expect("predecessor with a computed dominator");
        } else {
            b = parent[b].expect("predecessor with a computed dominator");
        }
    }
    a
}
