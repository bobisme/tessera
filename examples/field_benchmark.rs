//! Run on one pinned CPU. Allocation counters are off during timing.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    hint::black_box,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    time::Instant,
};
use tessera::modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project};

struct Counting;
static ENABLED: AtomicBool = AtomicBool::new(false);
static CALLS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
fn charge(bytes: usize) {
    if ENABLED.load(Relaxed) {
        CALLS.fetch_add(1, Relaxed);
        BYTES.fetch_add(bytes, Relaxed);
    }
}
// SAFETY: all pointer and layout arguments pass unchanged to System.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        charge(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        charge(n);
        unsafe { System.realloc(p, l, n) }
    }
}
#[global_allocator]
static ALLOC: Counting = Counting;
struct Pure;
impl EffectProvider for Pure {
    fn supports(&self, _: Capability) -> bool {
        false
    }
}

fn main() {
    let linked = Project::load("examples/field-count.tes")
        .unwrap()
        .link()
        .unwrap();
    let fast = linked.scalar_plan().unwrap();
    let mut plain = linked.scalar_plan().unwrap();
    plain.disable_data_optimizations();
    assert!(fast.explain().contains("fused split"));
    assert!(!plain.explain().contains("fused split"));
    let grants = EffectGrants::default();
    println!("case\tbytes\tpath\tcalls\trequested\tmedian_ns\tMiB_s");
    for (name, record, sep) in [
        ("tiny", "a,  ,b".into(), ","),
        ("empty-fields", ",".repeat(8192), ","),
        ("long-field", "x".repeat(65536), ","),
        (
            "unicode",
            "λ💡\u{3000}💡e\u{301}💡\u{85}💡💡".repeat(1024),
            "💡",
        ),
        (
            "logs",
            (0..1024)
                .map(|i| {
                    format!(
                        "ts={i}\tINFO\t /v1/λ/{i}\t\t{}\t200\t",
                        if i % 3 == 0 { "  " } else { "ok" }
                    )
                })
                .collect(),
            "\t",
        ),
    ] {
        let raw = serde_json::to_string(&(&record, sep)).unwrap();
        let run = |path: usize| {
            let raw = black_box(raw.as_str());
            if path == 2 {
                let (s, d): (String, String) = serde_json::from_str(raw).unwrap();
                let n = s.split(&d).filter(|part| !part.trim().is_empty()).count();
                return format!("⟨result: Ok({n})⟩");
            }
            let mut provider = Pure;
            let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
            [&plain, &fast][path]
                .run(raw, false, &mut bindings)
                .unwrap()
                .0
        };
        let expected = run(2);
        let mut times = [vec![], vec![], vec![]];
        let mut iterations = [1; 3];
        for (path, count) in iterations.iter_mut().enumerate() {
            assert_eq!(run(path), expected);
            while *count < 65536 {
                let start = Instant::now();
                for _ in 0..*count {
                    black_box(run(path));
                }
                if start.elapsed().as_millis() >= 5 {
                    break;
                }
                *count *= 2;
            }
        }
        for round in 0..9 {
            for j in 0..3 {
                let path = (j + round) % 3;
                let start = Instant::now();
                for _ in 0..iterations[path] {
                    black_box(run(path));
                }
                times[path].push(start.elapsed().as_nanos() / iterations[path] as u128);
            }
        }
        for (path, label) in ["plain", "fused", "rust"].iter().enumerate() {
            CALLS.store(0, Relaxed);
            BYTES.store(0, Relaxed);
            ENABLED.store(true, Relaxed);
            let answer = run(path);
            ENABLED.store(false, Relaxed);
            assert_eq!(answer, expected);
            times[path].sort_unstable();
            let ns = times[path][4];
            println!(
                "{name}\t{}\t{label}\t{}\t{}\t{ns}\t{:.1}",
                record.len(),
                CALLS.load(Relaxed),
                BYTES.load(Relaxed),
                record.len() as f64 * 1e9 / 1048576.0 / ns as f64
            );
        }
    }
}
