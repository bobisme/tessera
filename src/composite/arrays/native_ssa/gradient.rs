//! Lower the operations whose private buffers and extents are metadata:
//! contraction, normalization, attention, and every reverse pass.
//!
//! The reverse pass is the interpreter's own plan (`Step::rule`), restricted
//! to the steps whose adjoint exists. One driver per loss runs at that loss's
//! first `grad` step, so its failures keep their place among later stages.
//! Every other `grad` of the loss publishes another result of that driver.
use super::*;
use crate::native_ssa::launcher::array_wire::{Check, Extent, Layout};
use crate::native_ssa::storage::{Contract, Contracts, Param, ResultMode};
use kernel::layout::{Arg, Forward, Interface, Roles, extents, retained};
use kernel::reverse::{Pull, unique};

pub(super) struct LayoutStage {
    pub(super) function: ssa::FunctionId,
    /// Read-only operand slots; the launcher keeps their roots alive.
    pub(super) operands: Vec<usize>,
    pub(super) layout: Layout<'static>,
    /// The reference failure for each arithmetic site.
    pub(super) failures: Vec<(ssa::SiteId, ExecutionFailure)>,
    /// Private-ABI violations, never a program failure.
    pub(super) bounds: Vec<ssa::SiteId>,
    /// What this step's own roles imply about its kernel. A reverse pass has a
    /// driver of its own.
    pub(super) own: Option<(ssa::Signature, Contract)>,
}

fn axes(slot: usize, ranks: &[usize]) -> Vec<Extent> {
    (0..ranks[slot])
        .map(|axis| Extent::Axis(slot, axis))
        .collect()
}

/// Split ordered kernel arguments into launcher operands and extents.
fn split(roles: &Roles) -> (Vec<usize>, Vec<Extent>) {
    let operands = roles.iter().filter_map(|(arg, _)| match *arg {
        Arg::Primal(slot) => Some(slot),
        _ => None,
    });
    let extents = roles.iter().filter_map(|(arg, _)| match *arg {
        Arg::Extent(slot, axis) => Some(Extent::Axis(slot, axis)),
        _ => None,
    });
    (operands.collect(), extents.collect())
}

/// Steps with an adjoint, in execution order of the reverse pass.
fn reached<'a>(plan: &'a Plan, loss: usize, targets: &[usize]) -> Vec<Pull<'a>> {
    let rules = plan.rules(loss);
    let mut active = vec![false; loss + 1];
    for &slot in targets {
        // A target admitted after the loss cannot influence it.
        if let Some(active) = active.get_mut(slot) {
            *active = true;
        }
    }
    for (index, &(source, _, rule)) in rules.iter().enumerate() {
        active[index + 1] |= rule
            .sources(source)
            .into_iter()
            .flatten()
            .any(|slot| active[slot]);
    }
    let mut live = vec![false; loss + 1];
    live[loss] = true;
    let mut pulls = Vec::new();
    for (index, &(source, _, rule)) in rules.iter().enumerate().rev() {
        let slot = index + 1;
        if !live[slot] || !active[slot] || matches!(rule, Rule::Input) {
            continue;
        }
        let targets = unique(
            rule.sources(source)
                .into_iter()
                .flatten()
                .filter(|&slot| active[slot]),
        );
        for &target in &targets {
            live[target] = true;
        }
        pulls.push(Pull {
            rule,
            source,
            slot,
            targets,
        });
    }
    pulls
}

/// Check the kernels in `contracts` against the storage modes their argument
/// roles imply. Unrelated kernels keep their IDs but lose their bodies.
pub(super) fn verify_kernels(
    module: &ssa::Module,
    contracts: &Contracts,
) -> Result<(), ExecutionFailure> {
    let mut isolated = module.clone();
    let mut contracts = contracts.clone();
    for (index, other) in isolated.functions.iter_mut().enumerate() {
        let id = ssa::FunctionId(index);
        if contracts.contains_key(&id) {
            continue;
        }
        other.body = None;
        // No checked kernel calls these placeholders; an external
        // declaration cannot carry the private checked-call ABI.
        other.signature.can_fail = false;
        let params = other.signature.params.iter().map(|ty| match ty {
            ssa::Type::Scalar(_) => Param::Scalar,
            ssa::Type::Buffer(_) => Param::Read,
        });
        let params = params.collect();
        let results = other.signature.results.iter().map(|ty| match ty {
            ssa::Type::Scalar(_) => Ok(ResultMode::Scalar),
            ssa::Type::Buffer(_) => Err(unsupported(
                "grad",
                "array storage check cannot isolate owned results",
            )),
        });
        let results = results.collect::<Result<_, _>>()?;
        contracts.insert(id, Contract { params, results });
    }
    isolated
        .verify()
        .map_err(invalid_ssa)?
        .verify_storage(&contracts)
        .map_err(|error| unsupported("storage", format!("native array storage check: {error}")))?;
    Ok(())
}

