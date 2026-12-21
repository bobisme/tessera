//! Persistent batch worker for notes/investigations/bn-1sku/run.py.
mod bench_support;
use bench_support::Pure;
use memchr::{memchr_iter, memmem::Finder};
use std::{
    hint::black_box,
    io::{self, BufRead, Write},
    time::Instant,
};
use tessera::modules::{EffectBindings, EffectGrants, Project};

fn rust(raw: &str, finders: &[Finder<'_>; 2], matched: bool) -> String {
    let (log, sep): (String, String) = serde_json::from_str(raw).unwrap();
    assert!(!sep.is_empty());
    let keep = |line: &str| {
        let s = line.as_bytes();
        s.len() >= finders[0].needle().len()
            && finders[0].find(s).is_some()
            && finders[1].find(s).is_none()
    };
    let mut count = 0i64;
    if matched && let [byte] = sep.as_bytes() {
        let mut start = 0;
        for end in memchr_iter(*byte, log.as_bytes()) {
            count += i64::from(keep(&log[start..end]));
            start = end + 1;
        }
        count += i64::from(keep(&log[start..]));
    } else if matched && (2..=4).contains(&sep.len()) {
        let bytes = log.as_bytes();
        let needle = sep.as_bytes();
        let last = needle.len() - 1;
        let sample = &bytes[..bytes.len().min(128)];
        let frequency = |i: usize| memchr_iter(needle[i], sample).count();
        let offset = if frequency(last) < frequency(0) {
            last
        } else {
            0
        };
        let mut start = 0;
        for pos in memchr_iter(needle[offset], bytes) {
            let Some(end) = pos.checked_sub(offset) else {
                continue;
            };
            if end >= start && bytes[end..].starts_with(needle) {
                count += i64::from(keep(&log[start..end]));
                start = end + needle.len();
            }
        }
        count += i64::from(keep(&log[start..]));
    } else {
        for line in log.split(&sep) {
            count += i64::from(keep(line));
        }
    }
    format!("⟨result: Ok({count})⟩")
}

fn main() {
    let linked = Project::load("examples/log-actionable.tes")
        .unwrap()
        .link_entry(Some("count"), false)
        .unwrap();
    let plan = linked.scalar_plan().unwrap();
    let explain = plan.explain();
    assert!(explain.contains("borrowed records") && explain.contains("direct marker count"));
    let grants = EffectGrants::default();
    let finders = ["ERROR", "/health"].map(Finder::new);
    let rows: Vec<_> = (0..512)
        .map(|i| {
            let route = if i % 97 == 0 { "/health" } else { "/文" };
            format!("ERROR GET {route}/λ/{i} 500")
        })
        .collect();
    let inputs = ["\n", "|", "\r\n", "💡", "EZ", "💡λ"]
        .map(|sep| serde_json::to_string(&(rows.join(sep), sep)).unwrap());
    let run = |path: usize, raw: &str| {
        if path != 0 {
            return rust(raw, &finders, path == 2);
        }
        let mut pure = Pure;
        let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
        plan.run(raw, false, &mut bindings).unwrap().0
    };
    for raw in &inputs {
        for path in 0..3 {
            assert_eq!(run(path, raw), "⟨result: Ok(506)⟩");
        }
    }
    println!("ready");
    io::stdout().flush().unwrap();
    for request in io::stdin().lock().lines() {
        let request = request.unwrap();
        let (case, path) = request.split_once(' ').unwrap();
        let raw = &inputs[case.parse::<usize>().unwrap()];
        let path = path.parse::<usize>().unwrap();
        let start = Instant::now();
        for _ in 0..256 {
            black_box(run(path, black_box(raw)));
        }
        println!("{}", start.elapsed().as_nanos());
        io::stdout().flush().unwrap();
    }
}
