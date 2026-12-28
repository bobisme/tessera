//! The builtin linker (bn-2gbg): what it writes, against real linkers, and
//! what it refuses.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "../examples/native-runtime-distribution.rs"]
#[allow(dead_code)]
mod distribution;
#[path = "support/link_audit.rs"]
mod link_audit;

use std::{
    collections::BTreeSet,
    fs,
    io::{Read as _, Write},
    os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use tessera::native_link::check_image;

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");
const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const FALLIBLE: &str = "main(x: Int) → Int ← quotient(100, x) + 1\n";

struct Package {
    dir: tempfile::TempDir,
}

fn success(output: &Output) {
    assert!(output.status.success(), "{output:?}");
}

fn read(path: impl AsRef<Path>) -> Vec<u8> {
    let path = path.as_ref();
    fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

impl Package {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path().join("runtime");
        fs::create_dir(&runtime).unwrap();
        fs::create_dir(dir.path().join("empty")).unwrap();
        let core = Path::new(ROOT).join("runtime/native_cpu/package_core_v1.c");
        let requirement = distribution::build_shared(&runtime, &core, "cc").unwrap();
        fs::write(dir.path().join("requirement.json"), requirement).unwrap();
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn source(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, text).unwrap();
        path
    }

    /// With all names, which most tests here read.
    fn build(&self, source: &Path, to: &Path, linker: &str, backend: &str) -> Command {
        let mut command = self.plain(source, to, linker, backend);
        command.arg("--symbols");
        command
    }

    /// As programs are built by default.
    fn plain(&self, source: &Path, to: &Path, linker: &str, backend: &str) -> Command {
        let mut command = Command::new(TESSERA);
        command.arg("build").arg(source).arg("-o").arg(to);
        command.args(["--backend", backend, "--linker", linker]);
        command.arg("--runtime-dir").arg(self.path("runtime"));
        command
            .arg("--runtime-requirement")
            .arg(self.path("requirement.json"));
        command
    }

    /// The objects and output of a build with a real linker. The driver is a
    /// script that keeps its inputs.
    fn capture(&self, source: &Path, flags: &[&str], linker: &str, backend: &str) -> Captured {
        let dir = tempfile::tempdir_in(self.dir.path()).unwrap();
        let script = format!(
            "#!/bin/sh\nfor f; do case $f in */kernel.o|*/metadata.o) cp \"$f\" '{0}';; \
             */*launcher-v1.o) basename \"$f\" > '{0}/launcher';; esac; done\nPATH={1} exec cc \"$@\"\n",
            dir.path().display(),
            std::env::var("PATH").unwrap()
        );
        let cc = dir.path().join("cc");
        fs::write(&cc, script).unwrap();
        fs::set_permissions(&cc, fs::Permissions::from_mode(0o755)).unwrap();
        let output = dir.path().join("linked");
        let path = format!(
            "{}:{}",
            dir.path().display(),
            std::env::var("PATH").unwrap()
        );
        let mut command = self.build(source, &output, linker, backend);
        success(&command.args(flags).env("PATH", path).output().unwrap());
        Captured::open(dir.path())
    }

    fn image(&self, launcher: &str) -> Vec<u8> {
        let name = launcher.replace(".o", ".image");
        read(self.path("runtime").join(name))
    }

    fn audit(&self, captured: &Captured) -> (Vec<u8>, link_audit::Compared) {
        let image = self.image(&captured.launcher);
        let objects = [&captured.kernel[..], &captured.metadata];
        let finished = finish_image(&image, &objects).unwrap();
        let launcher = read(self.path("runtime").join(&captured.launcher));
        let compared = link_audit::audit(&image, &finished, &captured.linked, &objects, &launcher);
        assert!(compared.bytes > 0, "{compared:?}");
        (finished, compared)
    }
}

struct Captured {
    kernel: Vec<u8>,
    metadata: Vec<u8>,
    linked: Vec<u8>,
    launcher: String,
}

impl Captured {
    fn open(dir: &Path) -> Self {
        let launcher = fs::read_to_string(dir.join("launcher")).unwrap();
        Self {
            kernel: read(dir.join("kernel.o")),
            metadata: read(dir.join("metadata.o")),
            linked: read(dir.join("linked")),
            launcher: launcher.trim().into(),
        }
    }
}

fn mold() -> bool {
    let path = std::env::var_os("PATH").unwrap();
    std::env::split_paths(&path).any(|dir| dir.join("ld.mold").is_file())
}

/// One program for each launcher and kind of import.
#[test]
fn finished_programs_mean_what_a_real_linker_makes_of_them() {
    let package = Package::new();
    let fallible = package.source("fallible.tes", FALLIBLE);
    let exponent = package.source(
        "exponent.tes",
        "main(xs: Vec F64 n) → Vec F64 n ← exp(xs)\n",
    );
    let softmax = package.source("softmax.tes", SOFTMAX);
    let words = Path::new(ROOT).join("examples/std-word-count.tes");
    let tasks = Path::new(ROOT).join("tests/fixtures/tasks");
    let pair = tasks.join("concurrent-pair.tes");
    let cancel = tasks.join("native-continuation-cancel.tes");
    let mut linkers = vec!["system"];
    linkers.extend(mold().then_some("mold"));
    for (source, flags) in [
        (&fallible, &[][..]),
        (&exponent, &[]),
        (&softmax, &[]),
        (&words, &[]),
        (&pair, &["--native-tasks"]),
        (&cancel, &["--native-tasks"]),
    ] {
        for backend in distribution::llvm_helper::backends() {
            for linker in &linkers {
                let captured = package.capture(source, flags, linker, backend);
                let (finished, compared) = package.audit(&captured);
                assert!(
                    compared.calls >= 3 && compared.references > 0,
                    "{source:?} {compared:?}"
                );
                assert_eq!(compared.dropped, 0, "{source:?}");
                // The compiler writes the same file.
                let output = package.path("built");
                fs::remove_file(&output).ok();
                let mut build = package.build(source, &output, "builtin", backend);
                let build = build.args(flags).env("PATH", package.path("empty"));
                success(&build.output().unwrap());
                assert!(read(&output) == finished, "{source:?} {backend} {linker}");
            }
        }
    }
}

const SOFTMAX: &str = "main(x: Matrix F32 m n) → Matrix F32 m n ← x → softmax(1)\n";

/// The forms of the launcher, each with a function that only it calls.
const FORMS: [(&str, &str); 4] = [
    ("tessera_launcher_form_scalar_v1", "10run_scalar"),
    ("tessera_launcher_form_arrays_v1", "6arrays3run"),
    ("tessera_launcher_form_flat_v1", "4flat7integer"),
    // Only `tessera bench` makes a program that names it.
    ("tessera_launcher_form_bench_v1", "5bench4form"),
];

/// Finish with all names.
fn finish_image(image: &[u8], objects: &[&[u8]]) -> Result<Vec<u8>, String> {
    tessera::native_link::finish_image(image, objects, true)
}

/// Functions and constants of a finished file by name.
fn addresses(program: &[u8]) -> Vec<(String, u64)> {
    use object::{Object, ObjectSymbol};
    let file = object::File::parse(program).unwrap();
    let defined = file.symbols().filter(|symbol| symbol.is_definition());
    let named = defined.map(|s| (s.name().unwrap_or_default().to_owned(), s.address()));
    named.collect()
}

fn address(names: &[(String, u64)], name: &str) -> u64 {
    let found = names.iter().find(|(other, _)| other == name);
    found.unwrap_or_else(|| panic!("no {name}")).1
}

/// The place in the file of the constant that names a form, and its address.
fn parts(program: &[u8]) -> (usize, u64) {
    use object::{Object, ObjectSegment};
    let at = address(&addresses(program), "tessera_launcher_parts_v1");
    let file = object::File::parse(program).unwrap();
    let mut segments = file.segments();
    let segment = segments.find(|s| (s.address()..s.address() + s.size()).contains(&at));
    let segment = segment.unwrap();
    let place = segment.file_range().0 + at - segment.address();
    (place as usize, at)
}

fn execute(program: &Path, args: &[&str], input: &str) -> Output {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A program that refuses to start does not read its input.
    child.stdin.take().unwrap().write_all(input.as_bytes()).ok();
    child.wait_with_output().unwrap()
}

/// Every kind of program and launcher: the finished file names the form that
/// it needs, and every linker leaves the others out (bn-2ze29).
#[test]
fn programs_carry_only_the_form_that_they_name() {
    let package = Package::new();
    let text = "main(xs: Seq String) → Seq String ← map(x ↦ f\"{x}.\", xs)\n";
    let print = "use std.io (printOrFail as print)\nmain(n: Int) → Int ←\n  _ ← print(f\"n is {n}\")\n  n\n";
    let contract = "f(n: Int) → Int\n  spec\n    requires n > 0\n    ensures result > 2\n  ← n + 1\nmain(n: Int) → Int ← f(n)\n";
    let array = "main(xs: Vec F64 n) → Vec F64 n ← exp(xs)\n";
    // Array entries with a contract have no native build.
    let items = "f(xs: Seq Int) → Int\n  spec\n    requires length(xs) > 0\n  ← xs[0]\nmain(xs: Seq Int) → Int ← f(xs)\n";
    let keys = "use std.random (Key, derive, uniformInt)\nmain(k: Key) → Int ← uniformInt(derive(k, \"a\"), 0, 100)\n";
    let pair = Path::new(ROOT).join("tests/fixtures/tasks/concurrent-pair.tes");
    let pair = fs::read_to_string(pair).unwrap();
    let key = r#"[{"generator":"philox4x32-10/1","seed":7,"path":[]}]"#;
    let [scalar, arrays, flat] = [0, 1, 2];
    let (snapshots, fusion) = ("--native-snapshots", "--native-fusion");
    let (effects, tasks) = ("--native-effects", "--native-tasks");
    let mut linkers = vec!["system", "builtin"];
    linkers.extend(mold().then_some("mold"));
    for (name, source, flag, input, form) in [
        ("scalar", FALLIBLE, "", "7", scalar),
        ("snapshots", FALLIBLE, snapshots, "7", scalar),
        ("contract", contract, "", "4", scalar),
        ("contract fusion", contract, fusion, "4", scalar),
        ("contract items", items, "", "[[4]]", flat),
        ("arrays", array, "", "[[1,0]]", arrays),
        ("fusion", array, fusion, "[[1,0]]", arrays),
        ("texts", text, "", r#"[["a","é"]]"#, flat),
        ("keys", keys, "", key, flat),
        ("effects", print, effects, "4", flat),
        ("tasks", &pair, tasks, "[[4,-3]]", flat),
    ] {
        let flags: Vec<_> = Some(flag)
            .filter(|flag| !flag.is_empty())
            .into_iter()
            .collect();
        let args: &[&str] = if flag == effects {
            &["--stdout", "-"]
        } else {
            &["-"]
        };
        // In thousands of bytes, about a tenth above today's files.
        let limit = match flag {
            "--native-effects" | "--native-tasks" => 990,
            _ => [420, 630, 740][form],
        };
        let source = package.source("program.tes", source);
        for backend in distribution::llvm_helper::backends() {
            let mut outputs = Vec::new();
            for linker in &linkers {
                let label = format!("{name} {backend} {linker}");
                let program = package.path(&label.replace(' ', "-"));
                let mut build = package.build(&source, &program, linker, backend);
                success(&build.args(&flags).output().unwrap());
                let run = execute(&program, args, input);
                success(&run);
                outputs.push(run.stdout);

                let data = read(&program);
                let names = addresses(&data);
                let (place, at) = parts(&data);
                let distance = i32::from_le_bytes(data[place..place + 4].try_into().unwrap());
                let target = at.wrapping_add_signed(distance.into());
                assert_eq!(target, address(&names, FORMS[form].0), "{label}");
                for (index, (symbol, function)) in FORMS.into_iter().enumerate() {
                    let has = |end: &str| names.iter().any(|(name, _)| name.contains(end));
                    let expected = index == form;
                    assert_eq!(has(symbol), expected, "{label}: {symbol}");
                    assert_eq!(has(function), expected, "{label}: {function}");
                }
                let limit = if *linker == "builtin" {
                    match flag {
                        "--native-effects" | "--native-tasks" => 1190,
                        _ => [540, 750, 870][form],
                    }
                } else {
                    limit
                };
                assert!(data.len() < limit * 1000, "{label}: {} bytes", data.len());
            }
            assert!(outputs.windows(2).all(|w| w[0] == w[1]), "{name} {backend}");
        }
    }
}

/// A program that names no form, another one, or some other function says so
/// and does not run it. A package without named forms is refused.
#[test]
fn a_form_that_does_not_fit_the_metadata_never_runs() {
    let package = Package::new();
    let array = "main(xs: Vec F64 n) → Vec F64 n ← exp(xs)\n";
    let text = "main(xs: Seq String) → Seq String ← map(x ↦ f\"{x}.\", xs)\n";
    let mut linkers = vec!["system", "builtin"];
    linkers.extend(mold().then_some("mold"));
    for (own, (source, input)) in [(FALLIBLE, "7"), (array, "[[1,0]]"), (text, r#"[["a"]]"#)]
        .into_iter()
        .enumerate()
    {
        let source = package.source("program.tes", source);
        for linker in &linkers {
            let label = format!("{own}-{linker}");
            let program = package.path(&label);
            let build = package
                .build(&source, &program, linker, "cranelift")
                .output();
            success(&build.unwrap());
            success(&execute(&program, &["-"], input));
            let data = read(&program);
            let names = addresses(&data);
            let (place, at) = parts(&data);
            let form = address(&names, FORMS[own].0);
            let mut targets = vec![at, form + 8, form - 1];
            targets.push(address(&names, "main"));
            targets.push(address(&names, "tessera_fn_0"));
            for (index, target) in targets.into_iter().enumerate() {
                let distance = (target.wrapping_sub(at) as i64) as i32;
                let mut wrong = data.clone();
                wrong[place..place + 4].copy_from_slice(&distance.to_le_bytes());
                let program = package.path(&format!("{label}-{index}"));
                fs::write(&program, wrong).unwrap();
                fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
                let run = execute(&program, &["--json", "-"], input);
                assert_eq!(run.status.code(), Some(1), "{label} {index}: {run:?}");
                assert!(run.stdout.is_empty(), "{label} {index}: {run:?}");
                let error: serde_json::Value = serde_json::from_slice(&run.stderr).unwrap();
                assert_eq!(error["class"], "host_abort");
                assert_eq!(
                    error["message"],
                    "the program does not name the launcher form that its metadata needs"
                );
            }
        }
    }
    for name in ["runtime/runtime-manifest.json", "requirement.json"] {
        let text = fs::read_to_string(package.path(name)).unwrap();
        fs::write(package.path(name), text.replace("launcher-parts-v1", "zz")).unwrap();
    }
    let (source, output) = (package.path("program.tes"), package.path("refused"));
    for linker in linkers {
        let build = package
            .build(&source, &output, linker, "cranelift")
            .output();
        let build = build.unwrap();
        let error = String::from_utf8_lossy(&build.stderr);
        assert!(!build.status.success() && !output.exists());
        assert!(
            error.contains("does not advertise launchers whose form a program names"),
            "{error}"
        );
    }
}

/// The pieces that a finished file has.
fn pieces_of(program: &[u8]) -> BTreeSet<String> {
    use object::{Object, ObjectSection};
    let file = object::File::parse(program).unwrap();
    let names = file.sections().map(|s| s.name().unwrap().to_owned());
    names.filter(|name| name.starts_with("tessera.")).collect()
}

fn owners(piece: &str) -> u128 {
    u128::from_str_radix(piece.rsplit('.').next().unwrap(), 16).unwrap()
}

/// Loaded ranges of memory.
fn loaded(program: &[u8]) -> Vec<std::ops::Range<u64>> {
    use object::{Object, ObjectSegment};
    let file = object::File::parse(program).unwrap();
    let segments = file.segments();
    segments
        .map(|s| s.address()..s.address() + s.size())
        .collect()
}

/// Ranges of memory that come from the file. The rest of a segment has zeros.
fn stored(program: &[u8]) -> Vec<std::ops::Range<u64>> {
    use object::{Object, ObjectSegment};
    let file = object::File::parse(program).unwrap();
    let segments = file.segments();
    segments
        .map(|s| s.address()..s.address() + s.file_range().1)
        .collect()
}

/// A finished file has nothing of what it leaves out, wherever that lies: what no
/// cut removes is overwritten (bn-wof8u). This looks at every byte of the file up
/// to the end of the last segment, and says how many are overwritten.
fn nothing_left(image: &[u8], finished: &[u8], left: &[std::ops::Range<u64>]) -> usize {
    use object::{Object, ObjectSegment};
    let file = object::File::parse(finished).unwrap();
    let mut segments: Vec<_> = file
        .segments()
        .map(|s| (s.file_range(), s.address()))
        .collect();
    segments.sort();
    let empty = |byte: &u8| [0, 0xa5, 0xcc].contains(byte);
    let (mut end, mut overwritten) = (0, 0);
    let mut check = |bytes: &[u8], at: u64| {
        let real = bytes.iter().position(|byte| !empty(byte));
        assert_eq!(real, None, "{at:#x} of {} bytes", image.len());
        overwritten += bytes.iter().filter(|&&byte| byte != 0).count();
    };
    for ((start, size), address) in segments {
        // Between the segments of a file is what is left of a gap.
        check(&finished[end.min(start) as usize..start as usize], end);
        for range in left {
            let from = range.start.max(address);
            let to = range.end.min(address + size);
            if from < to {
                let at = |place: u64| (place - address + start) as usize;
                check(&finished[at(from)..at(to)], from);
            }
        }
        end = end.max(start + size);
    }
    overwritten
}

/// The table of the loader: place, type and symbol, and addend.
fn relocations(program: &[u8]) -> Vec<(u64, u64, i64)> {
    use object::{Object, ObjectSection};
    let file = object::File::parse(program).unwrap();
    let table = file.section_by_name(".rela.dyn").unwrap();
    let words = table.data().unwrap().chunks(8);
    let words: Vec<_> = words
        .map(|w| u64::from_le_bytes(w.try_into().unwrap()))
        .collect();
    words.chunks(3).map(|e| (e[0], e[1], e[2] as i64)).collect()
}

/// The sections of an image that a finished file does not have.
fn left_out(image: &[u8], kept: &BTreeSet<String>) -> Vec<std::ops::Range<u64>> {
    use object::{Object, ObjectSection};
    let file = object::File::parse(image).unwrap();
    let pieces = file.sections().filter(|s| {
        let name = s.name().unwrap();
        name.starts_with("tessera.") && !kept.contains(name)
    });
    pieces
        .map(|s| s.address()..s.address() + s.size())
        .collect()
}

#[test]
fn typical_programs_decide_the_order_of_pieces() {
    distribution::image_build::pieces::tests::typical_programs_decide_the_order();
}

/// For each function of the runtime, a program that calls only this one has
/// everything that the function can reach, and no piece of other groups.
#[test]
fn each_function_comes_with_what_it_needs() {
    use distribution::image_build::pieces;
    use pieces::GROUPS;
    use pieces::tests::{
        faults_are_noticed, pieces_are_in_order, reached, wrong_constants_are_noticed,
        wrong_owners_are_noticed,
    };
    let package = Package::new();
    // It has every function, and only functions of the others.
    pieces::tests::groups_belong_together(&read(package.path("runtime/regex-launcher-v1.o")));
    let pair = Path::new(ROOT).join("tests/fixtures/tasks/concurrent-pair.tes");
    let source = package.source("fallible.tes", FALLIBLE);
    let (mut tried, mut overwritten) = (BTreeSet::new(), 0);
    let serve = Path::new(ROOT).join("tests/fixtures/network/serve.tes");
    for (source, flags, other) in [
        (&source, &[][..], None),
        (&pair, &["--native-tasks"], None),
        (&serve, &["--native-effects"], None),
        // It has everything that the network launcher has.
        (&serve, &["--native-effects"], Some("regex-launcher-v1.o")),
    ] {
        let captured = package.capture(source, flags, "system", "cranelift");
        let launcher = other.unwrap_or(&captured.launcher);
        let image = package.image(launcher);
        let launcher = read(package.path("runtime").join(launcher));
        wrong_owners_are_noticed(&launcher);
        wrong_constants_are_noticed(&launcher);
        faults_are_noticed(&launcher, &image);
        pieces_are_in_order(&launcher, &image);
        let program = [&captured.kernel[..], &captured.metadata];
        let own = pieces_of(&finish_image(&image, &program).unwrap());
        let all = pieces_of(&image);
        assert!(own.len() < all.len(), "{} of {}", own.len(), all.len());
        for (group, name) in (0..GROUPS.len()).flat_map(|g| GROUPS[g].1.iter().map(move |n| (g, n)))
        {
            let Some(needed) = reached(&launcher, name) else {
                continue; // Only another launcher has it.
            };
            let text = format!("extern int {name}(void); int extra(void) {{ return {name}(); }}");
            let extra = compile(&package, &text, &[]);
            let finished = finish_image(&image, &[program[0], program[1], &extra]).unwrap();
            let found = pieces_of(&finished);
            assert!(needed.is_subset(&found), "{name}: {needed:?} {found:?}");
            let expected = all
                .iter()
                .filter(|p| own.contains(*p) || owners(p) & 1 << group != 0);
            assert_eq!(found, expected.cloned().collect(), "{name}");
            // The loader still fills in every address of what is there, and no
            // other.
            let left = left_out(&image, &found);
            let gone = |at: u64| left.iter().any(|range| range.contains(&at));
            let kept: BTreeSet<_> = relocations(&finished).into_iter().collect();
            let mut dropped = 0;
            for entry in relocations(&image) {
                let (at, kind, _) = entry;
                if gone(at) {
                    assert!(!kept.contains(&entry), "{name}: {entry:x?}");
                    dropped += 1;
                } else if kind == 8 {
                    assert!(kept.contains(&entry), "{name}: {entry:x?}");
                }
            }
            assert_eq!(kept.len() + dropped, relocations(&image).len(), "{name}");
            overwritten += nothing_left(&image, &finished, &left);
            // Its pieces are in the file, whole.
            let ranges = stored(&finished);
            use object::{Object, ObjectSection};
            let file = object::File::parse(&finished[..]).unwrap();
            for section in file
                .sections()
                .filter(|s| found.contains(s.name().unwrap()))
            {
                let (start, end) = (section.address(), section.address() + section.size());
                let mut at = start;
                for range in &ranges {
                    if range.contains(&at) {
                        at = range.end.min(end);
                    }
                }
                assert_eq!(at, end, "{name}: {:?}", section.name());
            }
            tried.insert(name);
        }
    }
    let all: usize = GROUPS.iter().map(|(_, names)| names.len()).sum();
    assert_eq!(tried.len(), all);
    // Or the check above has seen nothing.
    assert!(overwritten > 100_000, "{overwritten}");
}

/// Without `--symbols` neighbouring pieces are one section. The loaded bytes are the
/// same, every function that is there has its section, and no name is left over.
#[test]
fn neighbouring_pieces_are_one_section() {
    use object::{Object, ObjectSection, ObjectSymbol};
    let package = Package::new();
    let words = Path::new(ROOT).join("examples/std-word-count.tes");
    for (source, flags) in [
        (package.source("fallible.tes", FALLIBLE), &[][..]),
        (words, &[]),
        (
            Path::new(ROOT).join("tests/fixtures/network/serve.tes"),
            &["--native-effects"],
        ),
    ] {
        let captured = package.capture(&source, flags, "system", "cranelift");
        let image = package.image(&captured.launcher);
        let program = [&captured.kernel[..], &captured.metadata];
        let plain = tessera::native_link::finish_image(&image, &program, false).unwrap();
        let named = finish_image(&image, &program).unwrap();
        // Here the unwinding tables go too.
        let mut left = left_out(&image, &pieces_of(&named));
        nothing_left(&image, &named, &left);
        let whole = object::File::parse(&image[..]).unwrap();
        let tables = whole.sections().filter(|s| {
            let name = s.name().unwrap();
            name.starts_with(".eh_frame") || name == ".gcc_except_table"
        });
        let before = left.len();
        left.extend(tables.map(|s| s.address()..s.address() + s.size()));
        assert!(left.len() > before);
        nothing_left(&image, &plain, &left);
        let [plain, named] = [&plain, &named].map(|data| object::File::parse(&data[..]).unwrap());
        let pieces = |file: &object::File<'_>| -> Vec<_> {
            let found = file
                .sections()
                .filter(|s| s.name().unwrap().starts_with("tessera."));
            found
                .map(|s| {
                    (
                        s.name().unwrap().to_owned(),
                        s.address()..s.address() + s.size(),
                    )
                })
                .collect()
        };
        let (few, all) = (pieces(&plain), pieces(&named));
        assert!(
            few.len() < 20 && all.len() > 50,
            "{} {}",
            few.len(),
            all.len()
        );
        for (name, piece) in &all {
            let within = few
                .iter()
                .find(|(_, s)| s.start <= piece.start && piece.end <= s.end);
            let (kind, _) = within.unwrap_or_else(|| panic!("{name}"));
            assert!(name.starts_with(kind), "{name} {kind}");
            // A section says where its bytes are.
            let bytes = |file: &object::File<'_>| {
                let mut sections = file.sections();
                let section = sections.find(|s| {
                    s.name().unwrap().starts_with("tessera.")
                        && s.address() <= piece.start
                        && piece.end <= s.address() + s.size()
                });
                let section = section.unwrap();
                let at = (piece.start - section.address()) as usize;
                section.data().unwrap()[at..at + (piece.end - piece.start) as usize].to_vec()
            };
            assert!(bytes(&plain) == bytes(&named), "{name}");
        }
        let mut functions = 0;
        for symbol in plain
            .symbols()
            .filter(|s| s.is_global() && s.name().unwrap().starts_with("nc_"))
        {
            let section = plain
                .section_by_index(symbol.section_index().unwrap())
                .unwrap();
            let range = section.address()..section.address() + section.size();
            assert!(range.contains(&symbol.address()), "{symbol:?} {range:x?}");
            functions += 1;
        }
        assert!(functions > 0);
        let names = plain.section_by_name(".shstrtab").unwrap().data().unwrap();
        let used: BTreeSet<_> = plain
            .sections()
            .map(|s| s.name().unwrap().to_owned())
            .collect();
        for name in names
            .split(|&byte| byte == 0)
            .filter(|name| !name.is_empty())
        {
            assert!(used.contains(std::str::from_utf8(name).unwrap()));
        }
    }
}

/// If a table that stays has the address of a part that goes, the image was
/// divided wrongly, and no program is made from it.
#[test]
fn an_address_of_what_is_left_out_is_noticed() {
    use object::{Object, ObjectSection};
    let package = Package::new();
    let source = package.source("fallible.tes", FALLIBLE);
    let captured = package.capture(&source, &[], "system", "cranelift");
    let image = package.image(&captured.launcher);
    let program = [&captured.kernel[..], &captured.metadata];
    let finished = finish_image(&image, &program).unwrap();
    let left = left_out(&image, &pieces_of(&finished));
    let file = object::File::parse(&image[..]).unwrap();
    let start = file
        .section_by_name(".rela.dyn")
        .unwrap()
        .file_range()
        .unwrap()
        .0;
    let tables = file.section_by_name(".data.rel.ro").unwrap();
    let tables = tables.address()..tables.address() + tables.size();
    let entries = relocations(&image);
    let stays = entries
        .iter()
        .position(|e| e.1 == 8 && tables.contains(&e.0));
    let at = start as usize + stays.unwrap() * 24 + 16;
    let mut tried = 0;
    // Code, constants and other tables; the first byte and the last.
    for part in left.iter().step_by(left.len() / 40 + 1) {
        for target in [part.start, part.end - 1] {
            let mut bad = image.clone();
            bad[at..at + 8].copy_from_slice(&target.to_le_bytes());
            let error = finish_image(&bad, &program).unwrap_err();
            assert!(error.contains("which the program leaves out"), "{error}");
            check_image(&bad).unwrap_err();
            tried += 1;
        }
    }
    assert!(tried > 40, "{tried}");
}

/// In this mode the parts that a program leaves out are in its file, and nothing
/// in them looks like a value. `tests/native_recompiled.py` runs programs so.
#[test]
fn left_out_parts_are_filled_for_tests() {
    use distribution::TEST_FILLED;
    use object::{Object, ObjectSection};
    if std::env::var_os(TEST_FILLED).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "left_out_parts_are_filled_for_tests"])
            .env(TEST_FILLED, "1")
            .output()
            .unwrap();
        success(&output);
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let package = Package::new();
    let source = package.source("fallible.tes", FALLIBLE);
    let captured = package.capture(&source, &[], "system", "cranelift");
    let image = package.image(&captured.launcher);
    let program = [&captured.kernel[..], &captured.metadata];
    let finished = finish_image(&image, &program).unwrap();
    let kept = pieces_of(&finished);
    let file = object::File::parse(&image[..]).unwrap();
    let mut kinds = BTreeSet::new();
    for section in file.sections() {
        let name = section.name().unwrap();
        if name.starts_with("tessera.") {
            let (at, size) = section.file_range().unwrap();
            let bytes = &finished[at as usize..(at + size) as usize];
            let code = name.starts_with("tessera.code.");
            let pattern = if code { 0xcc } else { 0xa5 };
            let filled = bytes.iter().all(|&byte| byte == pattern);
            assert_eq!(filled, !kept.contains(name), "{name}");
            kinds.insert((name.split('.').nth(1).unwrap(), filled));
        }
    }
    assert_eq!(kinds.len(), 6, "{kinds:?}");
    let path = package.path("filled");
    fs::write(&path, &finished).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let output = execute(&path, &["-"], "7");
    success(&output);
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("15"),
        "{output:?}"
    );
}

