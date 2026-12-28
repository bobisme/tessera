//! Run a program in `tessera run` and in a native build, and compare what they
//! say: status, output and the whole JSON report.
use super::{print::print, program::*, shrink};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

#[path = "claims.rs"]
mod claims;

const HEAP_CHECK: &str = "/usr/lib/libc_malloc_debug.so";

pub struct Tools {
    pub tessera: PathBuf,
    /// `cranelift` or `llvm`, or an older `tessera` to compare instead of a build.
    pub other: Other,
    pub dir: PathBuf,
    pub threads: usize,
}

pub enum Other {
    Backend(&'static str),
    Tessera(PathBuf),
}

/// What one run said.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Outcome {
    fn report(&self) -> Option<Value> {
        serde_json::from_str(&self.stderr).ok()
    }

    /// The class and the operation of a failure, for the statistics.
    pub fn failure(&self) -> String {
        let report = self.report().unwrap_or_default();
        let text = |key: &str| report[key].as_str().unwrap_or("?").to_owned();
        format!("{} {}", text("class"), text("operation"))
    }
}

/// Two outcomes that should be the same.
#[derive(Clone, Debug)]
pub struct Difference {
    pub seed: u64,
    pub program: Program,
    pub input: Vec<Datum>,
    pub run: Outcome,
    pub other: Outcome,
}

/// Differences that a bone explains. Each condition is as narrow as it can be.
fn known(run: &Outcome, other: &Outcome, side: &Other) -> Option<&'static str> {
    if matches!(side, Other::Tessera(_)) {
        // An older version stopped where an Int left 64 bits.
        let old = other.report().unwrap_or_default();
        let overflow = old["class"] == "arithmetic"
            && old["message"]
                .as_str()
                .is_some_and(|text| text.contains("overflow"));
        // `run` has no such stop for an Int now, only for an I64.
        let still = run.report().is_some_and(|new| {
            new["message"]
                .as_str()
                .is_some_and(|text| text.contains("overflow"))
        });
        return (overflow && !still && run != other)
            .then_some("bn-1rkna: run goes on with a larger Int");
    }
    // Since diff 5 of bn-1rkna a native program stops at an Int beyond 64 bits,
    // where `run` goes on.
    let limit = other
        .report()
        .is_some_and(|report| report["class"] == "resource_limit");
    if limit && other.stderr.contains("64 bits") && *run != *other {
        return Some("bn-1rkna: native programs have Ints of 64 bits");
    }
    None
}

impl Difference {
    /// What stays the same while a program is made smaller.
    pub fn kind(&self) -> String {
        kind(&self.run, &self.other)
    }

    pub fn show(&self) -> String {
        let (source, _) = print(&self.program);
        let input = given(0, &self.input);
        let side = |outcome: &Outcome| {
            format!("{:?} {}{}", outcome.status, outcome.stdout, outcome.stderr)
        };
        format!(
            "seed {}: {}\n{source}\ninput {input}\n  run    {}\n  other  {}\n",
            self.seed,
            self.kind(),
            side(&self.run).trim_end(),
            side(&self.other).trim_end()
        )
    }
}

/// What a refusal says that the compiler should not give for any program.
const BROKEN: [&str; 4] = [
    "internal error",
    "outside the admitted storage profile",
    "panicked",
    ": bb",
];

fn kind(run: &Outcome, other: &Outcome) -> String {
    if other.stdout == REFUSED {
        return format!("a build refused with: {}", general(&other.stderr));
    }
    if run.status != other.status {
        // The operation keeps a smaller program at the same failure.
        let side = |outcome: &Outcome| match outcome.status {
            Some(0) => "a value".to_owned(),
            Some(1) => outcome.failure(),
            status => format!("status {status:?}"),
        };
        return format!("{} and {}", side(run), side(other));
    }
    if run.stdout != other.stdout {
        return "another value".into();
    }
    let (a, b) = (
        run.report().unwrap_or_default(),
        other.report().unwrap_or_default(),
    );
    let keys = [
        "class",
        "operation",
        "message",
        "declaration",
        "call",
        "related",
    ];
    let differ: Vec<_> = keys.into_iter().filter(|key| a[key] != b[key]).collect();
    format!("another report of {}: {}", run.failure(), differ.join(", "))
}

