//! `mapConcurrent` and `both` in packaged programs, against the interpreter:
//! the same output, failures and exit status, byte for byte.
use super::task_effects::{checked_heap, compare, failure, text};
use super::*;
use serde_json::{Value, json};

const STDOUT: &[&str] = &["--stdout"];

fn source(fixture: &str) -> PathBuf {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tasks");
    fixtures.join(format!("{fixture}.tes"))
}

/// One entry of a fixture as a packaged program.
struct Entry {
    app: PathBuf,
    source: PathBuf,
    only: String,
}

impl Entry {
    fn new(
        root: &Path,
        fixture: &str,
        only: &str,
        build: &impl Fn(&Path, &Path) -> Command,
    ) -> Self {
        let (app, source) = (root.join(format!("{fixture}-{only}")), source(fixture));
        let output = build(&source, &app)
            .args(["--only", only, "--native-effects"])
            .output()
            .unwrap();
        success(&output);
        let only = only.to_owned();
        Self { app, source, only }
    }

    fn run(&self, input: &str) -> Output {
        self.run_with(STDOUT, input)
    }

    fn run_with(&self, flags: &[&str], input: &str) -> Output {
        let only = ["--only", &self.only];
        compare(&self.app, &self.source, &only, flags, input)
    }
}

/// Which task runs next. `tests/tasks.rs` states the order of each entry.
pub(super) fn turns(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let fixture = fs::read_to_string(source("turns")).unwrap();
    let entries = fixture.lines().filter_map(|line| line.strip_prefix("pub "));
    let entries: Vec<_> = entries
        .map(|line| line.split('(').next().unwrap())
        .collect();
    assert_eq!(entries.len(), 10);
    for entry in entries {
        success(&Entry::new(root, "turns", entry, &build).run(""));
    }
}

/// Every order in which `count` items can end, as (item, delay, divisor).
fn orders(count: usize) -> Vec<Vec<[usize; 3]>> {
    let mut orders = vec![vec![]];
    for delay in 1..=count {
        let longer = |order: &Vec<usize>| {
            let order = order.clone();
            (0..=order.len()).map(move |at| {
                let mut order = order.clone();
                order.insert(at, delay);
                order
            })
        };
        orders = orders.iter().flat_map(longer).collect();
    }
    let items = |order: Vec<usize>| {
        let items = order.into_iter().enumerate();
        items.map(|(at, delay)| [at + 1, delay, 1]).collect()
    };
    orders.into_iter().map(items).collect()
}

/// Owned results that are stored in every order. A failure and a cancellation
/// find some of them stored, some not yet taken and some not yet made.
pub(super) fn owned(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let app = Entry::new(root, "native-groups", "owned", &build);
    let mut cases = Vec::new();
    for items in orders(4) {
        cases.extend([2, 4].map(|limit| json!([limit, items])));
    }
    success(&app.run(&json!(["é", cases]).to_string()));
    let mut ended = std::collections::BTreeSet::new();
    for items in orders(3) {
        for bad in 0..3 {
            let mut items = items.clone();
            items[bad][2] = 0;
            let limit = 2 + bad % 2;
            let output = app.run(&json!(["é", [[limit, items]]]).to_string());
            let message = failure(&output)["message"].clone();
            assert_eq!(message, format!("division by zero [task root/{bad}]"));
            ended.insert(text(&output).lines().count());
        }
    }
    // The failing item was the first, the second and the last to end.
    assert_eq!(ended.into_iter().collect::<Vec<_>>(), [1, 2, 3]);
}

