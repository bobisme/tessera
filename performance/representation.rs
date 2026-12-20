//! Opt-in CPU experiment: a wavelet matrix shared by irregular slice queries.
//! See representation.md for the protocol and reproduction commands.
use std::hint::black_box;
use std::io::{self, Read, Write};
use std::ops::Range;
use std::thread;
use std::time::{Duration, Instant};

#[path = "representation/wavelet.rs"]
mod wavelet;
use wavelet::Matrix;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Query {
    // Two order statistics, followed by an inclusive count between them.
    Tail(usize, usize),
    // Difference of counts in two windows, using the same value interval.
    Contrast(usize, usize, i64, i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    start: usize,
    end: usize,
}

impl Window {
    fn len(self) -> usize {
        self.end - self.start
    }

    fn range(self) -> Range<usize> {
        self.start..self.end
    }
}

type Request = (Window, Query);
type Answer = (i64, i64, i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    Window(usize),
    Rank(usize),
    Interval(usize),
}

fn validate(xs: &[i64], requests: &[Request]) -> Result<u128, Failure> {
    let mut visits = 0;
    for (i, &(window, query)) in requests.iter().enumerate() {
        if window.start > window.end || window.end > xs.len() {
            return Err(Failure::Window(i));
        }
        visits += window.len() as u128;
        match query {
            Query::Tail(lo, hi) if lo > hi || hi >= window.len() => {
                return Err(Failure::Rank(i));
            }
            Query::Contrast(start, end, lo, hi) => {
                if start > end || end > xs.len() {
                    return Err(Failure::Window(i));
                }
                if lo > hi {
                    return Err(Failure::Interval(i));
                }
                visits += (end - start) as u128;
            }
            _ => (),
        }
    }
    Ok(visits)
}

fn contrast(window: Window, other: Window, count: impl Fn(Window) -> i64) -> Answer {
    let left = count(window);
    let right = count(other);
    (left, right, left - right)
}

fn scan(xs: &[i64], lo: i64, hi: i64) -> i64 {
    xs.iter().filter(|&&x| lo <= x && x <= hi).count() as i64
}

// Materialize/sort or independently filter each window. Fused scalar users still
// share the sorted tail values, as they would in a straightforward Rust program.
fn simple(xs: &[i64], (window, query): Request) -> Answer {
    match query {
        Query::Tail(lo, hi) => {
            let mut sorted = xs[window.range()].to_vec();
            sorted.sort_unstable();
            let (low, high) = (sorted[lo], sorted[hi]);
            let before = sorted.partition_point(|&x| x < low);
            let through = sorted.partition_point(|&x| x <= high);
            (low, high, (through - before) as i64)
        }
        Query::Contrast(start, end, lo, hi) => contrast(window, Window { start, end }, |w| {
            scan(&xs[w.range()], lo, hi)
        }),
    }
}

// Two nth selections reuse the buffer and the first partition. Count the shared
// intersection once, even for containment or non-overlapping/reversed windows.
fn tuned(xs: &[i64], (window, query): Request, scratch: &mut Vec<i64>) -> Answer {
    match query {
        Query::Tail(lo, hi) => {
            scratch.clear();
            scratch.extend_from_slice(&xs[window.range()]);
            let (_, low, above) = scratch.select_nth_unstable(lo);
            let low = *low;
            let high = if lo == hi {
                low
            } else {
                *above.select_nth_unstable(hi - lo - 1).1
            };
            (low, high, scan(scratch, low, high))
        }
        Query::Contrast(start, end, lo, hi) => {
            let count = |a, b| scan(&xs[a..b], lo, hi);
            let overlap_start = start.max(window.start);
            let overlap_end = end.min(window.end);
            if overlap_start >= overlap_end {
                return contrast(window, Window { start, end }, |w| count(w.start, w.end));
            }
            let shared = count(overlap_start, overlap_end);
            let left = shared + count(window.start, overlap_start) + count(overlap_end, window.end);
            let right = shared + count(start, overlap_start) + count(overlap_end, end);
            (left, right, left - right)
        }
    }
}

fn indexed(index: &Matrix, (window, query): Request) -> Answer {
    match query {
        Query::Tail(lo, hi) => {
            let low = index.quantile(window, lo);
            let high = index.quantile(window, hi);
            (low, high, index.count(window, low, high))
        }
        Query::Contrast(start, end, lo, hi) => {
            contrast(window, Window { start, end }, |w| index.count(w, lo, hi))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arm {
    Simple,
    Tuned,
    Forced,
    Guarded,
}

fn select(xs: &[i64], visits: u128, arm: Arm) -> Option<wavelet::Domain> {
    match arm {
        Arm::Forced => wavelet::Domain::discover(xs),
        // An untrained heuristic: approximate direct work with total window
        // length. This deliberately ignores skew and overlap.
        Arm::Guarded if visits >= 32 * xs.len() as u128 => wavelet::Domain::discover(xs),
        _ => None,
    }
}

fn batch(
    xs: &[i64],
    requests: &[Request],
    arm: Arm,
    index: Option<&Matrix>,
    workers: usize,
) -> Vec<Answer> {
    let run = |requests: &[Request], output: &mut [Answer]| {
        let mut scratch = Vec::new();
        for (&request, result) in requests.iter().zip(output) {
            *result = if let Some(index) = index {
                indexed(index, request)
            } else if arm == Arm::Simple {
                simple(xs, request)
            } else {
                tuned(xs, request, &mut scratch)
            };
        }
    };
    let mut output = vec![(0, 0, 0); requests.len()];
    if workers == 1 || requests.is_empty() {
        run(requests, &mut output);
    } else {
        let size = requests.len().div_ceil(workers);
        thread::scope(|scope| {
            for (requests, output) in requests.chunks(size).zip(output.chunks_mut(size)) {
                scope.spawn(move || run(requests, output));
            }
        });
    }
    output
}

fn execute(
    xs: &[i64],
    requests: &[Request],
    arm: Arm,
    workers: usize,
) -> Result<Vec<Answer>, Failure> {
    let visits = validate(xs, requests)?;
    let index = select(xs, visits, arm).map(|domain| Matrix::build(domain, domain.pack(xs)));
    Ok(batch(xs, requests, arm, index.as_ref(), workers))
}

// (min, median, max), in whole nanoseconds per call. Repetitions are calibrated
// once per arm; rotate the arm order in seven rounds to reduce order bias.
fn measure(arms: &[(&str, &dyn Fn())]) {
    let iterations: Vec<_> = arms
        .iter()
        .map(|(_, run)| {
            let start = Instant::now();
            run();
            (2_000_000 / start.elapsed().as_nanos().max(1)).clamp(1, 4096) as u32
        })
        .collect();
    let mut samples = vec![[0; 7]; arms.len()];
    for round in 0..7 {
        for offset in 0..arms.len() {
            let i = (round + offset) % arms.len();
            let start = Instant::now();
            for _ in 0..iterations[i] {
                arms[i].1();
            }
            samples[i][round] = start.elapsed().as_nanos() / u128::from(iterations[i]);
        }
    }
    for ((name, _), mut times) in arms.iter().zip(samples) {
        times.sort_unstable();
        println!("{name}\t{}\t{}\t{}", times[0], times[3], times[6]);
    }
}

fn benchmark(xs: &[i64], requests: &[Request], name: &str, workers: usize) {
    let visits = validate(xs, requests).unwrap();
    let domain = wavelet::Domain::discover(xs);
    let matrix = domain.map(|d| Matrix::build(d, d.pack(xs)));
    let expected = execute(xs, requests, Arm::Simple, 1).unwrap();
    for arm in [Arm::Simple, Arm::Tuned, Arm::Forced, Arm::Guarded] {
        assert_eq!(
            execute(xs, requests, arm, workers).unwrap(),
            expected,
            "{name}: {arm:?}"
        );
    }
    let policy = if select(xs, visits, Arm::Guarded).is_some() {
        "index"
    } else {
        "direct"
    };
    let (bytes, buffers) = matrix.as_ref().map_or((0, 0), Matrix::storage);
    println!(
        "# {name} n={} q={} window_visits={visits} workers={workers} guard={policy} bits={} index_bytes={bytes} index_buffers={buffers}",
        xs.len(),
        requests.len(),
        domain.map_or(0, |d| d.bits),
    );
    let simple = || {
        drop(black_box(
            execute(xs, requests, Arm::Simple, workers).unwrap(),
        ))
    };
    let tuned = || {
        drop(black_box(
            execute(xs, requests, Arm::Tuned, workers).unwrap(),
        ))
    };
    let guarded = || {
        drop(black_box(
            execute(xs, requests, Arm::Guarded, workers).unwrap(),
        ))
    };
    let forced = || {
        drop(black_box(
            execute(xs, requests, Arm::Forced, workers).unwrap(),
        ))
    };
    let discovery = || {
        black_box(wavelet::Domain::discover(black_box(xs)));
    };
    let validate = || {
        black_box(self::validate(black_box(xs), black_box(requests)).unwrap());
    };
    let pack = || drop(black_box(domain.unwrap().pack(black_box(xs))));
    let resident = || {
        drop(black_box(batch(
            xs,
            requests,
            Arm::Forced,
            matrix.as_ref(),
            workers,
        )))
    };
    let mut arms: Vec<(&str, &dyn Fn())> = vec![("simple", &simple), ("tuned", &tuned)];
    if workers == 1 {
        arms.extend([
            ("guarded", &guarded as &dyn Fn()),
            ("validate", &validate),
            ("range_guard", &discovery),
        ]);
        if matrix.is_some() {
            arms.extend([
                ("forced", &forced as &dyn Fn()),
                ("pack", &pack),
                ("resident", &resident),
            ]);
        }
    } else if matrix.is_some() {
        arms.extend([("forced", &forced as &dyn Fn()), ("resident", &resident)]);
    }
    measure(&arms);
    if let Some(domain) = domain.filter(|_| workers == 1) {
        // Measure allocation and build with packing outside each timed interval.
        let floor = Duration::from_millis(2);
        let mut samples = [0; 7];
        for sample in &mut samples {
            let mut elapsed = Duration::ZERO;
            let mut count = 0;
            while elapsed < floor && count < 4096 {
                let codes = domain.pack(xs);
                let start = Instant::now();
                drop(black_box(Matrix::build(domain, codes)));
                elapsed += start.elapsed();
                count += 1;
            }
            *sample = elapsed.as_nanos() / count;
        }
        samples.sort_unstable();
        println!("build\t{}\t{}\t{}", samples[0], samples[3], samples[6]);
    }
}

// Fixed workload geometry, new keys and requests per seed. No external crate or
// std hashing seed is needed to replay the exact input.
struct Draw(u64);

impl Draw {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        ((self.0 >> 32) as usize) % n
    }

    fn window(&mut self, n: usize, cap: usize) -> Window {
        let len = 1 + self.below(cap);
        let start = self.below(n - len + 1);
        Window {
            start,
            end: start + len,
        }
    }
}

struct Case {
    name: &'static str,
    len: usize,
    queries: usize,
    cap: usize,
    alphabet: usize,
    contrast: bool,
}

const CASES: &[Case] = &[
    Case {
        name: "tail-cold",
        len: 32768,
        queries: 1,
        cap: 16384,
        alphabet: 1024,
        contrast: false,
    },
    Case {
        name: "tail-few",
        len: 32768,
        queries: 16,
        cap: 16384,
        alphabet: 1024,
        contrast: false,
    },
    Case {
        name: "tail-medium",
        len: 32768,
        queries: 96,
        cap: 16384,
        alphabet: 1024,
        contrast: false,
    },
    Case {
        name: "tail-many",
        len: 32768,
        queries: 384,
        cap: 16384,
        alphabet: 1024,
        contrast: false,
    },
    Case {
        name: "tail-short",
        len: 32768,
        queries: 384,
        cap: 96,
        alphabet: 1024,
        contrast: false,
    },
    Case {
        name: "contrast-few",
        len: 65536,
        queries: 24,
        cap: 32768,
        alphabet: 4096,
        contrast: true,
    },
    Case {
        name: "contrast-medium",
        len: 65536,
        queries: 256,
        cap: 32768,
        alphabet: 4096,
        contrast: true,
    },
    Case {
        name: "contrast-many",
        len: 65536,
        queries: 2048,
        cap: 32768,
        alphabet: 4096,
        contrast: true,
    },
    Case {
        name: "contrast-small-domain",
        len: 65536,
        queries: 256,
        cap: 32768,
        alphabet: 16,
        contrast: true,
    },
    Case {
        name: "contrast-outlier",
        len: 65536,
        queries: 256,
        cap: 32768,
        alphabet: 4096,
        contrast: true,
    },
];

fn generate(case: &Case, seed: u64) -> (Vec<i64>, Vec<Request>) {
    let mut draw = Draw(seed);
    let base = -(case.alphabet as i64) / 2;
    let mut xs: Vec<_> = (0..case.len)
        .map(|i| {
            let alphabet = if i / 193 % 5 == 0 { 7 } else { case.alphabet };
            base + draw.below(alphabet) as i64
        })
        .collect();
    if case.name == "contrast-outlier" {
        xs[case.len - 1] = i64::MAX;
    }
    let requests = (0..case.queries)
        .map(|_| {
            let window = draw.window(case.len, case.cap);
            let query = if case.contrast {
                let other = draw.window(case.len, case.cap);
                let a = 2 * base + draw.below(2 * case.alphabet) as i64;
                let b = 2 * base + draw.below(2 * case.alphabet) as i64;
                Query::Contrast(other.start, other.end, a.min(b), a.max(b))
            } else {
                let a = draw.below(window.len());
                let b = draw.below(window.len());
                Query::Tail(a.min(b), a.max(b))
            };
            (window, query)
        })
        .collect();
    (xs, requests)
}

// A small interchange format for process-level timing and regression fixtures:
// first n then n values, followed by one whitespace-delimited request per line.
fn emit(xs: &[i64], requests: &[Request], mut writer: impl Write) -> io::Result<()> {
    writeln!(writer, "{}", xs.len())?;
    for x in xs {
        writeln!(writer, "{x}")?;
    }
    for (w, q) in requests {
        match q {
            Query::Tail(a, b) => writeln!(writer, "tail {} {} {a} {b}", w.start, w.end)?,
            Query::Contrast(a, b, lo, hi) => {
                writeln!(writer, "contrast {} {} {a} {b} {lo} {hi}", w.start, w.end)?;
            }
        }
    }
    Ok(())
}

fn read(text: &str) -> Option<(Vec<i64>, Vec<Request>)> {
    fn next<T: std::str::FromStr>(tokens: &mut std::str::SplitWhitespace<'_>) -> Option<T> {
        tokens.next()?.parse().ok()
    }
    let mut tokens = text.split_whitespace();
    let n: usize = next(&mut tokens)?;
    let xs = (0..n).map(|_| next(&mut tokens)).collect::<Option<_>>()?;
    let mut requests = Vec::new();
    while let Some(op) = tokens.next() {
        let window = Window {
            start: next(&mut tokens)?,
            end: next(&mut tokens)?,
        };
        let a = next(&mut tokens)?;
        let b = next(&mut tokens)?;
        let query = match op {
            "tail" => Query::Tail(a, b),
            "contrast" => Query::Contrast(a, b, next(&mut tokens)?, next(&mut tokens)?),
            _ => return None,
        };
        requests.push((window, query));
    }
    Some((xs, requests))
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let case = |name| {
        CASES
            .iter()
            .find(|case| case.name == name)
            .expect("unknown case")
    };
    match args
        .iter()
        .skip(1)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["bench", seed, workers] => {
            let workers = workers.parse().expect("worker count");
            assert!([1, 4].contains(&workers), "workers must be 1 or 4");
            println!("arm\tmin_ns\tmedian_ns\tmax_ns");
            for case in CASES {
                let (xs, requests) = generate(case, seed.parse().expect("seed"));
                benchmark(&xs, &requests, case.name, workers);
            }
        }
        ["emit", name, seed] => {
            let (xs, requests) = generate(case(*name), seed.parse().expect("seed"));
            emit(&xs, &requests, io::stdout().lock()).unwrap();
        }
        ["once", arm] => {
            let mut input = String::new();
            io::stdin().read_to_string(&mut input).unwrap();
            let (xs, requests) = read(&input).expect("invalid workload file");
            let arm = match *arm {
                "simple" => Arm::Simple,
                "tuned" => Arm::Tuned,
                "forced" => Arm::Forced,
                "guarded" => Arm::Guarded,
                _ => panic!("unknown arm"),
            };
            let mut stdout = io::BufWriter::new(io::stdout().lock());
            match execute(&xs, &requests, arm, 1) {
                Ok(answers) => {
                    for (a, b, c) in answers {
                        writeln!(stdout, "{a} {b} {c}").unwrap();
                    }
                    stdout.flush().unwrap();
                }
                Err(failure) => {
                    eprintln!("{failure:?}");
                    std::process::exit(1);
                }
            }
        }
        ["noop"] => (),
        _ => {
            eprintln!("usage: representation bench SEED 1|4 | emit CASE SEED | once ARM | noop");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_preserves_order_ties_and_empty_intervals() {
        let (xs, requests) = read(include_str!("representation/queries.txt")).unwrap();
        let expected = [
            (-2, 4, 6),
            (4, 4, 3),
            (4, 4, 0),
            (0, 2, -2),
            (1, 3, -2),
            (0, 0, 0),
        ];
        for arm in [Arm::Simple, Arm::Tuned, Arm::Forced, Arm::Guarded] {
            for workers in [1, 4] {
                assert_eq!(execute(&xs, &requests, arm, workers).unwrap(), expected);
            }
        }
        let mut text = Vec::new();
        emit(&xs, &requests, &mut text).unwrap();
        assert_eq!(
            read(std::str::from_utf8(&text).unwrap()),
            Some((xs, requests))
        );
    }

    #[test]
    fn adversarial_windows_and_wide_fallback() {
        for xs in [
            vec![i64::MIN, i64::MAX],
            vec![i64::MAX; 65],
            (0..130).map(|i| i64::MIN + (i * 2011 % 65536)).collect(),
            (0..64).map(|i| i64::MAX - (i * 23 % 64)).collect(),
        ] {
            let mut requests = Vec::new();
            for start in 0..=xs.len() {
                for end in start..=xs.len() {
                    let window = Window { start, end };
                    if start != end {
                        requests.push((window, Query::Tail(window.len() / 3, window.len() - 1)));
                    }
                    let threshold = xs[start % xs.len()];
                    requests.push((window, Query::Contrast(0, xs.len(), threshold, i64::MAX)));
                }
            }
            let expected = execute(&xs, &requests, Arm::Simple, 1);
            for arm in [Arm::Tuned, Arm::Forced, Arm::Guarded] {
                assert_eq!(execute(&xs, &requests, arm, 4), expected);
            }
        }
        let xs = [0, i64::MAX];
        assert!(select(&xs, 100_000, Arm::Guarded).is_none());
        assert!(select(&[0, 1], 63, Arm::Guarded).is_none());
        assert!(select(&[0, 1], 64, Arm::Guarded).is_some());
        assert!(select(&[], 0, Arm::Forced).is_none());
    }

    #[test]
    fn error_is_the_first_invalid_request_for_every_plan() {
        let xs = [1, 2];
        let window = Window { start: 0, end: 2 };
        let valid = (window, Query::Tail(0, 1));
        let bad_rank = (window, Query::Tail(1, 2));
        let bad_window = (window, Query::Contrast(2, 3, 1, 2));
        let bad_band = (window, Query::Contrast(0, 0, 2, 1));
        for arm in [Arm::Simple, Arm::Tuned, Arm::Forced, Arm::Guarded] {
            for (bad, error) in [
                (bad_rank, Failure::Rank(1)),
                (bad_window, Failure::Window(1)),
                (bad_band, Failure::Interval(1)),
            ] {
                assert_eq!(execute(&xs, &[valid, bad, bad_rank], arm, 4), Err(error));
            }
            assert_eq!(execute(&[], &[], arm, 4), Ok(Vec::new()));
        }
    }
}