/// Nothing is mapped where a program has a gap, and it has few headers: older
/// kernels accept at most a page of them.
#[test]
fn gaps_are_not_mapped() {
    let package = Package::new();
    let plain = package.source("fallible.tes", FALLIBLE);
    mapped(&package, &plain, &[], false);
    // Its launcher has many constants with addresses, and it needs few of them.
    let sockets = "use std.net (connect)\nmain(x: Int) → Bool ← if x > 100 then isOk(connect(\"tcp,127.0.0.1,9\")) else false\n";
    let sockets = package.source("sockets.tes", sockets);
    mapped(&package, &sockets, &["--native-effects"], true);
}

/// `zeros`: it must have a gap among the constants that the loader protects.
fn mapped(package: &Package, source: &Path, flags: &[&str], zeros: bool) {
    let program = package.path(if zeros { "zeros" } else { "program" });
    let mut build = package.build(source, &program, "builtin", "cranelift");
    success(&build.args(flags).output().unwrap());
    let ranges = loaded(&read(&program));
    assert!(ranges.len() * 56 < 4096, "{}", ranges.len());
    let gaps: Vec<_> = ranges
        .windows(2)
        .map(|pair| pair[0].end.next_multiple_of(4096)..pair[1].start / 4096 * 4096)
        .filter(|gap| gap.start < gap.end)
        .collect();
    let size: u64 = gaps.iter().map(|gap| gap.end - gap.start).sum();
    assert!(size > 500_000, "{size}");
    let mut child = Command::new(&program)
        .args(zeros.then_some("--network"))
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // It waits for input once it runs.
    let maps = format!("/proc/{}/maps", child.id());
    let path = program.to_str().unwrap();
    let own = loop {
        let maps = fs::read_to_string(&maps).unwrap();
        let wait = fs::read_to_string(format!("/proc/{}/wchan", child.id())).unwrap();
        if wait.contains("pipe") {
            break maps;
        }
        assert!(child.try_wait().unwrap().is_none(), "it ended");
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let range = |line: &str| {
        let (start, end) = line.split(' ').next().unwrap().split_once('-').unwrap();
        let number = |text| u64::from_str_radix(text, 16).unwrap();
        number(start)..number(end)
    };
    let base = own.lines().find(|line| line.ends_with(path)).unwrap();
    let base = range(base).start;
    for gap in &gaps {
        for line in own.lines() {
            let mapped = range(line);
            let apart = mapped.end <= base + gap.start || base + gap.end <= mapped.start;
            assert!(apart, "{gap:x?} {line}");
        }
    }
    // A gap among constants with addresses is memory with zeros that nobody can
    // write. The last such range has variables.
    let file = read(&program);
    let empty: Vec<_> = loaded(&file)
        .into_iter()
        .zip(stored(&file))
        .map(|(all, stored)| stored.end..all.end)
        .filter(|empty| empty.start < empty.end)
        .collect();
    let (_, empty) = empty.split_last().unwrap();
    assert!(!zeros || !empty.is_empty(), "{empty:x?}");
    for gap in empty {
        assert!(gap.end % 4096 == 0, "{gap:x?}");
        let first = gap.start.next_multiple_of(4096);
        if first == gap.end {
            continue; // The zeros are only in the last page of the part before it.
        }
        let mut lines = own.lines();
        let line = lines.find(|line| range(line).contains(&(base + first)));
        let line = line.unwrap();
        assert!(line.contains(" r--p 00000000 00:00 0"), "{line}");
        assert!(range(line).end >= base + gap.end, "{line}");
    }
    child.stdin.take().unwrap().write_all(b"7").unwrap();
    success(&child.wait_with_output().unwrap());
}

/// A panic prints its message and place and aborts. Backtraces are left out of
/// every program, with names or without. The program's function is replaced by one
/// that calls a panicking function of the standard library.
#[test]
fn a_panic_prints_its_message() {
    let package = Package::new();
    let source = package.source("fallible.tes", FALLIBLE);
    let mut linkers = vec!["system", "builtin"];
    linkers.extend(mold().then_some("mold"));
    for linker in linkers {
        let [named, plain] =
            ["named", "plain"].map(|kind| package.path(&format!("{linker}-{kind}")));
        success(
            &package
                .build(&source, &named, linker, "cranelift")
                .output()
                .unwrap(),
        );
        success(
            &package
                .plain(&source, &plain, linker, "cranelift")
                .output()
                .unwrap(),
        );
        let names = addresses(&read(&named));
        let panic = names
            .iter()
            .find(|(name, _)| name.contains("6option13unwrap_failed"));
        let panic = panic.unwrap().1;
        let code = |data: &[u8], address: u64| {
            use object::{Object, ObjectSegment};
            let file = object::File::parse(data).unwrap();
            let mut segments = file.segments();
            let segment =
                segments.find(|s| (s.address()..s.address() + s.size()).contains(&address));
            let segment = segment.unwrap();
            let place = (segment.file_range().0 + address - segment.address()) as usize;
            (place, segment.address() + segment.size() - address)
        };
        // Without names it is at the same place in the same code. mold puts the
        // tables before the code, which moves it.
        let text = [&named, &plain].map(|program| {
            use object::{Object, ObjectSection};
            let data = read(program);
            let file = object::File::parse(&data[..]).unwrap();
            file.section_by_name(".text").unwrap().address()
        });
        let places = text.map(|start| panic - text[0] + start);
        let functions = [(&named, places[0]), (&plain, places[1])].map(|(program, panic)| {
            let data = read(program);
            let (place, _) = code(&data, panic);
            data[place..place + 8].to_vec()
        });
        assert_eq!(functions[0], functions[1], "{linker}: another function");
        for (program, panic) in [(&named, places[0]), (&plain, places[1])] {
            let mut data = read(program);
            let start = address(&addresses(&data), "tessera_fn_0");
            let (place, room) = code(&data, start);
            assert!(room >= 53);
            let patch = call_with_place(start, panic);
            data[place..place + patch.len()].copy_from_slice(&patch);
            fs::write(program, data).unwrap();
            for backtrace in [None, Some("0"), Some("1"), Some("full")] {
                let mut command = Command::new(program);
                command.arg("-").env_remove("RUST_BACKTRACE");
                if let Some(value) = backtrace {
                    command.env("RUST_BACKTRACE", value);
                }
                let output = run(&mut command, "7");
                let error = String::from_utf8_lossy(&output.stderr);
                let label = format!("{program:?} {backtrace:?}: {error}");
                assert_eq!(output.status.signal(), Some(6), "{label}");
                assert!(output.stdout.is_empty(), "{label}");
                assert!(error.contains("panicked at here:7:1"), "{label}");
                assert!(error.contains("on a `None` value"), "{label}");
                assert_eq!(
                    error.ends_with("\nnative Tessera programs print no backtrace\n"),
                    matches!(backtrace, Some("1" | "full")),
                    "{label}"
                );
                assert!(!error.contains("stack backtrace"), "{label}");
                assert!(!error.contains("unwrap_failed"), "{label}");
            }
        }
    }
}

/// Code at `start` that calls `panic` with the place `here:7:1`.
fn call_with_place(start: u64, panic: u64) -> Vec<u8> {
    let mut code = Vec::new();
    code.extend([0x48, 0x83, 0xec, 0x28]); // sub $40,%rsp
    code.extend([0x48, 0x8d, 0x05, 0x26, 0, 0, 0]); // lea text(%rip),%rax
    code.extend([0x48, 0x89, 0x04, 0x24]); // mov %rax,(%rsp)
    code.extend([0x48, 0xc7, 0x44, 0x24, 8, 4, 0, 0, 0]); // movq $4,8(%rsp)
    code.extend([0x48, 0xb8, 7, 0, 0, 0, 1, 0, 0, 0]); // movabs $line and column,%rax
    code.extend([0x48, 0x89, 0x44, 0x24, 0x10]); // mov %rax,16(%rsp)
    code.extend([0x48, 0x89, 0xe7]); // mov %rsp,%rdi
    code.push(0xe8); // call unwrap_failed
    let next = start + code.len() as u64 + 4;
    code.extend((panic.wrapping_sub(next) as i32).to_le_bytes());
    code.extend([0x0f, 0x0b]); // ud2
    assert_eq!(code.len(), 49);
    code.extend(b"here");
    code
}

/// What a debugger reads is the only difference that `--symbols` makes: the same
/// output, failures, places and status, plain and as JSON, for every launcher,
/// backend and linker.
#[test]
fn programs_do_the_same_with_and_without_symbols() {
    const FAILS: &str = r#"use std.task
use std.io (printOrFail as print)
item(n: Int, x: Int) → Int ← quotient(x, n - x)
held(n: Int) → Int ← sum(task.mapConcurrent(2, x ↦ item(n, x), [1, 2, 3, 4], []))
main(n: Int) → Int ←
  _ ← print("start")
  task.bracket(n, held, (n, how) ↦ print("released"))
"#;
    let package = Package::new();
    let fallible = package.source("fallible.tes", FALLIBLE);
    let array = package.source("array.tes", "main(xs: Vec F64 n) → Vec F64 n ← exp(xs)\n");
    let fails = package.source("fails.tes", FAILS);
    let requests = package.source("requests.tes", include_str!("fixtures/network/get.tes"));
    let mut linkers = vec!["system", "builtin"];
    linkers.extend(mold().then_some("mold"));
    for (name, source, grants, inputs) in [
        ("scalar", &fallible, &[][..], &["7", "0", "x"][..]),
        ("array", &array, &[], &["[[1,0]]", "[[1e999]]", "[1"]),
        ("tasks", &fails, &["--stdout"], &["9", "3", "x"]),
        ("ungranted", &fails, &[], &["9"]),
        (
            "requests",
            &requests,
            &[
                "--net-connect=http,127.0.0.1,127.0.0.1:1",
                "--net-connect=http,here,127.0.0.1:1",
                "--net-resolve=here,1",
                "--net-host=here,127.0.0.1",
            ],
            &[
                r#"["http://127.0.0.1:1/", 9]"#,
                r#"["http://here:1/", 9]"#,
                r#"["https://127.0.0.1/", 9]"#,
                "0",
            ],
        ),
    ] {
        for backend in distribution::llvm_helper::backends() {
            for linker in &linkers {
                let label = format!("{name}-{backend}-{linker}");
                let [named, plain] =
                    ["named", "plain"].map(|kind| package.path(&format!("{label}-{kind}")));
                let [first, second] = [
                    package.build(source, &named, linker, backend),
                    package.plain(source, &plain, linker, backend),
                ]
                .map(|mut build| {
                    let built = build.arg("--dependency-inventory").output().unwrap();
                    success(&built);
                    let mut report: serde_json::Value =
                        serde_json::from_slice(&built.stdout).unwrap();
                    report["artifact"] = "".into();
                    report
                });
                assert_eq!(first, second, "{label}");
                let mut failed = 0;
                for input in inputs {
                    for json in [None, Some("--json")] {
                        let outputs = [&named, &plain].map(|program| {
                            let mut command = Command::new(program);
                            command.args(grants).args(json).arg("-");
                            command.env("RUST_BACKTRACE", "1");
                            run(&mut command, input)
                        });
                        assert_eq!(outputs[0], outputs[1], "{label} {input}");
                        failed += usize::from(!outputs[0].status.success());
                    }
                }
                assert!(failed > 0, "{label}: no failure was compared");

                let (named, plain) = (read(&named), read(&plain));
                let saved = named.len() - plain.len();
                assert!(saved > 40_000, "{label}: only {saved} bytes");
                let [all, few] = [&named, &plain].map(|data| addresses(data));
                let runtime = |names: &[(String, u64)]| {
                    let inner = names
                        .iter()
                        .filter(|(name, _)| name.contains("tessera_native_launcher"));
                    inner.count()
                };
                assert!(runtime(&all) > 50, "{label}: {}", runtime(&all));
                assert_eq!(runtime(&few), 0, "{label}");
                for names in [&all, &few] {
                    address(names, "main");
                    address(names, "tessera_fn_0");
                }
                // Its first entry is empty: index 0 means no symbol.
                for data in [&named, &plain] {
                    use object::{Object, ObjectSection};
                    let file = object::File::parse(&data[..]).unwrap();
                    let table = file.section_by_name(".symtab").unwrap();
                    assert_eq!(table.data().unwrap()[..24], [0; 24], "{label}");
                }
                let (tables, left) = (unwinding(&named), unwinding(&plain));
                assert!(tables > 20_000, "{label}: {tables}");
                assert!(left < 1000, "{label}: {left}");
                // Without the tables nothing may point at them.
                let index = |data: &[u8]| {
                    use object::{
                        LittleEndian, elf,
                        read::elf::{FileHeader, ProgramHeader},
                    };
                    let header = elf::FileHeader64::<LittleEndian>::parse(data).unwrap();
                    let segments = header.program_headers(LittleEndian, data).unwrap();
                    let mut kinds = segments.iter().map(|segment| segment.p_type(LittleEndian));
                    kinds.any(|kind| kind == elf::PT_GNU_EH_FRAME)
                };
                assert!(index(&named) && !index(&plain), "{label}");
            }
        }
    }
}

/// The bytes of unwinding tables in a file.
fn unwinding(program: &[u8]) -> u64 {
    use object::{Object, ObjectSection};
    let file = object::File::parse(program).unwrap();
    let tables = file.sections().filter(|section| {
        let name = section.name().unwrap_or_default();
        name.starts_with(".eh_frame") || name == ".gcc_except_table"
    });
    tables.map(|section| section.size()).sum()
}

fn run(command: &mut Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).ok();
    child.wait_with_output().unwrap()
}

