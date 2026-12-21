fn compact_positive(xs: &[i64]) -> Vec<i64> {
    #[cfg(target_arch = "x86_64")]
    if xs.len() >= 128 && is_x86_feature_detected!("avx512f") {
        #[target_feature(enable = "avx512f")]
        fn compress(xs: &[i64]) -> Vec<i64> {
            use std::arch::x86_64::*;
            let mut out = Vec::<i64>::with_capacity(xs.len());
            let (rows, tail) = xs.as_chunks::<8>();
            for row in rows {
                let x = unsafe { _mm512_loadu_si512(row.as_ptr().cast()) };
                let mask = _mm512_cmpgt_epi64_mask(x, _mm512_setzero_si512());
                // At least eight free slots remain. Compress stores exactly
                // popcount(mask) contiguous values, preserving input order.
                unsafe {
                    _mm512_mask_compressstoreu_epi64(out.as_mut_ptr().add(out.len()), mask, x);
                    out.set_len(out.len() + mask.count_ones() as usize);
                }
            }
            out.extend(tail.iter().copied().filter(|&x| x > 0));
            out
        }
        return unsafe { compress(xs) };
    }
    xs.iter().copied().filter(|&x| x > 0).collect()
}
