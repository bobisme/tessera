//! A native program in which an Int leaves 64 bits starts over with the evaluator of
//! `tessera run` and then does what `run` does (bn-ox7c5). The tests that need the
//! evaluator are ignored in a debug build without `TESSERA_SECOND_RUN=1`.
#![cfg(all(
    feature = "native-images",
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");
const LIMIT: &str = "this Int needs more than 64 bits, the limit of native builds";

/// Status, output and errors.
type Said = (Option<i32>, String, String);

fn call(program: &Path, args: &[&str], input: &str) -> Said {
    let mut command = Command::new(program);
    let streams = command.args(args).stdin(Stdio::piped());
    let streams = streams.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = streams.spawn().unwrap();
    // A program that stops early need not read its input.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let output = child.wait_with_output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    let status = output.status.code();
    (status, text(output.stdout), text(output.stderr))
}

struct Folder(tempfile::TempDir);

impl Folder {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.path().join(name);
        fs::write(&path, text).unwrap();
        path
    }

    /// The program and what the build said about it.
    fn build(&self, source: &Path, name: &str, flags: &[&str]) -> (PathBuf, String) {
        let app = self.0.path().join(name);
        let mut args = vec!["build", source.to_str().unwrap(), "-o"];
        args.push(app.to_str().unwrap());
        args.extend(flags);
        let (status, out, err) = call(Path::new(TESSERA), &args, "");
        assert_eq!(status, Some(0), "{out}{err}");
        (app, out)
    }
}

