//! Named, structural host records for a checked array entry.
use super::*;
use crate::products::Layout;

mod adamw;
pub use adamw::{AdamWCheckpoint, AdamWOptions, GroupedAdamW};

/// A scheme for grouping the named inputs of an array entry. Record fields
/// are declared in vector order; each entry input must occur exactly once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputGroup {
    Record(Vec<(String, Self)>),
    Input(String),
}

/// Distinct input paths that describe one logical floating parameter.
/// The earliest leaf in schema order represents the tie in gradients and
/// optimizer state, regardless of the order in which these paths are listed.
pub struct ParameterTie<'a> {
    pub paths: &'a [&'a [&'a str]],
}

/// A row-major tensor, with explicit extents even for empty axes.
#[derive(Clone, Debug, PartialEq)]
pub struct TensorLeaf<T> {
    pub shape: Vec<usize>,
    pub values: Vec<T>,
}

/// A structural value. Input fields may be supplied in any order.
#[derive(Clone, Debug, PartialEq)]
pub enum ArrayRecord<T> {
    Record(Vec<(String, Self)>),
    Tensor(TensorLeaf<T>),
}

impl<T> ArrayRecord<T> {
    /// Follow a path from this value. A missing or ambiguous field has no
    /// projection. The empty path denotes this value.
    pub fn project(&self, path: &[&str]) -> Option<&Self> {
        let mut current = self;
        for name in path {
            let Self::Record(fields) = current else {
                return None;
            };
            let mut matches = fields.iter().filter(|(key, _)| key == name);
            let (_, child) = matches.next()?;
            if matches.next().is_some() {
                return None;
            }
            current = child;
        }
        Some(current)
    }
}

/// A checked record interface for an array program, using the same graph as
/// its flat interface. A leaf's underlying entry input supplies its type.
pub struct GroupedProgram<'a> {
    plan: &'a Plan,
    layout: Layout<usize>,
    leaves: Vec<GradientSlot>,
    roots: Vec<usize>,
    discrete: Vec<bool>,
}

/// One logical optimizer slot, in group declaration order. The zero-based
/// entry input index links this slot to the flat array interface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GradientSlot {
    pub path: Vec<String>,
    pub input: usize,
}

/// A scalar objective and the selected gradients, with their group nesting.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupGradient<T> {
    pub loss: T,
    pub gradients: ArrayRecord<T>,
}

/// A checked gradient request that can be reused with new input values.
#[derive(Clone)]
pub struct GroupedGradient<'a, 'p> {
    group: &'a GroupedProgram<'p>,
    loss: usize,
    layout: Layout<usize>,
    slots: Vec<GradientSlot>,
    targets: Vec<usize>,
}

impl Program {
    /// Bind a root record to the entry's input names, without changing its
    /// signature, flat input order, or runtime.
    pub fn group_inputs(
        &self,
        schema: &InputGroup,
    ) -> Result<GroupedProgram<'_>, ExecutionFailure> {
        self.group_inputs_with_ties(schema, &[])
    }

    /// Bind a root record and declare ties between disjoint sets of inputs.
    /// Each tied input still occupies its own entry argument and record path.
    pub fn group_inputs_with_ties(
        &self,
        schema: &InputGroup,
        ties: &[ParameterTie<'_>],
    ) -> Result<GroupedProgram<'_>, ExecutionFailure> {
        let plan = self.arrays.as_ref().ok_or("expected array signature")?;
        let invalid =
            |message| plan.input_failure("input_group", TensorFailure::precondition(message));
        if !matches!(schema, InputGroup::Record(_)) {
            return Err(invalid("input group must be a record".to_owned()));
        }
        let mut seen = vec![false; plan.inputs.len()];
        let layout = bind_layout(schema, &plan.input_names, &mut seen).map_err(invalid)?;
        if let Some(i) = seen.iter().position(|present| !present) {
            return Err(invalid(format!(
                "no field for entry input {}",
                plan.input_names[i]
            )));
        }
        let mut leaves = Vec::new();
        enumerate_leaves(&layout, &mut Vec::new(), &mut leaves);
        let discrete = discrete_inputs(plan);
        let mut roots = (0..plan.inputs.len()).collect::<Vec<_>>();
        let mut tied = vec![false; plan.inputs.len()];
        for tie in ties {
            if tie.paths.len() < 2 || !plan.inputs[0].real {
                return Err(invalid(
                    "a tie requires at least two floating input leaves".into(),
                ));
            }
            let mut members = vec![false; plan.inputs.len()];
            for &path in tie.paths {
                let Some(Layout::Leaf(i)) = project_layout(&layout, path) else {
                    return Err(invalid(format!("no such tie leaf {}", path.join("."))));
                };
                if discrete[*i] {
                    return Err(invalid(format!(
                        "{} is a discrete ID input and cannot be tied",
                        plan.input_names[*i]
                    )));
                }
                if std::mem::replace(&mut tied[*i], true) {
                    return Err(invalid(format!("overlapping tie at {}", path.join("."))));
                }
                members[*i] = true;
            }
            let root = leaves
                .iter()
                .find(|leaf| members[leaf.input])
                .unwrap()
                .input;
            let mut fixed = vec![None; plan.inputs[root].shape.len()];
            for leaf in leaves.iter().filter(|leaf| members[leaf.input]) {
                let shape = &plan.inputs[leaf.input].shape;
                let compatible = shape.len() == fixed.len()
                    && shape.iter().zip(&mut fixed).all(|(axis, extent)| {
                        axis.parse::<usize>()
                            .map_or(true, |n| *extent.get_or_insert(n) == n)
                    });
                if !compatible {
                    return Err(invalid(format!(
                        "incompatible shapes in tie at {}",
                        leaf.path.join(".")
                    )));
                }
                roots[leaf.input] = root;
            }
        }
        Ok(GroupedProgram {
            plan,
            layout,
            leaves,
            roots,
            discrete,
        })
    }
}