/// The arguments of `main` as one line of JSON.
pub fn given(which: usize, input: &[Datum]) -> String {
    let all = [Value::from(which)]
        .into_iter()
        .chain(input.iter().map(Datum::json));
    Value::Array(all.collect()).to_string()
}

#[derive(Default, Debug)]
pub struct Report {
    pub functions: usize,
    /// Functions that `check` refuses, by message.
    pub refused: BTreeMap<String, usize>,
    /// Functions that only the other side refuses.
    pub unbuilt: BTreeMap<String, usize>,
    pub values: usize,
    /// Runs that stopped, by class and operation.
    pub failures: BTreeMap<String, usize>,
    /// How often each operation stood in a function that ran.
    pub operations: BTreeMap<String, usize>,
    pub known: BTreeMap<&'static str, usize>,
    /// Programs that some known difference is in, one for each kind.
    pub explained: BTreeMap<String, Difference>,
    /// How often an array of a run had this property.
    pub arrays: BTreeMap<String, usize>,
    /// Runs that gave a value, and all runs, of functions that reach this.
    pub reached: BTreeMap<&'static str, [usize; 2]>,
    pub differences: Vec<Difference>,
    /// Where the two evaluators of `run` differ.
    pub twins: Vec<Difference>,
    /// Runs of functions that `check` says always fail.
    pub claimed: usize,
    /// Where an older version has another verdict or type.
    pub verdicts: Vec<String>,
}

fn sum(counts: &BTreeMap<String, usize>) -> usize {
    counts.values().sum()
}

impl Report {
    pub fn add(&mut self, other: Self) {
        self.functions += other.functions;
        self.values += other.values;
        self.claimed += other.claimed;
        let all = [
            (&mut self.refused, other.refused),
            (&mut self.unbuilt, other.unbuilt),
            (&mut self.failures, other.failures),
            (&mut self.operations, other.operations),
            (&mut self.arrays, other.arrays),
        ];
        for (mine, theirs) in all {
            theirs
                .into_iter()
                .for_each(|(key, n)| *mine.entry(key).or_default() += n);
        }
        other
            .known
            .into_iter()
            .for_each(|(key, n)| *self.known.entry(key).or_default() += n);
        for (name, [value, all]) in other.reached {
            let mine = self.reached.entry(name).or_default();
            *mine = [mine[0] + value, mine[1] + all];
        }
        self.explained.extend(other.explained);
        self.differences.extend(other.differences);
        self.twins.extend(other.twins);
        self.verdicts.extend(other.verdicts);
    }

    /// Of a hundred functions, how many `check` accepts; of a hundred of those,
    /// how many the other side takes; of a hundred runs, how many give a value.
    pub fn shares(&self) -> [f64; 3] {
        let share = |part: usize, whole: usize| 100.0 * part as f64 / whole.max(1) as f64;
        let accepted = self.functions - sum(&self.refused);
        let built = accepted - sum(&self.unbuilt);
        let runs = self.values + sum(&self.failures);
        [
            share(accepted, self.functions),
            share(built, accepted),
            share(self.values, runs),
        ]
    }

    pub fn show(&self) -> String {
        let [accepted, built, values] = self.shares();
        let runs = self.values + sum(&self.failures);
        let mut out = format!(
            "{} functions: check accepts {accepted:.1} in 100, the other side takes {built:.1} of those\n{runs} runs: {values:.1} in 100 give a value\n",
            self.functions
        );
        let mut table = |name: &str, counts: &BTreeMap<String, usize>, most: usize| {
            let mut rows: Vec<_> = counts.iter().collect();
            rows.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
            writeln!(out, "{name}: {} kinds", rows.len()).unwrap();
            rows.iter()
                .take(most)
                .for_each(|(key, n)| writeln!(out, "  {n:6} {key}").unwrap());
        };
        table("refused by check", &self.refused, 25);
        table("refused by the other side", &self.unbuilt, 25);
        table("failures", &self.failures, 40);
        table("operations", &self.operations, 60);
        let reached = self.reached.iter();
        let reached = reached.map(|(name, [value, all])| (format!("{name}: {value} of"), *all));
        table("runs that gave a value and reach", &reached.collect(), 20);
        table(
            "runs that gave a value, with an array argument that",
            &self.arrays,
            20,
        );
        writeln!(
            out,
            "runs that check calls certain to fail: {}",
            self.claimed
        )
        .unwrap();
        for (bone, n) in &self.known {
            writeln!(out, "known difference, {n} times: {bone}").unwrap();
        }
        out
    }
}