/// Programs, and for each input whether a number in it leaves 64 bits.
const PROGRAMS: &[(&str, &[(&str, bool)])] = &[
    (
        "main(n: Int) → Int ← product(1..=n)\n",
        &[
            ("[5]", false),
            ("[30]", true),
            ("[1000]", true),
            ("[\"x\"]", false),
        ],
    ),
    // The launcher for single numbers.
    (
        "main(n: Int) → Int ← n + 1\n",
        &[
            ("1", false),
            ("9223372036854775807", true),
            ("99999999999999999999", false),
        ],
    ),
    // Another failure than the one that stopped the first run.
    (
        "main(n: Int) → Int ← quotient(n × 9223372036854775807, n - 3)\n",
        &[("3", true), ("4", true), ("-7", true), ("0", false)],
    ),
    (
        "main(xs: Seq Int, i: Int) → Int ← sum(xs) + xs[i]\n",
        &[
            ("[[9223372036854775807, 1], 1]", true),
            ("[[9223372036854775807, 1], 5]", true),
            ("[[1, 2], 0]", false),
        ],
    ),
    (
        "type Row ← ⟨name: String ∥ n: Int⟩\nmain(rows: Seq Row) → Seq (String, Int) ← map(r ↦ (r.name, r.n × 4294967296 × 4294967296), rows)\n",
        &[
            (r#"[[{"name":"é","n":3},{"name":"","n":0}]]"#, true),
            ("[[]]", false),
        ],
    ),
    // Functions of the runtime that the second run takes from the program.
    (
        "use std.text (upper, normalize, NFD)\nmain(s: String, n: Int) → String ← f\"{upper(s)} {n × n × n} {length(normalize(s, NFD()))}\"\n",
        &[
            (r#"["Straße é", 3000000000]"#, true),
            (r#"["a", 2]"#, false),
        ],
    ),
    (
        "use std.math (sin)\nmain(x: F64, n: Int) → (F64, Int) ← (sin(x), n × n)\n",
        &[("[0.5, 4000000000]", true), ("[0.5, 4]", false)],
    ),
    (
        "type Tree ← Leaf | Node(Tree, Int, Tree)\ntotal(t: Tree) → Int ← match t\n    Leaf → 0\n    Node(l, n, r) → total(l) × n + total(r) + n\nmain(n: Int) → Int ← total(Node(Node(Leaf(), n, Leaf()), 9223372036854775807, Leaf()))\n",
        &[("[12]", true), ("[0]", false)],
    ),
    // The result is small again, or an error that the program chose.
    (
        "main(n: Int) → Result Int String ← if n × n > 9223372036854775807 then Err(\"too large\") else Ok(n)\n",
        &[("[4000000000]", true), ("[4]", false)],
    ),
    (
        "share(n) : Int → Int\n  spec\n    requires n × n < 9223372036854775807\n    ensures result ≥ 0\n  ← n - 7\n\nmain(n) : Int → Int\n  ← share(n)\n",
        &[("[4000000000]", true), ("[1]", false), ("[8]", false)],
    ),
    // Times are numbers of 64 bits, but what a program makes of them is an Int.
    (
        "use std.time as time\nmain(a: Int, b: Int) → Int ← time.asNanoseconds(time.seconds(a)) + b\n",
        &[
            ("[9223372036, 9223372036854775807]", true),
            ("[9223372037, 1]", false),
            ("[1, 2]", false),
        ],
    ),
    (
        "main(xs: Vec Int n, ys: Vec Int n) → (Int, String) ← (sum(xs × ys), \"a\")\n",
        &[
            ("[[4000000000, 4000000000], [4000000000, 1]]", true),
            ("[[1, 2], [3]]", false),
        ],
    ),
];

#[test]
#[cfg_attr(not(tessera_second_run), ignore = "needs TESSERA_SECOND_RUN=1")]
fn a_program_goes_on_beyond_64_bits_as_run_does() {
    let folder = Folder::new();
    for (number, (text, inputs)) in PROGRAMS.iter().enumerate() {
        let source = folder.write(&format!("p{number}.tes"), text);
        let (app, said) = folder.build(&source, &format!("p{number}"), &[]);
        assert!(
            said.contains("the program also contains the evaluator"),
            "{said}"
        );
        let (without, _) = folder.build(&source, &format!("w{number}"), &["--no-large-int"]);
        for (input, leaves) in *inputs {
            for flags in [&[][..], &["--json"]] {
                let args = [&["-"], flags].concat();
                let run = [&["run", source.to_str().unwrap()], &args[..]].concat();
                let run = call(Path::new(TESSERA), &run, input);
                assert_eq!(call(&app, &args, input), run, "{text}{input}");
                // Otherwise this would test nothing.
                let stopped = call(&without, &args, input);
                assert_eq!(
                    stopped.2.contains(LIMIT),
                    *leaves,
                    "{text}{input} {stopped:?}"
                );
                assert_eq!(stopped == run, !leaves, "{text}{input}");
            }
        }
    }
}

#[test]
#[cfg_attr(not(tessera_second_run), ignore = "needs TESSERA_SECOND_RUN=1")]
fn the_input_can_be_a_file_and_is_read_once() {
    let folder = Folder::new();
    let source = folder.write("p.tes", "main(xs: Seq Int) → Int ← product(xs)\n");
    let (app, _) = folder.build(&source, "p", &[]);
    let numbers = vec!["3"; 1000].join(",");
    let input = folder.write("in", &format!("[[{numbers}]]"));
    let input = input.to_str().unwrap();
    let run = call(
        Path::new(TESSERA),
        &["run", source.to_str().unwrap(), input],
        "",
    );
    assert!(run.1.len() > 400);
    assert_eq!(call(&app, &[input], ""), run);
    // A pipe is empty after the first run.
    assert_eq!(call(&app, &["/dev/stdin"], &format!("[[{numbers}]]")), run);
}

/// Without a row, only `--dims` says how many columns there are.
#[test]
#[cfg_attr(not(tessera_second_run), ignore = "needs TESSERA_SECOND_RUN=1")]
fn the_second_run_knows_the_given_lengths() {
    let folder = Folder::new();
    let source = folder.write(
        "p.tes",
        "main(g: Matrix Int m n) → (Int, String) ← (length(g) + 9223372036854775807 + 3, \"a\")\n",
    );
    let (app, said) = folder.build(&source, "p", &[]);
    assert!(said.contains("the evaluator of tessera run ("), "{said}");
    let args = ["-", "--dims", "m=0,n=3"];
    let run = [&["run", source.to_str().unwrap()], &args[..]].concat();
    let run = call(Path::new(TESSERA), &run, "[[]]");
    assert!(run.1.contains("9223372036854775810"), "{run:?}");
    assert_eq!(call(&app, &args, "[[]]"), run);
}

/// Comparing and releasing a long chain goes as deep as it is long. `run` has a large
/// stack for that, so the second run needs one too.
#[test]
#[cfg_attr(not(tessera_second_run), ignore = "needs TESSERA_SECOND_RUN=1")]
fn the_second_run_has_the_stack_of_run() {
    let folder = Folder::new();
    let source = folder.write(
        "p.tes",
        "type Chain ← End | Link(Int, Chain)\nmain(n: Int) → (Bool, Int) ←\n  c ← fold((c, i) ↦ Link(i, c), End(), 1..=n)\n  (c = c, n × 9223372036854775807)\n",
    );
    let (app, _) = folder.build(&source, "p", &[]);
    let expected = "⟨result: (true, 276701161105643274210000)⟩\n".to_owned();
    let said = call(&app, &["-"], "[30000]");
    assert_eq!(said, (Some(0), expected, String::new()));
}

/// These count or show what native code does, so there is no second run.
#[test]
#[cfg_attr(not(tessera_second_run), ignore = "needs TESSERA_SECOND_RUN=1")]
fn a_limit_on_memory_keeps_the_first_run() {
    let folder = Folder::new();
    let source = folder.write("p.tes", "main(n: Int) → Int ← n + 1\n");
    let (app, _) = folder.build(&source, "p", &[]);
    let most = "9223372036854775807";
    let (status, _, said) = call(&app, &["-", "--max-memory=100000"], most);
    assert!(status == Some(1) && said.contains(LIMIT), "{said}");
    assert_eq!(
        call(&app, &["-"], most).1,
        "⟨result: 9223372036854775808⟩\n"
    );
}

fn large_ints(folder: &Folder, source: &Path, flags: &[&str]) -> (serde_json::Value, String) {
    let app = folder.0.path().join("inventoried");
    let _ = fs::remove_file(&app);
    let flags = [&["--dependency-inventory"], flags].concat();
    let (_, text) = folder.build(source, "inventoried", &flags);
    let mut inventory: serde_json::Value = serde_json::from_str(&text).unwrap();
    let launcher = inventory["launcher"].as_str().unwrap().to_owned();
    (inventory["large_ints"].take(), launcher)
}

/// The exception to commitment 9 of DESIGN.md is never silent.
#[test]
fn a_build_says_what_happens_beyond_64_bits() {
    let folder = Folder::new();
    let small = folder.write("small.tes", "main(s: String) → Int ← length(s)\n");
    let (_, said) = folder.build(&small, "small", &[]);
    assert_eq!(said.lines().count(), 1, "{said}");
    let (json, launcher) = large_ints(&folder, &small, &[]);
    assert_eq!(json, serde_json::json!({ "evaluator": "not_needed" }));
    assert_eq!(launcher, "native-launcher-v1");

    let source = folder.write("p.tes", "main(n: Int) → Int ←\n  m ← 1\n  n + m\n");
    let place = format!("{}:3", source.canonicalize().unwrap().display());
    let (app, said) = folder.build(&source, "p", &[]);
    assert!(said.contains(&place), "{said}");
    let (json, launcher) = large_ints(&folder, &source, &[]);
    assert_eq!(json["first_place"], place);
    if cfg!(tessera_second_run) {
        assert_eq!(
            (json["evaluator"].as_str(), &*launcher),
            (Some("included"), "native-second-run-v1")
        );
        let (without, _) = folder.build(&source, "without", &["--no-large-int"]);
        let [with, without] = [app, without].map(|app| fs::metadata(app).unwrap().len());
        let told = json["about_bytes"].as_u64().unwrap();
        assert!(
            told.abs_diff(with - without) < 100_000,
            "{told} {with} {without}"
        );
    } else {
        assert_eq!(json["evaluator"], "left_out");
        assert!(
            said.contains("this tessera was built without large Ints"),
            "{said}"
        );
    }

    let array = folder.write("a.tes", "main(xs: Vec Int n) → Int ← sum(xs × xs)\n");
    let (json, launcher) = large_ints(&folder, &array, &[]);
    assert_eq!(
        (json["evaluator"].as_str(), &*launcher),
        (Some("left_out"), "native-launcher-v1")
    );
    let why = json["reason"].as_str().unwrap();
    assert!(why.starts_with("arrays of numbers alone"), "{why}");
}

#[test]
fn an_option_or_the_package_leaves_the_evaluator_out() {
    let folder = Folder::new();
    let source = folder.write("p.tes", "main(n: Int) → Int ← n + 1\n");
    let off = "large Ints are turned off for this build";
    let (app, said) = folder.build(&source, "p", &["--no-large-int"]);
    assert!(said.contains(off), "{said}");
    assert!(call(&app, &["-"], "9223372036854775807").2.contains(LIMIT));

    let root = folder.0.path().join("package");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::copy(&source, root.join("src/main.tes")).unwrap();
    for (setting, left_out) in [
        ("large-int = false", true),
        ("large-int = true", false),
        ("", false),
    ] {
        let manifest =
            format!("[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n[build]\n{setting}\n");
        fs::write(root.join("tessera.toml"), manifest).unwrap();
        let (json, _) = large_ints(&folder, &root, &[]);
        assert_eq!(json["reason"] == off, left_out, "{setting} {json}");
        let (json, _) = large_ints(&folder, &root, &["--no-large-int"]);
        assert_eq!(json["reason"], off);
    }

    let source = source.to_str().unwrap();
    for (flags, why) in [
        (
            &["--no-large-int", "--no-large-int"][..],
            "duplicate --no-large-int",
        ),
        (
            &["--no-large-int", "--backend", "rust"],
            "--no-large-int requires --backend cranelift or llvm",
        ),
    ] {
        let args = [&["build", source, "-o", "unused"], flags].concat();
        let (status, _, said) = call(Path::new(TESSERA), &args, "");
        assert!(status == Some(1) && said.contains(why), "{said}");
    }
}