fn discrete_inputs(plan: &Plan) -> Vec<bool> {
    let mut used_as_id = vec![false; plan.slots.len()];
    for step in &plan.steps {
        if let Embedding(ids) | CrossEntropy(ids) = step.op {
            used_as_id[ids] = true;
        }
    }
    for (i, step) in plan.steps.iter().enumerate().rev() {
        if used_as_id[i + 1] {
            for source in step.rule().sources(step.src).into_iter().flatten() {
                used_as_id[source] = true;
            }
        }
    }
    used_as_id.truncate(plan.inputs.len());
    used_as_id
}

fn project_layout<'a>(layout: &'a Layout<usize>, path: &[&str]) -> Option<&'a Layout<usize>> {
    path.iter().try_fold(layout, |node, name| match node {
        Layout::Record(fields) => fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, child)| child),
        _ => None,
    })
}

fn bind_layout(
    group: &InputGroup,
    inputs: &[String],
    seen: &mut [bool],
) -> Result<Layout<usize>, String> {
    Ok(match group {
        InputGroup::Input(name) => {
            let i = inputs
                .iter()
                .position(|input| input == name)
                .ok_or_else(|| format!("unknown entry input {name}"))?;
            if std::mem::replace(&mut seen[i], true) {
                return Err(format!("entry input {name} is already mapped"));
            }
            Layout::Leaf(i)
        }
        InputGroup::Record(fields) => {
            let mut names = std::collections::BTreeSet::new();
            let fields = fields
                .iter()
                .map(|(name, child)| {
                    if !crate::source::identifier(name) {
                        return Err(format!("invalid group field {name:?}"));
                    }
                    if !names.insert(name) {
                        return Err(format!("duplicate group field {name}"));
                    }
                    Ok((name.clone(), bind_layout(child, inputs, seen)?))
                })
                .collect::<Result<_, String>>()?;
            Layout::Record(fields)
        }
    })
}

fn collect_inputs<'a, T>(
    layout: &Layout<usize>,
    value: &'a ArrayRecord<T>,
    path: &mut Vec<String>,
    inputs: &mut [Option<&'a TensorLeaf<T>>],
) -> Result<(), String> {
    let here = |path: &[String]| {
        if path.is_empty() {
            "root".to_owned()
        } else {
            path.join(".")
        }
    };
    match (layout, value) {
        (Layout::Leaf(i), ArrayRecord::Tensor(tensor)) => inputs[*i] = Some(tensor),
        (Layout::Record(fields), ArrayRecord::Record(values)) => {
            let mut by_name = BTreeMap::new();
            for (name, value) in values {
                if by_name.insert(name, value).is_some() {
                    return Err(format!("duplicate field {name} in {}", here(path)));
                }
            }
            for (name, child) in fields {
                let value = by_name
                    .remove(name)
                    .ok_or_else(|| format!("missing field {name} in {}", here(path)))?;
                path.push(name.clone());
                collect_inputs(child, value, path, inputs)?;
                path.pop();
            }
            if let Some((name, _)) = by_name.first_key_value() {
                return Err(format!("extra field {name} in {}", here(path)));
            }
        }
        (Layout::Leaf(_), _) => return Err(format!("expected tensor at {}", here(path))),
        _ => return Err(format!("expected record at {}", here(path))),
    }
    Ok(())
}

