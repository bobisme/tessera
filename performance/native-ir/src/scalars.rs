use super::{Binary, Kind, Plan, Scalar, ScalarOp, TextOp};
use crate::composite::trial::{Cmp, Ir, Math, V};
use std::ops::Range;

impl Plan {
    pub(in crate::composite) fn trial(&self, b: &mut Ir) -> Result<(), String> {
        if self.structured
            || self.outputs.len() != 1
            || !matches!(self.output_kinds.as_slice(), [Kind::Int(None)])
        {
            return Err("trial scalar entry requires a single Int result".into());
        }
        b.text = matches!(self.inputs.as_slice(), [Kind::String]);
        if !b.text && !self.inputs.iter().all(|v| matches!(v, Kind::Int(None))) {
            return Err("expected plain Int inputs or one String".into());
        }
        b.inputs = self.inputs.len();
        let mut values = vec![None; self.slots.len()];
        if b.inputs > 0 && !b.text {
            let zero = b.int(0);
            values[0] = Some(b.load(zero));
        }
        let v = self.region(b, &mut values, 0..self.steps.len(), self.outputs[0].1)?;
        let zero = b.int(0);
        b.store(zero, v);
        Ok(())
    }
    fn region(
        &self,
        b: &mut Ir,
        values: &mut [Option<V>],
        steps: Range<usize>,
        result: usize,
    ) -> Result<V, String> {
        let get =
            |v: &[Option<V>], k: usize| v[k].ok_or_else(|| format!("unsupported trial value %{k}"));
        for i in self.block_steps(steps) {
            let s = &self.steps[i];
            let value = match &s.op {
                ScalarOp::Argument(j) if !b.text => {
                    let idx = b.int(*j as i64);
                    b.load(idx)
                }
                ScalarOp::Constant(Scalar::Int(x), _)
                    if matches!(self.slots[i + 1], Kind::Int(_)) =>
                {
                    b.int(*x)
                }
                ScalarOp::Text(TextOp::Length, _) if b.text && s.src == 0 => b.runes(),
                ScalarOp::Binary(op, right)
                    if matches!(self.slots[s.src], Kind::Int(_))
                        && matches!(self.slots[*right], Kind::Int(_)) =>
                {
                    let x = get(values, s.src)?;
                    let y = get(values, *right)?;
                    match op {
                        Binary::Add | Binary::Sub | Binary::Mul => {
                            let m = match op {
                                Binary::Add => Math::Add,
                                Binary::Sub => Math::Sub,
                                _ => Math::Mul,
                            };
                            let site = b.site(s.line, "integer");
                            let at = b.int(0);
                            b.checked(m, x, y, site, at)
                        }
                        _ => b.cmp(
                            match op {
                                Binary::Equal => Cmp::Eq,
                                Binary::Unequal => Cmp::Ne,
                                Binary::Less => Cmp::Lt,
                                Binary::LessEqual => Cmp::Le,
                                Binary::Greater => Cmp::Gt,
                                Binary::GreaterEqual => Cmp::Ge,
                                _ => return Err("unsupported scalar operator".into()),
                            },
                            x,
                            y,
                        ),
                    }
                }
                ScalarOp::Select { arms, lazy: true } => {
                    let cond = get(values, s.src)?;
                    b.branch(cond, |ir, j| {
                        self.region(
                            ir,
                            &mut values.to_vec(),
                            arms[j].steps.clone(),
                            arms[j].result,
                        )
                    })?
                }
                _ => return Err(format!("unsupported trial scalar step: {:?}", s.op)),
            };
            values[i + 1] = Some(value);
        }
        get(values, result)
    }
}
