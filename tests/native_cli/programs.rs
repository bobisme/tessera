//! Whole example programs. Their output, errors and exit status must be those
//! of `tessera run`.
use super::{TESSERA, fs, success};
use std::{
    path::Path,
    process::{Command, Output},
};

const EXAMPLES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/examples");
const COLUMNS: [&str; 4] = ["--by", "bench", "--value", "ms"];

const TABLES: [(&str, &[u8]); 9] = [
    (
        "a.csv",
        b"bench,ms,note\nsort,12.5,ok\nparse,3.25,ok\nsort,11.0,\"a, b\"\nhash,0.5,x\n",
    ),
    (
        "b.csv",
        b"bench,ms\r\nsort,10\r\nnew,\"2.5\"\r\n\"q\"\"x\",1e3\r\n",
    ),
    ("empty.csv", b""),
    ("number.csv", b"bench,ms\nsort,abc\n"),
    ("short.csv", b"bench,ms\nsort\n"),
    ("text.csv", b"bench,ms\n\xff,1\n"),
    ("twice.csv", b"bench,bench\n1,2\n"),
    ("open.csv", b"bench,ms\n\"sort,1\n"),
    ("huge.csv", b"bench,ms\na,1e308\na,1e308\n"),
];

struct Program<'a> {
    source: &'a Path,
    binary: &'a Path,
    root: &'a Path,
}

impl Program<'_> {
    fn compare(&self, flags: &[&str], keys: &[&str], words: &[&str]) -> Output {
        let launch = |command: &mut Command| {
            command
                .args(flags)
                .arg(format!("--fs-root={}", self.root.display()))
                .args(keys.iter().map(|key| format!("--read={key}")))
                .arg("--")
                .args(words)
                .output()
                .unwrap()
        };
        let native = launch(&mut Command::new(self.binary));
        let expected = launch(Command::new(TESSERA).arg("run").arg(self.source));
        assert_eq!(native, expected, "{flags:?} {words:?}");
        native
    }
}

pub fn tstat(root: &Path, backend: &str, build: impl Fn(&Path, &Path) -> Command) {
    let source = Path::new(EXAMPLES).join("packages/tstat");
    let binary = root.join(format!("{backend}-tstat"));
    success(
        &build(&source, &binary)
            .arg("--native-effects")
            .output()
            .unwrap(),
    );
    if backend == "cranelift" {
        small_frame(&fs::read(&binary).unwrap());
    }
    let files = root.join(format!("{backend}-tables"));
    fs::create_dir(&files).unwrap();
    for (name, text) in TABLES {
        fs::write(files.join(name), text).unwrap();
    }
    let program = Program {
        source: &source,
        binary: &binary,
        root: &files,
    };
    let mut keys = TABLES.map(|(name, _)| name).to_vec();
    keys.push("absent.csv");
    let flags = ["--args", "--stdout"];
    let mut passed = 0;
    for file in keys.iter().chain(&["ungranted.csv"]) {
        let words = [&["summary", file], &COLUMNS[..]].concat();
        passed += u32::from(program.compare(&flags, &keys, &words).status.success());
        program.compare(&["--args", "--stdout", "--json"], &keys, &words);
        let words = [&["compare", "a.csv", file], &COLUMNS[..]].concat();
        program.compare(&flags, &keys, &words);
    }
    assert_eq!(passed, 2);
    for words in [
        &[][..],
        &["summary", "a.csv"],
        &["summary", "a.csv", "--by"],
        &["summary", "a.csv", "--other"],
        &["summary", "a.csv", "--by", "none", "--value", "ms"],
    ] {
        program.compare(&flags, &keys, words);
    }
    let words = [&["summary", "a.csv"], &COLUMNS[..]].concat();
    program.compare(&["--args"], &keys, &words);
    program.compare(&["--stdout"], &keys, &words);
}

/// The generated function reuses its stack slots, which needs the patch in
/// `third_party/README.md`. Without it, this frame takes 15 KB, and one over
/// 4 KB costs a quarter of the time of the program.
fn small_frame(binary: &[u8]) {
    // push %rbp; mov %rsp, %rbp; sub $imm32, %rsp
    let prologue = [0x55, 0x48, 0x89, 0xe5, 0x48, 0x81, 0xec];
    let mut frames = binary
        .windows(prologue.len() + 4)
        .filter_map(|code| code.strip_prefix(&prologue))
        .map(|size| u32::from_le_bytes(size.try_into().unwrap()))
        .peekable();
    assert!(frames.peek().is_some(), "no large frame");
    let largest = frames.max().unwrap();
    assert!(largest < 4096, "a frame of {largest} bytes");
}

pub fn csv_totals(root: &Path, backend: &str, build: impl Fn(&Path, &Path) -> Command) {
    let source = Path::new(EXAMPLES).join("csv-totals.tes");
    let binary = root.join(format!("{backend}-totals"));
    success(
        &build(&source, &binary)
            .arg("--native-effects")
            .output()
            .unwrap(),
    );
    let mut passed = 0;
    // Rows and characters that end in another chunk.
    let long = "é,1.5\n".repeat(30_000);
    let long = format!("name,ms\n{long}");
    for (name, text) in TABLES.into_iter().chain([("long", long.as_bytes())]) {
        let files = root.join(format!("{backend}-totals-{name}"));
        fs::create_dir(&files).unwrap();
        fs::write(files.join("runs.csv"), text).unwrap();
        let program = Program {
            source: &source,
            binary: &binary,
            root: &files,
        };
        for flags in [&[][..], &["--json"]] {
            let output = program.compare(flags, &["runs.csv"], &[]);
            passed += u32::from(output.status.success());
            program.compare(flags, &["other"], &[]);
        }
    }
    assert_eq!(passed, 6);
}