impl<'p> GroupedProgram<'p> {
    pub fn run_f32(&self, value: &ArrayRecord<f32>) -> Result<String, ExecutionFailure> {
        self.run(value)
    }

    pub fn run_real(&self, value: &ArrayRecord<f64>) -> Result<String, ExecutionFailure> {
        self.run(value)
    }

    pub fn run_int(&self, value: &ArrayRecord<i64>) -> Result<String, ExecutionFailure> {
        self.run(value)
    }

    /// Differentiate a named scalar result of a forward array program.
    /// Select leaves or entire subrecords by path (the empty path is root).
    /// The request order does not change the returned declaration order.
    pub fn gradients(
        &self,
        objective: &str,
        paths: &[&[&str]],
    ) -> Result<GroupedGradient<'_, 'p>, ExecutionFailure> {
        let plan = self.plan;
        let invalid = |message| plan.input_failure("grad", TensorFailure::precondition(message));
        let loss = plan
            .outputs
            .iter()
            .find(|(name, _)| name == objective)
            .map(|(_, slot)| *slot)
            .ok_or_else(|| invalid(format!("no such objective output {objective}")))?;
        if !plan.inputs[0].real || !plan.slots[loss].is_empty() {
            return Err(invalid("grad requires a scalar floating objective".into()));
        }
        if plan.steps.iter().any(|step| matches!(step.op, Grad(_))) {
            return Err(invalid(
                "grouped grad requires a forward-only program".into(),
            ));
        }
        if plan
            .steps
            .iter()
            .any(|step| matches!(step.op, MapInput { .. }))
        {
            return Err(invalid(
                "grad is not supported in programs using map or mapRows".into(),
            ));
        }
        let mut selected = vec![false; plan.inputs.len()];
        for &path in paths {
            let node = project_layout(&self.layout, path)
                .ok_or_else(|| invalid(format!("no such gradient path {}", path.join("."))))?;
            node.try_map(&mut |&i| {
                if std::mem::replace(&mut selected[i], true) {
                    return Err(invalid(format!(
                        "overlapping gradient path {}",
                        path.join(".")
                    )));
                }
                Ok(())
            })?;
        }
        let mut canonical = vec![false; plan.inputs.len()];
        for (i, &root) in self.roots.iter().enumerate() {
            canonical[root] |= selected[i];
        }
        let targets = self
            .roots
            .iter()
            .enumerate()
            .filter_map(|(i, &root)| canonical[root].then_some(i))
            .collect::<Vec<_>>();
        for &i in &targets {
            if self.discrete[i] {
                return Err(invalid(format!(
                    "{} is a discrete ID input and cannot be differentiated",
                    plan.input_names[i]
                )));
            }
        }
        let slots = self
            .leaves
            .iter()
            .filter(|leaf| canonical[leaf.input])
            .cloned()
            .collect();
        let layout = prune_layout(&self.layout, &|i| canonical[i])
            .ok_or_else(|| invalid("select at least one gradient leaf".into()))?;
        Ok(GroupedGradient {
            group: self,
            loss,
            layout,
            slots,
            targets,
        })
    }

    fn run<T: Element>(&self, value: &ArrayRecord<T>) -> Result<String, ExecutionFailure> {
        let slots = self.execute(self.record_inputs(value)?)?;
        let p = self.plan;
        Ok(crate::products::render_outputs(
            &p.outputs,
            p.structured.then_some(&p.result_layout),
            |i| slots[*i].to_string(),
        ))
    }

    fn record_inputs<T: Element>(
        &self,
        value: &ArrayRecord<T>,
    ) -> Result<Vec<Tensor<T>>, ExecutionFailure> {
        let mut ordered = vec![None; self.plan.inputs.len()];
        self.collect_record(&self.layout, value, &mut ordered)?;
        Ok(ordered.into_iter().map(Option::unwrap).collect())
    }

