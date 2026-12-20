use super::Shape;
use std::fmt;

// Exact quotients are opaque factors when a later operation forms another
// product. Their own guard has already run by the time that product is used.
fn factors(axis: &str) -> impl Iterator<Item = &str> {
    let separator = if axis.contains('/') { '\0' } else { '*' };
    axis.split(separator)
}

struct Product<'a> {
    constants: Vec<usize>,
    zero: bool,
    symbols: Vec<&'a str>,
}

impl<'a> Product<'a> {
    fn new(axes: impl IntoIterator<Item = &'a str>) -> Self {
        let (mut constants, mut symbols) = (vec![], vec![]);
        for factor in axes.into_iter().flat_map(factors) {
            if let Ok(n) = factor.parse::<usize>() {
                constants.push(n);
            } else {
                symbols.push(factor);
            }
        }
        let zero = constants.contains(&0);
        constants.retain(|&n| n > 1);
        // Combining constants in an inference label is separate from
        // validating each concrete axis or allocation.
        if let Some(value) = constants.iter().try_fold(1usize, |n, &k| n.checked_mul(k))
            && !constants.is_empty()
        {
            constants = vec![value];
        } else {
            constants.sort_unstable();
        }
        symbols.sort_unstable();
        Self {
            constants,
            zero,
            symbols,
        }
    }

    fn constant(&self) -> Option<usize> {
        match self.constants.as_slice() {
            [] => Some(1),
            &[n] => Some(n),
            _ => None,
        }
    }
}

impl fmt::Display for Product<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.zero && self.symbols.is_empty() {
            return f.write_str("0");
        }
        let mut factors = Vec::new();
        if self.zero {
            factors.push("0".to_owned());
        }
        factors.extend(self.constants.iter().map(usize::to_string));
        factors.extend(self.symbols.iter().map(|&s| s.to_owned()));
        if factors.is_empty() {
            return f.write_str("1");
        }
        f.write_str(&factors.join("*"))
    }
}

pub(super) fn product<'a>(axes: impl IntoIterator<Item = &'a str>) -> String {
    Product::new(axes).to_string()
}

pub(super) fn quotient<'a>(
    source: &'a Shape,
    divisor: impl Iterator<Item = &'a str>,
) -> Result<String, String> {
    let mut total = Product::new(source.iter().map(String::as_str));
    let divisor = Product::new(divisor);
    if divisor.zero {
        return Err("ambiguous reshape with zero and _".into());
    }
    if total.zero {
        return Ok("0".into());
    }
    if let (Some(n), Some(k)) = (total.constant(), divisor.constant())
        && n.is_multiple_of(k)
    {
        let mut remaining = total.symbols.clone();
        let cancels = divisor.symbols.iter().all(|factor| {
            remaining.binary_search(factor).is_ok_and(|index| {
                remaining.remove(index);
                true
            })
        });
        if cancels {
            total.constants = (n / k > 1).then_some(n / k).into_iter().collect();
            total.symbols = remaining;
            return Ok(total.to_string());
        }
    }
    if total.symbols.is_empty() && divisor.symbols.is_empty() {
        return Err("reshape requires exact divisibility".into());
    }
    Ok(format!("({total})/({divisor})"))
}

pub(super) struct ReshapeFact {
    equality: String,
    guard: Option<String>,
}

impl ReshapeFact {
    pub fn new(source: &Shape, requested: &Shape, inferred: &Shape) -> Self {
        let total = product(source.iter().map(String::as_str));
        let output = product(inferred.iter().map(String::as_str));
        if let Some(hole) = requested.iter().position(|axis| axis == "_") {
            let divisor = product(
                requested
                    .iter()
                    .filter(|axis| *axis != "_")
                    .map(String::as_str),
            );
            let guard = if total == output {
                divisor
                    .parse::<usize>()
                    .is_err()
                    .then(|| format!("{divisor} ≠ 0"))
            } else {
                Some(format!("{divisor} ≠ 0 and {total} divisible by {divisor}"))
            };
            return Self {
                equality: format!("reshape axis {hole} = {}", inferred[hole]),
                guard,
            };
        }
        Self {
            equality: format!("reshape {total} = {output}"),
            guard: (total != output).then(|| "check element count".to_owned()),
        }
    }
}

impl fmt::Display for ReshapeFact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.equality)?;
        if let Some(guard) = &self.guard {
            write!(f, "; guard: {guard}")?;
        }
        Ok(())
    }
}
