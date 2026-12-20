use super::Window;
use std::mem::size_of;

#[derive(Clone, Copy)]
pub(super) struct Domain {
    min: i64,
    max: i64,
    pub(super) bits: u32,
}

impl Domain {
    pub(super) fn discover(xs: &[i64]) -> Option<Self> {
        let (&first, rest) = xs.split_first()?;
        if u32::try_from(xs.len()).is_err() {
            return None;
        }
        let (min, max) = rest
            .iter()
            .fold((first, first), |(min, max), &x| (min.min(x), max.max(x)));
        let span = u16::try_from(i128::from(max) - i128::from(min)).ok()?;
        Some(Self {
            min,
            max,
            bits: u16::BITS - span.leading_zeros(),
        })
    }

    pub(super) fn pack(self, xs: &[i64]) -> Vec<u16> {
        // discover proved every difference nonnegative and at most u16::MAX.
        xs.iter().map(|&x| (x - self.min) as u16).collect()
    }
}

struct Level {
    words: Vec<u64>,
    prefix: Vec<u32>,
    zeros: usize,
}

impl Level {
    fn rank_one(&self, end: usize) -> usize {
        let (word, bit) = (end / 64, end % 64);
        let mut count = self.prefix[word] as usize;
        if bit != 0 {
            count += (self.words[word] & ((1 << bit) - 1)).count_ones() as usize;
        }
        count
    }

    fn split(&self, w: Window) -> (Window, Window) {
        let first_one = self.rank_one(w.start);
        let last_one = self.rank_one(w.end);
        (
            Window {
                start: w.start - first_one,
                end: w.end - last_one,
            },
            Window {
                start: self.zeros + first_one,
                end: self.zeros + last_one,
            },
        )
    }
}

pub(super) struct Matrix {
    domain: Domain,
    levels: Vec<Level>,
}

impl Matrix {
    pub(super) fn build(domain: Domain, mut codes: Vec<u16>) -> Self {
        let mut levels = Vec::with_capacity(domain.bits as usize);
        let mut scratch = vec![0; codes.len()];
        for bit in (0..domain.bits).rev() {
            let mask = 1 << bit;
            let blocks = codes.len().div_ceil(64);
            let mut words = Vec::with_capacity(blocks);
            let mut prefix = Vec::with_capacity(blocks + 1);
            prefix.push(0);
            let mut ones = 0;
            for chunk in codes.chunks(64) {
                let mut word = 0_u64;
                for (i, &code) in chunk.iter().enumerate() {
                    word |= u64::from(code & mask != 0) << i;
                }
                words.push(word);
                ones += word.count_ones();
                prefix.push(ones);
            }
            let zeros = codes.len() - ones as usize;
            levels.push(Level {
                words,
                prefix,
                zeros,
            });
            if bit != 0 {
                let (mut zero, mut one) = (0, zeros);
                for &code in &codes {
                    if code & mask == 0 {
                        scratch[zero] = code;
                        zero += 1;
                    } else {
                        scratch[one] = code;
                        one += 1;
                    }
                }
                std::mem::swap(&mut codes, &mut scratch);
            }
        }
        Self { domain, levels }
    }

    pub(super) fn quantile(&self, mut window: Window, mut k: usize) -> i64 {
        let mut code = 0;
        for level in &self.levels {
            let (zeros, ones) = level.split(window);
            code <<= 1;
            if k < zeros.len() {
                window = zeros;
            } else {
                k -= zeros.len();
                window = ones;
                code |= 1;
            }
        }
        self.domain.min + code
    }

    // Widen the upper endpoint so a closed interval can include i64::MAX.
    pub(super) fn count(&self, window: Window, lo: i64, hi: i64) -> i64 {
        (self.less_than(window, i128::from(hi) + 1) - self.less_than(window, i128::from(lo))) as i64
    }

    fn less_than(&self, mut window: Window, threshold: i128) -> usize {
        if threshold <= i128::from(self.domain.min) {
            return 0;
        }
        if threshold > i128::from(self.domain.max) {
            return window.len();
        }
        let code = (threshold - i128::from(self.domain.min)) as u16;
        let mut count = 0;
        for (bit, level) in (0..self.domain.bits).rev().zip(&self.levels) {
            let (zeros, ones) = level.split(window);
            if code & (1 << bit) == 0 {
                window = zeros;
            } else {
                count += zeros.len();
                window = ones;
            }
        }
        count
    }

    pub(super) fn storage(&self) -> (usize, usize) {
        let mut bytes = self.levels.capacity() * size_of::<Level>();
        for level in &self.levels {
            bytes += level.words.capacity() * size_of::<u64>();
            bytes += level.prefix.capacity() * size_of::<u32>();
        }
        (
            bytes,
            2 * self.levels.len() + usize::from(!self.levels.is_empty()),
        )
    }
}
