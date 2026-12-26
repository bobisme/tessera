//! Reverse-mode kernels. One leaf "pull" per reached step adds that step's
//! contributions to its operands' adjoints; one driver per loss seeds the
//! loss and calls the pulls in descending slot order.
//!
//! The rules, their element order and their rounding are those of
//! `arrays/reverse.rs`. Adjoints start at +0 and take one checked addition
//! per contribution. Inside a pull every failure outside `failure_reasons`'
//! second entry carries the same message, so checking an intermediate as soon
//! as it is computed reports what the reference reports at the addition: a
//! non-finite intermediate cannot reach a finite contribution.
use super::layout::{Arg, Contraction, Definition, Frame, Interface, Roles, axes, define, lanes};
use super::layout::{extents, retained};
use super::nest::{Axis, Cells};
use super::*;
use crate::composite::arrays::{Rule, layout as contraction_labels};
use crate::native_ssa::storage::{Contracts, Param};

/// One reached step of the interpreter's reverse plan.
pub(in super::super) struct Pull<'a> {
    pub(in super::super) rule: Rule<'a>,
    /// The step's first operand and its result.
    pub(in super::super) source: usize,
    pub(in super::super) slot: usize,
    /// Slots that receive contributions, without repeats.
    pub(in super::super) targets: Vec<usize>,
}

/// What a pull reads besides the incoming adjoint.
struct Needs {
    primals: Vec<usize>,
    shapes: Vec<usize>,
    /// Scratch shapes as `(slot, axis)` extents.
    scratch: Vec<Vec<(usize, usize)>>,
}

pub(in super::super) fn unique(slots: impl IntoIterator<Item = usize>) -> Vec<usize> {
    let mut result = vec![];
    for slot in slots {
        if !result.contains(&slot) {
            result.push(slot);
        }
    }
    result
}

impl Pull<'_> {
    fn active(&self, slot: usize) -> bool {
        self.targets.contains(&slot)
    }

    /// The minimal tape. A rule that only moves or adds adjoints retains no
    /// primal value, just the extents it needs. `None` has no native rule.
    fn needs(&self, ranks: &[usize]) -> Option<Needs> {
        let (x, y) = (self.source, self.slot);
        // The other operand of each active edge of a product.
        let partners = |b: usize| {
            let left = self.active(x).then_some(b);
            unique(left.into_iter().chain(self.active(b).then_some(x)))
        };
        let (primals, shapes, scratch) = match self.rule {
            Rule::Sum
            | Rule::Reshape
            | Rule::Reduce(_)
            | Rule::Swap(..)
            | Rule::Contract(_, None, _) => (vec![], vec![x], vec![]),
            Rule::Slice(..) => (vec![], vec![x, y], vec![]),
            Rule::Unary("exp") | Rule::Normalize(_, false) => (vec![y], vec![x], vec![]),
            Rule::Unary("abs" | "sign") => (vec![x], vec![x], vec![]),
            // The root is zero exactly where its operand is.
            Rule::Unary("sqrt") => (vec![y], vec![x], vec![]),
            Rule::Binary(op, b) => {
                let primals = match op {
                    "+" | "-" => vec![],
                    "*" => partners(b),
                    "/" => unique([b].into_iter().chain(self.active(b).then_some(y))),
                    _ => return None,
                };
                (primals, unique([x, b, y]), vec![])
            }
            Rule::Embedding(ids) => (vec![ids], unique([x, ids]), vec![]),
            Rule::Causal => (vec![y], vec![x], vec![]),
            Rule::CrossEntropy(ids) => (unique([x, ids]), unique([x, ids]), vec![vec![(x, 1)]]),
            Rule::Normalize(axis, true) => (vec![x, y], vec![x], vec![vec![(x, axis)]]),
            Rule::Product(b) => {
                let parts = [x, b].into_iter().filter(|&slot| self.active(slot));
                let scratch = parts
                    .map(|slot| (0..ranks[slot]).map(|axis| (slot, axis)).collect())
                    .collect();
                (partners(b), unique([x, b]), scratch)
            }
            Rule::Contract(_, Some((b, _)), _) => (partners(b), unique([x, b]), vec![]),
            Rule::Attention(k, v) => {
                let scores = self.active(x) || self.active(k);
                let keys = vec![(k, ranks[k] - 2)];
                (
                    unique([x, k].into_iter().chain(scores.then_some(v))),
                    unique([x, k, v]),
                    vec![keys.clone(), keys],
                )
            }
            _ => return None,
        };
        Some(Needs {
            primals,
            shapes,
            scratch,
        })
    }

    /// Diagnostics of the arithmetic and accumulation sites.
    pub(in super::super) fn failure_reasons(&self) -> [Option<&'static str>; 2] {
        [
            Some("non-finite gradient"),
            match self.rule {
                Rule::Product(_) => Some("non-finite matrix product"),
                Rule::Unary("abs") => Some("abs derivative undefined at zero"),
                Rule::Unary("sign") => Some("sign derivative undefined at zero"),
                Rule::Unary("sqrt") => Some("sqrt derivative undefined at zero"),
                _ => None,
            },
        ]
    }
}

