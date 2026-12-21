use super::{ArrayOp, Plan, Shape};
use crate::composite::trial::{Ir, Math, V};
use std::collections::BTreeMap;

impl Plan {
    pub(in crate::composite) fn trial(
        &self,
        b: &mut Ir,
        dims: &BTreeMap<String, usize>,
    ) -> Result<(), String> {
        if self.structured
            || self.outputs.len() != 1
            || self.outputs[0].1 != self.steps.len()
            || self.inputs.iter().any(|v| v.single || v.range.is_some())
            || self.guards.values().any(|gs| !gs.is_empty())
        {
            return Err("trial needs one terminal result, Int or F64, no dynamic guards".into());
        }
        let resolve = |s: &Shape| -> Result<Vec<usize>, String> {
            s.iter()
                .map(|k| {
                    k.parse::<usize>()
                        .ok()
                        .or_else(|| dims.get(k).copied())
                        .filter(|&n| n <= crate::array_view::LIMIT)
                        .ok_or_else(|| format!("missing or invalid dimension: {k}"))
                })
                .collect()
        };
        if dims
            .keys()
            .any(|k| k.parse::<usize>().is_ok() || !self.inputs.iter().any(|x| x.shape.contains(k)))
        {
            return Err("unused dimension".into());
        }
        let shapes = self
            .slots
            .iter()
            .map(resolve)
            .collect::<Result<Vec<_>, _>>()?;
        for s in &shapes {
            super::checked_volume(s)?;
        }
        let mut offsets = vec![];
        for input in &self.inputs {
            offsets.push(b.inputs);
            b.inputs += super::checked_volume(&resolve(&input.shape)?)?;
            if b.inputs > crate::array_view::LIMIT {
                return Err("input too large".into());
            }
        }
        b.real = self.inputs[0].real;
        let zero = if b.real { b.real(0.) } else { b.int(0) };
        let first = b.int(0);
        let mut sites = vec![];
        let mut mat = None;
        let mut reduction = false;
        for (id, s) in self.steps.iter().enumerate() {
            let name = match s.op {
                ArrayOp::Argument(_) => "input",
                ArrayOp::Literal(_) | ArrayOp::IntLiteral(_) => "literal",
                ArrayOp::Binary("+" | "-" | "*", rhs)
                    if mat.is_none()
                        && !shapes[id + 1].is_empty()
                        && [s.src, rhs]
                            .iter()
                            .all(|&i| shapes[i].is_empty() || shapes[i] == shapes[id + 1]) =>
                {
                    "elementwise"
                }
                ArrayOp::Sum if id + 1 == self.steps.len() => {
                    reduction = true;
                    "sum"
                }
                ArrayOp::Matmul(rhs)
                    if mat.is_none()
                        && shapes[s.src].len() == 2
                        && shapes[rhs].len() == 2
                        && shapes[s.src][1] == shapes[rhs][0]
                        && self.steps[..id]
                            .iter()
                            .all(|x| matches!(x.op, ArrayOp::Argument(_))) =>
                {
                    mat = Some((id + 1, s.src, rhs));
                    "matmul"
                }
                _ => return Err(format!("unsupported trial array step: {:?}", s.op)),
            };
            sites.push(b.site(s.line, name));
        }
        let result = self.steps.len();
        let data = if reduction {
            self.steps.last().unwrap().src
        } else {
            result
        };
        let shape = &shapes[data];
        if shape.is_empty() || shape.len() > 2 {
            return Err("need a vector or matrix".into());
        }
        let n = super::checked_volume(shape)?;
        b.shape = shapes[result].clone();
        let load = |ir: &mut Ir, arg: usize, i: V| {
            let base = ir.int(offsets[arg] as i64);
            let pos = if self.inputs[arg].shape.is_empty() {
                base
            } else {
                ir.index(Math::Add, base, i)
            };
            ir.load(pos)
        };
        let finish = |ir: &mut Ir, index: V, acc: V, x: V| {
            if reduction {
                ir.checked(Math::Add, acc, x, sites[result - 1], index)
            } else {
                ir.store(index, x);
                acc
            }
        };
        let total = if let Some((id, a, c)) = mat {
            if id != data {
                return Err("expected terminal matmul or its sum".into());
            }
            let arg = |slot: usize| {
                if slot == 0 {
                    0
                } else if let ArrayOp::Argument(i) = self.steps[slot - 1].op {
                    i
                } else {
                    unreachable!()
                }
            };
            let (m, k, n) = (shape[0], shapes[a][1], shape[1]);
            let width = b.int(n as i64);
            let depth = b.int(k as i64);
            b.fold(m, zero, |ir, row, acc| {
                let left = ir.index(Math::Mul, row, depth);
                let out = ir.index(Math::Mul, row, width);
                ir.fold(n, acc, |ir, col, acc| {
                    let at = ir.index(Math::Add, out, col);
                    let value = ir.fold(k, zero, |ir, t, dot| {
                        let x = ir.index(Math::Add, left, t);
                        let y = ir.index(Math::Mul, t, width);
                        let y = ir.index(Math::Add, y, col);
                        let x = load(ir, arg(a), x);
                        let y = load(ir, arg(c), y);
                        let product = ir.checked(Math::Mul, x, y, sites[id - 1], at);
                        ir.checked(Math::Add, dot, product, sites[id - 1], at)
                    });
                    finish(ir, at, acc, value)
                })
            })
        } else {
            if shapes[0] != *shape
                || self
                    .steps
                    .iter()
                    .enumerate()
                    .any(|(i, _)| !shapes[i + 1].is_empty() && shapes[i + 1] != *shape)
            {
                return Err("trial requires identical array shapes".into());
            }
            b.fold(n, zero, |ir, i, acc| {
                let mut values = vec![load(ir, 0, i)];
                for (j, s) in self.steps.iter().enumerate() {
                    let v = match s.op {
                        ArrayOp::Argument(arg) => load(ir, arg, i),
                        ArrayOp::Literal(x) => ir.real(x),
                        ArrayOp::IntLiteral(x) => {
                            if ir.real {
                                ir.real(x as f64)
                            } else {
                                ir.int(x)
                            }
                        }
                        ArrayOp::Binary(op, rhs) => {
                            let m = match op {
                                "+" => Math::Add,
                                "-" => Math::Sub,
                                _ => Math::Mul,
                            };
                            ir.checked(m, values[s.src], values[rhs], sites[j], i)
                        }
                        ArrayOp::Sum => break,
                        _ => unreachable!(),
                    };
                    values.push(v);
                }
                finish(ir, i, acc, values[data])
            })
        };
        if reduction {
            b.store(first, total)
        }
        Ok(())
    }
}