/// A message without places, names and numbers.
fn general(message: &str) -> String {
    let line = message.lines().next().unwrap_or_default();
    let line = line.split(". To build with Rust instead").next().unwrap();
    let words = line
        .split(' ')
        .map(|word| word.rsplit_once(".tes:").map_or(word, |(_, after)| after));
    let line = words.collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for c in line.chars() {
        let c = if c.is_ascii_digit() { '#' } else { c };
        if c != '#' || !out.ends_with('#') {
            out.push(c);
        }
    }
    out
}

/// Stands for the output of a program that was not built.
const REFUSED: &str = "not built";

static FILES: AtomicUsize = AtomicUsize::new(0);

impl Tools {
    fn call(&self, program: &Path, args: &[&str], input: &str, check: bool) -> Outcome {
        let mut command = Command::new("sh");
        let limits = "ulimit -v 4194304 && exec timeout -k 5 60 \"$0\" \"$@\"";
        command.args(["-c", limits]).arg(program).args(args);
        command.env("CUDA_VISIBLE_DEVICES", "");
        if check && Path::new(HEAP_CHECK).exists() {
            command.env("LD_PRELOAD", HEAP_CHECK);
            command.env(
                "GLIBC_TUNABLES",
                "glibc.malloc.check=3:glibc.malloc.perturb=165",
            );
        }
        let pipes = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = pipes.spawn().expect("the program starts");
        // A program that refuses its launch does not read this.
        let _ = child
            .stdin
            .take()
            .expect("a pipe")
            .write_all(input.as_bytes());
        let output = child.wait_with_output().expect("the program ends");
        let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
        Outcome {
            status: output.status.code(),
            stdout: text(output.stdout),
            stderr: text(output.stderr),
        }
    }

    /// The program without the functions that `accept` refuses, and why it
    /// refuses them. `accept` gets the path of the source.
    fn accepted(
        &self,
        mut program: Program,
        accept: &dyn Fn(&Path) -> Result<(), String>,
    ) -> (Program, PathBuf, Vec<(String, String)>) {
        let mut refused = vec![];
        loop {
            let name = format!(
                "random-{}-{}.tes",
                std::process::id(),
                FILES.fetch_add(1, Ordering::Relaxed)
            );
            let path = self.dir.join(name);
            let (source, lines) = print(&program);
            fs::write(&path, source).expect("a place for programs");
            let Err(message) = accept(&path) else {
                return (program, path, refused);
            };
            fs::remove_file(&path).expect("the program was there");
            let mut guilty = guilty(&message, &lines, &program);
            if guilty.is_empty() {
                // No place in it: try each half.
                if program.tests.len() < 2 {
                    guilty = program.tests.iter().map(|test| test.name.clone()).collect();
                } else {
                    let mut left = program.clone();
                    let right = left.tests.split_off(left.tests.len() / 2);
                    let (left, path, mut found) = self.accepted(left, accept);
                    let _ = fs::remove_file(path);
                    let rest = Program {
                        tests: right,
                        ..program.clone()
                    };
                    let (right, path, more) = self.accepted(rest, accept);
                    let _ = fs::remove_file(path);
                    found.extend(more);
                    refused.extend(found);
                    let before = program.tests.len();
                    program.tests = left.tests.into_iter().chain(right.tests).collect();
                    if program.tests.len() < before {
                        continue;
                    }
                    // Each half fits, and both together do not.
                    assert!(
                        message.contains("too large for the native backends"),
                        "refused only as a whole: {message}"
                    );
                    let rest = program.tests.split_off(before / 2);
                    let why = |test: Function| (test.name, "left out, too large".to_owned());
                    refused.extend(rest.into_iter().map(why));
                    continue;
                }
            }
            for name in &guilty {
                refused.push((name.clone(), message.clone()));
            }
            program.tests.retain(|test| !guilty.contains(&test.name));
            if program.tests.is_empty() {
                let path = self.dir.join("none");
                return (program, path, refused);
            }
        }
    }