/// The same results when the task that waits for the group is cancelled after
/// each number of turns, until the group is complete.
pub(super) fn cancelled(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let app = Entry::new(root, "native-groups", "stopped", &build);
    let mut cases = Vec::new();
    for items in orders(4) {
        for limit in [2, 4] {
            cases.extend((0..20).map(|turns| json!([limit, items, vec![0; turns]])));
        }
    }
    let output = app.run(&json!(["é", cases]).to_string());
    success(&output);
    let (ends, result) = text(&output).split_once("⟨result: ").unwrap();
    // Cancelled with no item, some items and all items ended.
    let ended = |case: &str| case.matches("end ").count();
    let ended: std::collections::BTreeSet<_> = ends.split("cancel\n").map(ended).collect();
    assert_eq!(ended.into_iter().collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
    let whole = result.matches("Some(").count();
    assert!(whole >= 48 && whole < cases.len() / 2, "{whole}");
}

/// Items and results of every representation, and callbacks that return `Err`.
pub(super) fn values(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let entry = |only| Entry::new(root, "native-groups", only, &build);
    let errs = entry("errs");
    for limit in 1..4 {
        success(&errs.run(&limit.to_string()));
    }
    let shapes = entry("shapes");
    for limit in [1, 3] {
        for words in [json!([]), json!(["a", "bcd", "", "é"])] {
            success(&shapes.run(&json!([words, limit]).to_string()));
        }
    }
    let data = root.join("data");
    fs::write(&data, "hello").unwrap();
    let files = format!("--fs-root={}", root.display());
    let output = entry("files").run_with(&[&files, "--read=data", "--read=absent"], "");
    assert_eq!(text(&output), "⟨result: (Ok(5), Err(NotFound))⟩\n");
}

/// Rights at each level, and what is checked before any item starts.
pub(super) fn rights(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let app = Entry::new(root, "native-groups", "rights", &build);
    let denied = [0, 1, 3].map(|mode| text(&app.run(&mode.to_string())).matches("Denied").count());
    assert_eq!(denied, [4, 12, 9]);
    let unknown = failure(&app.run("2"));
    assert_eq!(
        unknown["message"],
        "unknown task capability 'io.stdou' [task root/1]"
    );
    let app = Entry::new(root, "native-groups", "checks", &build);
    for limit in [-1, 0, 1, 256, 257] {
        for right in ["io.stdout", "io.stdou"] {
            for items in [&[][..], &[1, 2]] {
                app.run(&json!([limit, right, items]).to_string());
            }
        }
    }
}

/// Failures in groups inside groups, and scopes inside items.
pub(super) fn nested(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let app = Entry::new(root, "native-groups", "paths", &build);
    for bad in [0, 11, 12, 13, 21, 22, 23, 31, 32, 33] {
        app.run(&bad.to_string());
    }
    let app = Entry::new(root, "native-groups", "scopes", &build);
    for items in [&[][..], &[1, 2, 4], &[3], &[1, 3, 4], &[1, 2, 4, 3]] {
        app.run(&json!([items]).to_string());
    }
}

/// Nothing of a scope that has stopped runs again, in particular no item of a
/// group that one of its children waits for.
pub(super) fn stopped(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let app = Entry::new(root, "native-groups", "leaves", &build);
    let printed = [0, 1].map(|mode| {
        let output = app.run(&mode.to_string());
        failure(&output);
        text(&output).to_owned()
    });
    assert_eq!(printed, ["owner\n", "owner\n"]);
    assert!(text(&app.run("2")).starts_with("owner\nitem 1\nitem 2\n"));
}

/// Failures of cancelled tasks, at every level and in order, in JSON and text.
pub(super) fn failures(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let app = Entry::new(root, "native-groups", "failures", &build);
    let report = failure(&app.run("1"));
    let inner = &report["cleanup"][1]["cleanup"][0]["message"];
    assert_eq!(inner, "division by zero [task root/1/1/0]");
    success(&app.run("3"));
    let plain = |command: &mut Command| {
        let output = call(command, Path::new(""), "1");
        assert_eq!(output.status.code(), Some(1));
        String::from_utf8(output.stderr).unwrap()
    };
    let mut reference = Command::new(TESSERA);
    let only = ["--only", "failures"];
    let run = plain(reference.arg("run").arg(&app.source).args(only));
    assert_eq!(plain(&mut Command::new(&app.app)), run);
    assert_eq!(run.matches("cleanup (quotient)").count(), 3);

    let app = Entry::new(root, "native-groups", "halts", &build);
    let counts = (0..7).map(|turns| {
        let report = failure(&app.run(&json!([vec![0; turns]]).to_string()));
        report["cleanup"].as_array().map_or(0, Vec::len)
    });
    // The owner's failure comes first, and then those of both children.
    assert_eq!(counts.collect::<Vec<_>>()[4], 2);
}

/// The task programs of the coverage gate's `tasks` row that use groups.
pub(super) fn programs(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let contract = Entry::new(root, "native-contract", "main", &build);
    assert_eq!(failure(&contract.run(""))["class"], "postcondition");
    let owners = Entry::new(root, "native-task-owners", "main", &build);
    for limit in [1, 3] {
        for mode in 0..3 {
            owners.run(&json!(["é😀", i64::MAX, mode, limit]).to_string());
        }
    }
    for entry in ["main", "spawned", "stopped"] {
        let app = Entry::new(root, "native-cancel-point", entry, &build);
        for turns in 0..5 {
            app.run(&json!([vec![0; turns], 1]).to_string());
        }
    }
}

/// A group whose tasks do not fit in the address space fails like any other
/// and releases what the tasks that did start own.
pub(super) fn crowded(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let app = Entry::new(root, "native-groups", "crowded", &build);
    let input = json!(["é", 256, (0..300).collect::<Vec<_>>()]).to_string();
    success(&app.run(&input));
    // In about 128 KB of every MiB the program aborts, because nothing is left
    // to report with (bn-85nop). Its size decides where, so try a whole MiB: at
    // most one of these limits is there.
    let mut aborted = 0;
    for limit in (0..4).map(|part| 100_000 + 256 * part) {
        let mut command = Command::new(tool("sh").unwrap());
        command
            .arg("-c")
            .arg(format!(
                "ulimit -c 0; ulimit -v {limit}; exec \"$0\" 60 \"$1\" --json"
            ))
            .arg(tool("timeout").unwrap())
            .arg(&app.app);
        checked_heap(&mut command);
        let output = call(&mut command, Path::new(""), &input);
        assert!(output.stdout.is_empty());
        if output.stderr.starts_with(b"memory allocation of ") {
            aborted += 1;
            continue;
        }
        let refused = failure(&output);
        assert_eq!(refused["class"], "resource_limit", "{refused}");
        assert_eq!(refused["operation"], "mapConcurrent");
        let message = refused["message"].as_str().unwrap();
        let why = "no memory for the stack of another task [task root/";
        assert!(message.starts_with(why), "{message}");
    }
    assert!(aborted <= 1, "{aborted} limits");
}

/// A group with a deadline whose results do not fit in memory leaves nothing
/// for a group beside it, whether the deadline has passed or not.
pub(super) fn deadline_left(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let app = Entry::new(root, "native-deadline-left", "main", &build);
    const FLAGS: &[&str] = &["--stdout", "--clock-monotonic", "--timer"];
    for ahead in [3600, 0] {
        success(&app.run_with(FLAGS, &json!([4, ahead]).to_string()));
        let mut command = Command::new(tool("sh").unwrap());
        command
            .args(["-c", "ulimit -v 60000; exec \"$0\" 60 \"$@\""])
            .arg(tool("timeout").unwrap())
            .arg(&app.app)
            .args(FLAGS)
            .arg("--json");
        let input = json!([1_000_000, ahead]).to_string();
        let output = call(&mut command, Path::new(""), &input);
        let refused = failure(&output);
        assert_eq!(refused["operation"], "mapConcurrentUntil", "{refused}");
        let why = "host allocator refused native collection storage [task root/0/0] [task root/0]";
        assert_eq!(refused["message"], why);
        assert!(refused.get("cleanup").is_none(), "{refused}");
        assert_eq!(text(&output), "beside\ntold\n");
    }
}

/// What groups cannot do in packaged programs is refused before anything is
/// written.
pub(super) fn refused(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    const FILES: &str = "'withFile' in a program that opens a task scope";
    const HELD: &str = "a packaged bracket cannot use";
    const LOOP: &str = "the next and work functions of a packaged serve loop cannot use";
    let app = root.join("refused-group");
    for (body, operation, why) in [
        (
            "main() : () → Result Int IOError ←\n  _ ← task.both(unit ↦ 1, unit ↦ 2, [])\n  fs.withFile(\"data\", ReadOnly, f ↦ Ok(1))",
            "withFile",
            FILES,
        ),
        (
            "main() : () → Result Int IOError ← task.bracket(1, n ↦ fs.withFile(\"data\", ReadOnly, f ↦ Ok(n)), (n, ended) ↦ ())",
            "withFile",
            HELD,
        ),
        (
            "work(n) ← match fs.withFile(\"data\", ReadOnly, f ↦ Ok(n))\n  Ok(n) → ()\n  Err(error) → ()\nmain() : () → Unit ← task.serve(unit ↦ 1, work, reason ↦ ())",
            "withFile",
            LOOP,
        ),
        (
            "next(unit) ← match fs.withFile(\"data\", ReadOnly, f ↦ Ok(1))\n  Ok(n) → n\n  Err(error) → 0\nmain() : () → Unit ← task.serve(next, n ↦ (), reason ↦ ())",
            "withFile",
            LOOP,
        ),
    ] {
        let path = root.join("refused-group.tes");
        let head = "use std.task as task\nuse std.fs as fs\nuse std.time as time\n";
        fs::write(&path, format!("{head}{body}\n")).unwrap();
        let output = build(&path, &app)
            .args(["--native-effects", "--json"])
            .output()
            .unwrap();
        let failure: Value = failure(&output);
        assert_eq!(failure["class"], "unsupported_target", "{failure}");
        assert!(failure["operation"] == operation, "{failure}");
        assert!(
            failure["message"].as_str().unwrap().contains(why),
            "{failure}"
        );
        assert!(!app.exists());
    }
}