/// The function of std that prints backtraces is found by its path. If it is not
/// there exactly once, or used in a way that is not known, nothing is changed.
#[test]
fn a_launcher_that_is_not_as_expected_is_left_alone() {
    use distribution::backtraces::{PRINTER, silence};
    let package = Package::new();
    let object = read(package.path("runtime").join("launcher-v1.o"));
    let line = |name: &str| format!("{name} t 0 10\n");
    let refused = |mangled: &str, readable: &str| silence(&object, mangled, readable).unwrap_err();
    let other = line("core::fmt::Display");
    assert_eq!(
        refused(&other, &other),
        format!("the launcher has 0 functions {PRINTER}, not one")
    );
    let twice = line(PRINTER).repeat(2);
    assert_eq!(
        refused(&twice, &twice),
        format!("the launcher has 2 functions {PRINTER}, not one")
    );
    // A longer name is another function.
    let longer = line(&format!("{PRINTER}::{{closure#0}}"));
    assert!(refused(&longer, &longer).contains("has 0 functions"));
    let readable = line(PRINTER);
    assert_eq!(
        refused(&line("missing"), &readable),
        "the launcher does not define missing once"
    );
    // Nothing refers to it any more, because the package has redirected it.
    let names = addresses(&object);
    let printer = names
        .iter()
        .find(|(name, _)| name.contains("16DisplayBacktrace"));
    let printer = &printer
        .expect("the function itself is still in the object")
        .0;
    assert_eq!(
        refused(&line(printer), &readable),
        format!("nothing refers to {printer}")
    );
    // One that programs call directly can be redirected, and once only.
    let main = silence(&object, &line("tessera_no_backtrace_v1"), &readable).unwrap();
    assert_eq!(main.len(), object.len());
}

