use super::{
    Plan,
    plan::{adjust, magnitude},
};

/// A fixed-length editable input. Only the plan creates valid summary state.
pub struct Live<'p, 'a> {
    plan: &'p Plan<'a>,
    xs: Vec<i64>,
    state: Option<Summary>,
}

struct Summary {
    bound: u128,
    sums: Vec<i64>,
}

impl<'a> Plan<'a> {
    fn summary(&self, xs: &[i64]) -> Option<Summary> {
        let bound = magnitude(xs);
        self.safe(xs.len(), bound).then(|| Summary {
            bound,
            sums: self.build(xs),
        })
    }
    pub fn live(&self, xs: Vec<i64>) -> Live<'_, 'a> {
        Live {
            state: self.summary(&xs),
            xs,
            plan: self,
        }
    }
    /// Window order is observable on overflow: replay a failed guard on
    /// the original slice, never on a rotated ring buffer.
    pub fn windows(&self, xs: &[i64], width: usize) -> Result<Vec<Vec<i64>>, String> {
        if width == 0 {
            return Err("window width must be positive".into());
        }
        let mut state = None;
        let mut out = vec![];
        for (i, window) in xs.windows(width).enumerate() {
            if i == 0 || !self.shift(&mut state, width, xs[i - 1], window[width - 1]) {
                state = self.summary(window);
            }
            out.push(match &state {
                Some(s) => self.finish(&s.sums),
                None => self
                    .program
                    .reference(window)
                    .map_err(|e| format!("window {i}: {e}"))?,
            });
        }
        Ok(out)
    }
    fn shift(&self, state: &mut Option<Summary>, n: usize, old: i64, new: i64) -> bool {
        let Some(s) = state else { return false };
        let bound = s.bound.max(new.unsigned_abs() as u128);
        if !self.safe(n, bound) {
            return false;
        }
        adjust(&mut s.sums, old, -1);
        adjust(&mut s.sums, new, 1);
        s.bound = bound;
        true
    }
}

impl Live<'_, '_> {
    pub fn values(&self) -> Result<Vec<i64>, String> {
        match &self.state {
            Some(s) => Ok(self.plan.finish(&s.sums)),
            None => self.plan.program.reference(&self.xs),
        }
    }
    /// On failure the input and any prior summary remain unchanged.
    pub fn replace(&mut self, index: usize, new: i64) -> Result<Vec<i64>, String> {
        let old = *self.xs.get(index).ok_or("edit index out of bounds")?;
        self.xs[index] = new;
        if self.plan.shift(&mut self.state, self.xs.len(), old, new) {
            return self.values();
        }
        let candidate = self.plan.summary(&self.xs);
        let result = match &candidate {
            Some(s) => Ok(self.plan.finish(&s.sums)),
            None => self.plan.program.reference(&self.xs),
        };
        if result.is_ok() {
            self.state = candidate
        } else {
            self.xs[index] = old
        }
        result
    }
}