    /// Whether `tessera` compiles the source. No function has this number.
    fn compiles(
        &self,
        tessera: &Path,
        source: &Path,
        pool: &[(&'static str, Ty)],
    ) -> Result<(), String> {
        let input = given(
            9999,
            &super::generate::input(&mut super::generate::Random::new(0), pool, 0),
        );
        let said = self.call(tessera, &["run", path(source), "-"], &input, false);
        if said.status == Some(0) {
            Ok(())
        } else {
            Err(errors(&said.stderr))
        }
    }

    fn built(&self, source: &Path, backend: &str) -> Result<PathBuf, String> {
        let binary = source.with_extension(backend);
        let said = self.call(
            &self.tessera,
            &[
                "build",
                path(source),
                "--backend",
                backend,
                "-o",
                path(&binary),
            ],
            "",
            false,
        );
        if said.status == Some(0) {
            Ok(binary)
        } else {
            Err(errors(&said.stderr))
        }
    }

    /// What `tessera fmt` cannot read. Every program is right in its notation, so
    /// this is a fault, although `check` may take the program: it asks the syntax
    /// tree only if there is a lambda (bn-7ivyi).
    fn unreadable(&self, seed: u64, program: &Program) -> Option<String> {
        let path = self.dir.join(format!(
            "notation-{}.tes",
            FILES.fetch_add(1, Ordering::Relaxed)
        ));
        let (source, lines) = print(program);
        fs::write(&path, &source).expect("a place for programs");
        let said = self.call(&self.tessera, &["fmt", self::path(&path)], "", false);
        let _ = fs::remove_file(&path);
        if said.status == Some(0) {
            return None;
        }
        let message = errors(&said.stderr);
        let names = guilty(&message, &lines, program);
        let mut tests = program.tests.clone();
        tests.retain(|test| names.contains(&test.name));
        let shown = if tests.is_empty() {
            source
        } else {
            print(&program.only(tests)).0
        };
        let message = message.trim();
        Some(format!(
            "UNREADABLE for fmt, seed {seed}: {message}\n{shown}"
        ))
    }

    /// Compare one program on these inputs.
    pub fn compare(&self, seed: u64, program: Program, inputs: &[Vec<Datum>]) -> Report {
        let mut report = Report {
            functions: program.tests.len(),
            ..Report::default()
        };
        let pool = program.pool.clone();
        report.verdicts.extend(self.unreadable(seed, &program));
        let (mine, source, refused) = self.accepted(program.clone(), &|source| {
            self.compiles(&self.tessera, source, &pool)
        });
        for (_, message) in &refused {
            *report.refused.entry(general(message)).or_default() += 1;
        }
        let _ = fs::remove_file(&source);
        // The other side sees the functions that `run` takes.
        let binary = Mutex::new(PathBuf::new());
        let (both, source, unbuilt) = match &self.other {
            Other::Backend(backend) => self.accepted(mine.clone(), &|source| {
                *binary.lock().unwrap() = self.built(source, backend)?;
                Ok(())
            }),
            Other::Tessera(old) => {
                let (theirs, path, before) =
                    self.accepted(program.clone(), &|source| self.compiles(old, source, &pool));
                let _ = fs::remove_file(path);
                let took =
                    |side: &Program, name: &str| side.tests.iter().any(|test| test.name == name);
                for test in &program.tests {
                    let (now, then) = (took(&mine, &test.name), took(&theirs, &test.name));
                    if now != then {
                        let why = refused
                            .iter()
                            .chain(&before)
                            .find(|(name, _)| *name == test.name);
                        let word = if now { "accepted now" } else { "REFUSED now" };
                        let (source, _) = print(&program.only(vec![test.clone()]));
                        let why = why.map_or("", |(_, message)| message.trim());
                        report.verdicts.push(format!(
                            "{word}, seed {seed} {}: {why}\n{source}",
                            test.name
                        ));
                    }
                }
                let mut both = mine.clone();
                both.tests.retain(|test| took(&theirs, &test.name));
                self.accepted(both, &|source| self.compiles(old, source, &pool))
            }
        };
        for (name, message) in &unbuilt {
            *report.unbuilt.entry(general(message)).or_default() += 1;
            if BROKEN.iter().any(|words| message.contains(words)) {
                let test = program.tests.iter().find(|test| test.name == *name);
                let small = program.only(test.cloned().into_iter().collect());
                let input = inputs
                    .first()
                    .map(|input| kept(&pool, input, &small))
                    .unwrap_or_default();
                let run = Outcome {
                    status: Some(0),
                    stdout: String::new(),
                    stderr: String::new(),
                };
                let other = Outcome {
                    status: None,
                    stdout: REFUSED.into(),
                    stderr: message.clone(),
                };
                report.differences.push(Difference {
                    seed,
                    program: small,
                    input,
                    run,
                    other,
                });
            }
        }
        // What `run` says where there is no build: only a crash of its own counts.
        for test in mine
            .tests
            .iter()
            .filter(|test| both.tests.iter().all(|other| other.name != test.name))
        {
            let small = mine.only(vec![test.clone()]);
            let (source, _) = print(&small);
            let place = self.dir.join(format!(
                "alone-{}-{}.tes",
                std::process::id(),
                FILES.fetch_add(1, Ordering::Relaxed)
            ));
            fs::write(&place, source).expect("a place for programs");
            for input in inputs.iter().take(2) {
                let input = kept(&pool, input, &small);
                let run = self.run(&self.tessera, &place, &given(0, &input));
                if !matches!(run.status, Some(0 | 1)) {
                    let other = Outcome {
                        status: None,
                        stdout: String::new(),
                        stderr: String::new(),
                    };
                    report.differences.push(Difference {
                        seed,
                        program: small.clone(),
                        input,
                        run,
                        other,
                    });
                }
            }
            let _ = fs::remove_file(place);
        }
        if both.tests.is_empty() {
            return report;
        }
        if let Other::Tessera(old) = &self.other {
            let ty = |tessera: &Path| self.call(tessera, &["type", path(&source)], "", false);
            if ty(&self.tessera) != ty(old) {
                report
                    .verdicts
                    .push(format!("another output of tessera type, seed {seed}"));
            }
        }
        for test in &both.tests {
            test.body.visit(&mut |e| {
                let op = format!("{:?}", e.op);
                let op = op.split(['(', ' ']).next().unwrap().to_owned();
                *report.operations.entry(op).or_default() += 1;
            });
        }
        let binary = binary.into_inner().unwrap();
        let cases: Vec<_> = (0..both.tests.len())
            .flat_map(|test| (0..inputs.len()).map(move |input| (test, input)))
            .collect();
        let claims = claims::Claims::of(self, &source);
        let next = AtomicUsize::new(0);
        let outcomes = Mutex::new(vec![]);
        std::thread::scope(|scope| {
            for _ in 0..self.threads {
                scope.spawn(|| {
                    while let Some(&(test, input)) = cases.get(next.fetch_add(1, Ordering::Relaxed))
                    {
                        let line = given(test, &inputs[input]);
                        let run = self.run(&self.tessera, &source, &line);
                        let other = match &self.other {
                            Other::Backend(_) => self.call(&binary, &["-", "--json"], &line, true),
                            Other::Tessera(old) => self.run(old, &source, &line),
                        };
                        outcomes.lock().unwrap().push((test, input, run, other));
                    }
                });
            }
        });
        let _ = fs::remove_file(&binary);
        let _ = fs::remove_file(&source);
        let mut outcomes = outcomes.into_inner().unwrap();
        outcomes.sort_by_key(|(test, input, ..)| (*test, *input));
        // The two evaluators of `run`.
        for (one, two) in &program.twins {
            let at = |number: usize| {
                both.tests
                    .iter()
                    .position(|test| test.name == program.tests[number].name)
            };
            let (Some(one), Some(two)) = (at(*one), at(*two)) else {
                continue;
            };
            for (input, line) in inputs.iter().enumerate() {
                let said = |wanted: usize| {
                    outcomes
                        .iter()
                        .find(|(test, at, ..)| (*test, *at) == (wanted, input))
                        .map(|found| found.2.clone())
                };
                let (Some(run), Some(other)) = (said(one), said(two)) else {
                    continue;
                };
                // Their words for a failure differ, its class does not.
                let class =
                    |outcome: &Outcome| outcome.report().map(|report| report["class"].clone());
                if (run.status, &run.stdout, class(&run))
                    != (other.status, &other.stdout, class(&other))
                {
                    let small = both.only(vec![both.tests[one].clone(), both.tests[two].clone()]);
                    let input = kept(&pool, line, &small);
                    report.twins.push(Difference {
                        seed,
                        program: Program {
                            twins: vec![(0, 1)],
                            ..small
                        },
                        input,
                        run,
                        other,
                    });
                }
            }
        }
        let reach: Vec<_> = both.tests.iter().map(|test| reached(&both, test)).collect();
        for (test, input, run, other) in outcomes {
            for name in &reach[test] {
                let [value, all] = report.reached.entry(name).or_default();
                *all += 1;
                *value += usize::from(run.status == Some(0));
            }
            if claims.holds(&both, test) {
                report.claimed += 1;
                if run.status == Some(0) {
                    report.verdicts.push(claims.broken(seed, &both, test, &run));
                }
            }
            if run.status == Some(0) {
                report.values += 1;
                lengths(&both.tests[test], &pool, &inputs[input], &mut report.arrays);
            } else {
                *report.failures.entry(run.failure()).or_default() += 1;
            }
            if run == other {
                continue;
            }
            if let Some(bone) = known(&run, &other, &self.other) {
                *report.known.entry(bone).or_default() += 1;
                let small = both.only(vec![both.tests[test].clone()]);
                let input = kept(&pool, &inputs[input], &small);
                let found = Difference {
                    seed,
                    program: small,
                    input,
                    run,
                    other,
                };
                report.explained.entry(found.kind()).or_insert(found);
                continue;
            }
            // `main` of the smaller program takes fewer arguments.
            let small = both.only(vec![both.tests[test].clone()]);
            let input = kept(&pool, &inputs[input], &small);
            report.differences.push(Difference {
                seed,
                program: small,
                input,
                run,
                other,
            });
        }
        report
    }

    fn run(&self, tessera: &Path, source: &Path, input: &str) -> Outcome {
        self.call(tessera, &["run", path(source), "-", "--json"], input, false)
    }

    /// The difference that this program still has, if it is of the same kind.
    pub fn still(
        &self,
        was: &Difference,
        program: Program,
        input: Vec<Datum>,
    ) -> Option<Difference> {
        let kind = was.kind();
        let one = Self {
            tessera: self.tessera.clone(),
            other: self.other.copy(),
            dir: self.dir.clone(),
            threads: 1,
        };
        let report = one.compare(was.seed, program, &[input]);
        report
            .differences
            .into_iter()
            .find(|found| found.kind() == kind)
    }

    pub fn smaller(&self, difference: Difference, attempts: usize) -> Difference {
        shrink::smaller(self, difference, attempts)
    }
}

impl Other {
    fn copy(&self) -> Self {
        match self {
            Self::Backend(name) => Self::Backend(name),
            Self::Tessera(path) => Self::Tessera(path.clone()),
        }
    }
}

/// A message without the warnings before it.
fn errors(text: &str) -> String {
    let lines = text.lines().filter(|line| !line.contains(": warning: "));
    lines.map(|line| format!("{line}\n")).collect()
}

/// What a function and the helpers behind it have of recursion and tasks. Whether a
/// run comes there is not known.
fn reached(program: &Program, test: &Function) -> Vec<&'static str> {
    let part = program.only(vec![test.clone()]);
    let functions = || part.helpers.iter().chain(&part.tests);
    let mut out = vec![];
    let named = |word: &str| part.helpers.iter().any(|helper| helper.name.contains(word));
    let mut recursive = part
        .helpers
        .iter()
        .filter(|helper| helper.name.starts_with("rec"));
    out.extend(named("rec").then_some("a recursive function"));
    out.extend(named("back").then_some("two that call each other"));
    let tree = recursive.any(|helper| helper.params[0].1 == Ty::Shape);
    out.extend(tree.then_some("recursion over a tree"));
    let has = |wanted: &dyn Fn(&Op) -> bool| {
        let mut found = false;
        functions().for_each(|function| function.body.visit(&mut |e| found |= wanted(&e.op)));
        found
    };
    out.extend(has(&|op| *op == Op::Both).then_some("task.both"));
    out.extend(has(&|op| matches!(op, Op::MapTasks(_))).then_some("task.mapConcurrent"));
    out.extend(has(&|op| *op == Op::Spawn).then_some("task.spawn"));
    out.extend(has(&|op| *op == Op::Cancel).then_some("task.cancel"));
    let tasks = functions().any(Function::has_tasks);
    out.extend((tasks && named("rec")).then_some("recursion and tasks"));
    out
}

/// Count what the arrays of a run were like, each property once for the run.
fn lengths(
    test: &Function,
    pool: &[(&'static str, Ty)],
    input: &[Datum],
    counts: &mut BTreeMap<String, usize>,
) {
    let mut found = std::collections::BTreeSet::new();
    let mut plain = vec![];
    for (name, ty) in &test.params {
        if ty.any(&|ty| {
            matches!(
                ty,
                Ty::Vec(_, Len::Any)
                    | Ty::Grid(_, Len::Any, _)
                    | Ty::Grid(_, _, Len::Any)
                    | Ty::Seq(_)
            )
        }) {
            found.insert("has a length that no type says");
        }
        let at = pool
            .iter()
            .position(|(other, _)| other == name)
            .expect("an argument of main");
        walk(&input[at], &mut found);
        if let Datum::List(items) = &input[at]
            && matches!(ty, Ty::Vec(..) | Ty::Seq(_))
        {
            plain.push(items.len());
        }
    }
    if plain.windows(2).any(|pair| pair[0] != pair[1]) {
        found.insert("is not as long as another one");
    }
    *counts.entry("(all such runs)".into()).or_default() += 1;
    found
        .into_iter()
        .for_each(|name| *counts.entry(name.into()).or_default() += 1);
}

fn walk(value: &Datum, found: &mut std::collections::BTreeSet<&'static str>) {
    match value {
        Datum::List(items) => {
            match items.len() {
                0 => drop(found.insert("is empty")),
                1 => drop(found.insert("has one item")),
                _ => {}
            }
            let widths: Vec<_> = items
                .iter()
                .filter_map(|item| {
                    if let Datum::List(row) = item {
                        Some(row.len())
                    } else {
                        None
                    }
                })
                .collect();
            if widths.windows(2).any(|pair| pair[0] != pair[1]) {
                found.insert("has rows of different lengths");
            }
            items.iter().for_each(|item| walk(item, found));
        }
        Datum::Pair(items) => items.iter().for_each(|item| walk(item, found)),
        Datum::Record(fields) => fields.iter().for_each(|(_, item)| walk(item, found)),
        Datum::Option(Some(item)) => walk(item, found),
        _ => {}
    }
}

/// The part of an input that a smaller program takes.
fn kept(pool: &[(&'static str, Ty)], input: &[Datum], small: &Program) -> Vec<Datum> {
    let given = pool.iter().zip(input);
    let given = given.filter(|((name, _), _)| small.pool.iter().any(|(other, _)| other == name));
    given.map(|(_, value)| value.clone()).collect()
}

fn path(path: &Path) -> &str {
    path.to_str().expect("a path of ordinary text")
}

/// The functions under test that a refusal is about: one that a line of the
/// message is in, or all that reach the helper there.
fn guilty(message: &str, lines: &[Option<String>], program: &Program) -> Vec<String> {
    let mut named = vec![];
    for (at, _) in message.match_indices(".tes:") {
        let rest = message[at + 5..].trim_start();
        let rest = rest.strip_prefix("line ").unwrap_or(rest);
        let digits = rest
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap_or_default();
        if let Ok(line) = digits.parse::<usize>()
            && let Some(Some(name)) = lines.get(line.wrapping_sub(1))
        {
            named.push(name.clone());
        }
    }
    let test = |name: &String| program.tests.iter().any(|test| test.name == *name);
    if let Some(name) = named.iter().find(|name| test(name)) {
        return vec![name.clone()];
    }
    let reaches = |test: &Function| {
        let only = program.only(vec![test.clone()]);
        only.helpers
            .iter()
            .any(|helper| named.contains(&helper.name))
    };
    program
        .tests
        .iter()
        .filter(|test| reaches(test))
        .map(|test| test.name.clone())
        .collect()
}