impl<'a> NativeArray<'a> {
    pub(super) fn origin(&self, index: usize) -> ssa::Origin {
        let (_, origin, call) = self.site(index);
        match self.linked {
            Some(linked) => ssa::Origin::from_linked(
                linked,
                Some(index + 1),
                origin,
                call.into_iter().collect(),
            ),
            None => ssa::Origin {
                graph_slot: Some(index + 1),
                operation: origin,
                inlined_at: call.into_iter().collect(),
            },
        }
    }

    /// Lower a contraction, normalization or attention step, if it is one.
    pub(super) fn forward_layout(
        &mut self,
        plan: &'a Plan,
        index: usize,
    ) -> Result<bool, ExecutionFailure> {
        let step = &plan.steps[index];
        let ranks: Vec<_> = plan.slots.iter().map(Vec::len).collect();
        let single = self.element != ssa::Scalar::F64;
        // The language itself refuses this one.
        if single && matches!(step.op, Attention(..)) {
            return Err(self.refuse(index, "only F64 attention is supported"));
        }
        let mut labels = vec![];
        let mut keys = vec![];
        let (slots, forward, checks, buffers, reasons) = match &step.op {
            Contract(names, out, rhs) => {
                let slots: Vec<_> = [step.src].into_iter().chain(*rhs).collect();
                labels.extend(names.iter().map(String::as_str));
                // The typed plan already matched extents, so each label can
                // stand for its own extent while ordering the loops.
                let shapes: Vec<_> = labels.iter().map(|names| names.as_bytes()).collect();
                (keys, _) = super::super::layout(&labels, &shapes, out)
                    .map_err(|error| self.array_failure(index, error))?;
                let extent = |key: &u8| {
                    labels
                        .iter()
                        .zip(&slots)
                        .find_map(|(names, &slot)| {
                            let axis = names.bytes().position(|name| name == *key)?;
                            Some(Extent::Axis(slot, axis))
                        })
                        .expect("typed contraction label")
                };
                let shape: Vec<_> = keys[..out.len()].iter().map(extent).collect();
                let reduced = keys[out.len()..].iter().map(extent).collect();
                (
                    slots,
                    None,
                    vec![
                        Check::Volume(shape.clone()),
                        Check::Terms(shape.clone(), reduced),
                    ],
                    vec![shape],
                    ["einsum product overflow", "einsum sum overflow"],
                )
            }
            &Normalize(axis, layer) => (
                vec![step.src],
                Some(Forward::Normalize {
                    source: step.src,
                    axis,
                    layer,
                }),
                vec![Check::Nonempty(
                    vec![Extent::Axis(step.src, axis)],
                    "normalization needs a nonempty axis",
                )],
                vec![axes(step.src, &ranks)],
                if single && layer {
                    ["non-finite layerNorm statistics", ""]
                } else {
                    [""; 2]
                },
            ),
            &Attention(key, value) => {
                let h = ranks[step.src] - 2;
                let keys = Extent::Axis(key, h);
                let mut scores = axes(step.src, &ranks);
                scores[h + 1] = keys;
                let mut result = scores.clone();
                result[h + 1] = Extent::Axis(value, h + 1);
                (
                    vec![step.src, key, value],
                    Some(Forward::Attention([step.src, key, value])),
                    vec![
                        Check::Nonempty(
                            vec![Extent::Axis(step.src, h + 1), keys],
                            "attention needs nonempty depth and keys",
                        ),
                        Check::Volume(scores),
                    ],
                    vec![result, vec![keys]],
                    ["non-finite matrix product", ""],
                )
            }
            Causal => (
                vec![step.src],
                Some(Forward::Causal(step.src)),
                vec![],
                vec![axes(step.src, &ranks)],
                [""; 2],
            ),
            &CrossEntropy(labels) => (
                vec![step.src, labels],
                Some(Forward::CrossEntropy(step.src, labels)),
                vec![],
                vec![vec![Extent::Axis(step.src, 0)]],
                ["non-finite cross entropy", ""],
            ),
            _ => return Ok(false),
        };
        let forward = forward.unwrap_or(Forward::Contract {
            slots: slots.clone(),
            labels,
            keys,
            kept: buffers[0].len(),
        });
        let distinct = unique(slots.iter().copied());
        let mut roles: Roles = distinct.iter().map(|&s| retained(s, &ranks)).collect();
        roles.push((Arg::Output, Param::Write));
        roles.extend((1..buffers.len()).map(|i| (Arg::Scratch(i - 1), Param::Write)));
        roles.extend(extents(&distinct, &ranks));
        let operation = self.site(index).0;
        let interface = Interface {
            operation,
            element: self.element,
            ranks,
            roles,
            mixed: None,
            tokens: matches!(step.op, CrossEntropy(_)),
        };
        let kernel::layout::Compiled {
            function, sites, ..
        } = self.layout_kernel(index, &interface, &forward)?;
        let failures: Vec<_> = [sites.arithmetic, sites.accumulation]
            .into_iter()
            .flatten()
            .zip(reasons)
            .filter(|(_, reason)| !reason.is_empty())
            .map(|(site, reason)| {
                let error = TensorFailure::arithmetic(self.beyond_says(index, reason));
                let failure = self.array_failure(index, error);
                (site, self.beyond_class(index, failure))
            })
            .chain(sites.token.map(|site| (site, self.token_failure(index))))
            .collect();
        let lanes = failures.iter().map(|(site, _)| match sites.token {
            Some(token) if token == *site => Layout::TOKEN,
            _ => 0,
        });
        let lanes = lanes.collect();
        let (operands, extents) = split(&interface.roles);
        self.steps.push(StepAction::Layout(LayoutStage {
            function,
            operands,
            layout: Layout {
                checks,
                buffers,
                results: 1,
                extents,
                lanes,
                ..Layout::default()
            },
            failures,
            bounds: sites.bounds.into_iter().collect(),
            own: Some(interface.abi()),
        }));
        Ok(true)
    }

