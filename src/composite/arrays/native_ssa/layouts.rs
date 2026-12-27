//! Lower the operations whose private buffers and extents are metadata:
//! contraction, normalization and attention.
use super::*;
use crate::native_ssa::launcher::array_wire::{Check, Extent, Layout};
use crate::native_ssa::storage::{Contract, Contracts, Param, ResultMode};
use kernel::layout::{Arg, Forward, Interface, Roles, extents, retained, unique};

pub(super) struct LayoutStage {
    pub(super) function: ssa::FunctionId,
    /// Read-only operand slots; the launcher keeps their roots alive.
    pub(super) operands: Vec<usize>,
    pub(super) layout: Layout<'static>,
    /// The reference failure for each arithmetic site.
    pub(super) failures: Vec<(ssa::SiteId, ExecutionFailure)>,
    /// Private-ABI violations, never a program failure.
    pub(super) bounds: Vec<ssa::SiteId>,
    /// What this step's own roles imply about its kernel.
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
                "layout",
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
            .collect();
        let lanes = vec![0; failures.len()];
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
}
