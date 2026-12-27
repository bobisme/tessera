//! Compare random programs between `tessera run` and native builds, for as long as
//! you like (bn-7uex7). The suite does the same for a few fixed seeds.
//!
//! ```sh
//! cargo run --release --example random-programs -- --seconds 600 --seed 1
//! cargo run --release --example random-programs -- --seed 17 --programs 1 --print
//! cargo run --release --example random-programs -- --against OLD/tessera
//! ```
//!
//! With `--lists`, programs have sequences in place of arrays, so that native ones can
//! start over with large Ints. With `--against`, an older `tessera run` takes the place of the native build. The
//! report then also lists programs that only one of the two accepts.
#[path = "../tests/support/random_programs/mod.rs"]
mod random_programs;

use random_programs::{
    compare::{Other, Report, Tools},
    generate, print, trial,
};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    process::ExitCode,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const USAGE: &str = "usage: random-programs [--seed N] [--seconds N | --programs N] [--functions N] [--inputs N] [--threads N] [--backend cranelift|llvm] [--against TESSERA] [--tessera TESSERA] [--show N] [--explained] [--lists] [--print]";

fn main() -> Result<ExitCode, String> {
    let mut options: BTreeMap<String, String> = BTreeMap::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let name = arg.strip_prefix("--").ok_or(USAGE)?.to_owned();
        let value = if ["print", "explained", "lists"].contains(&&*name) {
            String::new()
        } else {
            args.next().ok_or(USAGE)?
        };
        options.insert(name, value);
    }
    let mut number = |name: &str, default: u64| match options.remove(name) {
        Some(text) => text.parse().map_err(|_| format!("--{name} takes a number")),
        None => Ok(default),
    };
    let (first, functions) = (number("seed", 1)?, number("functions", 60)? as usize);
    let (seconds, programs) = (number("seconds", 60)?, number("programs", u64::MAX)?);
    let inputs = number("inputs", 6)? as usize;
    let (threads, most) = (number("threads", 8)?, number("show", 10)? as usize);
    let lists = options.remove("lists").is_some();
    if options.remove("print").is_some() {
        println!(
            "{}",
            print::print(&generate::program(first, functions, lists)).0
        );
        return Ok(ExitCode::SUCCESS);
    }
    let tessera = options
        .remove("tessera")
        .map_or("target/release/tessera".into(), PathBuf::from);
    let backend = options.remove("backend").unwrap_or("cranelift".into());
    let other = || match (options.get("against"), backend.as_str()) {
        (Some(old), _) => Ok(Other::Tessera(old.into())),
        (None, "cranelift") => Ok(Other::Backend("cranelift")),
        (None, "llvm") => Ok(Other::Backend("llvm")),
        _ => Err(USAGE),
    };
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let tools = Tools {
        tessera,
        other: other()?,
        dir: dir.path().into(),
        threads: 1,
        lists,
    };
    let end = Instant::now() + Duration::from_secs(seconds);
    let next = AtomicU64::new(0);
    let total = Mutex::new(Report::default());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    if at >= programs || Instant::now() >= end {
                        return;
                    }
                    let report = trial(&tools, first + at, functions, inputs);
                    total.lock().unwrap().add(report);
                }
            });
        }
    });
    let mut total = total.into_inner().unwrap();
    println!(
        "{} programs from seed {first}",
        next.into_inner().min(programs)
    );
    println!("{}", total.show());
    for verdict in total.verdicts.iter().take(most) {
        println!("{verdict}");
    }
    if options.contains_key("explained") {
        for found in total.explained.values().take(most) {
            println!("---- explained\n{}", found.show());
        }
    }
    println!("{} kinds of explained differences", total.explained.len());
    let mut kinds: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for found in std::mem::take(&mut total.differences) {
        kinds.entry(found.kind()).or_default().push(found);
    }
    println!("{} runs where the two evaluators differ", total.twins.len());
    let mut seen = vec![];
    for found in &total.twins {
        let kind = found.kind();
        if !seen.contains(&kind) && seen.len() < most {
            println!("---- two evaluators\n{}", found.show());
            seen.push(kind);
        }
    }
    let clean = kinds.is_empty() && total.verdicts.is_empty() && total.twins.is_empty();
    println!(
        "{} other verdicts, {} kinds of differences",
        total.verdicts.len(),
        kinds.len()
    );
    let shown = Mutex::new(kinds.into_iter().take(most).collect::<Vec<_>>());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let Some((kind, mut all)) = shown.lock().unwrap().pop() else {
                        return;
                    };
                    let count = all.len();
                    let small = tools.smaller(all.swap_remove(0), 1500);
                    println!("---- {count} times: {kind}\n{}", small.show());
                }
            });
        }
    });
    Ok(if clean {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