    /// Lower `grad(loss, target)`. The first one for a loss runs its driver.
    pub(super) fn reverse_layout(
        &mut self,
        plan: &Plan,
        index: usize,
        loss: usize,
    ) -> Result<(), ExecutionFailure> {
        let targets = plan.targets(loss);
        let source = plan.steps[index].src;
        let first = plan
            .steps
            .iter()
            .position(|step| matches!(step.op, Grad(id) if id == loss))
            .expect("this step differentiates the loss");
        if first != index {
            let result = targets.iter().position(|&slot| slot == source);
            self.steps.push(StepAction::Result {
                stage: first,
                result: result.expect("collected gradient target"),
            });
            return Ok(());
        }
        let ranks: Vec<_> = plan.slots.iter().map(Vec::len).collect();
        let pulls = reached(plan, loss, &targets);
        // Each argument of the driver becomes one private-ABI word pair.
        if pulls.len() > MAX_PULLS {
            return Err(self.refuse(index, "the reverse pass has too many steps"));
        }
        let name = format!("{}slot{}_grad", self.prefix, index + 1);
        let driver = (
            name.as_str(),
            self.origin(index),
            self.element,
            ranks.as_slice(),
        );
        let site = |slot: usize| (self.site(slot - 1).0, self.origin(slot - 1));
        // `site` borrows `self`, so build into a copy of the module.
        let mut module = self.module.clone();
        let mut contracts = self.storage.clone();
        let tape = kernel::reverse::compile(
            &mut module,
            &mut contracts,
            &pulls,
            (loss, &targets),
            driver,
            site,
        )
        .map_err(invalid_ssa)?
        .map_err(|pull| {
            self.refuse(
                pulls[pull].slot - 1,
                "its derivative has no native reverse rule",
            )
        })?;
        self.module = module;
        self.storage = contracts;
        let mut failures = Vec::new();
        let mut bounds = Vec::new();
        for (pull, sites) in pulls.iter().zip(&tape.sites) {
            bounds.extend(sites.bounds);
            for (site, reason) in [sites.arithmetic, sites.accumulation]
                .into_iter()
                .zip(pull.failure_reasons())
            {
                if let (Some(site), Some(reason)) = (site, reason) {
                    let error = TensorFailure::Backward {
                        slot: pull.slot,
                        line: plan.steps[pull.slot - 1].line,
                        failure: Box::new(TensorFailure::arithmetic(reason)),
                    };
                    let failure = plan.backward_failure(error, Some(&plan.steps[index]));
                    failures.push((site, self.remap(failure)));
                }
            }
        }
        let adjoints = tape.roles.iter().filter_map(|(arg, _)| match *arg {
            Arg::Adjoint(slot) => Some(axes(slot, &ranks)),
            _ => None,
        });
        let scratch = tape.scratch.iter().map(|shape| {
            shape
                .iter()
                .map(|&(slot, axis)| Extent::Axis(slot, axis))
                .collect()
        });
        let buffers: Vec<_> = adjoints.chain(scratch).collect();
        if buffers.len() > Layout::MAX_BUFFERS {
            return Err(self.refuse(index, "the reverse pass needs too many private buffers"));
        }
        let (operands, extents) = split(&tape.roles);
        self.steps.push(StepAction::Layout(LayoutStage {
            function: tape.driver,
            operands,
            layout: Layout {
                checks: vec![],
                buffers,
                results: targets.len(),
                extents,
                lanes: vec![0; failures.len()],
                ..Layout::default()
            },
            failures,
            bounds,
            own: None,
        }));
        Ok(())
    }
}

/// Bounds generated code; a differentiated program is far smaller.
const MAX_PULLS: usize = 1024;
