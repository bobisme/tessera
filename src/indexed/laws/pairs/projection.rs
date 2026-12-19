//! Filter candidate pairs without changing their order or acceptance test.
use super::*;

const P: u32 = 257;
pub(super) type Row = [u32; PROBES.len()];
const INVERSE: [u32; P as usize] = {
    let mut table = [0; P as usize];
    table[1] = 1;
    let mut i = 2;
    while i < P {
        table[i as usize] = P - (P / i) * table[(P % i) as usize] % P;
        i += 1;
    }
    table
};

pub(super) fn reduce(s: &Signature) -> Row {
    s.map(|v| v.rem_euclid(P.into()) as u32)
}

// Remove the component along y by zeroing coordinate k. If u*a+v*b=y
// over the integers, the projected vectors satisfy u*A+v*B=0 mod P.
// Since y is nonzero mod P, at least one multiplier survives. Thus two
// nonzero projections must have the same normalized direction. A zero
// projection can pair with anything, even when one multiplier vanishes.
fn direction(row: &Row, y: &Row, k: usize) -> u64 {
    let mut projected = [0; PROBES.len()];
    for i in 0..row.len() {
        projected[i] = (row[i] * y[k] + (P - row[k]) * y[i]) % P;
    }
    let Some(first) = projected.iter().find(|&&v| v != 0) else {
        return 0;
    };
    let inverse = INVERSE[*first as usize];
    projected
        .iter()
        .fold(0, |key, &x| (key << 9) | u64::from((x * inverse) % P))
}

impl LawPairs<'_> {
    pub(super) fn projected(&self, target: &Signature) -> Option<Parts> {
        let y = reduce(target);
        let Some(k) = y.iter().position(|&v| v != 0) else {
            return self.exhaustive(target);
        };
        // Each chain keeps insertion order. Hash collisions merely invoke
        // more exact checks. Merge the wildcard chain by original index.
        let n = self.residues.len();
        let size = (2 * n).next_power_of_two();
        let wildcard = size;
        let mut chains = vec![(n, n); size + 1];
        let mut next = vec![n; n];
        for (j, row) in self.residues.iter().enumerate() {
            let key = direction(row, &y, k);
            let slot = if key == 0 {
                wildcard
            } else {
                (key.wrapping_mul(0x9e3779b97f4a7c15) >> (64 - size.ilog2())) as usize
            };
            let mut a = chains[slot].0;
            let mut b = chains[wildcard].0;
            let mut i = if slot == wildcard { 0 } else { a.min(b) };
            while i < j {
                if let Some((u, v)) = solve(&self.entries[i].1, &self.entries[j].1, target) {
                    return Some([(u, i), (v, j)]);
                }
                if slot == wildcard {
                    i += 1;
                } else {
                    if i == a {
                        a = next[i];
                    } else {
                        b = next[i];
                    }
                    i = a.min(b);
                }
            }
            let (head, tail) = &mut chains[slot];
            if *tail == n {
                *head = j;
            } else {
                next[*tail] = j;
            }
            *tail = j;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_keeps_first_exact_match() {
        for v in 1..P {
            assert_eq!(v * INVERSE[v as usize] % P, 1);
        }
        let book = LawBook::load(include_str!("../../../../performance/laws/book.json")).unwrap();
        let index = book.pairs();
        let mut seed = 42u64;
        let mut draw = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            seed >> 32
        };
        for iter in 0..512 {
            let a = index.entries[draw() as usize % index.patterns()].1;
            let b = index.entries[draw() as usize % index.patterns()].1;
            let (u, v) = match iter % 8 {
                0 => (257, 1),
                1 => (1, -257),
                2 => (257, 514),
                3 => (0, 0),
                _ => (draw() as i128 % 17 - 8, draw() as i128 % 19 - 9),
            };
            let mut target = std::array::from_fn(|k| a[k] * u + b[k] * v);
            if iter % 8 == 4 {
                target[0] += 1;
            }
            assert_eq!(
                index.projected(&target),
                index.exhaustive(&target),
                "query {iter}"
            );
        }
    }

    #[test]
    fn degenerate_and_colliding_signatures() {
        let book = LawBook::default();
        let a = [1, 0, 0, 0, 0, 0];
        let b = [0, 1, 0, 0, 0, 0];
        let mut index = book.pairs();
        assert_eq!(index.projected(&a), None);
        for sig in [[0; 6], [257; 6], a, a, b, b, [i128::MAX; 6]] {
            index.entries.push((
                Conjecture {
                    terms: Terms::new(),
                },
                sig,
            ));
            index.residues.push(reduce(&sig));
        }
        for y in [
            [1, 1, 0, 0, 0, 0],
            [257, 1, 0, 0, 0, 0],
            [1, 257, 0, 0, 0, 0],
            [i64::MIN as i128; 6],
        ] {
            assert_eq!(index.projected(&y), index.exhaustive(&y));
        }
        assert_eq!(index.projected(&[1, 1, 0, 0, 0, 0]), Some([(1, 2), (1, 4)]));
    }
}