    fn collect_record<T: Element>(
        &self,
        layout: &Layout<usize>,
        value: &ArrayRecord<T>,
        ordered: &mut [Option<Tensor<T>>],
    ) -> Result<(), ExecutionFailure> {
        let plan = self.plan;
        let mut leaves = vec![None; ordered.len()];
        collect_inputs(layout, value, &mut Vec::new(), &mut leaves).map_err(|message| {
            plan.input_failure("input_group", TensorFailure::precondition(message))
        })?;
        for (slot, leaf) in ordered.iter_mut().zip(leaves) {
            if let Some(leaf) = leaf {
                *slot = Some(
                    Tensor::new(leaf.shape.clone(), leaf.values.clone())
                        .map_err(|error| plan.input_failure("input", error))?,
                );
            }
        }
        Ok(())
    }

    fn bind<T: Element>(&self, ordered: &mut [Tensor<T>]) -> Result<Bindings, ExecutionFailure> {
        let plan = self.plan;
        plan.check_input_element::<T>()?;
        if ordered.len() != plan.inputs.len() {
            return Err(plan.input_failure(
                "input_group",
                TensorFailure::precondition(format!(
                    "expected {} input views, got {}",
                    plan.inputs.len(),
                    ordered.len()
                )),
            ));
        }
        let mut env = Bindings::new();
        let mut products = Vec::new();
        for (i, (tensor, input)) in ordered.iter().zip(&plan.inputs).enumerate() {
            let name = &plan.input_names[i];
            let invalid =
                |message| plan.input_failure("input_shape", TensorFailure::precondition(message));
            if tensor.shape.len() != input.shape.len() {
                return Err(invalid(format!(
                    "{name}: expected rank {}, got {}",
                    input.shape.len(),
                    tensor.shape.len()
                )));
            }
            for (axis, &actual) in input.shape.iter().zip(&tensor.shape) {
                if axis.contains('*') {
                    products.push((name.as_str(), axis.as_str(), actual));
                    continue;
                }
                let expected = match axis.parse::<usize>() {
                    Ok(n) => n,
                    Err(_) => *env.entry(axis.clone()).or_insert(actual),
                };
                if actual != expected {
                    return Err(invalid(format!(
                        "{name}: extent {axis} is {actual}, expected {expected}"
                    )));
                }
            }
        }
        while !products.is_empty() {
            let count = products.len();
            let mut pending = Vec::new();
            for (name, axis, actual) in products {
                let failure = |error| plan.input_failure("input_shape", error);
                let mut known = Vec::new();
                let mut missing = Vec::new();
                for factor in axis.split('*') {
                    if let Some(value) = factor.parse().ok().or_else(|| env.get(factor).copied()) {
                        known.push(value);
                    } else {
                        missing.push(factor);
                    }
                }
                let product = volume_checked(&known).map_err(failure)?;
                match missing.as_slice() {
                    [] if actual == product => (),
                    [] => {
                        return Err(failure(TensorFailure::precondition(format!(
                            "{name}: extent {axis} is {actual}, expected {product}"
                        ))));
                    }
                    &[factor] if product != 0 => {
                        if !actual.is_multiple_of(product) {
                            return Err(failure(TensorFailure::precondition(format!(
                                "{name}: extent {axis} is {actual}, not divisible by {product}"
                            ))));
                        }
                        env.insert(factor.into(), actual / product);
                    }
                    _ => pending.push((name, axis, actual)),
                }
            }
            if pending.len() == count {
                let (name, axis, _) = pending[0];
                return Err(plan.input_failure(
                    "input_shape",
                    TensorFailure::precondition(format!("{name}: ambiguous extent {axis}")),
                ));
            }
            products = pending;
        }
        for (i, &root) in self.roots.iter().enumerate() {
            if i != root {
                let (a, b) = (&ordered[i], &ordered[root]);
                let same_view = a.shares_storage(b)
                    && a.base_offset() == b.base_offset()
                    && a.strides() == b.strides();
                if a.shape != b.shape
                    || (!same_view && !a.values().zip(b.values()).all(|(a, b)| a.same_value(b)))
                {
                    return Err(plan.input_failure(
                        "input_group",
                        TensorFailure::precondition(format!(
                            "tied inputs {} and {} must have identical shapes and values",
                            plan.input_names[root], plan.input_names[i]
                        )),
                    ));
                }
                ordered[i] = ordered[root].clone();
            }
        }
        Ok(env)
    }