pub(in super::super) struct Tape {
    pub(in super::super) driver: FunctionId,
    /// Driver arguments in ABI order: retained primals, adjoints with the
    /// published targets first, scratch, then extents.
    pub(in super::super) roles: Roles,
    /// Shapes of the scratch arguments.
    pub(in super::super) scratch: Vec<Vec<(usize, usize)>>,
    /// Failure sites of each pull.
    pub(in super::super) sites: Vec<Sites>,
}

/// Compile every pull and the driver, whose own roles are computed here.
/// `site` supplies each pull's operation and origin. An inner `Err(index)`
/// is a pull without a native rule; nothing has been compiled then.
pub(in super::super) fn compile(
    module: &mut Module,
    contracts: &mut Contracts,
    pulls: &[Pull<'_>],
    (loss, targets): (usize, &[usize]),
    (driver, origin, element, ranks): (&str, Origin, Scalar, &[usize]),
    site: impl Fn(usize) -> (&'static str, Origin),
) -> Result<Result<Tape, usize>, Error> {
    let mut needs = Vec::with_capacity(pulls.len());
    for (index, pull) in pulls.iter().enumerate() {
        match pull.needs(ranks) {
            Some(need) => needs.push(need),
            None => return Ok(Err(index)),
        }
    }
    let write = |slot: usize| (Arg::Adjoint(slot), Param::Write);
    let mut leaves = Vec::with_capacity(pulls.len());
    let mut sites = Vec::with_capacity(pulls.len());
    let mut scratch = Vec::new();
    for (pull, need) in pulls.iter().zip(&needs) {
        let first = scratch.len();
        let mut roles: Roles = need.primals.iter().map(|&s| retained(s, ranks)).collect();
        roles.push((Arg::Adjoint(pull.slot), Param::Read));
        // Tied operands share one exclusive loan, so their contributions
        // interleave in one buffer exactly as in the reference.
        roles.extend(pull.targets.iter().copied().map(write));
        roles.extend((0..need.scratch.len()).map(|i| (Arg::Scratch(first + i), Param::Write)));
        scratch.extend(need.scratch.iter().cloned());
        roles.extend(extents(&need.shapes, ranks));
        let (operation, origin) = site(pull.slot);
        let interface = Interface {
            operation,
            element,
            ranks: ranks.to_vec(),
            roles,
            mixed: None,
            tokens: false,
        };
        let (function, leaf_sites) = define(
            module,
            contracts,
            Definition {
                name: format!("{driver}_pull{}", pull.slot),
                origin,
                interface: &interface,
            },
            |b, frame| b.pull(frame, pull, first).map(|()| vec![]),
        )?;
        leaves.push((function, interface.roles));
        sites.push(leaf_sites);
    }
    let reached = pulls.iter().flat_map(|pull| pull.targets.iter().copied());
    let adjoints = unique(targets.iter().copied().chain([loss]).chain(reached));
    let primals = unique(needs.iter().flat_map(|need| need.primals.iter().copied()));
    let shapes = unique(needs.iter().flat_map(|need| need.shapes.iter().copied()));
    let mut roles: Roles = primals.iter().map(|&s| retained(s, ranks)).collect();
    roles.extend(adjoints.into_iter().map(write));
    roles.extend((0..scratch.len()).map(|i| (Arg::Scratch(i), Param::Write)));
    roles.extend(extents(&shapes, ranks));
    let interface = Interface {
        operation: "grad",
        element,
        ranks: ranks.to_vec(),
        roles,
        mixed: None,
        tokens: false,
    };
    let definition = Definition {
        name: driver.into(),
        origin,
        interface: &interface,
    };
    let (function, _) = define(module, contracts, definition, |b, frame| {
        let origin = b.int(0)?;
        let one = b.int(1)?;
        let seed = b.number(element, 1.)?;
        let adjoint = frame.value(Arg::Adjoint(loss));
        b.exact_len(adjoint, one)?;
        b.put(adjoint, origin, seed)?;
        for (callee, roles) in &leaves {
            let success = b.block(&[])?;
            let args = roles.iter().map(|&(arg, _)| frame.value(arg)).collect();
            b.end(Terminator::TryCall {
                callee: *callee,
                args,
                success,
                cleanup: None,
                sites: None,
            })?;
            b.current = success;
        }
        Ok(vec![])
    })?;
    Ok(Ok(Tape {
        driver: function,
        roles: interface.roles,
        scratch,
        sites,
    }))
}

fn steps(strides: &[ValueId]) -> Vec<Option<ValueId>> {
    strides.iter().copied().map(Some).collect()
}

impl LoopBuilder<'_, '_> {
    fn pull(&mut self, frame: &Frame<'_>, pull: &Pull<'_>, scratch: usize) -> Result<(), Error> {
        let (x, y) = (pull.source, pull.slot);
        let g = frame.value(Arg::Adjoint(y));
        let gradient = self.sites.arithmetic.unwrap();
        match pull.rule {
            Rule::Sum => {
                let adjoint = frame.value(Arg::Adjoint(x));
                self.strides(&frame.extents(x), frame.buffers(x))?;
                let origin = self.int(0)?;
                let one = self.int(1)?;
                self.exact_len(g, one)?;
                let value = self.get(g, origin)?;
                let count = self.one(Op::Len(adjoint))?;
                self.fold(count, None, |b, i, _| {
                    b.accumulate(adjoint, i, value).map(|()| None)
                })
                .map(drop)
            }
            Rule::Reshape => self.elementwise(frame, x, g, |_, v, _| Ok(v)),
            Rule::Unary("exp") => {
                let output = frame.primal(y);
                self.elementwise(frame, x, g, |b, v, i| {
                    let value = b.read(output, i)?;
                    b.calc(Math::Mul, v, value, gradient)
                })
            }
            Rule::Unary("abs") => {
                let input = frame.primal(x);
                let undefined = self.sites.accumulation.unwrap();
                let nothing = self.zero(frame.element)?;
                let up = self.number(frame.element, 1.)?;
                let down = self.number(frame.element, -1.)?;
                self.elementwise(frame, x, g, |b, v, i| {
                    let u = b.read(input, i)?;
                    let flat = b.one(Op::Compare(Compare::Eq, u, nothing))?;
                    b.guard(flat, undefined, None)?;
                    let positive = b.one(Op::Compare(Compare::Gt, u, nothing))?;
                    let sign = b.one(Op::Select(positive, up, down))?;
                    b.calc(Math::Mul, v, sign, gradient)
                })
            }
            // Zero wherever it exists.
            Rule::Unary("sign") => {
                let input = frame.primal(x);
                let undefined = self.sites.accumulation.unwrap();
                let nothing = self.zero(frame.element)?;
                self.elementwise(frame, x, g, |b, _, i| {
                    let u = b.read(input, i)?;
                    let flat = b.one(Op::Compare(Compare::Eq, u, nothing))?;
                    b.guard(flat, undefined, None)?;
                    Ok(nothing)
                })
            }
            Rule::Unary("sqrt") => {
                let output = frame.primal(y);
                let undefined = self.sites.accumulation.unwrap();
                let nothing = self.zero(frame.element)?;
                self.elementwise(frame, x, g, |b, v, i| {
                    let root = b.read(output, i)?;
                    let flat = b.one(Op::Compare(Compare::Eq, root, nothing))?;
                    b.guard(flat, undefined, None)?;
                    let twice = b.calc(Math::Add, root, root, gradient)?;
                    b.calc(Math::Div, v, twice, gradient)
                })
            }
            Rule::Reduce(axis) => {
                let extents = frame.extents(x);
                let strides = self.strides(&extents, frame.buffers(x))?;
                let mut kept = extents.clone();
                kept.remove(axis);
                let mut from = steps(&self.strides(&kept, [g])?);
                from.insert(axis, None);
                self.scatter(frame, x, g, &axes(&extents, &[steps(&strides), from]), None)
            }
            Rule::Swap(i, j) => {
                let mut extents = frame.extents(x);
                let mut strides = self.strides(&extents, frame.buffers(x))?;
                extents.swap(i, j);
                strides.swap(i, j);
                let from = self.strides(&extents, [g])?;
                let loops = axes(&extents, &[steps(&strides), steps(&from)]);
                self.scatter(frame, x, g, &loops, None)
            }
            Rule::Slice(axis, start) => {
                let strides = self.strides(&frame.extents(x), frame.buffers(x))?;
                let extents = frame.extents(y);
                let from = self.strides(&extents, [g])?;
                let origin = self.int(0)?;
                let start = self.int(i64::try_from(start).expect("bounded slice start"))?;
                let base = self.offset(origin, start, strides[axis])?;
                let loops = axes(&extents, &[steps(&strides), steps(&from)]);
                self.scatter(frame, x, g, &loops, Some(base))
            }
            Rule::Binary(op, r) => self.binary_pull(frame, pull, op, r),
            Rule::Normalize(axis, layer) => {
                self.normalize_pull(frame, pull, (axis, layer), scratch)
            }
            Rule::Embedding(ids) => self.embedding_pull(frame, pull, ids),
            Rule::Causal => self.causal_pull(frame, pull),
            Rule::CrossEntropy(ids) => self.cross_entropy_pull(frame, pull, ids, scratch),
            Rule::Product(r) => self.product_pull(frame, pull, r, scratch),
            Rule::Contract(left, right, out) => {
                let mut labels = vec![left];
                let mut slots = vec![x];
                if let Some((slot, names)) = right {
                    labels.push(names);
                    slots.push(slot);
                }
                self.contract_pull(frame, pull, &slots, &labels, out)
            }
            Rule::Attention(k, v) => self.attention_pull(frame, pull, [x, k, v], scratch),
            _ => unreachable!("pull without a native rule"),
        }
    }

    /// Add `value(g[i], i)` to the source adjoint for each element.
    fn elementwise(
        &mut self,
        frame: &Frame<'_>,
        source: usize,
        g: ValueId,
        mut value: impl FnMut(&mut Self, ValueId, ValueId) -> Result<ValueId, Error>,
    ) -> Result<(), Error> {
        let adjoint = frame.value(Arg::Adjoint(source));
        let buffers = frame.buffers(source).into_iter().chain([g]);
        self.strides(&frame.extents(source), buffers)?;
        let count = self.one(Op::Len(g))?;
        self.fold(count, None, |b, i, _| {
            let v = b.get(g, i)?;
            let value = value(b, v, i)?;
            b.accumulate(adjoint, i, value).map(|()| None)
        })
        .map(drop)
    }

    /// Move adjoint cells: offset zero is the target, offset one is `g`.
    fn scatter(
        &mut self,
        frame: &Frame<'_>,
        source: usize,
        g: ValueId,
        loops: &[Axis],
        base: Option<ValueId>,
    ) -> Result<(), Error> {
        let adjoint = frame.value(Arg::Adjoint(source));
        let origin = self.int(0)?;
        self.each(loops, &[base.unwrap_or(origin), origin], |b, at| {
            let v = b.get(g, at[1])?;
            b.accumulate(adjoint, at[0], v)
        })
    }

    /// Steps of an operand over `rank` result axes. An axis of extent one
    /// repeats its cell, so its contributions add up in result order.
    fn broadcast(
        &mut self,
        frame: &Frame<'_>,
        slot: usize,
        rank: usize,
    ) -> Result<Vec<Option<ValueId>>, Error> {
        let extents = frame.extents(slot);
        let strides = self.strides(&extents, frame.buffers(slot))?;
        let zero = self.int(0)?;
        let one = self.int(1)?;
        let mut steps = vec![None; rank - extents.len()];
        for (extent, stride) in extents.into_iter().zip(strides) {
            let repeated = self.one(Op::Compare(Compare::Eq, extent, one))?;
            steps.push(Some(self.one(Op::Select(repeated, zero, stride))?));
        }
        Ok(steps)
    }

    fn binary_pull(
        &mut self,
        frame: &Frame<'_>,
        pull: &Pull<'_>,
        op: &str,
        r: usize,
    ) -> Result<(), Error> {
        let (x, y) = (pull.source, pull.slot);
        let site = self.sites.arithmetic.unwrap();
        let g = frame.value(Arg::Adjoint(y));
        let [dx, dr] =
            [x, r].map(|slot| pull.active(slot).then(|| frame.value(Arg::Adjoint(slot))));
        let extents = frame.extents(y);
        let from = steps(&self.strides(&extents, frame.buffers(y))?);
        let left = self.broadcast(frame, x, extents.len())?;
        let right = self.broadcast(frame, r, extents.len())?;
        let origin = self.int(0)?;
        let minus = self.number(frame.element, -1.)?;
        let loops = axes(&extents, &[from, left, right]);
        self.each(&loops, &[origin; 3], |b, at| {
            let [i, j, k] = *at else { unreachable!() };
            let v = b.get(g, i)?;
            if let Some(adjoint) = dx {
                let value = match op {
                    "*" | "/" => {
                        let u = b.read(frame.primal(r), k)?;
                        let math = if op == "*" { Math::Mul } else { Math::Div };
                        b.calc(math, v, u, site)?
                    }
                    _ => v,
                };
                b.accumulate(adjoint, j, value)?;
            }
            if let Some(adjoint) = dr {
                let value = match op {
                    "+" => v,
                    "-" => b.calc(Math::Mul, v, minus, site)?,
                    "*" => {
                        let u = b.read(frame.primal(x), j)?;
                        b.calc(Math::Mul, v, u, site)?
                    }
                    _ => {
                        let negated = b.calc(Math::Mul, v, minus, site)?;
                        let quotient = b.read(frame.primal(y), i)?;
                        let scaled = b.calc(Math::Mul, negated, quotient, site)?;
                        let u = b.read(frame.primal(r), k)?;
                        b.calc(Math::Div, scaled, u, site)?
                    }
                };
                b.accumulate(adjoint, k, value)?;
            }
            Ok(())
        })
    }

    fn contract_pull(
        &mut self,
        frame: &Frame<'_>,
        pull: &Pull<'_>,
        slots: &[usize],
        labels: &[&str],
        out: &str,
    ) -> Result<(), Error> {
        let site = self.sites.arithmetic.unwrap();
        let g = frame.value(Arg::Adjoint(pull.slot));
        // Only the label order matters here, so each label is its own extent.
        let names: Vec<_> = labels.iter().map(|names| names.as_bytes()).collect();
        let (keys, _) = contraction_labels(labels, &names, out).expect("typed contraction");
        let Contraction { kept, reduced } =
            self.contraction(frame, slots, labels, (&keys, out.len()), g)?;
        let origin = self.int(0)?;
        self.each(&kept, &vec![origin; slots.len() + 1], |b, at| {
            let v = b.get(g, at[0])?;
            b.each(&reduced, at, |b, at| {
                for (i, &slot) in slots.iter().enumerate() {
                    if !pull.active(slot) {
                        continue;
                    }
                    let value = match slots.get(1 - i) {
                        Some(&other) => {
                            let u = b.read(frame.primal(other), at[2 - i])?;
                            b.calc(Math::Mul, v, u, site)?
                        }
                        None => v,
                    };
                    b.accumulate(frame.value(Arg::Adjoint(slot)), at[i + 1], value)?;
                }
                Ok(())
            })
        })
    }

    fn product_pull(
        &mut self,
        frame: &Frame<'_>,
        pull: &Pull<'_>,
        r: usize,
        scratch: usize,
    ) -> Result<(), Error> {
        let x = pull.source;
        let g = frame.value(Arg::Adjoint(pull.slot));
        let (left, right) = (frame.extents(x), frame.extents(r));
        let h = left.len() - 2;
        self.same_extent(left[h + 1], right[h])?;
        for axis in 0..h {
            self.same_extent(left[axis], right[axis])?;
        }
        let mut result = left.clone();
        result[h + 1] = right[h + 1];
        let sx = steps(&self.strides(&left, frame.buffers(x))?);
        let sr = steps(&self.strides(&right, frame.buffers(r))?);
        let sg = steps(&self.strides(&result, [g])?);
        // Steps of one matrix operand over the contribution's two axes.
        let over = |steps: &[Option<ValueId>], row, column| {
            let mut result = steps[..h].to_vec();
            result.extend([row, column]);
            result
        };
        let mut part = scratch;
        if pull.active(x) {
            // dx[i,k] = sum over j of g[i,j] * r[k,j]
            let loops = axes(
                &left,
                &[sx.clone(), over(&sg, sg[h], None), over(&sr, None, sr[h])],
            );
            let terms = Axis {
                extent: right[h + 1],
                steps: vec![None, sg[h + 1], sr[h + 1]],
            };
            let buffers = (
                frame.value(Arg::Scratch(part)),
                frame.value(Arg::Adjoint(x)),
            );
            self.product_part(frame, (g, frame.primal(r)), &loops, terms, buffers)?;
            part += 1;
        }
        if pull.active(r) {
            // dr[k,j] = sum over i of x[i,k] * g[i,j]
            let loops = axes(
                &right,
                &[
                    sr.clone(),
                    over(&sg, None, sg[h + 1]),
                    over(&sx, sx[h + 1], None),
                ],
            );
            let terms = Axis {
                extent: left[h],
                steps: vec![None, sg[h], sx[h]],
            };
            let buffers = (
                frame.value(Arg::Scratch(part)),
                frame.value(Arg::Adjoint(r)),
            );
            self.product_part(frame, (g, frame.primal(x)), &loops, terms, buffers)?;
        }
        Ok(())
    }

    /// Compute a whole matrix contribution before adding any of it: a
    /// non-finite product anywhere is reported ahead of a failed addition.
    fn product_part(
        &mut self,
        frame: &Frame<'_>,
        (g, other): (ValueId, Cells),
        loops: &[Axis],
        terms: Axis,
        (part, adjoint): (ValueId, ValueId),
    ) -> Result<(), Error> {
        let site = self.sites.accumulation.unwrap();
        let ty = Type::Scalar(frame.element);
        let identity = self.zero(frame.element)?;
        let origin = self.int(0)?;
        let count = self.one(Op::Len(adjoint))?;
        self.exact_len(part, count)?;
        self.each(loops, &[origin; 3], |b, at| {
            let terms = std::slice::from_ref(&terms);
            let sum = b.nest(terms, at, Some((ty, identity)), &mut |b, at, sum| {
                let left = b.get(g, at[1])?;
                let right = b.read(other, at[2])?;
                let term = b.calc(Math::Mul, left, right, site)?;
                b.calc(Math::Add, sum.unwrap(), term, site).map(Some)
            })?;
            b.put(part, at[0], sum.unwrap())
        })?;
        self.fold(count, None, |b, i, _| {
            let value = b.get(part, i)?;
            b.accumulate(adjoint, i, value).map(|()| None)
        })
        .map(drop)
    }

    fn normalize_pull(
        &mut self,
        frame: &Frame<'_>,
        pull: &Pull<'_>,
        (axis, layer): (usize, bool),
        scratch: usize,
    ) -> Result<(), Error> {
        let site = self.sites.arithmetic.unwrap();
        let x = pull.source;
        let g = frame.value(Arg::Adjoint(pull.slot));
        let adjoint = frame.value(Arg::Adjoint(x));
        let output = frame.primal(pull.slot);
        let extents = frame.extents(x);
        let mut buffers = frame.buffers(x);
        buffers.extend(frame.buffers(pull.slot));
        let strides = self.strides(&extents, buffers)?;
        let (count, step) = (extents[axis], strides[axis]);
        let origin = self.int(0)?;
        let unit = self.int(1)?;
        let element = frame.element;
        let ty = Type::Scalar(element);
        let zero = self.number(element, 0.)?;
        self.each(&lanes(&extents, &strides, axis), &[origin], |b, at| {
            let base = at[0];
            let dot = b.total(count, ty, zero, |b, i, dot| {
                let at = b.offset(base, i, step)?;
                let z = b.read(output, at)?;
                let v = b.get(g, at)?;
                let term = b.calc(Math::Mul, z, v, site)?;
                b.calc(Math::Add, dot, term, site)
            })?;
            let statistics = if layer {
                let sum = b.total(count, ty, zero, |b, i, sum| {
                    let at = b.offset(base, i, step)?;
                    let v = b.get(g, at)?;
                    b.calc(Math::Add, sum, v, site)
                })?;
                let row = frame.value(Arg::Scratch(scratch));
                b.exact_len(row, count)?;
                let input = frame.primal(x);
                let read = |b: &mut Self, i| {
                    let at = b.offset(base, i, step)?;
                    b.read(input, at)
                };
                let lane = (row, origin, unit);
                let inverse = if element == Scalar::F32 {
                    // The forward pass has already accepted this row.
                    let accepted = b.sites.bounds.unwrap();
                    b.layer_lane32(count, lane, accepted, read)?
                } else {
                    b.layer_lane(count, lane, read)?
                };
                let cells = b.cells(element, count)?;
                let mean = b.calc(Math::Div, sum, cells, site)?;
                let slope = b.calc(Math::Div, dot, cells, site)?;
                Some((inverse, mean, slope))
            } else {
                None
            };
            b.fold(count, None, |b, i, _| {
                let at = b.offset(base, i, step)?;
                let v = b.get(g, at)?;
                let z = b.read(output, at)?;
                let value = match statistics {
                    Some((inverse, mean, slope)) => {
                        let centered = b.calc(Math::Sub, v, mean, site)?;
                        let tilt = b.calc(Math::Mul, z, slope, site)?;
                        let difference = b.calc(Math::Sub, centered, tilt, site)?;
                        b.calc(Math::Mul, inverse, difference, site)?
                    }
                    None => {
                        let difference = b.calc(Math::Sub, v, dot, site)?;
                        b.calc(Math::Mul, z, difference, site)?
                    }
                };
                b.accumulate(adjoint, at, value).map(|()| None)
            })
            .map(drop)
        })
    }

    /// Add each row of `g` to the row that its token selected. Tokens keep
    /// their order, so repeated ones round as in the reference.
    fn embedding_pull(
        &mut self,
        frame: &Frame<'_>,
        pull: &Pull<'_>,
        ids: usize,
    ) -> Result<(), Error> {
        let bounds = self.sites.bounds.unwrap();
        let x = pull.source;
        let g = frame.value(Arg::Adjoint(pull.slot));
        let adjoint = frame.value(Arg::Adjoint(x));
        let tokens = frame.primal(ids);
        let extents = frame.extents(x);
        let (rows, width) = (extents[0], extents[1]);
        let count = frame.extents(ids)[0];
        self.strides(&extents, frame.buffers(x))?;
        self.strides(&[count], frame.buffers(ids))?;
        self.strides(&[count, width], [g])?;
        self.fold(count, None, |b, r, _| {
            // The forward pass has already accepted this token.
            let row = b.token(tokens, r, rows, bounds)?;
            let to = b.one(Op::WrapMul(row, width))?;
            let from = b.one(Op::WrapMul(r, width))?;
            b.fold(width, None, |b, j, _| {
                let at = b.one(Op::WrapAdd(from, j))?;
                let v = b.get(g, at)?;
                let at = b.one(Op::WrapAdd(to, j))?;
                b.accumulate(adjoint, at, v).map(|()| None)
            })
        })
        .map(drop)
    }

    /// The pull of `softmax` over the visible cells of each row. The hidden
    /// cells receive nothing.
    fn causal_pull(&mut self, frame: &Frame<'_>, pull: &Pull<'_>) -> Result<(), Error> {
        let site = self.sites.arithmetic.unwrap();
        let x = pull.source;
        let g = frame.value(Arg::Adjoint(pull.slot));
        let adjoint = frame.value(Arg::Adjoint(x));
        let output = frame.primal(pull.slot);
        let extents = frame.extents(x);
        let mut buffers = frame.buffers(x);
        buffers.extend(frame.buffers(pull.slot));
        let strides = self.strides(&extents, buffers)?;
        let zero = self.number(Scalar::F32, 0.)?;
        self.causal_rows(&extents, &strides, |b, base, visible| {
            let dot = b.total(visible, Type::F32, zero, |b, i, dot| {
                let at = b.one(Op::WrapAdd(base, i))?;
                let p = b.read(output, at)?;
                let v = b.get(g, at)?;
                let term = b.calc(Math::Mul, p, v, site)?;
                b.calc(Math::Add, dot, term, site)
            })?;
            b.fold(visible, None, |b, i, _| {
                let at = b.one(Op::WrapAdd(base, i))?;
                let v = b.get(g, at)?;
                let p = b.read(output, at)?;
                let difference = b.calc(Math::Sub, v, dot, site)?;
                let value = b.calc(Math::Mul, p, difference, site)?;
                b.accumulate(adjoint, at, value).map(|()| None)
            })
            .map(drop)
        })
    }

    /// Recompute the probabilities of each row, as the reference does.
    fn cross_entropy_pull(
        &mut self,
        frame: &Frame<'_>,
        pull: &Pull<'_>,
        ids: usize,
        scratch: usize,
    ) -> Result<(), Error> {
        let site = self.sites.arithmetic.unwrap();
        let bounds = self.sites.bounds.unwrap();
        let x = pull.source;
        let g = frame.value(Arg::Adjoint(pull.slot));
        let adjoint = frame.value(Arg::Adjoint(x));
        let (input, labels) = (frame.primal(x), frame.primal(ids));
        let extents = frame.extents(x);
        let strides = self.strides(&extents, frame.buffers(x))?;
        self.strides(&extents[..1], frame.buffers(ids).into_iter().chain([g]))?;
        let (width, unit) = (extents[1], strides[1]);
        let row = frame.value(Arg::Scratch(scratch));
        self.exact_len(row, width)?;
        let origin = self.int(0)?;
        let zero = self.number(Scalar::F32, 0.)?;
        let one = self.number(Scalar::F32, 1.)?;
        self.fold(extents[0], None, |b, r, _| {
            let v = b.get(g, r)?;
            // The forward pass has already accepted this label.
            let label = b.token(labels, r, width, bounds)?;
            let base = b.one(Op::WrapMul(r, strides[0]))?;
            b.softmax_lane32(width, (row, origin, unit), |b, i| {
                let at = b.one(Op::WrapAdd(base, i))?;
                b.read(input, at)
            })?;
            b.fold(width, None, |b, i, _| {
                let p = b.get(row, i)?;
                let hit = b.one(Op::Compare(Compare::Eq, i, label))?;
                let target = b.one(Op::Select(hit, one, zero))?;
                let excess = b.calc(Math::Sub, p, target, site)?;
                let value = b.calc(Math::Mul, v, excess, site)?;
                let at = b.one(Op::WrapAdd(base, i))?;
                b.accumulate(adjoint, at, value).map(|()| None)
            })
        })
        .map(drop)
    }

    /// Recompute one probability row per query, as the reference does.
    fn attention_pull(
        &mut self,
        frame: &Frame<'_>,
        pull: &Pull<'_>,
        slots: [usize; 3],
        scratch: usize,
    ) -> Result<(), Error> {
        let site = self.sites.arithmetic.unwrap();
        let g = frame.value(Arg::Adjoint(pull.slot));
        let shape = self.attention_shape(frame, slots, g)?;
        let [weights, slopes] = [scratch, scratch + 1].map(|i| frame.value(Arg::Scratch(i)));
        self.exact_len(weights, shape.keys)?;
        self.exact_len(slopes, shape.keys)?;
        let [da, dk, dv] =
            slots.map(|slot| pull.active(slot).then(|| frame.value(Arg::Adjoint(slot))));
        let scores = da.is_some() || dk.is_some();
        let [query, key] = [slots[0], slots[1]].map(|slot| frame.primal(slot));
        let value = scores.then(|| frame.primal(slots[2]));
        let origin = self.int(0)?;
        let zero = self.number(Scalar::F64, 0.)?;
        self.each(&shape.queries, &[origin; 4], |b, at| {
            let [q, k, v, row] = *at else { unreachable!() };
            b.attention_row(&shape, (query, q), (key, k), weights)?;
            let dot = b.total(shape.keys, Type::F64, zero, |b, j, dot| {
                let p = b.get(weights, j)?;
                let from = b.offset(v, j, shape.width)?;
                let slope = b.total(shape.width, Type::F64, zero, |b, t, slope| {
                    let at = b.one(Op::WrapAdd(row, t))?;
                    let dy = b.get(g, at)?;
                    let at = b.one(Op::WrapAdd(from, t))?;
                    if let Some(adjoint) = dv {
                        let term = b.calc(Math::Mul, p, dy, site)?;
                        b.accumulate(adjoint, at, term)?;
                    }
                    let Some(value) = value else {
                        return Ok(slope);
                    };
                    let u = b.read(value, at)?;
                    let term = b.calc(Math::Mul, dy, u, site)?;
                    b.calc(Math::Add, slope, term, site)
                })?;
                b.put(slopes, j, slope)?;
                let term = b.calc(Math::Mul, slope, p, site)?;
                b.calc(Math::Add, dot, term, site)
            })?;
            if !scores {
                return Ok(());
            }
            b.fold(shape.keys, None, |b, j, _| {
                let p = b.get(weights, j)?;
                let slope = b.get(slopes, j)?;
                let centered = b.calc(Math::Sub, slope, dot, site)?;
                let scaled = b.calc(Math::Mul, p, centered, site)?;
                let ds = b.calc(Math::Div, scaled, shape.scale, site)?;
                let from = b.offset(k, j, shape.depth)?;
                b.fold(shape.depth, None, |b, t, _| {
                    let u = b.one(Op::WrapAdd(q, t))?;
                    let z = b.one(Op::WrapAdd(from, t))?;
                    if let Some(adjoint) = da {
                        let other = b.read(key, z)?;
                        let term = b.calc(Math::Mul, ds, other, site)?;
                        b.accumulate(adjoint, u, term)?;
                    }
                    if let Some(adjoint) = dk {
                        let other = b.read(query, u)?;
                        let term = b.calc(Math::Mul, ds, other, site)?;
                        b.accumulate(adjoint, z, term)?;
                    }
                    Ok(None)
                })
            })
            .map(drop)
        })
    }
}
