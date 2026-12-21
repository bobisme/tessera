// Pre-admitted contiguous, single-batch inputs from adverse.py only.
use std::{hint::black_box, io::BufRead, time::Instant};
type Entry = unsafe extern "C" fn(*const u64, *mut u64, *mut u64) -> u32;
unsafe extern "C" {
    fn cranelift_entry(args: *const u64, results: *mut u64, failure: *mut u64) -> u32;
    fn llvm_entry(args: *const u64, results: *mut u64, failure: *mut u64) -> u32;
}
type Reply = Result<Vec<i64>, (usize, usize)>;
#[derive(Clone, Copy, PartialEq)]
enum Mode { Ordered, Portable, Direct, Pack }

#[inline(never)]
fn apply(entry: Entry, mode: Mode, [m,k,n]: [usize;3], xs: &[i64]) -> Reply {
    let (a,b) = xs.split_at(m*k);
    assert_eq!(b.len(), k*n);
    let mut out = vec![0i64; m*n];
    if mode != Mode::Ordered && m*k*n != 0 {
        let max = |v: &[i64]| v.iter().map(|x| x.unsigned_abs()).max().unwrap() as u128;
        let (left,right) = (max(a),max(b));
        // Sufficient for every product and partial sum, including padded zeros.
        if left.saturating_mul(right).saturating_mul(k as u128) <= i64::MAX as u128 {
            let narrow = left.max(right) <= i32::MAX as u128;
            let tiles = mode != Mode::Portable && narrow && is_x86_feature_detected!("avx512f");
            if mode == Mode::Pack && tiles && (m%4 != 0 || n%16 != 0) {
                let (h,w) = (m.next_multiple_of(4),n.next_multiple_of(16));
                let mut lhs = vec![0; h*k];
                let mut rhs = vec![0; k*w];
                let mut product = vec![0; h*w];
                lhs[..a.len()].copy_from_slice(a);
                for (src,dst) in b.chunks_exact(n).zip(rhs.chunks_exact_mut(w)) {
                    dst[..n].copy_from_slice(src);
                }
                array_runtime::probe_dense(&lhs,&rhs,&mut product,k,w,true);
                for (src,dst) in product.chunks_exact(w).zip(out.chunks_exact_mut(n)) {
                    dst.copy_from_slice(&src[..n]);
                }
            } else {
                array_runtime::probe_dense(a,b,&mut out,k,n,tiles);
            }
            return Ok(out);
        }
    }
    let args = [a.as_ptr() as u64,a.len() as u64,b.as_ptr() as u64,b.len() as u64,
                out.as_mut_ptr() as u64,out.len() as u64,1,m as u64,k as u64,n as u64];
    let mut failure = [0;3];
    // Read-only inputs, disjoint output with exactly m*n cells.
    match unsafe {entry(args.as_ptr(),std::ptr::null_mut(),failure.as_mut_ptr())} {
        0 => Ok(out),
        1 if failure[1] == 1 => Err((failure[0] as usize,failure[2] as usize)),
        _ => panic!("invalid matrix reply"),
    }
}

fn main() {
    let variants = [("clif",cranelift_entry as Entry),("llvm",llvm_entry as Entry)];
    let modes = [("ordered",Mode::Ordered),("portable",Mode::Portable),
                 ("direct",Mode::Direct),("pack",Mode::Pack)];
    println!("case m k n mode sample ns count avx512f peak_payload_bytes");
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let mut fields = line.split_whitespace();
        let tag = fields.next().unwrap();
        let [m,k,n] = std::array::from_fn(|_| fields.next().unwrap().parse::<usize>().unwrap());
        let xs: Vec<i64> = fields.by_ref().take(m*k+k*n).map(|s| s.parse().unwrap()).collect();
        let expected: Reply = match fields.next().unwrap() {
            "ok" => Ok(fields.map(|x| x.parse().unwrap()).collect()),
            "err" => Err((fields.next().unwrap().parse().unwrap(),fields.next().unwrap().parse().unwrap())),
            _ => unreachable!(),
        };
        let stock = array_runtime::prepare(&xs,m,k,n);
        let stock_out = stock();
        match (&expected,&stock_out) {
            (Ok(want),Ok(got)) => assert_eq!(want.as_slice(),got.as_slice()),
            (Err((site,_)),Err(got)) => assert_eq!(site,got),
            _ => panic!("stock disagrees on {tag}"),
        }
        drop(stock_out);
        let isa = is_x86_feature_detected!("avx512f");
        let pads = isa && m*k*n != 0 && (m%4 != 0 || n%16 != 0) && tag == "small";
        if tag != "small" {
            assert!(xs.iter().any(|&x| x == i64::MAX));
        } else {
            assert!(xs.iter().all(|&x| (-16..=16).contains(&x)));
        }
        for (_,entry) in variants {
            for (_,mode) in modes {
                assert_eq!(apply(entry,mode,[m,k,n],&xs),expected,"{tag} {m} {k} {n}");
            }
        }
        for sample in 0..12 {
            for step in 0..9 {
                let slot = (sample+step)%9;
                let (backend,entry) = variants[(slot/4)%2];
                let (label,mode) = modes[slot%4];
                let name = if slot == 8 { "stock".into() } else {format!("{backend}_{label}")};
                let mut bytes = m*n*8;
                if slot != 8 && mode == Mode::Pack && pads {
                    let (h,w) = (m.next_multiple_of(4),n.next_multiple_of(16));
                    bytes += (h*k+k*w+h*w)*8;
                }
                let start = Instant::now();
                let mut count = 0u64;
                let batch = if m*k*n >= 32768 {1} else {32};
                loop {
                    for _ in 0..batch {
                        if slot == 8 {
                            drop(black_box(stock()));
                        } else {
                            drop(black_box(apply(entry,mode,[m,k,n],black_box(&xs))));
                        }
                    }
                    count += batch;
                    if start.elapsed().as_millis() >= 30 {break}
                }
                let ns = start.elapsed().as_nanos() as f64 / count as f64;
                println!("{tag} {m} {k} {n} {name} {sample} {ns:.4} {count} {isa} {bytes}");
            }
        }
    }
}
