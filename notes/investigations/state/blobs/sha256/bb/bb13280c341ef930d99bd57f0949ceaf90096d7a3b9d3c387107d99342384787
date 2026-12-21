// Mechanism probe for a precompiled helper before the ordered private SSA entry.
// Only dense immutable Int input is admitted. No effectful or floating caller.
use std::{hint::black_box, io::BufRead, time::Instant};
type Reply = Result<i64, usize>;
type Entry = unsafe extern "C" fn(*const u64, *mut u64, *mut u64) -> u32;

unsafe extern "C" {
    fn cranelift_entry(args: *const u64, results: *mut u64, failure: *mut u64) -> u32;
    fn llvm_entry(args: *const u64, results: *mut u64, failure: *mut u64) -> u32;
}

#[inline(never)]
fn ordered(entry: Entry, input: &[i64]) -> Reply {
    let args = [input.as_ptr() as u64, input.len() as u64];
    let mut result = 0;
    let mut failure = [0; 3];
    // The two imported entry points are compiled from the same sum-int.tes.
    match unsafe { entry(args.as_ptr(), &mut result, failure.as_mut_ptr()) } {
        0 => Ok(result as i64),
        1 if failure[1] == 1 => Err(failure[2] as usize),
        _ => panic!("invalid private status"),
    }
}

#[inline(never)]
#[target_feature(enable = "sse2")]
fn guarded(entry: Entry, xs: &[i64]) -> Reply {
    // At most 2^32 terms in [-2^30, 2^30) bound every prefix and
    // reassociated partial by 2^62. Invalid chunks never publish a value.
    if xs.len() < 32 || xs.len() > 1usize << 32 {
        return ordered(entry, xs);
    }
    use std::arch::x86_64::*;
    // SSE2 is mandatory on the x86-64 v1 target.
    let mut sum = [_mm_setzero_si128(); 4];
    let bias = _mm_set1_epi64x(1 << 30);
    let mut blocks = xs.chunks_exact(32);
    for block in &mut blocks {
        let mut high = [_mm_setzero_si128(); 4];
        for eight in block.chunks_exact(8) {
            for j in 0..4 {
                // Exactly two adjacent i64 values at offsets 0,2,4,6.
                let x = unsafe { _mm_loadu_si128(eight[2*j..].as_ptr().cast()) };
                high[j] = _mm_or_si128(high[j], _mm_add_epi64(x, bias));
                sum[j] = _mm_add_epi64(sum[j], x);
            }
        }
        let bits = _mm_or_si128(_mm_or_si128(high[0], high[1]), _mm_or_si128(high[2], high[3]));
        let either = _mm_or_si128(bits, _mm_srli_si128::<8>(bits));
        if _mm_cvtsi128_si64(either) as u64 >= 1 << 31 {
            return ordered(entry, xs);
        }
    }
    let pair = _mm_add_epi64(_mm_add_epi64(sum[0], sum[1]), _mm_add_epi64(sum[2], sum[3]));
    let mut total = _mm_cvtsi128_si64(_mm_add_epi64(pair, _mm_srli_si128::<8>(pair)));
    for &x in blocks.remainder() {
        let Some(next) = total.checked_add(x) else { return ordered(entry, xs) };
        total = next;
    }
    Ok(total)
}

fn main() {
    println!("case n mode sample ns count");
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let mut fields = line.split_whitespace();
        let label = fields.next().unwrap();
        let expected = match fields.next().unwrap() {
            "ok" => Ok(fields.next().unwrap().parse().unwrap()),
            "err" => Err(fields.next().unwrap().parse().unwrap()),
            _ => panic!("invalid fixture"),
        };
        let data: Vec<i64> = fields.map(|x| x.parse().unwrap()).collect();
        let stock_call = array_runtime::prepare(&data);
        let modes: [(&str, &dyn Fn(&[i64]) -> Reply); 5] = [
            ("stock", &stock_call),
            ("clif", &|xs| ordered(cranelift_entry, xs)),
            ("llvm", &|xs| ordered(llvm_entry, xs)),
            // The private ABI is x86-64, which always has SSE2.
            ("clif_guard", &|xs| unsafe { guarded(cranelift_entry, xs) }),
            ("llvm_guard", &|xs| unsafe { guarded(llvm_entry, xs) }),
        ];
        for &(name, call) in &modes {
            assert_eq!(call(&data), expected, "{name} {label} n={}", data.len());
        }
        if label.starts_with("boundary") {
            continue;
        }
        for sample in 0..12 {
            for step in 0..modes.len() {
                let (name, call) = modes[(sample + step) % modes.len()];
                let start = Instant::now();
                let mut count = 0u64;
                loop {
                    for _ in 0..64 {
                        let _ = black_box(call(black_box(&data)));
                    }
                    count += 64;
                    if start.elapsed().as_millis() >= 30 {
                        break;
                    }
                }
                let ns = start.elapsed().as_nanos() as f64 / count as f64;
                println!("{label} {} {name} {sample} {ns:.4} {count}", data.len());
            }
        }
    }
}
