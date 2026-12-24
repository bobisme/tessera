//! Conservative value and control dependencies over the scalar graph.
use super::{Kind, Plan, ScalarOp, Step, Sum, resources};
use crate::ExecutionFailure;
use crate::modules::{Capability, EffectBindings, FlowPolicy, HostOp, NetworkOp, flow_failure};
use std::{collections::VecDeque, ops::Range};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Label {
    private: bool,
    untrusted: bool,
}

impl Label {
    fn join(self, other: Self) -> Self {
        Self {
            private: self.private || other.private,
            untrusted: self.untrusted || other.untrusted,
        }
    }
}

struct Dependencies {
    edges: Vec<Vec<usize>>,
    labels: Vec<Label>,
}

impl Dependencies {
    fn new() -> Self {
        Self {
            edges: Vec::new(),
            labels: Vec::new(),
        }
    }

    fn node(&mut self, label: Label) -> usize {
        let node = self.labels.len();
        self.labels.push(label);
        self.edges.push(Vec::new());
        node
    }

    fn inherit(&mut self, to: usize, from: impl IntoIterator<Item = usize>) {
        for source in from {
            self.edges[source].push(to);
        }
    }

    fn propagate(&mut self) {
        let mut queue: VecDeque<_> = self
            .labels
            .iter()
            .enumerate()
            .filter_map(|(node, label)| (*label != Label::default()).then_some(node))
            .collect();
        while let Some(source) = queue.pop_front() {
            for &target in &self.edges[source] {
                let merged = self.labels[target].join(self.labels[source]);
                if merged != self.labels[target] {
                    self.labels[target] = merged;
                    queue.push_back(target);
                }
            }
        }
    }
}

impl Plan {
    pub(super) fn check_flow(
        &self,
        bindings: &mut EffectBindings<'_>,
        observing: bool,
    ) -> Result<(), ExecutionFailure> {
        let mut private_run = self.has_secret_data();
        if let Some(policy) = bindings.flow_policy() {
            for step in &self.steps {
                if let Some(capability) = protected_source(step, policy) {
                    private_run = true;
                    if !matches!(
                        step.op,
                        ScalarOp::Host(
                            HostOp::TryReadText
                                | HostOp::TryReadBytes
                                | HostOp::ReadStdinText
                                | HostOp::ReadStdinBytes,
                            _
                        )
                    ) {
                        return Err(at(
                            step,
                            "protected provider requires a result-bearing read",
                        ));
                    }
                    if policy.releases(capability) {
                        bindings.check_release(capability)?;
                    }
                }
            }
            self.check_dependencies(policy)?;
        }
        if private_run {
            if observing {
                return Err(flow_failure(
                    "inspection and recording cannot observe classified execution",
                ));
            }
            bindings.block_observation()?;
        }
        Ok(())
    }

    fn check_dependencies(&self, policy: &FlowPolicy) -> Result<(), ExecutionFailure> {
        let mut graph = Dependencies::new();
        // Value nodes reuse scalar slot numbers. Program-counter and completion
        // nodes follow them; neither is stored in the runtime value.
        graph.node(Label {
            private: false,
            untrusted: !self.inputs.is_empty(),
        });
        for step in &self.steps {
            let source = protected_source(step, policy);
            graph.node(Label {
                private: source.is_some_and(|capability| !policy.releases(capability)),
                untrusted: matches!(step.op, ScalarOp::Argument(_))
                    || Self::required_capabilities(step).next().is_some(),
            });
        }
        let controls: Vec<_> = self
            .steps
            .iter()
            .map(|_| graph.node(Label::default()))
            .collect();
        let completes: Vec<_> = self
            .steps
            .iter()
            .map(|_| graph.node(Label::default()))
            .collect();

        for (index, step) in self.steps.iter().enumerate() {
            let value = index + 1;
            graph.inherit(value, [controls[index]]);
            if !matches!(step.op, ScalarOp::Sum(Sum::Discard)) {
                graph.inherit(value, operands(step));
            }
            match &step.op {
                ScalarOp::Repeat(repeat) => {
                    if let Some(state) = repeat.state {
                        graph.inherit(state, [repeat.body.result]);
                    }
                }
                ScalarOp::TryFold {
                    arguments, body, ..
                } => {
                    graph.inherit(arguments[0], [body.result]);
                }
                ScalarOp::Task(..)
                | ScalarOp::TaskGroup(_)
                | ScalarOp::TaskPair(_)
                | ScalarOp::Channel(..)
                | ScalarOp::Stream(..)
                | ScalarOp::WithFile { .. }
                | ScalarOp::ReadUpTo { .. } => {
                    return Err(at(
                        step,
                        "information-flow policy does not support task, stream or scoped file execution",
                    ));
                }
                _ => {}
            }
        }
        let entry = graph.node(Label::default());
        self.control_dependencies(
            0..self.steps.len(),
            entry,
            &controls,
            &completes,
            &mut graph,
        );
        graph.propagate();
        for (index, step) in self.steps.iter().enumerate() {
            let pc = graph.labels[controls[index]];
            let data = operands(step).fold(Label::default(), |label, operand| {
                label.join(graph.labels[operand])
            });
            if pc.private
                || (data.private && !carries_opaque_data(&step.op, &self.slots[index + 1]))
            {
                return Err(at(
                    step,
                    "operation could disclose protected data through control, diagnostics or effects",
                ));
            }
            if Self::required_capabilities(step).next().is_some()
                && (pc.untrusted
                    || authority_operands(step).any(|slot| graph.labels[slot].untrusted))
            {
                return Err(at(step, "untrusted data cannot select provider authority"));
            }
        }
        if self
            .outputs
            .iter()
            .any(|(_, slot)| graph.labels[*slot].private)
        {
            return Err(flow_failure("result cannot disclose protected data"));
        }
        Ok(())
    }

