// Embedded in standalone Rust. All moments are speculative until the caller
// checks the original expression's bound. Positive keys reserve zero as padding.
#[derive(Default)]
struct Stats {
    s: [i64; 3],
    top: [i64; 3],
}
impl Stats {
    fn insert<const K: usize>(&mut self, mut x: i64) {
        for y in &mut self.top[..K] {
            (*y, x) = ((*y).max(x), (*y).min(x));
        }
    }
    fn add<const K: usize>(&mut self, x: i64) {
        if x > 0 {
            self.s[0] += 1;
            self.s[1] = self.s[1].wrapping_add(x);
            self.s[2] = self.s[2].wrapping_add(x.wrapping_mul(x));
            if x > self.top[K - 1] {
                self.insert::<K>(x);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512dq")]
unsafe fn lanes<const K: usize, const PACK: bool, const NARROW: bool>(
    xs: &[i64],
    buf: &mut Vec<i64>,
) -> Stats {
    use std::arch::x86_64::*;
    let zero = _mm512_setzero_si512();
    let mut top = [zero; 3];
    let (mut sum, mut sq) = (zero, zero);
    let mut n = 0usize;
    if PACK {
        buf.clear();
        buf.reserve(xs.len());
    }
    let mut chunks = xs.chunks_exact(8);
    for chunk in &mut chunks {
        // The chunk contains eight complete, possibly unaligned i64s.
        let raw = unsafe { _mm512_loadu_si512(chunk.as_ptr().cast()) };
        let mask = _mm512_cmpgt_epi64_mask(raw, zero);
        if PACK {
            // n <= processed elements. At least eight reserved slots remain.
            unsafe { _mm512_mask_compressstoreu_epi64(buf.as_mut_ptr().add(n), mask, raw) };
        }
        n += mask.count_ones() as usize;
        let mut x = _mm512_max_epi64(raw, zero);
        sum = _mm512_add_epi64(sum, x);
        let square = if NARROW {
            _mm512_mul_epi32(x, x)
        } else {
            _mm512_mullo_epi64(x, x)
        };
        sq = _mm512_add_epi64(sq, square);
        for y in &mut top[..K] {
            (*y, x) = (_mm512_max_epi64(*y, x), _mm512_min_epi64(*y, x));
        }
    }
    // Compress stores initialized exactly the first n slots, in source order.
    if PACK {
        unsafe { buf.set_len(n) }
    }
    let mut out = Stats {
        s: [
            n as i64,
            _mm512_reduce_add_epi64(sum),
            _mm512_reduce_add_epi64(sq),
        ],
        ..Stats::default()
    };
    for lane in &top[..K] {
        // Both types represent 512 bits; every i64 bit pattern is valid.
        for x in unsafe { std::mem::transmute::<__m512i, [i64; 8]>(*lane) } {
            out.insert::<K>(x);
        }
    }
    for &x in chunks.remainder() {
        out.add::<K>(x);
        if PACK && x > 0 {
            buf.push(x);
        }
    }
    out
}

fn scan<const K: usize, const MODE: u8>(xs: &[i64], buf: &mut Vec<i64>) -> Option<Stats> {
    #[cfg(target_arch = "x86_64")]
    if MODE != 0 && is_x86_feature_detected!("avx512f") && is_x86_feature_detected!("avx512dq") {
        // CPU features checked above. Mode 2 uses signed low halves for
        // multiplication only; the maximum always uses the complete key.
        let out = unsafe {
            match MODE {
                1 => lanes::<K, false, false>(xs, buf),
                2 => lanes::<K, true, true>(xs, buf),
                _ => lanes::<K, true, false>(xs, buf),
            }
        };
        return (MODE != 2 || out.top[0] <= i32::MAX as i64).then_some(out);
    }
    let mut out = Stats::default();
    for &x in xs {
        out.add::<K>(x);
    }
    Some(out)
}

fn centered(xs: &[i64], buf: &[i64], mean: f64) -> f64 {
    let square = |x: i64| {
        let d = x as f64 - mean;
        d * d
    };
    if buf.is_empty() {
        xs.iter().copied().filter(|&x| x > 0).map(square).sum()
    } else {
        buf.iter().copied().map(square).sum()
    }
}
