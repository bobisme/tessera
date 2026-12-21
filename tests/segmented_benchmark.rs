//! Opt-in, single-threaded comparison of the actual CLI interpreter plans.
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::Instant;
use tessera::{composite::Program, modules::Project};

struct CountingAllocator;

static COUNT: AtomicBool = AtomicBool::new(false);
static CALLS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);

fn record(size: usize) {
    if COUNT.load(Relaxed) {
        CALLS.fetch_add(1, Relaxed);
        BYTES.fetch_add(size, Relaxed);
    }
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        record(new_size);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

const NAMES: [&str; 3] = ["nested", "packed", "flat"];

fn output(program: &Program, input: &str) -> serde_json::Value {
    program.run_scalar_json_entry(black_box(input)).unwrap().0
}

fn requested(program: &Program, input: &str) -> (usize, usize) {
    CALLS.store(0, Relaxed);
    BYTES.store(0, Relaxed);
    COUNT.store(true, Relaxed);
    black_box(output(program, input));
    COUNT.store(false, Relaxed);
    (CALLS.load(Relaxed), BYTES.load(Relaxed))
}

#[test]
#[ignore = "allocation and wall-time measurement; run alone on a pinned core"]
fn compare_segmented_with_nested_loops() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("performance/segmented/loops.tes");
    let project = Project::load(source).unwrap();
    let plans = NAMES.map(|name| {
        project
            .link_entry(Some(name), false)
            .unwrap()
            .composite_program()
            .unwrap()
    });
    let words = ["A", "", "café", "先", "a\u{301}", "📦 shipped", "returned"];
    for (label, count, width) in [
        (
            "many-short",
            4_096,
            (|i| (i * 17) % 9) as fn(usize) -> usize,
        ),
        ("skewed", 513, |i| if i % 101 == 1 { 3_072 } else { i % 5 }),
    ] {
        let parts: Vec<Vec<&str>> = (0..count)
            .map(|i| {
                (0..width(i))
                    .map(|j| words[(i * 3 + j) % words.len()])
                    .collect()
            })
            .collect();
        let mut offsets = vec![0];
        let mut values = Vec::new();
        let mut lengths = Vec::new();
        let mut prefixes = Vec::new();
        let mut totals = Vec::new();
        for part in &parts {
            let mut total = 0;
            for word in part {
                values.push(*word);
                let length = word.chars().count();
                lengths.push(length);
                total += length;
                prefixes.push(total);
            }
            offsets.push(values.len());
            totals.push(total);
        }
        let nested = serde_json::to_string(&[parts]).unwrap();
        let flat = serde_json::to_string(&(offsets, &values)).unwrap();
        let inputs = [&nested, &nested, &flat];
        let expected = serde_json::json!([lengths, prefixes, totals]);
        for ((plan, input), name) in plans.iter().zip(inputs).zip(NAMES) {
            assert!(
                output(plan, input) == expected,
                "{label} {name}: differs from Rust nested loops"
            );
        }

        let mut samples: [Vec<f64>; 3] = std::array::from_fn(|_| Vec::new());
        for round in 0..21 {
            for offset in 0..3 {
                let i = (round + offset) % 3;
                let start = Instant::now();
                black_box(output(&plans[i], inputs[i]));
                samples[i].push(start.elapsed().as_secs_f64());
            }
        }
        for (i, times) in samples.iter_mut().enumerate() {
            times.sort_by(f64::total_cmp);
            let median = times[times.len() / 2];
            let (calls, bytes) = requested(&plans[i], inputs[i]);
            println!(
                "{label} {}: {count} segments / {} values; {:.3} ms/run; {:.3} Mvalues/s; {calls} alloc/realloc calls; {bytes} requested bytes",
                NAMES[i],
                values.len(),
                median * 1e3,
                values.len() as f64 / median / 1e6,
            );
        }
    }
}