/// The F32 functions of libm that a program binds, with their versions.
fn math_imports(program: &Path) -> Vec<String> {
    let output = Command::new("nm").arg("-D").arg(program).output().unwrap();
    success(&output);
    let text = String::from_utf8(output.stdout).unwrap();
    let symbols = text.lines().filter_map(|line| line.split(' ').next_back());
    let known = ["expf@", "logf@"];
    let mut found: Vec<_> = symbols
        .filter(|symbol| known.iter().any(|name| symbol.starts_with(name)))
        .map(str::to_owned)
        .collect();
    found.sort();
    found
}

/// glibc has two versions of `expf`. With every linker, a program must bind the one
/// that the interpreter binds. That can be an indirect function, which the loader
/// resolves at start under `-z now`.
#[test]
fn f32_math_binds_the_functions_of_the_interpreter() {
    let package = Package::new();
    let source = package.source("softmax.tes", SOFTMAX);
    let expected = ["expf@GLIBC_2.27"];
    assert_eq!(math_imports(Path::new(TESSERA)), expected);
    let run = |command: &mut Command| {
        let mut child = command
            .args(["--dims", "m=2,n=3"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(b"0.5 -1.25 3 100 -3e38 99").unwrap();
        drop(input);
        let output = child.wait_with_output().unwrap();
        success(&output);
        output.stdout
    };
    let mut reference = Command::new(TESSERA);
    let reference = run(reference.arg("run").arg(&source).arg("-"));
    let mut linkers = vec!["system", "builtin"];
    linkers.extend(mold().then_some("mold"));
    for backend in distribution::llvm_helper::backends() {
        for linker in &linkers {
            let output = package.path(&format!("softmax-{backend}-{linker}"));
            let mut build = package.build(&source, &output, linker, backend);
            success(&build.output().unwrap());
            assert_eq!(math_imports(&output), expected, "{backend} {linker}");
            for now in ["", "1"] {
                let mut program = Command::new(&output);
                assert_eq!(run(program.env("LD_BIND_NOW", now)), reference);
            }
        }
    }
}

/// Each of these faults keeps a valid file. The audit must see all of them.
#[test]
fn the_audit_notices_single_faults() {
    let package = Package::new();
    let words = Path::new(ROOT).join("examples/std-word-count.tes");
    let captured = package.capture(&words, &[], "system", "cranelift");
    let image = package.image(&captured.launcher);
    let launcher = read(package.path("runtime").join(&captured.launcher));
    let objects = [&captured.kernel[..], &captured.metadata];
    let (good, _) = package.audit(&captured);
    let changes = link_audit::faults(&good, &captured.linked, &captured.kernel);
    assert!(changes.len() >= 11, "{}", changes.len());
    std::panic::set_hook(Box::new(|_| {}));
    let missed: Vec<_> = changes
        .into_iter()
        .filter(|(_, bad)| {
            assert!(bad.len() == good.len() && *bad != good);
            let audit = || link_audit::audit(&image, bad, &captured.linked, &objects, &launcher);
            std::panic::catch_unwind(audit).is_ok()
        })
        .map(|(name, _)| name)
        .collect();
    drop(std::panic::take_hook());
    assert!(missed.is_empty(), "{missed:?}");
}

/// Links that a suite run collected: `cc_capture.py` in performance/self-link.
#[test]
#[ignore = "needs TESSERA_LINK_AUDIT, a directory of captured links"]
fn captured_links_mean_the_same() {
    let package = Package::new();
    let root = std::env::var_os("TESSERA_LINK_AUDIT").expect("TESSERA_LINK_AUDIT");
    let mut totals = link_audit::Compared::default();
    let (mut count, mut launchers) = (0, std::collections::BTreeMap::new());
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        println!("{}", path.display());
        let captured = Captured::open(&path);
        let theirs = read(path.join("launcher.o"));
        let ours = read(package.path("runtime").join(&captured.launcher));
        assert!(theirs == ours, "{path:?} has another launcher");
        let (_, compared) = package.audit(&captured);
        totals.references += compared.references;
        totals.calls += compared.calls;
        totals.bytes += compared.bytes;
        totals.dropped += compared.dropped;
        count += 1;
        *launchers.entry(captured.launcher).or_insert(0) += 1;
    }
    println!("{count} links agree {launchers:?} {totals:?}");
}

/// The program must run however its loader is asked to work.
#[test]
fn finished_programs_run_with_auditing_and_eager_binding() {
    let package = Package::new();
    let source = package.source("fallible.tes", FALLIBLE);
    let library = package.path("audit.so");
    // An entry and an exit function make the loader keep the call table lazy.
    let audit = package.source(
        "audit.c",
        "#define _GNU_SOURCE
#include <link.h>
#include <unistd.h>
unsigned la_version(unsigned v) { return v; }
unsigned la_objopen(struct link_map *m, Lmid_t l, uintptr_t *c) {
    return LA_FLG_BINDTO | LA_FLG_BINDFROM;
}
Elf64_Addr la_x86_64_gnu_pltenter(Elf64_Sym *s, unsigned n, uintptr_t *r, uintptr_t *d,
    La_x86_64_regs *regs, unsigned *flags, const char *name, long *frame) {
    static int once; if (!once++) write(2, \"audited\\n\", 8);
    return s->st_value;
}
",
    );
    let mut cc = Command::new("cc");
    cc.args(["-shared", "-fPIC", "-w", "-o"])
        .arg(&library)
        .arg(audit);
    success(&cc.output().unwrap());
    let program = package.path("program");
    success(
        &package
            .build(&source, &program, "builtin", "cranelift")
            .output()
            .unwrap(),
    );
    let input = package.source("input", "5");
    for (name, value) in [
        ("NONE", "".as_ref()),
        ("LD_AUDIT", library.as_os_str()),
        ("LD_BIND_NOW", "1".as_ref()),
        ("LD_PRELOAD", library.as_os_str()),
        ("LD_PROFILE", "libc.so.6".as_ref()),
    ] {
        let run = Command::new(&program)
            .arg(&input)
            .env(name, value)
            .env("LD_PROFILE_OUTPUT", package.dir.path())
            .output()
            .unwrap();
        success(&run);
        assert_eq!(String::from_utf8_lossy(&run.stdout), "⟨result: 21⟩\n");
    }
}

/// Compile C or assembly and return the object.
fn compile(package: &Package, text: &str, flags: &[&str]) -> Vec<u8> {
    let kind = if text.starts_with('.') { "s" } else { "c" };
    let source = package.source(&format!("unit.{kind}"), text);
    let object = package.path("unit.o");
    let mut cc = Command::new("cc");
    cc.args(["-O1", "-fPIC", "-w", "-c", "-Wa,-mx86-used-note=no"]);
    cc.args(["-fcf-protection=none", "-fno-stack-protector"]);
    success(
        &cc.args(flags)
            .arg(source)
            .arg("-o")
            .arg(&object)
            .output()
            .unwrap(),
    );
    read(object)
}

#[test]
fn unknown_input_is_refused() {
    let package = Package::new();
    let source = package.source("fallible.tes", FALLIBLE);
    let captured = package.capture(&source, &[], "system", "cranelift");
    let image = package.image(&captured.launcher);
    let program = [&captured.kernel[..], &captured.metadata];
    let link = |extra: &[u8]| finish_image(&image, &[program[0], program[1], extra]);
    link(&compile(
        &package,
        "int helper(int x) { return x + 1; }",
        &[],
    ))
    .unwrap();
    for (text, expected) in [
        (
            "extern int f(void); int g(void) { return f(); }",
            "undefined symbol f: the builtin linker supplies only",
        ),
        (
            "extern int puts(char *); int g(char *s) { return puts(s); }",
            "undefined symbol puts",
        ),
        (
            "int tessera_fn_0(void) { return 0; }",
            "duplicate symbol tessera_fn_0",
        ),
        // The runtime, the launcher and the C library already have these.
        (
            "int nc_utf8_len_v1(void) { return 0; }",
            "duplicate symbol nc_utf8_len_v1",
        ),
        ("int main(void) { return 0; }", "duplicate symbol main"),
        ("int read(void) { return 0; }", "duplicate symbol read"),
        (
            "int tessera_import_exp(void) { return 0; }",
            "duplicate symbol tessera_import_exp",
        ),
        (
            "__attribute__((weak)) int f(void) { return 0; }",
            "unsupported weak or unique symbol f",
        ),
        (
            "extern __attribute__((weak)) int f(void); int g(void) { return f ? f() : 0; }",
            "unsupported weak reference f",
        ),
        (
            "_Thread_local int t = 3; int *f(void) { return &t; }",
            "unsupported thread-local section .tdata",
        ),
        ("int v = 3;", "unsupported writable section .data"),
        ("int v[9];", "unsupported writable section .bss"),
        ("int x; int *const f = &x;", "unsupported writable section"),
        (
            "__attribute__((constructor)) void f(void) {}",
            "unsupported writable section .init_array",
        ),
        (
            ".section .preinit_array,\"aw\",@preinit_array\n.quad 0\nx:\n",
            "unsupported writable section .preinit_array",
        ),
        (
            ".section .ctors,\"aw\",@progbits\n.quad 0\nx:\n",
            "unsupported writable section .ctors",
        ),
        (
            ".section .init,\"ax\",@progbits\nnop\nx:\n",
            "unsupported loaded section .init",
        ),
        (
            ".section .rodata.x,\"a\",@init_array\n.quad 0\nx:\n",
            "unsupported type 0xe flags 0x2 in section .rodata.x",
        ),
        (
            ".section .text.x,\"axG\",@progbits,g,comdat\nnop\nx:\n",
            "unsupported type 0x11 in section .group",
        ),
        (
            ".section .note.x,\"a\",@note\n.long 0\nx:\n",
            "unsupported loaded section .note.x",
        ),
        (
            ".section .note.GNU-stack,\"x\",@progbits\nx:\n",
            "an object asks for an executable stack",
        ),
        (
            ".text\n.globl f\n.type f,@gnu_indirect_function\nf: ret\n",
            "unsupported symbol f of type 10",
        ),
        (".globl f\nf = 3\n", "unsupported symbol f of type 0"),
        (".comm f,8,8\n", "unsupported symbol f of type 1"),
        (".text\n.quad f\nf:\n", "unsupported relocation type 1"),
        (
            ".text\nmovl $f, %eax\nf:\n",
            "unsupported relocation type 10",
        ),
        (
            ".text\ncmpq main@GOTPCREL(%rip), %rax\nx:\n",
            "undefined symbol main",
        ),
        (
            ".text\ncmpq nc_utf8_len_v1@GOTPCREL(%rip), %rax\nx:\n",
            "unsupported relocation type",
        ),
        // The instruction would load the word after the address.
        (
            ".text\nmovq nc_utf8_len_v1@GOTPCREL+4(%rip), %rax\nx:\n",
            "unsupported relocation type",
        ),
        (
            ".text\ncall *nc_utf8_len_v1@GOTPCREL+4(%rip)\nx:\n",
            "unsupported relocation type",
        ),
    ] {
        let error = link(&compile(&package, text, &["-fno-common"])).unwrap_err();
        assert!(error.contains(expected), "{text}\n{error}");
    }
    for (objects, expected) in [
        (
            &program[..1],
            "the program does not define tessera_launcher_entry_v1",
        ),
        (&program[1..], "undefined symbol tessera_fn_0"),
        (&[&image[..], program[1]][..], "not an x86-64 relocatable"),
    ] {
        let error = finish_image(&image, objects).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
    let finished = finish_image(&image, &program).unwrap();
    for (image, expected) in [
        (
            program[0],
            "it is not an x86-64 position-independent executable",
        ),
        // A finished program has no openings left.
        (&finished, "duplicate symbol tessera_fn_0"),
        (&image[..image.len() / 2], "invalid launcher image"),
        (&image[..image.len() - 1], "invalid launcher image"),
    ] {
        let error = finish_image(image, &program).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
}

/// The package pins the images, so damage never reaches the linker. If it did,
/// it must be an error or a wrong file, not a crash of the compiler.
#[test]
fn damaged_input_never_panics() {
    let package = Package::new();
    let source = package.source("fallible.tes", FALLIBLE);
    let captured = package.capture(&source, &[], "system", "cranelift");
    let files = [
        package.image(&captured.launcher),
        captured.kernel,
        captured.metadata,
    ];
    let run = |files: &[Vec<u8>; 3]| finish_image(&files[0], &[&files[1], &files[2]]);
    let good = run(&files).unwrap();
    let mut seed = 1u64;
    let mut next = |limit: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % limit
    };
    let mut refused = 0;
    for round in 0..1500 {
        let mut files = files.clone();
        let file = &mut files[round % 3];
        // Headers and tables are near both ends, so aim there more often.
        let near = file.len().min(4096);
        let at = match next(4) {
            0 => next(near),
            1 => file.len() - 1 - next(near),
            _ => next(file.len()),
        };
        if round % 8 == 0 {
            file.truncate(at);
        } else {
            file[at] ^= 1 << next(8);
        }
        refused += usize::from(run(&files).is_err());
    }
    assert!(refused > 100, "{refused}");
    assert!(run(&files).unwrap() == good);
}

#[test]
fn images_are_checked_when_packaged_and_when_used() {
    let package = Package::new();
    let source = package.source("fallible.tes", FALLIBLE);
    let output = package.path("program");
    let image = package.image("launcher-v1.o");
    check_image(&image).unwrap();
    // A piece must not lie where a program could change it.
    let mut open = image.clone();
    let headers = 64..64 + 56 * usize::from(u16::from_le_bytes([image[56], image[57]]));
    let protected = headers
        .step_by(56)
        .find(|&at| image[at..at + 4] == 0x6474_e552u32.to_le_bytes());
    let size = protected.unwrap() + 32;
    open[size..size + 8].copy_from_slice(&0x1000u64.to_le_bytes());
    let error = check_image(&open).unwrap_err();
    assert!(
        error.contains("a piece is not in read-only memory"),
        "{error}"
    );
    // A name from a newer C library, of the same length.
    let version = b"\0GLIBC_2.34\0";
    let at = image.windows(version.len()).position(|w| w == version);
    let mut newer = image.clone();
    newer[at.unwrap() + 10] = b'5';
    let error = check_image(&newer).unwrap_err();
    assert!(error.contains("needs GLIBC_2.35 of libc.so.6"), "{error}");
    assert!(error.contains("__libc_start_main"), "{error}");
    assert!(error.contains("must run with glibc 2.34"), "{error}");

    let refuse = |expected: &str| {
        let result = package
            .build(&source, &output, "builtin", "cranelift")
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && !output.exists());
        assert!(error.contains(expected), "{error}");
        assert!(result.stdout.is_empty());
    };
    let path = package.path("runtime/launcher-v1.image");
    fs::remove_file(&path).unwrap();
    refuse("native-launcher-v1-image");
    let mut altered = image.clone();
    altered[5000] ^= 1;
    fs::write(&path, altered).unwrap();
    refuse("is not the one this package requires: size or SHA-256 differs");
    fs::write(&path, &image).unwrap();

    // Without a file at the destination a build works, and never replaces one.
    let build = || {
        package
            .build(&source, &output, "builtin", "cranelift")
            .env("PATH", package.path("empty"))
            .output()
            .unwrap()
    };
    let built = build();
    success(&built);
    let text = format!("Built {} with the builtin linker\n", output.display());
    assert_eq!(String::from_utf8_lossy(&built.stdout), text);
    let first = read(&output);
    let again = build();
    assert!(!again.status.success());
    let error = String::from_utf8_lossy(&again.stderr).into_owned();
    assert!(
        error.contains("without replacing an existing file"),
        "{error}"
    );
    assert!(read(&output) == first);
    let left = fs::read_dir(package.dir.path()).unwrap();
    let left = left.filter(|entry| {
        let name = entry.as_ref().unwrap().file_name();
        name.to_string_lossy().starts_with(".tessera-link-")
    });
    assert_eq!(left.count(), 0);

    // A package from before the images existed says so.
    for name in ["runtime/runtime-manifest.json", "requirement.json"] {
        let text = fs::read_to_string(package.path(name)).unwrap();
        fs::write(package.path(name), text.replace("launcher-images-v3", "zz")).unwrap();
    }
    fs::remove_file(&output).unwrap();
    refuse("the runtime package has no launcher images, which --linker builtin needs");
}

/// Tasks that switch all the time, and one that prints on a stack of its own.
const SWITCHING: &str = r#"use std.task
use std.time as clock
use std.io (printOrFail as print)
turns(n: Int, unit: Unit) → Int ← iterate(turn, n, 0)
turn(n: Int) → Int ←
  _ ← task.yield()
  _ ← clock.sleep(clock.nanoseconds(1000))
  n + 1
line(unit: Unit) → Int ←
  _ ← print("in a task")
  1
main(n: Int) → Int ←
  both ← task.both(line, turns(3), ["io.stdout", "time.timer"])
  _ ← print("switching")
  more ← task.both(turns(n), turns(n), ["time.timer"])
  both.0 + more.1
"#;

/// Prints, but first uses up the stack of a task and sends a signal there.
const DEEP: &str = r#"
#include <alloca.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
extern char **environ;
uint32_t __real_nc_effect_text_v1(const uint64_t *, uint64_t *, uint64_t *);
uint32_t __wrap_nc_effect_text_v1(const uint64_t *a, uint64_t *r, uint64_t *f)
{
    char here, line[512];
    uintptr_t at = (uintptr_t)&here, away = (uintptr_t)environ - at;
    unsigned long low = 0, high = 0;
    if (!getenv("DEEP") || away < (64 << 20))
        return __real_nc_effect_text_v1(a, r, f);
    FILE *maps = fopen("/proc/self/maps", "r");
    while (fgets(line, sizeof line, maps))
        if (sscanf(line, "%lx-%lx", &low, &high) == 2 && low <= at && at < high)
            break;
    fclose(maps);
    /* The mapping begins above the guard. */
    size_t size = (uintptr_t)alloca(16) - low - 512;
    volatile char *space = alloca(size);
    for (size_t page = size; page > 4096; page -= 4096)
        space[page - 1] = 1;
    space[0] = 1;
    register long number __asm__("rax") = 39, id;
    __asm__ volatile("syscall" : "+a"(number) : : "rcx", "r11", "memory");
    id = number;
    __asm__ volatile("syscall" : : "a"(62L), "D"(id), "S"((long)SIGTERM) : "rcx", "r11", "memory");
    _exit(77);
}
"#;

/// The form for programs that handle signals, in a program without a bracket
/// that names the other form. Nothing is held, so a signal ends the process as
/// before, but now by way of the handler.
#[test]
fn the_form_for_signals_handles_them_on_a_stack_of_its_own() {
    let package = Package::new();
    let source = package.source("switching.tes", SWITCHING);
    // Two frames of the kernel and the handlers fit on the launcher's 64 KiB.
    let frame = unsafe { libc::getauxval(51) }; // AT_MINSIGSTKSZ
    assert!(2 * frame + (16 << 10) <= 64 << 10, "{frame}");
    let args = ["--stdout", "--timer", "-"];
    let whole = "in a task\nswitching\n⟨result: 21⟩\n";
    let deep = compile(&package, DEEP, &["-fno-stack-protector", "-Wno-all"]);
    for backend in distribution::llvm_helper::backends() {
        let captured = package.capture(&source, &["--native-effects"], "system", backend);
        let own = [&captured.kernel[..], &captured.metadata];
        let metadata = for_signals(&package, &captured.metadata);
        let objects = [&captured.kernel[..], &metadata];
        let image = package.image(&captured.launcher);
        let finished = finish_image(&image, &objects).unwrap();
        // Only this program has the code that handles signals.
        let names = [&finish_image(&image, &own).unwrap(), &finished].map(|p| addresses(p));
        let handles = |names: &[(String, u64)]| {
            let parts = ["7signals6handle", "7signals5sleep", "form_flat_stop"];
            let has = |part| names.iter().any(|(name, _)| name.contains(part));
            parts.map(has)
        };
        let [without, with] = names.each_ref().map(|names| handles(names));
        assert_eq!([without, with], [[false; 3], [true; 3]]);

        let launcher = package.path("runtime").join(&captured.launcher);
        let link = |name: &str, extra: &[&[u8]], flags: &[&str]| {
            let program = package.path(&format!("{name}-{backend}"));
            let mut cc = Command::new("cc");
            for (index, object) in objects.iter().chain(extra).enumerate() {
                let path = package.path(&format!("{name}-{backend}-{index}.o"));
                fs::write(&path, object).unwrap();
                cc.arg(path);
            }
            let cc = cc.arg(&launcher).args(flags).arg("-Wl,--gc-sections");
            success(&cc.arg("-o").arg(&program).output().unwrap());
            program
        };
        let builtin = package.path(&format!("builtin-{backend}"));
        fs::write(&builtin, &finished).unwrap();
        fs::set_permissions(&builtin, fs::Permissions::from_mode(0o755)).unwrap();
        for program in [&builtin, &link("system", &[], &[])] {
            let run = execute(program, &args, "20");
            success(&run);
            assert_eq!(String::from_utf8(run.stdout).unwrap(), whole);
            assert!(run.stderr.is_empty());
            // Wherever the program is, also between two stacks.
            for moment in 0..40 {
                let mut child = Command::new(program)
                    .args(args)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap();
                child.stdin.take().unwrap().write_all(b"1000000").unwrap();
                let mut line = [0; 20];
                child
                    .stdout
                    .as_mut()
                    .unwrap()
                    .read_exact(&mut line)
                    .unwrap();
                assert_eq!(caught(&child), [true; 3]);
                std::thread::sleep(std::time::Duration::from_micros(moment * 37));
                let signal = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP][moment as usize % 3];
                assert_eq!(unsafe { libc::kill(child.id() as i32, signal) }, 0);
                let output = child.wait_with_output().unwrap();
                assert_eq!(output.status.signal(), Some(signal), "{output:?}");
                assert!(output.stderr.is_empty(), "{output:?}");
            }
        }
        // The metadata says which form it needs.
        for (kernel, metadata, form) in [
            (&captured.kernel, &metadata, "tessera_launcher_form_flat_v1"),
            (
                &captured.kernel,
                &captured.metadata,
                "tessera_launcher_form_flat_stop_v1",
            ),
        ] {
            let metadata = named(&package, metadata, form);
            let program = package.path(&format!("misnamed-{backend}"));
            fs::write(
                &program,
                finish_image(&image, &[&kernel[..], &metadata]).unwrap(),
            )
            .unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
            let run = execute(&program, &args, "20");
            assert_eq!(run.status.code(), Some(1), "{run:?}");
            let error = "the program does not name the launcher form that its metadata needs\n";
            assert_eq!(String::from_utf8(run.stderr).unwrap(), error);
        }
        let program = link("deep", &[&deep], &["-Wl,--wrap=nc_effect_text_v1"]);
        success(&execute(&program, &args, "20"));
        let deep = [&["DEEP=1", program.to_str().unwrap()], &args[..]].concat();
        let output = execute(Path::new("/usr/bin/env"), &deep, "20");
        assert_eq!(output.status.signal(), Some(libc::SIGTERM), "{output:?}");
    }
}

/// Whether a process handles SIGHUP, SIGINT and SIGTERM.
fn caught(child: &std::process::Child) -> [bool; 3] {
    let status = fs::read_to_string(format!("/proc/{}/status", child.id())).unwrap();
    let mask = status.lines().find_map(|line| line.strip_prefix("SigCgt:"));
    let mask = u64::from_str_radix(mask.unwrap().trim(), 16).unwrap();
    [libc::SIGHUP, libc::SIGINT, libc::SIGTERM].map(|signal| mask >> (signal - 1) & 1 != 0)
}

/// The metadata object of a provider program, for the form that handles
/// signals.
fn for_signals(package: &Package, metadata: &[u8]) -> Vec<u8> {
    let (old, new) = (b"TSLAUNE2", b"TSLAUNG2");
    let at = metadata.windows(8).position(|bytes| bytes == old).unwrap();
    let mut metadata = metadata.to_vec();
    metadata[at..at + 8].copy_from_slice(new);
    named(package, &metadata, "tessera_launcher_form_flat_stop_v1")
}

/// The same metadata object, but it names this form.
fn named(package: &Package, metadata: &[u8], form: &str) -> Vec<u8> {
    let path = package.path("named.o");
    fs::write(&path, metadata).unwrap();
    let mut objcopy = Command::new("objcopy");
    for old in ["flat", "flat_stop"].map(|old| format!("tessera_launcher_form_{old}_v1")) {
        if old != form {
            objcopy.arg(format!("--redefine-sym={old}={form}"));
        }
    }
    success(&objcopy.arg(&path).output().unwrap());
    read(path)
}
