use super::*;

impl LawBook {
    /// Exponent translation and dilation preserve equality of total
    /// degrees. Count distinct stored shapes, not training repetitions.
    pub fn homogeneous_support(&self) -> (usize, usize) {
        let hits = self
            .0
            .iter()
            .filter(|shape| {
                let (a, b, _) = shape[0];
                shape.iter().all(|(i, j, _)| i + j == a + b)
            })
            .count();
        (hits, self.0.len())
    }
    pub(super) fn prefers_homogeneous(&self) -> bool {
        let (hits, n) = self.homogeneous_support();
        hits >= 2 && hits * 2 > n
    }
}

impl<F: FnMut(&[i64]) -> Result<i64, String>> Observations<F> {
    pub(super) fn homogeneous(&mut self) -> Result<Option<(usize, Conjecture)>, String> {
        // Reserve validation calls even if interpolation later fails.
        for &xs in PROBES {
            self.get(xs)?;
        }
        let mut degree = None;
        for t in 2..=5 {
            if self.cache.len() + 2 > self.budget {
                return Ok(None);
            }
            let a = self.get(&[1, t])?;
            if a != 0 {
                let b = self.get(&[2, 2 * t])?;
                degree = (1..=DEGREE).find(|&d| a * (1 << d) == b);
                break;
            }
        }
        let Some(d) = degree else {
            return Ok(None);
        };
        let missing = (2..=d / 2)
            .filter(|&t| !self.cache.contains_key(&[1, t as i64][..]))
            .count();
        if self.cache.len() + missing + 1 > self.budget {
            return Ok(None);
        }
        let one = self.get(&[1])?;
        let mut values = Vec::new();
        for t in 0..=d / 2 {
            let cross = match t {
                0 => self.get(&[0, 1])? - one,
                1 => 2 * one,
                _ => self.get(&[1, t as i64])? - (1 + (t as i128).pow(d as u32)) * one,
            };
            values.push(cross);
        }
        let Some(law) = recover(d, &values) else {
            return Ok(None);
        };
        // Validate against every query, including the scaling experiment.
        for (xs, &actual) in &self.cache {
            if !PROBES.contains(&xs.as_slice()) && law.predict(xs) != Some(actual as i128) {
                return Ok(None);
            }
        }
        Ok(Some((d, law)))
    }
}

// H(x,y)=F([x,y])-F([x])-F([y]) is symmetric. For homogeneous
// degree d, P(t)=H(1,t) has palindromic coefficients. The cardinal
// polynomial at i contains (t-j)(1-jt) for every j≠i, and also (1+t)
// for odd d. Thus only floor(d/2)+1 values are needed. Scale each
// basis polynomial by its value at i and accumulate exact fractions.
fn recover(d: usize, values: &[i128]) -> Option<Conjecture> {
    let mut nums = [0i128; DEGREE + 1];
    let mut den = 1i128;
    for (i, &value) in values.iter().enumerate() {
        let mut poly = [0i128; DEGREE + 1];
        poly[0] = 1;
        let mut mul = |a: i128, b: i128| {
            for k in (1..=d).rev() {
                poly[k] = a * poly[k] + b * poly[k - 1];
            }
            poly[0] *= a;
        };
        if d % 2 == 1 {
            mul(1, 1);
        }
        for j in 0..values.len() {
            if i != j {
                mul(-(j as i128), 1);
                mul(1, -(j as i128));
            }
        }
        let divisor = poly.iter().rev().fold(0i128, |v, c| v * i as i128 + c);
        let (mut a, mut b) = (den, divisor.abs());
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let lcm = den.checked_mul(divisor.abs() / a)?;
        for k in 0..=d / 2 {
            let term = value.checked_mul(poly[k])?.checked_mul(lcm / divisor)?;
            nums[k] = nums[k].checked_mul(lcm / den)?.checked_add(term)?;
        }
        den = lcm;
    }
    let mut terms = Terms::new();
    for (i, &n) in nums.iter().enumerate().take(d / 2 + 1) {
        let divisor = if 2 * i == d { 2 * den } else { den };
        if n % divisor != 0 {
            return None;
        }
        if n != 0 {
            terms.insert((i, d - i), i64::try_from(n / divisor).ok()?);
        }
    }
    Some(Conjecture { terms })
}
