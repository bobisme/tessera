//! Audit allocation separately, so counters cannot distort timings.
#[allow(dead_code)]
mod mechanisms;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::Relaxed},
};

struct Meter;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static ALLOCS: AtomicUsize = AtomicUsize::new(0);
#[global_allocator]
static METER: Meter = Meter;
// SAFETY: forward each request with its original layout to System. Atomic
// counters never allocate, and only successful allocations enter LIVE.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(l) };
        if !ptr.is_null() {
            let end = LIVE.fetch_add(l.size(), Relaxed) + l.size();
            PEAK.fetch_max(end, Relaxed);
            ALLOCS.fetch_add(1, Relaxed);
        }
        ptr
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}

fn main() {
    println!(
        "case size mode allocations peak_bytes retained_bytes after_snapshot after_closure balance"
    );
    for n in [8, 4093, 65536] {
        let xs = vec![1; n];
        for mode in ["arc", "region", "reuse"] {
            for kind in ["failure", "fanout", "slice", "compact"] {
                let base = LIVE.load(Relaxed);
                PEAK.store(base, Relaxed);
                ALLOCS.store(0, Relaxed);
                let escape = matches!(kind, "slice" | "compact");
                let (_, mut out) = mechanisms::buffers(&xs, mode, escape, kind == "failure");
                if kind == "compact" {
                    out = Some(Arc::new(out.unwrap()[..1].to_vec()));
                }
                let retained = LIVE.load(Relaxed) - base;
                let mut snap = 0;
                if let Some(owner) = out {
                    let snapshot = owner.clone();
                    let capture = owner.clone();
                    let closure = move || capture[0];
                    assert_eq!(Arc::strong_count(&owner), 3);
                    drop(owner);
                    assert_eq!(Arc::strong_count(&snapshot), 2);
                    drop(snapshot);
                    snap = LIVE.load(Relaxed) - base;
                    assert_eq!(closure(), 20);
                    drop(closure);
                }
                let after = LIVE.load(Relaxed) - base;
                let peak = PEAK.load(Relaxed) - base;
                let allocs = ALLOCS.load(Relaxed);
                for _ in 0..100 {
                    std::hint::black_box(mechanisms::buffers(&xs, mode, false, true));
                    assert_eq!(LIVE.load(Relaxed), base);
                }
                let balance = LIVE.load(Relaxed) - base;
                println!("{kind} {n} {mode} {allocs} {peak} {retained} {snap} {after} {balance}");
            }
        }
    }
}
