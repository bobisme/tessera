use std::{
    hint::black_box,
    io::{self, BufRead, Write},
    time::{Duration, Instant},
};

// The same timer and result barrier are used by both independently built arms.
fn batch(mut call: impl FnMut(), timed: bool) -> (u128, u64) {
    let start = Instant::now();
    let mut calls = 0;
    loop {
        for _ in 0..16 {
            call();
        }
        calls += 16;
        let elapsed = start.elapsed();
        if !timed || elapsed >= Duration::from_millis(2) {
            return (elapsed.as_nanos(), calls);
        }
    }
}

fn serve(mut request: impl FnMut(&str, &str, &str, bool) -> String) {
    let stdout = io::stdout();
    let mut out = stdout.lock();
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let mut words = line.split_whitespace();
        let workload = words.next().unwrap();
        let input = words.next().unwrap();
        let mode = words.next().unwrap();
        let timed = match words.next().unwrap() {
            "batch" => true,
            "verify" => false,
            other => panic!("unknown action: {other}"),
        };
        writeln!(out, "{}", request(workload, input, mode, timed)).unwrap();
        out.flush().unwrap();
    }
}
