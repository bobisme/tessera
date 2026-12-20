//! Versioned deterministic sampling for numerical simulations.

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
enum Generator {
    #[serde(rename = "philox4x32-10/1")]
    PhiloxV1,
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Label {
    Int(i64),
    Text(String),
}

/// A reusable numerical key. JSON retains the version, seed and typed path.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    generator: Generator,
    seed: u64,
    path: Vec<Label>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(tag = "version", deny_unknown_fields)]
pub enum Distribution {
    /// Uniform over the half-open interval `[lower, upper)`.
    #[serde(rename = "uniform-i64/1")]
    UniformI64 { lower: i64, upper: i64 },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    SplitCount,
    EmptyRange,
    ShapeOverflow,
    CoordinateRank {
        expected: usize,
        actual: usize,
    },
    CoordinateBounds {
        axis: usize,
        index: u64,
        extent: u64,
    },
    RetryExhausted {
        index: u64,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SplitCount => f.write_str("split count exceeds the nonnegative Int label space"),
            Self::EmptyRange => f.write_str("uniform-i64 needs lower < upper"),
            Self::ShapeOverflow => f.write_str("shape element count exceeds u64"),
            Self::CoordinateRank { expected, actual } => {
                write!(f, "coordinate has rank {actual}, expected {expected}")
            }
            Self::CoordinateBounds {
                axis,
                index,
                extent,
            } => {
                write!(
                    f,
                    "coordinate {index} is outside axis {axis} of extent {extent}"
                )
            }
            Self::RetryExhausted { index } => {
                write!(f, "random retry limit exhausted at element {index}")
            }
        }
    }
}

impl std::error::Error for Error {}

impl Key {
    pub fn new(seed: u64) -> Self {
        Self {
            generator: Generator::PhiloxV1,
            seed,
            path: Vec::new(),
        }
    }

    pub fn derive(&self, label: Label) -> Self {
        let mut key = self.clone();
        key.path.push(label);
        key
    }

    /// Enumerate integer children without allocating the collection.
    pub fn split(&self, count: u64) -> Result<impl Iterator<Item = Self> + '_, Error> {
        if count > i64::MAX as u64 + 1 {
            return Err(Error::SplitCount);
        }
        Ok((0..count).map(|index| self.derive(Label::Int(index as i64))))
    }

    pub fn prepare(&self, distribution: Distribution) -> Result<Draw, Error> {
        let Distribution::UniformI64 { lower, upper } = distribution;
        if lower >= upper {
            return Err(Error::EmptyRange);
        }
        let mut hash = match self.generator {
            Generator::PhiloxV1 => self.philox_v1_path(),
        };
        hash.update(b"uniform-i64/1\0");
        hash.update(&lower.to_le_bytes());
        hash.update(&upper.to_le_bytes());
        let stream = hash.finalize();
        let (chunks, _) = stream.as_bytes().as_chunks::<4>();
        let mut words = [0; 3];
        for (word, &bytes) in words.iter_mut().zip(chunks) {
            *word = u32::from_le_bytes(bytes);
        }
        let width = upper.abs_diff(lower);
        Ok(Draw {
            stream: words,
            lower,
            width,
            threshold: ((1u128 << 64) % u128::from(width)) as u64,
        })
    }

    fn philox_v1_path(&self) -> blake3::Hasher {
        let mut hash = blake3::Hasher::new();
        hash.update(b"tessera.random/philox4x32-10/1\0");
        hash.update(&self.seed.to_le_bytes());
        hash.update(&(self.path.len() as u64).to_le_bytes());
        for label in &self.path {
            match label {
                Label::Int(value) => {
                    hash.update(&[0]);
                    hash.update(&value.to_le_bytes());
                }
                Label::Text(text) => {
                    hash.update(&[1]);
                    hash.update(&(text.len() as u64).to_le_bytes());
                    hash.update(text.as_bytes());
                }
            }
        }
        hash
    }
}

/// The number of row-major elements. `[]` is a scalar; any zero extent is empty.
pub fn element_count(shape: &[u64]) -> Result<u64, Error> {
    if shape.contains(&0) {
        return Ok(0);
    }
    shape.iter().try_fold(1u64, |count, &extent| {
        count.checked_mul(extent).ok_or(Error::ShapeOverflow)
    })
}