    fn execute<T: Element>(
        &self,
        mut ordered: Vec<Tensor<T>>,
    ) -> Result<Vec<Tensor<T>>, ExecutionFailure> {
        let env = self.bind(&mut ordered)?;
        self.plan
            .execute_bound(&env, true, false, &mut (), |i| {
                let tensor = &ordered[i];
                T::validate_values(tensor.values(), self.plan.inputs[i].range)?;
                Ok(tensor.clone())
            })
            .map(|(slots, _)| slots)
    }
}

fn enumerate_leaves(node: &Layout<usize>, path: &mut Vec<String>, slots: &mut Vec<GradientSlot>) {
    match node {
        Layout::Leaf(i) => {
            slots.push(GradientSlot {
                path: path.clone(),
                input: *i,
            });
        }
        Layout::Record(fields) => {
            for (name, child) in fields {
                path.push(name.clone());
                enumerate_leaves(child, path, slots);
                path.pop();
            }
        }
        Layout::Tuple(_) => unreachable!("input groups have no tuples"),
    }
}

fn prune_layout(node: &Layout<usize>, keep: &impl Fn(usize) -> bool) -> Option<Layout<usize>> {
    match node {
        Layout::Leaf(i) => keep(*i).then_some(Layout::Leaf(*i)),
        Layout::Record(fields) => {
            let fields = fields
                .iter()
                .filter_map(|(key, child)| {
                    prune_layout(child, keep).map(|child| (key.clone(), child))
                })
                .collect::<Vec<_>>();
            (!fields.is_empty()).then_some(Layout::Record(fields))
        }
        Layout::Tuple(_) => unreachable!("input groups have no tuples"),
    }
}

impl GroupedGradient<'_, '_> {
    /// Slots correspond to the gradient leaves in depth-first declaration order.
    pub fn optimizer_slots(&self) -> &[GradientSlot] {
        &self.slots
    }

    pub fn run_f32(
        &self,
        value: &ArrayRecord<f32>,
    ) -> Result<GroupGradient<f32>, ExecutionFailure> {
        self.run(self.group.record_inputs(value)?)
    }

    pub fn run_real(
        &self,
        value: &ArrayRecord<f64>,
    ) -> Result<GroupGradient<f64>, ExecutionFailure> {
        self.run(self.group.record_inputs(value)?)
    }

    /// Differentiate checked owning views supplied in entry argument order.
    pub fn run_f32_views(
        &self,
        inputs: &[ArrayView<f32>],
    ) -> Result<GroupGradient<f32>, ExecutionFailure> {
        self.run(inputs.iter().cloned().map(Tensor).collect())
    }

    /// Differentiate checked owning views supplied in entry argument order.
    pub fn run_real_views(
        &self,
        inputs: &[ArrayView<f64>],
    ) -> Result<GroupGradient<f64>, ExecutionFailure> {
        self.run(inputs.iter().cloned().map(Tensor).collect())
    }

    fn run<T: Element>(
        &self,
        inputs: Vec<Tensor<T>>,
    ) -> Result<GroupGradient<T>, ExecutionFailure> {
        let plan = self.group.plan;
        let slots = self.group.execute(inputs)?;
        let adj = reverse_with_ties(
            &slots.iter().collect::<Vec<_>>(),
            &self.targets,
            &plan.rules(self.loss),
            true,
            None,
            &self.group.roots,
        )
        .map_err(|error| plan.backward_failure(error, None))?;
        Ok(GroupGradient {
            loss: slots[self.loss].values().next().expect("scalar objective"),
            gradients: gradient_record(&self.layout, &adj, &slots)
                .map_err(|error| plan.input_failure("grad", error))?,
        })
    }
}

fn gradient_record<T: Element>(
    layout: &Layout<usize>,
    adj: &Adjoints<'_>,
    slots: &[Tensor<T>],
) -> TensorResult<ArrayRecord<T>> {
    Ok(match layout {
        Layout::Leaf(i) => {
            let tensor = adj.get(*i, &slots[*i])?;
            ArrayRecord::Tensor(TensorLeaf {
                shape: tensor.shape.clone(),
                values: tensor.values().collect(),
            })
        }
        Layout::Record(fields) => ArrayRecord::Record(
            fields
                .iter()
                .map(|(key, child)| Ok((key.clone(), gradient_record(child, adj, slots)?)))
                .collect::<TensorResult<_>>()?,
        ),
        Layout::Tuple(_) => unreachable!("input groups have no tuples"),
    })
}