    fn control_dependencies(
        &self,
        range: Range<usize>,
        entry: usize,
        controls: &[usize],
        completes: &[usize],
        graph: &mut Dependencies,
    ) -> usize {
        let mut previous = entry;
        for index in self.block_steps(range) {
            let step = &self.steps[index];
            let pc = controls[index];
            graph.inherit(pc, [previous]);
            let completion = completes[index];
            graph.inherit(completion, [pc]);
            if !carries_opaque_data(&step.op, &self.slots[index + 1]) {
                // A failed checked operation can prevent later effects. Only
                // value operands contribute; a modeled Result doesn't itself exit.
                graph.inherit(completion, operands(step));
            }
            let branch = graph.node(Label::default());
            graph.inherit(branch, [pc]);
            match &step.op {
                ScalarOp::Select { .. }
                | ScalarOp::Logical { .. }
                | ScalarOp::Chain(_)
                | ScalarOp::Match(_)
                | ScalarOp::MapErr { .. }
                | ScalarOp::Map { .. }
                | ScalarOp::TryFold { .. }
                | ScalarOp::Repeat(_) => {
                    graph.inherit(branch, [step.src]);
                }
                _ => {}
            }
            match &step.op {
                ScalarOp::Match(pattern) => {
                    graph.inherit(
                        branch,
                        pattern
                            .arms
                            .iter()
                            .zip(pattern.blocks.as_chunks::<2>().0)
                            .filter_map(|(arm, blocks)| arm.guarded.then_some(blocks[0].result)),
                    );
                }
                ScalarOp::TryFold { body, .. } => graph.inherit(branch, [body.result]),
                ScalarOp::Repeat(repeat) if repeat.kind.takes_transition() => {
                    graph.inherit(branch, [repeat.body.result]);
                }
                _ => {}
            }
            let mut next = branch;
            for block in step.op.nested() {
                let end = self.control_dependencies(
                    block.steps.clone(),
                    next,
                    controls,
                    completes,
                    graph,
                );
                graph.inherit(completion, [end]);
                if matches!(step.op, ScalarOp::Chain(_)) {
                    next = graph.node(Label::default());
                    graph.inherit(next, [end, block.result]);
                }
            }
            previous = completion;
        }
        previous
    }
}

fn at(step: &Step, message: &'static str) -> ExecutionFailure {
    resources::at(step, "information flow", flow_failure(message))
}

fn protected_source(step: &Step, policy: &FlowPolicy) -> Option<Capability> {
    Plan::required_capabilities(step).find(|&capability| policy.protects(capability))
}

pub(super) fn operands(step: &Step) -> impl Iterator<Item = usize> + '_ {
    let source = match &step.op {
        ScalarOp::Argument(_)
        | ScalarOp::Constant(..)
        | ScalarOp::Collection(_)
        | ScalarOp::Product(..)
        | ScalarOp::Construct(..)
        | ScalarOp::ArrayCall(..)
        | ScalarOp::Recurse(..)
        | ScalarOp::Interpolate(_)
        | ScalarOp::Sum(Sum::None) => None,
        ScalarOp::Host(op, _) if op.arity() == 0 => None,
        _ => Some(step.src),
    };
    let predicate = match &step.op {
        ScalarOp::Contract { predicate, .. } => Some(predicate.result),
        _ => None,
    };
    source
        .into_iter()
        .chain(step.op.operands())
        .chain(predicate)
}

fn authority_operands(step: &Step) -> impl Iterator<Item = usize> {
    match step.op {
        ScalarOp::Origin(_) => [Some(step.src), None],
        ScalarOp::Host(HostOp::Rename | HostOp::TryRename, args) => [Some(step.src), args[0]],
        ScalarOp::Host(HostOp::Network(NetworkOp::Resolve), args) => [Some(step.src), args[0]],
        ScalarOp::Host(
            HostOp::ReadText
            | HostOp::ReadBytes
            | HostOp::TryReadText
            | HostOp::TryReadBytes
            | HostOp::WriteText
            | HostOp::TryWriteText
            | HostOp::ReplaceFileAtomic
            | HostOp::Process(crate::modules::ProcessOp::EnvGet)
            | HostOp::Time(crate::modules::TimeOp::Sleep | crate::modules::TimeOp::SleepUntil)
            | HostOp::Network(
                NetworkOp::Connect
                | NetworkOp::Listen
                | NetworkOp::HttpGet
                | NetworkOp::Accept
                | NetworkOp::Read
                | NetworkOp::Write
                | NetworkOp::Close
                | NetworkOp::Receive
                | NetworkOp::Respond,
            ),
            _,
        ) => [Some(step.src), None],
        _ => [None, None],
    }
    .into_iter()
    .flatten()
}

fn carries_opaque_data(op: &ScalarOp, output: &Kind) -> bool {
    match op {
        ScalarOp::Collection(_) => matches!(output, Kind::Seq(_)),
        ScalarOp::Product(..)
        | ScalarOp::Construct(..)
        | ScalarOp::Field(_)
        | ScalarOp::Argument(_)
        | ScalarOp::Constant(..)
        | ScalarOp::Sum(Sum::None | Sum::Some | Sum::Ok | Sum::Err | Sum::Discard) => true,
        _ => false,
    }
}