/// Resolve a zero-based coordinate in a shape with a representable element count.
pub fn row_major_index(shape: &[u64], coordinate: &[u64]) -> Result<u64, Error> {
    if shape.len() != coordinate.len() {
        return Err(Error::CoordinateRank {
            expected: shape.len(),
            actual: coordinate.len(),
        });
    }
    element_count(shape)?;
    for (axis, (&index, &extent)) in coordinate.iter().zip(shape).enumerate() {
        if index >= extent {
            return Err(Error::CoordinateBounds {
                axis,
                index,
                extent,
            });
        }
    }
    // The count fits, and all coordinates are in bounds.
    Ok(shape
        .iter()
        .zip(coordinate)
        .fold(0, |flat, (extent, index)| flat * extent + index))
}

/// A prepared key and distribution. Sampling never changes either.
#[derive(Debug)]
pub struct Draw {
    stream: [u32; 3],
    lower: i64,
    width: u64,
    threshold: u64,
}

/// The number of attempts per element in `uniform-i64/1`.
pub const RETRY_LIMIT: u32 = 256;

impl Draw {
    pub fn at(&self, index: u64) -> Result<i64, Error> {
        self.sample(index, |retry| {
            let counter = [index as u32, (index >> 32) as u32, retry, self.stream[2]];
            let output = philox(counter, [self.stream[0], self.stream[1]]);
            u64::from(output[0]) | (u64::from(output[1]) << 32)
        })
    }

    fn sample(&self, index: u64, candidate: impl Fn(u32) -> u64) -> Result<i64, Error> {
        for retry in 0..RETRY_LIMIT {
            let word = candidate(retry);
            if word >= self.threshold {
                // With rejection, the accepted interval has a whole number of
                // residue cycles. The final value is in [lower, upper).
                return Ok((i128::from(self.lower) + i128::from(word % self.width)) as i64);
            }
        }
        Err(Error::RetryExhausted { index })
    }
}

fn philox(mut counter: [u32; 4], mut key: [u32; 2]) -> [u32; 4] {
    for _ in 0..10 {
        let left = u64::from(counter[0]) * 0xd251_1f53;
        let right = u64::from(counter[2]) * 0xcd9e_8d57;
        counter = [
            (right >> 32) as u32 ^ counter[1] ^ key[0],
            right as u32,
            (left >> 32) as u32 ^ counter[3] ^ key[1],
            left as u32,
        ];
        // Only the reference PRNG's internal round key uses modular arithmetic.
        key[0] = key[0].wrapping_add(0x9e37_79b9);
        key[1] = key[1].wrapping_add(0xbb67_ae85);
    }
    counter
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random123_philox4x32_ten_round_vectors() {
        // DEShawResearch/random123, tests/kat_vectors (philox4x32 10).
        assert_eq!(
            philox([0; 4], [0; 2]),
            [0x6627_e8d5, 0xe169_c58d, 0xbc57_ac4c, 0x9b00_dbd8]
        );
        assert_eq!(
            philox([u32::MAX; 4], [u32::MAX; 2]),
            [0x408f_276d, 0x41c8_3b0e, 0xa20b_c7c6, 0x6d54_51fd]
        );
        assert_eq!(
            philox(
                [0x243f_6a88, 0x85a3_08d3, 0x1319_8a2e, 0x0370_7344],
                [0xa409_3822, 0x299f_31d0]
            ),
            [0xd16c_fe09, 0x94fd_cceb, 0x5001_e420, 0x2412_6ea1]
        );
    }

    #[test]
    fn rejection_reaches_last_retry_but_cannot_wrap() {
        let draw = Key::new(0)
            .prepare(Distribution::UniformI64 {
                lower: -2,
                upper: 1,
            })
            .unwrap();
        assert_eq!(draw.threshold, 1);
        let attempts = std::cell::Cell::new(0);
        let last = draw.sample(u64::MAX, |retry| {
            assert_eq!(retry, attempts.get());
            attempts.set(retry + 1);
            if retry == RETRY_LIMIT - 1 {
                u64::MAX
            } else {
                0
            }
        });
        assert_eq!(last, Ok(-2));
        assert_eq!(attempts.get(), RETRY_LIMIT);
        attempts.set(0);
        assert_eq!(
            draw.sample(u64::MAX, |retry| {
                assert_eq!(retry, attempts.get());
                attempts.set(retry + 1);
                0
            }),
            Err(Error::RetryExhausted { index: u64::MAX }),
        );
        assert_eq!(attempts.get(), RETRY_LIMIT);
    }
}
